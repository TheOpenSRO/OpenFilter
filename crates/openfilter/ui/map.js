// The map lives in the same authenticated panel as the Players page.
// Coordinates are in tiles, east to the right and north up. See TrueSRO
// docs/protocol/minimap.md and server/internal/worldmap/local.go.
// The most names the Follow list offers; the search narrows it.
const FOLLOW_MAX = 500;

function createWorldMap() {
  const canvas = $('map-canvas');
  const ctx = canvas.getContext('2d');
  const follow = $('map-follow');
  const area = $('map-area');
  const floor = $('map-floor');
  const layers = new Map();
  let layer = 0;
  const mobs = $('map-mobs');
  const players = $('map-players');
  const inspect = $('map-inspect');
  const cache = new Map();
  const loading = new Set();
  let wanted = new Set();
  let epoch = 0, request = 0, scheduled = false;
  let regions = [], overview = [], people = [], animals = null;
  let dots = [], roster = '', hover = null, drag = null;
  let cx = 0, cy = 0, scale = 0, minimum = 1;
  let width = 0, height = 0;

  function reset() {
    epoch++;
    request++;
    regions = [];
    layers.clear();
    layer = 0;
    area.replaceChildren();
    floor.replaceChildren();
    $('map-layers').hidden = true;
    people = [];
    overview = [];
    animals = null;
    dots = [];
    roster = '';
    hover = drag = null;
    scale = 0;
    wanted.clear();
    for (const tile of cache.values()) tile?.close();
    cache.clear();
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    inspect.hidden = true;
    inspect.textContent = $('map-count').textContent = $('map-service').textContent = '';
    follow.replaceChildren(new Option('Follow player…', ''));
    players.checked = true;
    mobs.checked = false;
    for (const id of ['kind', 'search', 'rank', 'species']) $('map-' + id).value = '';
  }

  function schedule() {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => {
      scheduled = false;
      if (page === 'map' && token && scale && regions.length) draw();
    });
  }

  // Queue only the current viewport, dropping obsolete work on each pan.
  async function fetchTile(key, generation) {
    loading.add(key);
    let tile = null;
    try {
      const r = await fetch(API + '/map/tiles/' + key, {
        headers: { Authorization: 'Bearer ' + token }, cache: 'no-store',
      });
      if (r.ok) tile = await createImageBitmap(await r.blob());
      else if (r.status === 401 && generation === epoch) signOut('The token was not accepted.');
    } catch (e) {
      // Missing or unreadable regions leave a gap. Reload retries them.
    } finally {
      loading.delete(key);
      if (generation === epoch) cache.set(key, tile);
      else tile?.close();
      schedule();
    }
  }

  function terrain() {
    const span = scale < 100 ? 8 : 1;
    const next = new Set();
    for (const id of span === 8 ? overview : regions) {
      const x = Math.round(width / 2 + ((id & 255) - cx) * scale);
      const y = Math.round(height / 2 + (-(id >> 8) - span - cy) * scale);
      const size = Math.ceil(span * scale);
      if (x >= width || y >= height || x + size <= 0 || y + size <= 0) continue;
      const key = span + '/' + (layer * 65536 + id);
      next.add(key);
      const tile = cache.get(key);
      if (tile) ctx.drawImage(tile, x, y, size, size);
    }
    wanted = next;
    for (const [key, tile] of cache) {
      if (cache.size <= 160) break;
      if (!wanted.has(key)) {
        cache.delete(key);
        tile?.close();
      }
    }
    for (const key of wanted) {
      if (loading.size >= 5) break;
      if (!cache.has(key) && !loading.has(key)) fetchTile(key, epoch);
    }
  }

  function draw() {
    ctx.clearRect(0, 0, width, height);
    terrain();
    ctx.font = 'bold 13px system-ui';
    ctx.strokeStyle = '#102026';
    let nearest = null, distance = 144;
    for (const d of dots) {
      const x = width / 2 + (d.x - cx) * scale;
      const y = height / 2 + (d.y - cy) * scale;
      if (x < -6 || y < -6 || x > width + 6 || y > height + 6) continue;
      if (hover) {
        const dist = (hover.x - x) ** 2 + (hover.y - y) ** 2;
        if (dist <= distance) { distance = dist; nearest = d; }
      }
      if (d.mob) {
        const r = scale < 24 ? 1 : 2;
        ctx.fillStyle = '#ff895b';
        ctx.fillRect(x - r, y - r, 2 * r, 2 * r);
      } else {
        const tracked = d.name === follow.value;
        ctx.fillStyle = tracked ? '#ffdc54' : '#62e0ff';
        ctx.beginPath();
        ctx.arc(x, y, tracked ? 6 : 4, 0, Math.PI * 2);
        ctx.lineWidth = 1.8;
        ctx.stroke();
        ctx.fill();
        if (tracked || scale >= 110) {
          ctx.lineWidth = 3;
          ctx.strokeText(d.name, x + 8, y + 4);
          ctx.fillStyle = '#fff';
          ctx.fillText(d.name, x + 8, y + 4);
        }
      }
    }
    inspect.textContent = nearest ? nearest.name + ' · Lv ' + nearest.level + ' · ' + nearest.detail
      + ' · Region ' + nearest.region + ' (' + nearest.local + ')' : pointerPosition();
    inspect.hidden = !inspect.textContent;
  }

  function pointerPosition() {
    if (!hover || !scale) return '';
    const east = cx + (hover.x - width / 2) / scale;
    const north = -(cy + (hover.y - height / 2) / scale);
    const col = Math.floor(east), row = Math.floor(north);
    if (col < 0 || col > 255 || row < 0 || row >= (layer ? 256 : 128)) return '';
    const x = Math.floor((east - (layer ? 128 : col)) * 1920);
    const z = Math.floor((north - (layer ? 128 : row)) * 1920);
    const place = layer ? floorTitle(layers.get(layer)) : 'Region ' + (row * 256 + col);
    return place + ' · X ' + x + ' · Z ' + z;
  }

  function size() {
    width = canvas.clientWidth;
    height = canvas.clientHeight;
    if (!width || !height) return;
    const ratio = Math.min(devicePixelRatio || 1, 2);
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    if (regions.length && !scale) fit();
    schedule();
  }

  function fit() {
    if (!regions.length || !width || !height) return;
    const cols = regions.map(id => id & 255);
    const rows = regions.map(id => id >> 8);
    const west = Math.min(...cols), east = Math.max(...cols) + 1;
    const south = Math.min(...rows), north = Math.max(...rows) + 1;
    cx = (east + west) / 2;
    cy = -(north + south) / 2;
    minimum = Math.min(256, width / (east - west), height / (north - south)) * 0.94;
    scale = minimum;
    follow.value = '';
    schedule();
  }

  function zoom(factor, x = width / 2, y = height / 2) {
    if (!scale) return;
    if (follow.value) { x = width / 2; y = height / 2; }
    const next = Math.min(1024, Math.max(minimum, scale * factor));
    cx += (x - width / 2) * (1 / scale - 1 / next);
    cy += (y - height / 2) * (1 / scale - 1 / next);
    scale = next;
    schedule();
  }

  function pan(dx, dy) {
    if (!scale) return;
    follow.value = '';
    cx += dx / scale;
    cy += dy / scale;
    schedule();
  }

  function matches(input) {
    const search = input.value.toLowerCase().split(',').map(v => v.trim()).filter(Boolean);
    return text => !search.length || search.some(v => text.toLowerCase().includes(v));
  }

  function title(key) {
    return key.replace(/_/g, ' ').replace(/\b[a-z]/g, c => c.toUpperCase());
  }

  function floorTitle(item) {
    const match = item.floor.match(/_floor0*(\d+)$/);
    return item.label || (match ? 'Floor ' + match[1] : title(item.floor));
  }

  function selectLayer(id) {
    const item = layers.get(id);
    if (!item) return;
    layer = id;
    area.value = item.folder;
    floor.replaceChildren();
    for (const entry of layers.values()) {
      if (entry.folder !== item.folder) continue;
      const label = floorTitle(entry);
      const duplicate = [...layers.values()].some(other => other !== entry && other.folder === item.folder
        && floorTitle(other) === label);
      floor.add(new Option(duplicate ? label + ' · ' + title(entry.floor) : label, entry.id));
    }
    floor.value = String(id);
    floor.hidden = $('map-floor-label').hidden = !id;
    $('map-world').hidden = !id || !layers.has(0);
    $('map-fit').textContent = id ? 'Fit floor' : 'Fit world';
    $('map-layer-info').textContent = id && !item.regions.length ? 'Artwork only · no matching region'
      : id && item.needs_geometry ? 'Player floors need Data.pk2' : '';
    regions = item.tiles;
    overview = [...new Set(regions.map(tile => tile & 0xf8f8))];
    hover = drag = null;
    inspect.hidden = true;
    scale = 0;
    size();
    updateControls();
  }

  function configure(result) {
    if (result.regions.length) {
      layers.set(0, { id: 0, folder: '', floor: '', tiles: result.regions });
      area.add(new Option('World', ''));
    }
    const folders = new Set();
    for (const item of result.layers || []) {
      layers.set(item.id, item);
      if (!folders.has(item.folder)) {
        area.add(new Option(title(item.folder), item.folder));
        folders.add(item.folder);
      }
    }
    $('map-layers').hidden = !folders.size;
    selectLayer(layers.keys().next().value);
  }

  function changeLayer(id) {
    follow.value = '';
    selectLayer(id);
    filter();
  }

  area.onchange = () => changeLayer([...layers.values()].find(f => f.folder === area.value).id);
  floor.onchange = () => changeLayer(Number(floor.value));
  $('map-world').onclick = () => changeLayer(0);

  function locate() {
    const target = dots.find(d => !d.mob && d.name === follow.value);
    if (target) { cx = target.x; cy = target.y; }
    schedule();
  }

  function filter() {
    const playerMatches = matches($('map-search'));
    const mobMatches = matches($('map-species'));
    const kind = $('map-kind').value;
    const rank = $('map-rank').value;
    const matchesPlayer = p => (!kind || (kind === 'bot') === !!p.bot) && playerMatches(p.name + ' ' + p.zone);
    const selected = players.checked ? people.filter(matchesPlayer) : [];
    const names = [];
    let missing = 0;
    dots = [];
    const tracking = selected.find(p => p.name === follow.value);
    if (tracking && tracking.layer !== layer && layers.has(tracking.layer)) {
      selectLayer(tracking.layer);
      follow.value = tracking.name;
      scale = Math.max(scale, 160);
    }
    function add(region, x, z, name, level, detail, mob) {
      // Dungeon x and z are signed offsets from the origin at tile 128,128.
      const east = layer ? 128 : region & 255;
      const north = layer ? 128 : region >> 8;
      dots.push({ name, level, detail, mob, region, local: Math.floor(x) + ', ' + Math.floor(z),
        x: east + x / 1920, y: -north - z / 1920 });
    }
    if (!layer && mobs.checked && animals) {
      missing += animals.unmapped || 0;
      const accepted = animals.species.map(s => (!rank || rank.split(',').includes(String(s.rank)))
        && mobMatches(s.name + ' ' + s.code));
      for (const [id, index, region, x, z] of animals.mobs) {
        if (!accepted[index] || region >= 32768) continue;
        const s = animals.species[index];
        add(region, x, z, s.name || s.code, s.level, s.code + ' #' + id, true);
      }
    }
    const mobCount = dots.length;
    for (const p of selected) {
      const loc = p.local;
      if (!loc || !layers.has(p.layer) || !Number.isFinite(loc.x) || !Number.isFinite(loc.z)) {
        missing++;
        continue;
      }
      names.push(p.name);
      if (p.layer === layer) add(loc.region, loc.x, loc.z, p.name, p.level,
        p.zone + (p.bot ? ' · ' + p.bot : ''), false);
    }
    names.sort();
    const signature = JSON.stringify(names);
    if (roster !== signature) {
      roster = signature;
      const selected = follow.value;
      follow.replaceChildren(new Option('Follow player…', ''));
      const listed = names.slice(0, FOLLOW_MAX);
      if (names.includes(selected) && !listed.includes(selected)) listed.push(selected);
      for (const name of listed) follow.add(new Option(name, name));
      if (names.length > FOLLOW_MAX) {
        const more = new Option(num(names.length - FOLLOW_MAX) + ' more: search for a name', '');
        more.disabled = true;
        follow.add(more);
      }
      if (names.includes(selected)) follow.value = selected;
    }
    follow.disabled = !names.length;
    const count = (n, label) => num(n) + ' ' + label + (n === 1 ? '' : 's');
    const here = dots.length - mobCount;
    $('map-count').textContent = count(here, 'player') + (names.length > here ? ' · ' + num(names.length - here) + ' on other maps' : '')
      + (!layer && mobs.checked ? ' · ' + count(mobCount, 'mob') : '')
      + (missing ? ' · ' + num(missing) + ' unmapped' : '');
    locate();
  }

  function updateControls() {
    const live = state.status.control;
    mobs.disabled = !!layer || !can('monsters.read');
    if (!can('monsters.read')) mobs.checked = false;
    players.disabled = !live;
    $('map-search').disabled = $('map-kind').disabled = !live || !players.checked;
    $('map-rank').disabled = $('map-species').disabled = mobs.disabled || !mobs.checked;
    $('map-service').textContent = !live ? 'Configure [control] for live positions.'
      : layer ? 'Mob positions are available on the field only.'
      : mobs.disabled ? 'Mob positions require monsters.read on the server.' : '';
  }

  async function refresh() {
    const serial = ++request;
    const live = state.status.control;
    updateControls();
    if (!regions.length) {
      const result = await api('/map');
      if (serial !== request) return;
      configure(result);
    }
    const [list, group] = await Promise.allSettled([
      live && players.checked ? api('/map/players') : null,
      !layer && mobs.checked ? api('/server/monsters') : null,
    ]);
    if (serial !== request) return;
    people = list.value?.players || [];
    animals = group.value;
    if (list.status === 'rejected') $('map-service').textContent = 'Player positions unavailable. ' + list.reason.message;
    if (group.status === 'rejected') $('map-service').textContent = 'Mob positions unavailable. ' + group.reason.message;
    filter();
  }

  new ResizeObserver(size).observe(canvas);
  $('map-plus').onclick = () => zoom(1.6);
  $('map-minus').onclick = () => zoom(1 / 1.6);
  $('map-fit').onclick = fit;
  canvas.addEventListener('wheel', e => {
    e.preventDefault();
    zoom(Math.exp(-Math.sign(e.deltaY) * 0.23), e.offsetX, e.offsetY);
  }, { passive: false });
  canvas.onpointerdown = e => {
    canvas.setPointerCapture(e.pointerId);
    drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
    hover = { x: e.offsetX, y: e.offsetY };
    schedule();
  };
  canvas.onpointermove = e => {
    if (drag && drag.id === e.pointerId) {
      pan(drag.x - e.clientX, drag.y - e.clientY);
      drag.x = e.clientX;
      drag.y = e.clientY;
    }
    hover = { x: e.offsetX, y: e.offsetY };
    schedule();
  };
  canvas.onlostpointercapture = () => { drag = null; };
  canvas.onpointerleave = e => { if (e.pointerType === 'mouse') hover = null; schedule(); };
  canvas.onkeydown = e => {
    const keys = { ArrowLeft: () => pan(-60, 0), ArrowRight: () => pan(60, 0),
      ArrowUp: () => pan(0, -60), ArrowDown: () => pan(0, 60), Home: fit,
      '+': () => zoom(1.6), '=': () => zoom(1.6), '-': () => zoom(1 / 1.6) };
    if (Object.hasOwn(keys, e.key)) { e.preventDefault(); keys[e.key](); }
  };
  follow.onchange = () => { if (follow.value) scale = Math.max(scale, 160); filter(); };
  for (const id of ['kind', 'rank', 'species', 'search']) $('map-' + id).oninput = filter;
  mobs.onchange = players.onchange = () => {
    if (!mobs.checked) animals = null;
    filter();
    refresh().catch(e => toast(e.message, true));
  };
  return { refresh, reset };
}

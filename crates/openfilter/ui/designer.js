// The launcher's designer: its window as players see it, where every part can
// be moved, resized and changed. What is drawn here follows OpenLauncher's
// docs/DESIGN.md, and the launcher draws the same file.
'use strict';

const designer = {
  look: null, // the API's answer without the design
  design: null,
  start: null,
  picked: null,
  when: 'ready',
  panel: '',
  language: 'en',
  zoom: 0,
  undo: [],
  redo: [],
  last: '', // the design as it was before the change under way
  files: {}, // hash -> { url, size } once loaded
  saving: null,
  unsaved: false,
  failed: '',
  notices: [],
  name: '',
};

const LAUNCHER_LANGUAGES = [['en', 'English'], ['de', 'Deutsch'], ['es', 'Espa\u00f1ol'], ['ar', '\u0627\u0644\u0639\u0631\u0628\u064a\u0629'], ['ko', '\ud55c\uad6d\uc5b4'], ['tr', 'T\u00fcrk\u00e7e']];
const WHENS = [['always', 'Always'], ['ready', 'When the game can be started'], ['working', 'During an update'], ['failed', 'After an error']];
const PANELS = [['', 'None'], ['options', 'Options'], ['languages', 'Languages']];
const KINDS = {
  picture: 'Picture', text: 'Text', button: 'Button', box: 'Box', banner: 'Changing pictures', progress: 'Progress bar',
  headlines: 'Notice headlines', article: 'Notice text', language: 'Current language', languages: 'Choice of languages',
  choice: 'Game setting: list', switch: 'Game setting: on or off',
};
const CLICKS = [
  ['start', 'Start the game'], ['exit', 'Close the launcher'], ['minimize', 'Minimize'], ['options', 'Open the options'], ['languages', 'Open the languages'],
  ['check', 'Check all files'], ['accept', 'Close a panel and keep the choice'], ['cancel', 'Close a panel without keeping it'], ['link', 'Open a web page'], ['nothing', 'Nothing'],
];
const SETTINGS_OF = [['resolution', 'Resolution'], ['brightness', 'Brightness'], ['graphic1', 'Graphic 1'], ['graphic2', 'Graphic 2'], ['sound', 'Sound']];
const SAMPLES = { resolution: '1280 X 720', brightness: 'Normal', graphic1: 'High', graphic2: 'High', sound: 'On' };
const CLEAR_COLOR = '#00000000';
const USUAL_TEXT = { font: 'arial', size: 13, color: '#ffffff', shadow: CLEAR_COLOR, align: 'left', stretch: 1 };

// ------------------------------------------------------------- the model

function at(o, path) {
  return path.split('.').reduce((v, k) => (v === null || v === undefined ? undefined : v[k]), o);
}

function put(o, path, value) {
  const keys = path.split('.');
  const last = keys.pop();
  keys.forEach((k) => { if (typeof o[k] !== 'object' || o[k] === null) o[k] = {}; o = o[k]; });
  if (value === undefined) delete o[last]; else o[last] = value;
}

const pickedElement = () => designer.design.elements.find((e) => e.id === designer.picked) || null;

// A change is over: it can be undone from here, and is saved.
function settled() {
  const now = JSON.stringify(designer.design);
  if (now === designer.last) return;
  designer.undo.push(designer.last);
  if (designer.undo.length > 100) designer.undo.shift();
  designer.redo = [];
  designer.last = now;
  saveSoon();
  drawDesigner();
}

function step(from, to) {
  if (!from.length) return;
  to.push(designer.last);
  designer.last = from.pop();
  designer.design = JSON.parse(designer.last);
  if (!pickedElement()) designer.picked = null;
  saveSoon();
  drawDesigner();
}

function saveSoon() {
  designer.unsaved = true;
  clearTimeout(designer.saving);
  designer.saving = setTimeout(saveDesign, 700);
  sayState();
}

async function saveDesign() {
  clearTimeout(designer.saving);
  const sent = designer.last;
  try {
    await api('/releases/design', { method: 'PUT', body: JSON.parse(sent) });
    if (sent === designer.last) designer.unsaved = false;
    designer.failed = '';
  } catch (e) {
    designer.failed = e.message;
  }
  sayState();
  return !designer.failed;
}

function sayState() {
  const s = $('design-state');
  if (!s) return;
  s.textContent = designer.failed ? 'Not saved: ' + designer.failed : designer.unsaved ? 'Saving\u2026' : 'Saved. Players see it with the next release.';
  s.className = designer.failed ? 'bad' : 'dim';
}

window.addEventListener('beforeunload', (e) => { if (designer.unsaved) e.preventDefault(); });

// ----------------------------------------------------------- the pictures

async function loadFile(named) {
  if (!named || designer.files[named.hash]) return;
  designer.files[named.hash] = { url: null, size: [1, 1] };
  const response = await fetch(API + '/releases/design/files/' + named.hash, { headers: { Authorization: 'Bearer ' + token } });
  if (!response.ok) return;
  const url = URL.createObjectURL(await response.blob());
  const img = new Image();
  await new Promise((done) => { img.onload = done; img.onerror = done; img.src = url; });
  designer.files[named.hash] = { url: url, size: [img.naturalWidth || 1, img.naturalHeight || 1] };
}

async function loadFonts() {
  await Promise.all(Object.entries(designer.design.fonts || {}).map(async ([name, named]) => {
    const family = 'design-' + named.hash.slice(0, 12);
    if ([...document.fonts].some((f) => f.family.replace(/"/g, '') === family)) return;
    const response = await fetch(API + '/releases/design/files/' + named.hash, { headers: { Authorization: 'Bearer ' + token } });
    if (!response.ok) return;
    try { document.fonts.add(await new FontFace(family, await response.arrayBuffer()).load()); } catch (e) { toast('The font ' + name + ' cannot be shown here.', true); }
  }));
}

async function loadDesignFiles() {
  await Promise.all(Object.values(designer.design.pictures || {}).map(loadFile).concat(loadFonts()));
}

const fileOf = (name) => designer.files[((designer.design.pictures || {})[name] || {}).hash];

function freeName(wanted, taken) {
  const base = wanted.toLowerCase().replace(/\.[a-z0-9]+$/, '').replace(/[^a-z0-9_-]+/g, '_').slice(0, 40) || 'file';
  let name = base;
  for (let n = 2; taken[name]; n += 1) name = base + '_' + n;
  return name;
}

async function sendAsset(file) {
  const response = await fetch(API + '/releases/design/files', { method: 'POST', headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/octet-stream' }, body: file });
  const data = await response.json().catch(() => null);
  if (!response.ok) throw new Error((data && data.error) || 'HTTP ' + response.status);
  return data;
}

// Takes a picture or font into the design; its name there.
async function addFile(file, replace) {
  const got = await sendAsset(file);
  const named = { hash: got.hash, size: got.size };
  const kind = got.size_px ? 'pictures' : 'fonts';
  designer.design[kind] = designer.design[kind] || {};
  const name = replace || freeName(file.name, designer.design[kind]);
  designer.design[kind][name] = named;
  if (got.size_px) await loadFile(named); else await loadFonts();
  return { name: name, font: !got.size_px, size: got.size_px };
}

function chooseFile(accept, then, several) {
  const input = el('input');
  input.type = 'file';
  input.accept = accept;
  input.multiple = !!several;
  input.addEventListener('change', async () => {
    try { await then(several ? Array.from(input.files) : input.files[0]); } catch (e) { toast(e.message, true); }
  });
  input.click();
}

const PICTURE_TYPES = '.png,.jpg,.jpeg,.webp,.bmp';

// --------------------------------------------------------------- drawing

function px(node, x, y, w, h) {
  Object.assign(node.style, { left: x + 'px', top: y + 'px', width: w + 'px', height: h + 'px' });
  return node;
}

// A picture, or a part of it, in a place.
function drawPicture(name, cut, w, h, fit, part) {
  const box = px(el('div', null, 'd-part'), 0, 0, w * (part === undefined ? 1 : part), h);
  const f = fileOf(name);
  if (!f || !f.url) return box;
  const [cx, cy, cw, ch] = cut || [0, 0, f.size[0], f.size[1]];
  let sx = w / cw;
  let sy = h / ch;
  if (fit === 'whole') sx = sy = Math.min(sx, sy);
  if (fit === 'cover') sx = sy = Math.max(sx, sy);
  const window_ = px(el('div', null, 'd-part'), (w - cw * sx) / 2, (h - ch * sy) / 2, cw * sx, ch * sy);
  const img = el('img');
  img.alt = '';
  img.draggable = false;
  img.src = f.url;
  px(img, -cx * sx, -cy * sy, f.size[0] * sx, f.size[1] * sy);
  window_.appendChild(img);
  box.appendChild(window_);
  return box;
}

function drawPaint(paint, w, h) {
  const box = px(el('div', null, 'd-part'), 0, 0, w, h);
  const fill = paint.fill || CLEAR_COLOR;
  box.style.background = paint.fade ? 'linear-gradient(' + fill + ', ' + paint.fade + ')' : fill;
  if (paint.width) box.style.border = paint.width + 'px solid ' + (paint.edge || CLEAR_COLOR);
  if (paint.round) box.style.borderRadius = paint.round + 'px';
  return box;
}

function wordsIn(words) {
  if (typeof words === 'string' || !words) return words || '';
  return words[designer.language] || words.en || Object.values(words)[0] || '';
}

function filled(text) {
  const percent = designer.when === 'working' ? '62' : '100';
  const states = { ready: 'Ready', working: 'Downloading', failed: 'The server cannot be reached', always: 'Ready' };
  const known = { name: designer.name || 'Your server', version: designer.version, status: states[designer.when], speed: designer.when === 'working' ? '24.8 MB/s' : '', percent: percent, launcher: '0.1.0' };
  return text.replace(/\{(\w+)\}/g, (all, k) => (k in known ? known[k] : all));
}

function fontFamily(name) {
  if (!name) return '"Alegreya Sans", "Trebuchet MS", sans-serif';
  if (name === 'arial' || name === 'arial-bold') return 'Arial, "Liberation Sans", sans-serif';
  const named = (designer.design.fonts || {})[name];
  return named ? 'design-' + named.hash.slice(0, 12) : 'sans-serif';
}

function dress(node, style, color) {
  const s = Object.assign({}, USUAL_TEXT, style);
  node.style.fontFamily = fontFamily(s.font);
  node.style.fontWeight = s.font === 'arial-bold' ? '700' : '400';
  node.style.fontSize = s.size + 'px';
  node.style.color = color || s.color;
  if (s.shadow && !/^#.{6}00$/.test(s.shadow)) node.style.textShadow = ['0 1px', '1px 0', '-1px 0', '0 -1px', '1px 1px'].map((o) => o + ' 0 ' + s.shadow).join(', ');
  return s;
}

function drawWords(text, style, w, h, color) {
  const box = px(el('div', null, 'd-words'), 0, 0, w, h);
  const s = dress(box, style, color);
  const line = el('span', text);
  box.style.textAlign = s.align;
  box.dataset.size = s.size;
  // Stretched letters get a narrower line, which fills the place again.
  line.style.width = w / s.stretch + 'px';
  if (s.stretch !== 1) line.style.transform = 'scaleX(' + s.stretch + ')';
  box.appendChild(line);
  return box;
}

// Words that do not fit become smaller, down to two thirds, and then end in
// dots, as in the launcher. It needs the words on the page to measure them.
function fitWords(root) {
  root.querySelectorAll('.d-words').forEach((box) => {
    const line = box.firstChild;
    const h = parseFloat(box.style.height);
    const size = Number(box.dataset.size);
    for (let n = 0; n <= 6; n += 1) {
      box.style.fontSize = size * (1 - n / 18) + 'px';
      if (line.scrollHeight <= Math.max(h + 4, size * (1 - n / 18) * 1.25) && line.scrollWidth <= line.clientWidth + 1) return;
    }
    line.classList.add('d-cut');
    line.style.webkitLineClamp = Math.max(1, Math.floor(h / (size / 1.5 * 1.2)));
  });
}

// A state of something: what it does not give is as in `usual`.
function drawFace(into, now, usual, w, h) {
  const paint = now.paint || usual.paint;
  if (paint) into.appendChild(drawPaint(paint, w, h));
  const picture = now.picture || usual.picture;
  const cut = now.picture ? now.cut : now.cut || usual.cut;
  if (picture) into.appendChild(drawPicture(picture, cut, w, h, 'fill'));
  const icon = now.icon || usual.icon;
  if (icon) into.appendChild(drawPicture(icon, null, h, h, 'whole'));
  return icon ? h + 2 : 0;
}

const shortDate = (d) => { const m = /^\d{4}-(\d\d)-(\d\d)$/.exec(d); return m ? m[1] + '.' + m[2] : d; };

function drawElement(e, state) {
  const [x, y, w, h] = e.at;
  const node = px(el('div', null, 'd-element'), x, y, w, h);
  const words = (face) => {
    const left = drawFace(node, face, e.normal || {}, w, h);
    const t = drawWords(filled(wordsIn(e.text)), e.style, w - left, h, face.color || (e.normal || {}).color);
    t.style.left = left + 'px';
    node.appendChild(t);
  };
  const news = designer.notices.length ? designer.notices : [{ title: 'A notice', date: '2027-01-01', text: 'The notices you write are shown here.' }];
  switch (e.type) {
    case 'picture': node.appendChild(drawPicture(e.picture, e.cut, w, h, e.fit)); break;
    case 'box': node.appendChild(drawPaint(e, w, h)); break;
    case 'text': node.appendChild(drawWords(filled(wordsIn(e.text)), e.style, w, h)); break;
    case 'button': words(e[state] || (e.action === 'start' && designer.when !== 'ready' ? e.off : null) || e.normal || {}); break;
    case 'banner': if (e.slides[0]) node.appendChild(drawPicture(e.slides[0].picture, e.slides[0].cut, w, h, e.fit)); break;
    case 'progress': {
      const part = designer.when === 'working' ? (e.of === 'step' ? 0.35 : 0.62) : 1;
      node.appendChild(drawPaint(e.back || {}, w, h));
      node.appendChild(e.picture ? drawPicture(e.picture, null, w, h, 'fill', part) : drawPaint(e.bar || {}, w * part, h));
      break;
    }
    case 'headlines':
      news.slice(0, Math.ceil(h / (e.row || 18))).forEach((n, i) => {
        const row = px(el('div', null, 'd-part'), 0, i * (e.row || 18), w, e.line || 17);
        if (i === 0 && e.picked) drawFace(row, e.picked, {}, w, e.line || 17);
        const t = drawWords((e.dates && n.date ? shortDate(n.date) + ' ' : '') + n.title, Object.assign({}, e.style, { align: 'left' }), w - (e.indent || 0), e.line || 17, i === 0 && e.picked ? e.picked.color : undefined);
        t.style.left = (e.indent || 0) + 'px';
        row.appendChild(t);
        node.appendChild(row);
      });
      break;
    case 'article': {
      const text = noticeNodes(news[0].text);
      text.className = 'd-article';
      const s = dress(text, e.style);
      text.style.textAlign = s.align;
      if (e.row) text.style.lineHeight = e.row + 'px';
      node.appendChild(text);
      break;
    }
    case 'language': {
      const picture = (e.pictures || {})[designer.language];
      node.appendChild(picture ? drawPicture(picture, null, w, h, 'fill') : drawWords(LAUNCHER_LANGUAGES.find((l) => l[0] === designer.language)[1], e.style, w, h));
      break;
    }
    case 'languages':
      LAUNCHER_LANGUAGES.forEach(([code, name], i) => {
        const columns = e.columns || 3;
        const cell = px(el('div', null, 'd-part d-free'), (i % columns) * e.cell[0], Math.floor(i / columns) * e.cell[1], e.cell[0], e.cell[1]);
        const mark = px(el('div', null, 'd-part'), ...e.mark);
        drawFace(mark, code === designer.language ? e.chosen || {} : e.normal || {}, {}, e.mark[2], e.mark[3]);
        const label = px(el('div', null, 'd-part d-free'), ...e.name);
        const picture = (e.pictures || {})[code];
        label.appendChild(picture ? drawPicture(picture, null, e.name[2], e.name[3], 'fill') : drawWords(name, e.style, e.name[2], e.name[3]));
        cell.appendChild(label);
        cell.appendChild(mark);
        node.appendChild(cell);
      });
      break;
    case 'choice': {
      drawFace(node, e.normal || {}, {}, w, h);
      const arrow = px(el('div', null, 'd-part'), w - h, 0, h, h);
      drawFace(arrow, (e.arrow || {}).normal || {}, {}, h, h);
      node.appendChild(drawWords(SAMPLES[e.setting] || '', e.style, w - h, h));
      node.appendChild(arrow);
      break;
    }
    case 'switch': drawFace(node, e.not ? e.normal || {} : e.on || {}, {}, w, h); break;
    default:
  }
  return node;
}

function isShown(e) {
  const when = e.when || 'always';
  return (when === 'always' || when === designer.when) && (!e.panel || e.panel === designer.panel) && (!e.behind || e.behind !== designer.panel);
}

function drawStage() {
  const stage = $('design-stage');
  if (!stage) return;
  clear(stage);
  const [w, h] = designer.design.size;
  const room = stage.parentNode.clientWidth - 2;
  // In its true size, or smaller where there is no room for that.
  designer.zoom = Math.max(0.2, Math.min(1, room / w));
  const win = px(el('div', null, 'd-window'), 0, 0, w, h);
  win.style.transform = 'scale(' + designer.zoom + ')';
  stage.style.width = w * designer.zoom + 'px';
  stage.style.height = h * designer.zoom + 'px';
  designer.design.elements.filter(isShown).forEach((e) => {
    const node = drawElement(e);
    node.dataset.id = e.id;
    if (e.type === 'button') {
      // Under the pointer it looks as it will there.
      const look = (state) => () => {
        if (dragging || !e.over) return;
        clear(node).append(...drawElement(e, state).childNodes);
        fitWords(node);
      };
      node.addEventListener('pointerenter', look('over'));
      node.addEventListener('pointerleave', look());
    }
    win.appendChild(node);
  });
  const e = pickedElement();
  if (e && isShown(e)) {
    const frame = px(el('div', null, 'd-frame'), ...e.at);
    frame.style.outlineWidth = 1.5 / designer.zoom + 'px';
    if (isAdmin()) {
      // A small part would vanish under all eight.
      (Math.min(e.at[2], e.at[3]) * designer.zoom < 28 ? ['se'] : ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w']).forEach((side) => {
        const dot = el('i', null, 'd-grip ' + side);
        dot.dataset.side = side;
        dot.style.transform = 'translate(-50%, -50%) scale(' + 1 / designer.zoom + ')';
        frame.appendChild(dot);
      });
    }
    win.appendChild(frame);
  }
  stage.appendChild(win);
  fitWords(win);
}

// ---------------------------------------------------- moving and resizing

let dragging = null;

function stagePoint(event) {
  const r = $('design-stage').getBoundingClientRect();
  return [(event.clientX - r.left) / designer.zoom, (event.clientY - r.top) / designer.zoom];
}

// The topmost part there; the whole ground only when nothing else is, and
// what is picked already stays picked.
function partAt(x, y) {
  const hit = designer.design.elements.filter((e) => isShown(e) && x >= e.at[0] && y >= e.at[1] && x <= e.at[0] + e.at[2] && y <= e.at[1] + e.at[3]);
  return hit[hit.length - 1] || null;
}

function stageDown(event) {
  if (event.button !== 0) return;
  event.preventDefault();
  $('design-stage').focus({ preventScroll: true });
  const [x, y] = stagePoint(event);
  const side = event.target.dataset.side;
  if (!side) {
    const e = partAt(x, y);
    const id = e ? e.id : null;
    if (id !== designer.picked) { designer.picked = id; drawDesigner(); }
  }
  const e = pickedElement();
  if (!e || !isAdmin()) return;
  dragging = { side: side || '', from: [x, y], at: e.at.slice(), moved: false };
  $('design-stage').setPointerCapture(event.pointerId);
}

function stageMove(event) {
  if (!dragging) return;
  const e = pickedElement();
  const [x, y] = stagePoint(event);
  let [dx, dy] = [x - dragging.from[0], y - dragging.from[1]];
  // A click with a trembling hand is no move.
  if (!dragging.moved && Math.hypot(dx, dy) * designer.zoom < 3) return;
  dragging.moved = true;
  const [l, t, w, h] = dragging.at;
  const s = dragging.side;
  let [nl, nt, nw, nh] = [l, t, w, h];
  if (!s) {
    if (event.shiftKey) { if (Math.abs(dx) > Math.abs(dy)) dy = 0; else dx = 0; }
    [nl, nt] = [l + dx, t + dy];
  } else {
    if (s.includes('e')) nw = Math.max(4, w + dx);
    if (s.includes('s')) nh = Math.max(4, h + dy);
    if (event.shiftKey && s.length === 2) nh = nw * h / w;
    if (s.includes('w')) { nw = Math.max(4, w - dx); nl = l + w - nw; }
    if (s.includes('n')) { nh = Math.max(4, h - dy); nt = t + h - nh; }
  }
  // Only what changed becomes a whole number.
  e.at = [[nl, l], [nt, t], [nw, w], [nh, h]].map(([now, was]) => (now === was ? was : Math.round(now)));
  drawStage();
  drawPlace();
}

function stageUp() {
  if (!dragging) return;
  dragging = null;
  settled();
}

function stageKey(event) {
  const mod = event.ctrlKey || event.metaKey;
  if (mod && event.key.toLowerCase() === 'z') {
    event.preventDefault();
    if (event.shiftKey) step(designer.redo, designer.undo); else step(designer.undo, designer.redo);
    return;
  }
  const e = pickedElement();
  if (!e || !isAdmin()) return;
  const by = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[event.key];
  if (by) {
    event.preventDefault();
    const n = event.shiftKey ? 10 : 1;
    e.at = [e.at[0] + by[0] * n, e.at[1] + by[1] * n, e.at[2], e.at[3]];
    settled();
  } else if (event.key === 'Delete' || event.key === 'Backspace') {
    event.preventDefault();
    removePicked();
  } else if (mod && event.key.toLowerCase() === 'd') {
    event.preventDefault();
    copyPicked();
  }
}

function removePicked() {
  designer.design.elements = designer.design.elements.filter((e) => e.id !== designer.picked);
  designer.picked = null;
  settled();
}

function freeId(wanted) {
  const ids = {};
  designer.design.elements.forEach((e) => { ids[e.id] = true; });
  let id = wanted;
  for (let n = 2; ids[id]; n += 1) id = wanted + ' ' + n;
  return id;
}

function copyPicked() {
  const e = JSON.parse(JSON.stringify(pickedElement()));
  e.id = freeId(e.id.replace(/ \d+$/, ''));
  e.at = [e.at[0] + 10, e.at[1] + 10, e.at[2], e.at[3]];
  addElement(e);
}

function addElement(e) {
  e.id = freeId(e.id);
  designer.design.elements.push(e);
  designer.picked = e.id;
  settled();
}

function newElement(kind) {
  const [w, h] = designer.design.size;
  const center = (ew, eh) => [Math.round((w - ew) / 2), Math.round((h - eh) / 2), ew, eh];
  const style = Object.assign({}, USUAL_TEXT);
  const box = { paint: { fill: '#2a2118', edge: '#a8843c', width: 1, round: 3 } };
  const add = (rest, size) => addElement(Object.assign({ id: KINDS[kind].toLowerCase(), at: center(...size), type: kind }, rest));
  if (kind === 'picture' || kind === 'banner') {
    chooseFile(PICTURE_TYPES, async (files) => {
      const got = [];
      for (const f of files) got.push(await addFile(f));
      const first = got.filter((g) => !g.font);
      if (!first.length) return;
      const [pw, ph] = first[0].size;
      const scale = Math.min(1, w / pw, h / ph);
      const size = [Math.round(pw * scale), Math.round(ph * scale)];
      if (kind === 'banner') add({ slides: first.map((g) => ({ picture: g.name })), seconds: 8, fit: 'cover' }, size);
      else first.forEach((g) => add({ picture: g.name, fit: 'fill' }, size));
    }, true);
    return;
  }
  const kinds = {
    text: [{ text: 'Text', style: style }, [160, 20]],
    button: [{ action: { link: 'https://example.org/' }, text: 'Button', style: Object.assign({}, style, { align: 'center' }), normal: box, over: { paint: Object.assign({}, box.paint, { fill: '#4a3a26' }) } }, [120, 28]],
    box: [{ fill: '#000000a0', edge: '#a8843c', width: 1, round: 0 }, [200, 100]],
    progress: [{ of: 'all', back: { fill: '#000000', edge: '#a8843c', width: 1 }, bar: { fill: '#c8973a', fade: '#7a5418' } }, [Math.round(w * 0.8), 10]],
    headlines: [{ style: style, row: 18, line: 17, indent: 6, dates: true, picked: { paint: { fill: '#4a7a1c' } }, over: { paint: { fill: '#33302a' } } }, [260, 54]],
    article: [{ style: style, row: 19 }, [260, 140]],
    language: [{ style: Object.assign({}, style, { align: 'center' }) }, [100, 20]],
    languages: [{ style: style, columns: 3, cell: [90, 22], mark: [2, 4, 14, 14], name: [20, 2, 68, 18], normal: { paint: { fill: '#00000000', edge: '#ffffff', width: 1, round: 7 } }, chosen: { paint: { fill: '#c8973a', edge: '#ffffff', width: 1, round: 7 } }, }, [270, 44]],
    choice: [{ setting: 'resolution', style: Object.assign({}, style, { align: 'center' }), normal: box, arrow: { normal: { paint: { fill: '#a8843c' } } }, row: 14, list: { fill: '#000000', edge: '#646464', width: 1 }, over: { fill: '#4a7a1c' } }, [120, 20]],
    switch: [{ setting: 'sound', normal: { paint: { fill: '#000000', edge: '#ffffff', width: 1 } }, on: { paint: { fill: '#c8973a', edge: '#ffffff', width: 1 } } }, [14, 14]],
  };
  add(...kinds[kind]);
}

// ------------------------------------------------------------ properties

// Inputs change the design while they are used; leaving them settles it.
function field(into, label, input, hint) {
  const l = el('label', null, 'd-field');
  l.appendChild(el('span', label));
  l.appendChild(input);
  if (hint) l.appendChild(el('span', hint, 'hint'));
  into.appendChild(l);
  return input;
}

function wire(input, set) {
  input.disabled = !isAdmin();
  input.addEventListener('input', () => { set(); drawStage(); });
  // Drawn anew once the cursor is in the next field, where it then stays.
  input.addEventListener('change', () => { set(); setTimeout(settled); });
  return input;
}

function numberField(into, label, o, path, usual, step_) {
  const input = el('input');
  input.type = 'number';
  input.step = step_ || 1;
  const v = at(o, path);
  input.value = v === undefined ? usual : Math.round(v * 1000) / 1000;
  wire(input, () => { if (input.value !== '' && Number.isFinite(Number(input.value))) put(o, path, Number(input.value)); });
  return field(into, label, input);
}

function choiceField(into, label, o, path, options, usual, after) {
  const input = el('select');
  options.forEach(([value, name]) => { const option = el('option', name); option.value = value; input.appendChild(option); });
  const v = at(o, path);
  input.value = v === undefined || v === null ? usual : v;
  input.disabled = !isAdmin();
  input.addEventListener('change', () => {
    put(o, path, input.value === '' ? undefined : input.value);
    if (after) after(input.value);
    settled();
  });
  return field(into, label, input);
}

function checkField(into, label, o, path) {
  const input = el('input');
  input.type = 'checkbox';
  input.checked = !!at(o, path);
  wire(input, () => put(o, path, input.checked));
  return field(into, label, input);
}

function colorField(into, label, o, path, optional) {
  const box = el('span', null, 'd-color');
  const now = at(o, path) || CLEAR_COLOR;
  const color = el('input');
  color.type = 'color';
  color.value = now.slice(0, 7);
  color.setAttribute('aria-label', label);
  const clear_ = el('input');
  clear_.type = 'range';
  clear_.min = 0;
  clear_.max = 255;
  clear_.value = now.length > 7 ? parseInt(now.slice(7), 16) : 255;
  clear_.title = 'How solid it is';
  clear_.setAttribute('aria-label', label + ': how solid');
  const set = () => {
    const a = Number(clear_.value);
    put(o, path, optional && a === 0 ? undefined : color.value + (a === 255 ? '' : a.toString(16).padStart(2, '0')));
  };
  color.addEventListener('input', () => { if (clear_.value === '0') clear_.value = 255; });
  wire(color, set);
  wire(clear_, set);
  box.appendChild(color);
  box.appendChild(clear_);
  return field(into, label, box);
}

function wordsField(into, label, o, path) {
  const v = at(o, path);
  if (v && typeof v === 'object') {
    LAUNCHER_LANGUAGES.forEach(([code, name]) => {
      const input = el('input');
      input.type = 'text';
      input.value = v[code] || '';
      wire(input, () => { if (input.value) v[code] = input.value; else delete v[code]; });
      field(into, label + ', ' + name, input);
    });
    if (isAdmin()) into.appendChild(button('Same in every language', () => { put(o, path, v.en || Object.values(v)[0] || ''); settled(); }, 'small'));
    return;
  }
  const input = el('input');
  input.type = 'text';
  input.value = v || '';
  wire(input, () => put(o, path, input.value));
  field(into, label, input, '{name}, {version}, {status}, {speed} and {percent} are filled in.');
  if (isAdmin()) into.appendChild(button('Different by language', () => { put(o, path, { en: v || '' }); settled(); }, 'small'));
}

function styleFields(into, o, path) {
  const fonts = [['', 'The launcher\u2019s'], ['arial', 'Arial'], ['arial-bold', 'Arial, bold']].concat(Object.keys(designer.design.fonts || {}).map((n) => [n, n]));
  if (!at(o, path)) put(o, path, Object.assign({}, USUAL_TEXT));
  const s = at(o, path);
  const font = el('select');
  fonts.concat([['+', 'Add a font\u2026']]).forEach(([value, name]) => { const option = el('option', name); option.value = value; font.appendChild(option); });
  font.value = s.font || '';
  font.disabled = !isAdmin();
  font.addEventListener('change', () => {
    if (font.value !== '+') { s.font = font.value; settled(); return; }
    font.value = s.font || '';
    chooseFile('.ttf,.otf', async (f) => { const got = await addFile(f); if (!got.font) throw new Error('This is no font.'); s.font = got.name; settled(); });
  });
  field(into, 'Font', font);
  numberField(into, 'Size', s, 'size', 13, 0.5);
  colorField(into, 'Colour', s, 'color');
  colorField(into, 'Shadow', s, 'shadow');
  choiceField(into, 'Side', s, 'align', [['left', 'Left'], ['center', 'Middle'], ['right', 'Right']], 'left');
  numberField(into, 'Width of letters', s, 'stretch', 1, 0.01);
}

function pictureField(into, label, o, path, optional) {
  const row = el('span', null, 'd-picture');
  const name = at(o, path);
  const shown = el('span', null, 'd-thumb');
  const f = name && fileOf(name);
  if (f && f.url) { const img = el('img'); img.src = f.url; img.alt = name; shown.appendChild(img); }
  const pick_ = el('select');
  (optional ? [['', 'None']] : []).concat(Object.keys(designer.design.pictures || {}).map((n) => [n, n])).forEach(([value, n]) => { const option = el('option', n); option.value = value; pick_.appendChild(option); });
  pick_.value = name || '';
  pick_.setAttribute('aria-label', label);
  pick_.disabled = !isAdmin();
  const cutPath = path.replace(/picture$/, 'cut');
  const set = (n) => { put(o, path, n || undefined); if (cutPath !== path) put(o, cutPath, undefined); settled(); };
  pick_.addEventListener('change', () => set(pick_.value));
  row.appendChild(shown);
  row.appendChild(pick_);
  if (isAdmin()) row.appendChild(button('New\u2026', () => chooseFile(PICTURE_TYPES, async (file) => set((await addFile(file)).name)), 'small'));
  const l = el('div', null, 'd-field');
  l.appendChild(el('span', label));
  l.appendChild(row);
  into.appendChild(l);
  if (name && cutPath !== path) cutField(into, label + ', part', o, cutPath, name);
}

// Which part of a picture is shown: left, top, width, height in its pixels.
function cutField(into, label, o, path, name) {
  const f = fileOf(name);
  const whole = f ? [0, 0, f.size[0], f.size[1]] : [0, 0, 1, 1];
  const input = el('input');
  input.type = 'text';
  input.value = (at(o, path) || whole).join(' ');
  input.disabled = !isAdmin();
  input.addEventListener('change', () => {
    const v = input.value.trim().split(/[\s,]+/).map(Number);
    if (v.length !== 4 || v.some((n) => !Number.isInteger(n) || n < 0) || !v[2] || !v[3]) { input.value = (at(o, path) || whole).join(' '); return; }
    put(o, path, String(v) === String(whole) ? undefined : v);
    settled();
  });
  field(into, label, input, 'Left, top, width and height in the picture, which is ' + whole[2] + ' \u00d7 ' + whole[3] + '.');
}

function paintFields(into, o, path, title) {
  const base = path ? path + '.' : '';
  colorField(into, title || 'Fill', o, base + 'fill');
  colorField(into, 'Running into', o, base + 'fade', true);
  colorField(into, 'Edge', o, base + 'edge');
  numberField(into, 'Edge width', o, base + 'width', 0, 0.5);
  numberField(into, 'Round corners', o, base + 'round', 0, 0.5);
}

function part(into, title, open) {
  const d = el('details');
  const key = pickedElement().type + title;
  d.open = key in partsOpen ? partsOpen[key] : !!open;
  d.addEventListener('toggle', () => { partsOpen[key] = d.open; });
  d.appendChild(el('summary', title));
  into.appendChild(d);
  return d;
}
const partsOpen = {};

function faceFields(into, title, o, path, words, open) {
  const box = part(into, title, open);
  pictureField(box, 'Picture', o, path + '.picture', true);
  if (words) colorField(box, 'Words', o, path + '.color', true);
  if (at(o, path + '.paint')) {
    paintFields(box, o, path + '.paint');
    if (isAdmin()) box.appendChild(button('No drawn box', () => { put(o, path + '.paint', undefined); settled(); }, 'small'));
  } else if (isAdmin()) {
    box.appendChild(button('Add a drawn box', () => { put(o, path + '.paint', { fill: '#2a2118', edge: '#a8843c', width: 1, round: 3 }); settled(); }, 'small'));
  }
}

function languagePictures(into, e) {
  const box = part(into, 'Pictures instead of words');
  LAUNCHER_LANGUAGES.forEach(([code, name]) => pictureField(box, name, e, 'pictures.' + code, true));
}

// One picture with a button's states next to each other, as the original
// launcher has them: plain, under the pointer, pressed.
function threeStates(e) {
  chooseFile(PICTURE_TYPES, async (file) => {
    const got = await addFile(file);
    const [w, h] = got.size;
    const third = Math.floor(w / 3);
    ['normal', 'over', 'down'].forEach((s, i) => { e[s] = { picture: got.name, cut: [third * i, 0, third, h] }; });
    e.at = [e.at[0], e.at[1], third, h];
    settled();
  });
}

const PARTS = {
  picture: (into, e) => {
    pictureField(into, 'Picture', e, 'picture');
    choiceField(into, 'Fills its place', e, 'fit', [['fill', 'Stretched'], ['whole', 'Whole, with room left over'], ['cover', 'Full, the rest cut off']], 'fill');
  },
  text: (into, e) => { wordsField(into, 'Text', e, 'text'); styleFields(into, e, 'style'); },
  box: (into, e) => paintFields(into, e, ''),
  button: (into, e) => {
    const action = { now: typeof e.action === 'object' ? 'link' : e.action };
    choiceField(into, 'A click', action, 'now', CLICKS, 'link', (v) => { e.action = v === 'link' ? { link: 'https://example.org/' } : v; });
    if (action.now === 'link') {
      const url = el('input');
      url.type = 'url';
      url.value = e.action.link;
      field(into, 'The page', wire(url, () => { e.action = { link: url.value }; }));
    }
    wordsField(into, 'Words', e, 'text');
    if (isAdmin()) into.appendChild(button('One picture with three states\u2026', () => threeStates(e), 'small'));
    styleFields(part(into, 'How the words look'), e, 'style');
    faceFields(into, 'Plain', e, 'normal', true, true);
    faceFields(into, 'Under the pointer', e, 'over', true);
    faceFields(into, 'Pressed', e, 'down', true);
    faceFields(into, 'When it does nothing', e, 'off', true);
  },
  progress: (into, e) => {
    choiceField(into, 'Shows', e, 'of', [['all', 'The whole update'], ['step', 'The present step']], 'all');
    pictureField(into, 'Picture', e, 'picture', true);
    paintFields(part(into, 'The bar, without a picture'), e, 'bar');
    paintFields(part(into, 'Behind it'), e, 'back');
  },
  banner: (into, e) => {
    numberField(into, 'Seconds for each', e, 'seconds', 8);
    choiceField(into, 'Fill the place', e, 'fit', [['cover', 'Full, the rest cut off'], ['whole', 'Whole, with room left over'], ['fill', 'Stretched']], 'fill');
    e.slides.forEach((s, i) => {
      const box = part(into, 'Picture ' + (i + 1), i === 0);
      pictureField(box, 'Picture', e, 'slides.' + i + '.picture');
      const url = el('input');
      url.type = 'url';
      url.value = s.link || '';
      field(box, 'A click opens', wire(url, () => put(s, 'link', url.value || undefined)));
      if (isAdmin() && e.slides.length > 1) box.appendChild(button('Take it out', () => { e.slides.splice(i, 1); settled(); }, 'small'));
    });
    if (isAdmin()) into.appendChild(button('Add pictures\u2026', () => chooseFile(PICTURE_TYPES, async (files) => { for (const f of files) e.slides.push({ picture: (await addFile(f)).name }); settled(); }, true), 'small'));
  },
  headlines: (into, e) => {
    numberField(into, 'From line to line', e, 'row', 18);
    numberField(into, 'Height of a line', e, 'line', 17);
    numberField(into, 'Space before it', e, 'indent', 0);
    checkField(into, 'With the date', e, 'dates');
    styleFields(into, e, 'style');
    faceFields(into, 'The chosen one', e, 'picked', true);
    faceFields(into, 'Under the pointer', e, 'over', true);
  },
  article: (into, e) => {
    numberField(into, 'From line to line', e, 'row', 0);
    styleFields(into, e, 'style');
  },
  language: (into, e) => { styleFields(into, e, 'style'); languagePictures(into, e); },
  languages: (into, e) => {
    numberField(into, 'In a line', e, 'columns', 3);
    numberField(into, 'Width of each', e, 'cell.0', 90);
    numberField(into, 'Height of each', e, 'cell.1', 22);
    styleFields(into, e, 'style');
    faceFields(into, 'The mark', e, 'normal');
    faceFields(into, 'The chosen one\u2019s', e, 'chosen');
    languagePictures(into, e);
  },
  choice: (into, e) => {
    choiceField(into, 'Setting', e, 'setting', SETTINGS_OF.slice(0, 4), 'resolution');
    styleFields(into, e, 'style');
    faceFields(into, 'The box', e, 'normal');
    faceFields(into, 'The arrow', e, 'arrow.normal');
  },
  switch: (into, e) => {
    choiceField(into, 'Setting', e, 'setting', SETTINGS_OF.slice(2), 'sound');
    checkField(into, 'Shows the opposite', e, 'not');
    faceFields(into, 'Off', e, 'normal');
    faceFields(into, 'On', e, 'on');
  },
};

function drawPlace() {
  const e = pickedElement();
  if (e) ['x', 'y', 'w', 'h'].forEach((k, i) => { const n = $('design-at-' + k); if (n) n.value = Math.round(e.at[i] * 10) / 10; });
}

function drawProperties() {
  const box = $('design-properties');
  const fields = () => Array.from(box.querySelectorAll('input, select, button, summary'));
  const held = fields().indexOf(document.activeElement);
  const what = box.dataset.of;
  // A field taken away with the cursor in it would report its change midway.
  if (held >= 0) document.activeElement.blur();
  clear(box);
  box.dataset.of = designer.picked || '';
  fillProperties(box);
  if (held >= 0 && what === box.dataset.of && fields()[held]) fields()[held].focus({ preventScroll: true });
}

function fillProperties(box) {
  const e = pickedElement();
  if (!e) {
    box.appendChild(el('h2', 'The window'));
    numberField(box, 'Width', designer.design, 'size.0', 758);
    numberField(box, 'Height', designer.design, 'size.1', 473);
    box.appendChild(el('p', 'Click a part of the launcher to change it. Drag it to move it, drag its corners to resize it. Arrow keys move it by one, with Shift by ten.', 'dim'));
    return;
  }
  box.appendChild(el('h2', KINDS[e.type] || e.type));
  const id = el('input');
  id.type = 'text';
  id.value = e.id;
  id.maxLength = 60;
  id.disabled = !isAdmin();
  id.addEventListener('change', () => {
    const wanted = id.value.trim();
    if (!wanted || wanted === e.id) { id.value = e.id; return; }
    const name = freeId(wanted);
    e.id = name;
    designer.picked = name;
    settled();
  });
  field(box, 'Name', id);
  const place = el('div', null, 'd-place');
  ['x', 'y', 'w', 'h'].forEach((k, i) => { numberField(place, ['Left', 'Top', 'Width', 'Height'][i], e, 'at.' + i, 0).id = 'design-at-' + k; });
  box.appendChild(place);
  PARTS[e.type](box, e);
  const more = part(box, 'When it is shown');
  choiceField(more, 'Shown', e, 'when', WHENS, 'always');
  choiceField(more, 'Only in the panel', e, 'panel', PANELS, '');
  choiceField(more, 'Hidden behind the panel', e, 'behind', PANELS, '');
  if (isAdmin()) {
    const acts = el('div', null, 'row');
    acts.appendChild(button('Copy', copyPicked, 'small'));
    acts.appendChild(button('Delete', removePicked, 'small'));
    box.appendChild(acts);
  }
}

// The parts from the top down, as they lie on each other.
function drawLayers() {
  const box = clear($('design-layers'));
  const all = designer.design.elements;
  all.slice().reverse().forEach((e) => {
    const line = el('div', null, 'd-layer' + (e.id === designer.picked ? ' on' : '') + (isShown(e) ? '' : ' away'));
    const name = button(e.id, () => {
      designer.picked = e.id;
      // What is not to be seen now is brought to view.
      if (!isShown(e)) {
        if (e.when && e.when !== 'always') designer.when = e.when;
        designer.panel = e.panel || (e.behind === designer.panel ? '' : designer.panel);
      }
      drawDesigner();
    }, 'link');
    name.title = KINDS[e.type];
    line.appendChild(name);
    if (isAdmin() && e.id === designer.picked) {
      const move = (by) => { const i = all.indexOf(e); const to = i + by; if (to < 0 || to >= all.length) return; all.splice(i, 1); all.splice(to, 0, e); settled(); };
      const up = button('\u2191', () => move(1), 'small');
      up.setAttribute('aria-label', 'Further up');
      const down = button('\u2193', () => move(-1), 'small');
      down.setAttribute('aria-label', 'Further down');
      line.appendChild(up);
      line.appendChild(down);
    }
    box.appendChild(line);
  });
}

function drawViews() {
  const box = clear($('design-views'));
  const choose = (label, options, key) => {
    const s = el('select');
    options.forEach(([value, name]) => { const o = el('option', name); o.value = value; s.appendChild(o); });
    s.value = designer[key];
    s.setAttribute('aria-label', label);
    s.addEventListener('change', () => { designer[key] = s.value; drawDesigner(); });
    const l = el('label', label + ' ', 'check');
    l.appendChild(s);
    box.appendChild(l);
  };
  choose('Show it', [['ready', 'ready to start'], ['working', 'during an update'], ['failed', 'after an error']], 'when');
  choose('with', [['', 'no panel open'], ['options', 'the options open'], ['languages', 'the languages open']], 'panel');
  choose('in', LAUNCHER_LANGUAGES, 'language');
  if (isAdmin()) {
    const undo = button('Undo', () => step(designer.undo, designer.redo), 'small');
    undo.disabled = !designer.undo.length;
    const redo = button('Redo', () => step(designer.redo, designer.undo), 'small');
    redo.disabled = !designer.redo.length;
    box.appendChild(undo);
    box.appendChild(redo);
  }
}

function drawDesigner() {
  drawViews();
  drawStage();
  drawProperties();
  drawLayers();
  sayState();
}

// ------------------------------------------- the look to begin from

function takeLook(from) {
  const links = (id) => { const e = designer.design.elements.find((x) => x.id === id); return e && e.action && e.action.link ? e.action.link : undefined; };
  ask({
    title: from === 'client' ? 'Take the look from your client' : 'Start again with the launcher\u2019s own look',
    text: 'Buttons without a page do nothing. ' + (from === 'client' ? 'The pictures and places of the launcher in your client\u2019s Media.pk2 take the place of the present look.' : 'The present look is replaced.') + ' This cannot be undone.',
    ok: 'Replace the look',
    danger: true,
    fields: [
      { name: 'home', label: 'Your website', type: 'url', value: links('homepage') },
      { name: 'guide', label: 'Page for Guide', type: 'url', value: links('guide') },
      { name: 'movie', label: 'Page for Movie', type: 'url', value: links('movie') },
    ],
    run: async (v) => {
      const body = { from: from };
      ['home', 'guide', 'movie'].forEach((k) => { if (v[k]) body[k] = v[k]; });
      clearTimeout(designer.saving);
      await api('/releases/design/look', { method: 'POST', body: body });
      designer.design = null;
    },
  });
}

// --------------------------------------------------- the start window

function startWindowBlock() {
  const box = el('div', null, 'block');
  const head = el('div', null, 'block-head');
  head.appendChild(el('h2', 'The game\u2019s start window'));
  const s = designer.start;
  const save = async (w) => {
    await api('/releases/start-window', { method: 'PUT', body: w });
    designer.start = w;
    drawBlocks();
  };
  const now = (w) => save(w).catch((e) => toast(e.message, true));
  if (isAdmin()) {
    const acts = el('div', null, 'row');
    acts.appendChild(button('Add pictures\u2026', () => chooseFile(PICTURE_TYPES, async (files) => {
      const pictures = s.pictures.slice();
      for (const f of files) { const got = await sendAsset(f); if (!got.size_px) throw new Error('This is no picture.'); pictures.push({ hash: got.hash, size: got.size }); }
      await save(Object.assign({}, s, { pictures: pictures }));
    }, true), 'small'));
    acts.appendChild(button('Size and pace', () => ask({
      title: 'The start window',
      ok: 'Save',
      fields: [
        { name: 'width', label: 'Width', type: 'number', value: s.size[0], min: 200, required: true },
        { name: 'height', label: 'Height', type: 'number', value: s.size[1], min: 80, required: true },
        { name: 'seconds', label: 'Seconds for each picture', type: 'number', value: s.seconds, min: 1, required: true },
      ],
      run: (v) => save(Object.assign({}, s, { size: [Number(v.width), Number(v.height)], seconds: Number(v.seconds) })),
    }), 'small'));
    head.appendChild(acts);
  }
  box.appendChild(head);
  box.appendChild(el('p', 'The small window without a frame that shows while the game loads: ' + s.size[0] + ' \u00d7 ' + s.size[1] + ', ' + s.seconds + ' s for each picture.' + (s.pictures.length ? '' : ' It shows the client\u2019s own pictures.'), 'dim'));
  const row = el('div', null, 'd-start');
  s.pictures.forEach((p, i) => {
    const one = el('div', null, 'd-start-one');
    const f = designer.files[p.hash];
    if (f && f.url) { const img = el('img'); img.src = f.url; img.alt = 'Picture ' + (i + 1); img.style.aspectRatio = s.size.join(' / '); one.appendChild(img); }
    if (isAdmin()) one.appendChild(button('Take it out', () => now(Object.assign({}, s, { pictures: s.pictures.filter((x, n) => n !== i) })), 'small'));
    row.appendChild(one);
  });
  box.appendChild(row);
  return box;
}

// ------------------------------------------------------- the launchers

// The icon as players see it; loaded anew when it has changed.
function iconPicture(l) {
  const img = el('img', null, 'd-icon');
  img.alt = l.icon ? 'Your icon' : 'OpenLauncher\u2019s icon';
  const key = l.icon || 'usual';
  if (designer.icon && designer.icon.key === key) {
    img.src = designer.icon.url;
    return img;
  }
  fetch(API + '/releases/launcher/icon', { headers: { Authorization: 'Bearer ' + token } }).then((r) => (r.ok ? r.blob() : null)).then((data) => {
    if (!data) return;
    designer.icon = { key: key, url: URL.createObjectURL(data) };
    img.src = designer.icon.url;
  }).catch(() => {});
  return img;
}

// Without a file it is OpenLauncher's own again.
async function sendIcon(file) {
  const response = await fetch(API + '/releases/launcher/icon', { method: 'PUT', headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/octet-stream' }, body: file || '' });
  const data = await response.json().catch(() => null);
  if (!response.ok) throw new Error((data && data.error) || 'HTTP ' + response.status);
  await reloadLook();
  toast('Build the launcher to give it this icon.');
}

function launcherBlock() {
  const l = designer.look;
  const box = el('div', null, 'block');
  const head = el('div', null, 'block-head');
  head.appendChild(el('h2', 'Your launcher'));
  box.appendChild(head);
  box.appendChild(el('p', 'One file to give to players. It knows where your releases are, which key they are signed with and how it looks, and it installs the whole game. It also goes into the next release, so launchers keep themselves up to date.', 'dim'));
  const rows = [
    { what: 'Icon', now: iconPicture(l), act: 'Change', run: () => chooseFile(PICTURE_TYPES, sendIcon), back: l.icon && (() => sendIcon().catch((e) => toast(e.message, true))) },
    { what: 'Where it finds releases', now: l.addresses.join(', ') || 'not set', act: 'Change', run: addressDialog },
    { what: 'Certificates', now: [l.authorities ? 'trusts your own authority' : 'trusts the usual authorities', l.certificate ? 'shows a certificate of its own' : ''].filter(Boolean).join(', '), act: 'Change', run: certificateDialog },
  ];
  box.appendChild(grid('', [{ label: 'Setting', show: (x) => x.what }, { label: 'Now', show: (x) => x.now, cls: 'wrap' }], rows, {
    acts: isAdmin() ? (x, td) => {
      td.appendChild(button(x.act, x.run, 'small'));
      if (x.back) td.appendChild(button('Use the usual one', x.back, 'small'));
    } : null,
  }));
  const systems = ['windows-x86_64', 'linux-x86_64', 'macos-universal'];
  box.appendChild(grid('', [
    { label: 'System', show: (s) => SYSTEM_NAMES[s] },
    { label: 'Launcher program', show: (s) => (l.programs[s] ? bytes(l.programs[s].size) + ', added ' + stamp(l.programs[s].at) : 'missing') },
    { label: 'Built', show: (s) => (l.built[s] ? l.built[s].name + ', ' + stamp(l.built[s].at) : 'not yet'), cls: 'wrap' },
  ], systems, {
    acts: isAdmin() ? (s, td) => {
      td.appendChild(button(l.programs[s] ? 'Replace the program' : 'Add the program', () => chooseFile('', async (file) => { await sendProgram(s, file); await reloadLook(); toast('The program for ' + SYSTEM_NAMES[s] + ' is here.'); }), 'small'));
      if (l.built[s]) td.appendChild(button('Download', () => downloadLauncher(s).catch((e) => toast(e.message, true)), 'small'));
    } : null,
  }));
  if (l.addresses.length) {
    const lines = el('div', null, 'toolbar');
    lines.appendChild(button('Use the launcher of the game\u2019s download', () => patchLinesDialog(l), 'small'));
    box.appendChild(lines);
  }
  if (isAdmin()) {
    const bar = el('div', null, 'toolbar');
    const build = button('Build the launcher', async () => {
      build.disabled = true;
      try {
        if (designer.unsaved && !(await saveDesign())) throw new Error(designer.failed);
        const got = await api('/releases/launcher/build', { method: 'POST' });
        toast('Built for ' + got.built.map((s) => SYSTEM_NAMES[s]).join(', ') + '. Download it here, and publish a release to update the launchers players have.');
        await reloadLook();
      } catch (e) {
        toast(e.message, true);
      } finally {
        build.disabled = false;
      }
    }, 'primary');
    const fetch_ = button('Get OpenLauncher\u2019s programs', async () => {
      fetch_.disabled = true;
      try {
        const got = await api('/releases/programs', { method: 'POST' });
        toast('OpenLauncher ' + got.version + ' is here. Build the launcher to use it.');
        await reloadLook();
      } catch (e) {
        toast(e.message, true);
      } finally {
        fetch_.disabled = false;
      }
    });
    bar.appendChild(build);
    bar.appendChild(fetch_);
    bar.appendChild(el('span', l.programs_version ? 'The programs are OpenLauncher ' + l.programs_version + '.' : 'They come from OpenLauncher\u2019s releases, and their signature is checked.', 'dim'));
    box.appendChild(bar);
  }
  return box;
}

/** What makes the launcher in a TrueSRO download install and update from here. */
function patchLines(l, signed) {
  const text = (s) => "'" + s.replace(/'/g, "''") + "'";
  const at = l.addresses.length === 1 ? ' ' + text(l.addresses[0]) : l.addresses.map((a) => '\n    - ' + text(a)).join('');
  return 'launcher:\n  address:' + at + '\n' + (signed ? '  key: signing-key.asc\n' : '  unsigned: true\n')
    + (l.authorities ? '  authorities: authorities.pem\n' : '') + (l.certificate ? '  certificate: launcher.pem\n  certificateKey: launcher-key.pem\n' : '');
}

async function patchLinesDialog(l) {
  const key = (await api('/releases')).key || {};
  const lines = patchLines(l, Boolean(key.public) || !key.allow_unsigned);
  ask({
    title: 'The launcher of the game\u2019s download',
    text: 'Players who have a TrueSRO download can use its launcher. Put these lines into setting/config.yaml in the game\u2019s folder'
      + (key.public ? ', and the public key beside that file' : key.allow_unsigned ? '' : ', and the public key beside that file once you have set one') + (l.authorities || l.certificate ? ', with your certificates under these names' : '')
      + '. Add them to the config.yaml of your releases too.',
    ok: key.public ? 'Save the public key' : 'Close',
    fields: [{ name: 'lines', label: 'Lines for config.yaml', lines: 6, value: lines }],
    run: async () => { if (key.public) saveText('signing-key.asc', key.public); },
  });
}

function addressDialog() {
  ask({
    title: 'Where the launcher finds releases',
    text: 'The address players reach this filter\u2019s launcher port under, such as https://patch.example.org or http://203.0.113.5:15781. More lines are mirrors, asked when the first does not answer.',
    ok: 'Save',
    fields: [{ name: 'addresses', label: 'Addresses, one in each line', lines: 4, value: designer.look.addresses.join('\n'), required: true }],
    run: async (v) => { await api('/releases/launcher', { method: 'PUT', body: { addresses: v.addresses.split('\n') } }); await reloadLook(); },
  });
}

function certificateDialog() {
  let boxes;
  ask({
    title: 'Certificates',
    text: 'Only needed when the host\u2019s certificate comes from an authority of your own, or when it lets in only launchers that show one. Leave all empty for neither.',
    ok: 'Save',
    fields: [
      { name: 'authorities', label: 'Authority to trust (PEM)', type: 'file' },
      { name: 'certificate', label: 'The launcher\u2019s certificate (PEM)', type: 'file' },
      { name: 'key', label: 'Its private key (PEM)', type: 'file', hint: 'It is in every launcher you give away: it keeps strangers out, not players.' },
    ],
    setup: (inputs) => { boxes = inputs; },
    run: async () => {
      const read = async (n) => (boxes[n].files[0] ? boxes[n].files[0].text() : '');
      await api('/releases/launcher', { method: 'PUT', body: { authorities: await read('authorities'), certificate: await read('certificate'), key: await read('key') } });
      await reloadLook();
    },
  });
}

async function sendProgram(system, file) {
  const response = await fetch(API + '/releases/programs/' + system, { method: 'PUT', headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/octet-stream' }, body: file });
  const data = await response.json().catch(() => null);
  if (!response.ok) throw new Error((data && data.error) || 'HTTP ' + response.status);
}

async function downloadLauncher(system) {
  const response = await fetch(API + '/releases/launcher/' + system, { headers: { Authorization: 'Bearer ' + token } });
  if (!response.ok) throw new Error('HTTP ' + response.status);
  const a = el('a');
  a.href = URL.createObjectURL(await response.blob());
  a.download = designer.look.built[system].name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 60000);
}

// Reads what there is beside the design, which may have changes of its own.
async function reloadLook() {
  const got = await api('/releases/design');
  designer.look = got.look;
  designer.start = got.start_window;
  drawBlocks();
}

function drawBlocks() {
  const box = $('design-blocks');
  if (!box) return;
  clear(box);
  box.appendChild(launcherBlock());
  box.appendChild(startWindowBlock());
  const missing = designer.start.pictures.filter((p) => !designer.files[p.hash]);
  if (missing.length) Promise.all(missing.map(loadFile)).then(drawBlocks);
}

// ------------------------------------------------------------- the page

pages.design = async function design() {
  // Once it is open it is the browser's: nothing is drawn over while
  // somebody works on it.
  if (designer.design && $('design-stage')) return;
  const [got, all] = [await api('/releases/design'), await api('/releases')];
  if (!got.look) {
    fill('design', el('p', NO_RELEASES, 'none'));
    return;
  }
  designer.notices = (await api('/releases/notices')).notices;
  designer.name = all.releases.name;
  designer.version = all.releases.version || all.releases.next_version;
  designer.look = got.look;
  designer.start = got.start_window;
  designer.design = got.look.design;
  designer.last = JSON.stringify(designer.design);
  Object.assign(designer, { undo: [], redo: [], picked: null, unsaved: false, failed: '' });
  await loadDesignFiles();

  const box = el('div');
  if (isAdmin()) {
    const bar = el('div', null, 'toolbar');
    const add = el('select');
    add.setAttribute('aria-label', 'Add a part');
    [['', 'Add a part\u2026']].concat(Object.entries(KINDS)).forEach(([value, name]) => { const o = el('option', name); o.value = value; add.appendChild(o); });
    add.addEventListener('change', () => { const kind = add.value; add.value = ''; if (kind) newElement(kind); });
    bar.appendChild(add);
    const client = button('Take the look from my client\u2026', () => takeLook('client'));
    client.disabled = !designer.look.client;
    client.title = client.disabled ? 'Add your client\u2019s Media.pk2 to the release\u2019s files first' : '';
    bar.appendChild(client);
    bar.appendChild(button('Start again\u2026', () => takeLook('own')));
    const state_ = el('span', '', 'dim');
    state_.id = 'design-state';
    bar.appendChild(state_);
    box.appendChild(bar);
  }
  const views = el('div', null, 'toolbar');
  views.id = 'design-views';
  box.appendChild(views);
  const desk = el('div', null, 'd-desk');
  const left = el('div', null, 'd-left');
  const stage = el('div');
  stage.id = 'design-stage';
  stage.tabIndex = 0;
  stage.setAttribute('aria-label', 'The launcher\u2019s window');
  stage.addEventListener('pointerdown', stageDown);
  stage.addEventListener('pointermove', stageMove);
  stage.addEventListener('pointerup', stageUp);
  stage.addEventListener('pointercancel', stageUp);
  stage.addEventListener('keydown', stageKey);
  if (isAdmin()) {
    stage.addEventListener('dragover', (e) => e.preventDefault());
    stage.addEventListener('drop', async (e) => {
      e.preventDefault();
      const [x, y] = stagePoint(e);
      try {
        for (const f of Array.from(e.dataTransfer.files)) {
          const added = await addFile(f);
          if (!added.font) addElement({ id: added.name, at: [Math.round(x), Math.round(y), added.size[0], added.size[1]], type: 'picture', picture: added.name, fit: 'fill' });
        }
      } catch (err) { toast(err.message, true); }
    });
  }
  left.appendChild(stage);
  const side = el('div', null, 'd-side');
  const properties = el('div');
  properties.id = 'design-properties';
  const layers = el('details');
  layers.open = true;
  layers.appendChild(el('summary', 'All parts, the top one first'));
  const list = el('div');
  list.id = 'design-layers';
  layers.appendChild(list);
  side.appendChild(properties);
  side.appendChild(layers);
  desk.appendChild(left);
  desk.appendChild(side);
  box.appendChild(desk);
  const blocks = el('div');
  blocks.id = 'design-blocks';
  box.appendChild(blocks);
  fill('design', box);
  drawDesigner();
  drawBlocks();
};

window.addEventListener('resize', () => { if (page === 'design' && designer.design) drawStage(); });

// The OpenFilter panel. Everything here goes through the REST API with the
// token the operator pasted; the page holds no secret of its own. Nodes are
// built with createElement and textContent only: nothing from the wire is
// ever parsed as markup.
'use strict';

const API = 'api/v1';
const KEY = 'openfilter.token';
const SVG = 'http://www.w3.org/2000/svg';
const EVERY_MS = 3000;

let token = sessionStorage.getItem(KEY) || '';
let role = 'read';
let page = 'overview';
let timer = null;
let busy = false;
// A refresh was asked for while one was running.
let queued = false;

const state = {
  status: null,
  minutes: 60,
  samples: [],
  playersView: 'connections',
  bansView: 'addresses',
  kinds: { door: true, login: true, trouble: true, ban: true, game: true, staff: true },
  events: [],
  lastSeq: 0,
  paused: false,
  chatView: 'log',
  chatLines: [],
  chatSeq: 0,
  chatLogging: null,
  names: null,
  sort: {},
  paging: {},
  turned: null,
  character: '',
  guild: '',
  guildsView: 'guilds',
  regionsView: 'all',
  board: 'tracker',
  chatgames: null,
  logKind: '',
  log: null,
  caps: null,
  groups: {},
  capsAt: 0,
  cache: {},
};

const $ = (id) => document.getElementById(id);

// ---------------------------------------------------------------- nodes

function el(tag, text, cls) {
  const node = document.createElement(tag);
  if (text !== undefined && text !== null) node.textContent = String(text);
  if (cls) node.className = cls;
  return node;
}

function svg(tag, attrs) {
  const node = document.createElementNS(SVG, tag);
  Object.keys(attrs || {}).forEach((k) => node.setAttribute(k, attrs[k]));
  return node;
}

function clear(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
  return node;
}

function fill(id, node) {
  clear($(id)).appendChild(node);
}

function button(label, onClick, cls) {
  const b = el('button', label, cls);
  b.type = 'button';
  b.addEventListener('click', onClick);
  return b;
}

// --------------------------------------------------------------- words

function num(n) {
  return Number(n || 0).toLocaleString('en-US');
}

function bytes(n) {
  n = Number(n || 0);
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i += 1; }
  return (i === 0 ? String(n) : n.toFixed(n < 10 ? 2 : n < 100 ? 1 : 0)) + ' ' + units[i];
}

function span(secs) {
  secs = Math.max(0, Math.floor(secs));
  if (secs < 60) return secs + 's';
  if (secs < 600) return Math.floor(secs / 60) + 'm ' + (secs % 60) + 's';
  if (secs < 3600) return Math.floor(secs / 60) + 'm';
  if (secs < 86400) return Math.floor(secs / 3600) + 'h ' + Math.floor((secs % 3600) / 60) + 'm';
  return Math.floor(secs / 86400) + 'd ' + Math.floor((secs % 86400) / 3600) + 'h';
}

function nowUnix() {
  return Math.floor(Date.now() / 1000);
}

function stamp(unix) {
  return unix ? new Date(unix * 1000).toLocaleString() : '';
}

function clock(unix) {
  const d = new Date(unix * 1000);
  const two = (n) => String(n).padStart(2, '0');
  return two(d.getHours()) + ':' + two(d.getMinutes()) + ':' + two(d.getSeconds());
}

function ago(unix) {
  return unix ? span(nowUnix() - unix) + ' ago' : '';
}

function until(unix) {
  if (!unix) return 'until lifted';
  const left = unix - nowUnix();
  return left <= 0 ? 'ending now' : 'in ' + span(left);
}

function hex(opcode) {
  return '0x' + Number(opcode).toString(16).toUpperCase().padStart(4, '0');
}

const REASONS = {
  banned: 'banned',
  denied: 'on a block list',
  full: 'the filter is full',
  too_many_from_address: 'too many connections from the address',
  connect_rate: 'connecting too fast',
  account_banned: 'the account is banned',
  account_address: 'not an address this account may use',
  gm_account: 'the account may not use GM commands',
  gm_command: 'the command is not allowed',
  chat_muted: 'muted',
  chat_word: 'a blocked word',
  chat_length: 'too long',
  chat_link: 'a web address',
  chat_repeat: 'said too often',
  account_sessions: 'the account is already logged in',
  address_accounts: 'too many accounts from the address',
  maintenance: 'maintenance',
  client_closed: 'the client left',
  server_closed: 'the server closed it',
  kicked: 'kicked',
  shutdown: 'the filter stopped',
  answered: 'answered by the filter',
};

function reason(code) {
  return REASONS[code] || String(code || '').replace(/_/g, ' ');
}

// ----------------------------------------------------------------- api

async function api(path, options) {
  const opts = options || {};
  const headers = { Authorization: 'Bearer ' + token };
  if (opts.body) headers['Content-Type'] = 'application/json';
  const response = await fetch(API + path, {
    method: opts.method || 'GET',
    headers: headers,
    body: opts.body ? JSON.stringify(opts.body) : undefined,
    cache: 'no-store',
    signal: opts.signal,
  });
  let data = null;
  try { data = await response.json(); } catch (e) { data = null; }
  if (response.status === 401) {
    signOut((data && data.error) || 'The token was not accepted.');
    throw new Error('signed out');
  }
  if (!response.ok) {
    throw new Error((data && data.error) || ('HTTP ' + response.status));
  }
  if (opts.method && opts.method !== 'GET' && path !== '/inspect/assets') state.cache = {};
  return data;
}

function toast(message, bad) {
  const t = el('div', message, bad ? 'toast bad' : 'toast');
  $('toasts').appendChild(t);
  setTimeout(() => t.remove(), bad ? 7000 : 3500);
}

// One question in a dialog. `fields` are inputs; `run` gets their values and
// may throw, which is shown in the dialog without closing it.
function ask(opts) {
  const dialog = $('ask');
  $('ask-title').textContent = opts.title;
  $('ask-text').textContent = opts.text || '';
  $('ask-text').hidden = !opts.text;
  $('ask-error').textContent = '';
  const ok = $('ask-ok');
  ok.textContent = opts.ok || 'OK';
  ok.className = opts.danger ? 'danger' : 'primary';
  const holder = clear($('ask-fields'));
  const inputs = {};
  (opts.fields || []).forEach((f) => {
    // A row of boxes has labels of its own, which may not sit in another.
    const label = el(f.checks ? 'div' : 'label', f.label, f.checks ? 'field' : '');
    let input;
    if (f.options) {
      input = el('select');
      f.options.forEach((o) => {
        const option = el('option', o[1]);
        option.value = o[0];
        input.appendChild(option);
      });
    } else if (f.checks) {
      // A row of boxes; its value is the ticked ones, comma separated.
      input = el('span', null, 'checks');
      const boxes = f.checks.map((c) => {
        const item = el('label', null, 'check');
        const box = el('input');
        box.type = 'checkbox';
        box.value = c[0];
        item.appendChild(box);
        item.appendChild(document.createTextNode(' ' + c[1]));
        input.appendChild(item);
        return box;
      });
      Object.defineProperty(input, 'value', {
        get: () => boxes.filter((b) => b.checked).map((b) => b.value).join(','),
        set: (v) => { const on = String(v).split(','); boxes.forEach((b) => { b.checked = on.indexOf(b.value) >= 0; }); },
      });
    } else if (f.lines) {
      input = el('textarea');
      input.rows = f.lines;
      input.spellcheck = false;
    } else {
      input = el('input');
      input.type = f.type || 'text';
      if (f.placeholder) input.placeholder = f.placeholder;
      if (f.max) input.maxLength = f.max;
      if (f.min) input.min = f.min;
    }
    if (f.value !== undefined) input.value = f.value;
    if (f.required) input.required = true;
    label.appendChild(input);
    if (f.hint) label.appendChild(el('span', f.hint, 'hint'));
    holder.appendChild(label);
    inputs[f.name] = input;
    if (f.showIf) {
      const sync = () => { label.hidden = !f.showIf(read()); };
      holder.addEventListener('change', sync);
      setTimeout(sync, 0);
    }
  });
  function read() {
    const values = {};
    Object.keys(inputs).forEach((k) => { values[k] = inputs[k].value.trim(); });
    return values;
  }
  if (opts.setup) opts.setup(inputs, holder);
  const form = $('ask-form');
  form.onsubmit = async (e) => {
    e.preventDefault();
    ok.disabled = true;
    try {
      await opts.run(read());
      dialog.close();
      refresh();
    } catch (err) {
      if (err.message === 'signed out') dialog.close();
      else $('ask-error').textContent = err.message;
    } finally {
      ok.disabled = false;
    }
  };
  $('ask-cancel').onclick = () => dialog.close();
  dialog.showModal();
}

// --------------------------------------------------------------- tables

// columns: { label, get(row) -> sortable value, show(row) -> text or node,
//            cls, key: the API's name for the column, where it sorts }.
// `acts(row, td)` adds buttons. A table shows one page of its rows. With
// `remote` ({ total, sorted, all() }) the rows are one page already: of
// `total`, in the order the API was asked for when `sorted`, and `all` reads
// every one of them, for the CSV file.
// The tables offered as a CSV file, by their id: the name the file gets.
const CSV_TABLES = {
  sessions: 'connections',
  accounts: 'accounts',
  everyone: 'players',
  'bans-addresses': 'address-bans',
  'bans-accounts': 'account-bans',
  mutes: 'mutes',
  characters: 'characters',
  guilds: 'guilds',
  unions: 'unions',
  'guild-members': 'guild-members',
  rankings: 'rankings',
  uniques: 'uniques',
  traffic: 'traffic',
  'player-alts': 'alts',
  regions: 'regions',
};

function grid(id, columns, rows, opts) {
  opts = opts || {};
  if (!rows.length) return el('p', opts.none || 'Nothing here.', 'none');
  const remote = opts.remote;
  const total = remote ? remote.total : rows.length;
  const sort = state.sort[id] || opts.sort;
  const sorted = (c, i) => !!sort && (c.key ? sort.key === c.key : sort.i === i);
  // The API's order is of all rows; the browser can sort only what it has.
  const sortable = (c) => c.get && (!remote || (remote.sorted ? c.key : total <= rows.length));
  if (sort && !(remote && remote.sorted)) {
    const column = columns.filter(sorted)[0];
    if (column && sortable(column)) {
      rows = rows.slice().sort((x, y) => {
        const a = column.get(x);
        const b = column.get(y);
        const order = typeof a === 'number' && typeof b === 'number'
          ? a - b
          : String(a).localeCompare(String(b), undefined, { numeric: true });
        return sort.down ? -order : order;
      });
    }
  }
  const every = rows;
  if (!remote) {
    const p = pageOf(id, sort ? [sort.i, sort.key, sort.down].join(' ') : '');
    p.page = Math.min(p.page, lastPage(total));
    rows = rows.slice(p.page * pageSize, (p.page + 1) * pageSize);
  }
  const table = el('table');
  const head = el('tr');
  columns.forEach((c, i) => {
    const th = el('th', c.label, c.cls === 'num' ? 'num' : '');
    if (sortable(c)) {
      th.classList.add('sortable');
      if (sorted(c, i)) {
        th.classList.add('sorted');
        th.textContent = c.label + (sort.down ? ' ↓' : ' ↑');
      }
      th.addEventListener('click', () => {
        const was = state.sort[id] || opts.sort;
        state.sort[id] = { i: i, key: c.key, down: was && sorted(c, i) ? !was.down : c.cls === 'num' };
        refresh();
      });
    }
    head.appendChild(th);
  });
  if (opts.acts) head.appendChild(el('th', ''));
  const thead = el('thead');
  thead.appendChild(head);
  table.appendChild(thead);
  const body = el('tbody');
  rows.forEach((row) => {
    const tr = el('tr');
    columns.forEach((c) => {
      const td = el('td', null, c.cls || '');
      const shown = c.show ? c.show(row) : c.get(row);
      if (shown instanceof Node) td.appendChild(shown);
      else td.textContent = shown === null || shown === undefined ? '' : String(shown);
      if (c.title) td.title = c.title(row);
      tr.appendChild(td);
    });
    if (opts.acts) {
      const td = el('td', null, 'acts');
      opts.acts(row, td);
      tr.appendChild(td);
    }
    body.appendChild(tr);
  });
  table.appendChild(body);
  const wrap = el('div', null, 'table-wrap');
  wrap.appendChild(table);
  const csv = opts.csv || CSV_TABLES[id];
  const turn = pager(id, rows.length, total);
  if (!csv && !turn) return wrap;
  const box = el('div');
  box.dataset.grid = id;
  box.appendChild(wrap);
  const foot = el('div', null, 'table-foot');
  if (turn) foot.appendChild(turn);
  box.appendChild(foot);
  if (!csv) return box;
  // The table (filtered and sorted, every page of it), for a spreadsheet.
  foot.appendChild(button('Download CSV', () => attempt(async () => {
    const list = remote && total > rows.length ? await remote.all() : every;
    // A cell's parts (a name and its tag) apart by a space.
    const text = (v) => (v instanceof Node
      ? (v.childNodes.length ? Array.from(v.childNodes) : [v]).map((n) => n.textContent.trim()).filter((s) => s).join(' ')
      : v === null || v === undefined ? '' : String(v));
    downloadCsv(csv, [columns.map((c) => c.label)].concat(list.map((r) => columns.map((c) => text(c.show ? c.show(r) : c.get(r))))));
  }), 'link'));
  return box;
}

// --------------------------------------------------------------- pages

const PAGE_SIZES = [50, 100, 250];
const ROWS_KEY = 'openfilter.rows';
let pageSize = 100;
try {
  const kept = parseInt(localStorage.getItem(ROWS_KEY), 10);
  if (PAGE_SIZES.indexOf(kept) >= 0) pageSize = kept;
} catch (e) { /* a browser that keeps nothing: the usual size */ }

// Which page of the list `id` is shown. Another search or order (`key`)
// starts at the first again.
function pageOf(id, key) {
  const p = state.paging[id] || (state.paging[id] = { page: 0, key: key });
  if (p.key !== key) { p.key = key; p.page = 0; }
  return p;
}

function lastPage(total) {
  return Math.max(0, Math.ceil(total / pageSize) - 1);
}

// The buttons below a list that has more than one page, or could have; null
// for a short one. `total` is null for a feed that is only known to go on
// (`more`), whose pages run from newer to older.
function pager(id, count, total, more) {
  const p = state.paging[id] || { page: 0 };
  const feed = total === null;
  const last = feed ? p.page + (more ? 1 : 0) : lastPage(total);
  if (!last && (feed ? count : total) <= PAGE_SIZES[0]) return null;
  const nav = el('nav', null, 'pager');
  nav.setAttribute('aria-label', 'Pages');
  const from = p.page * pageSize;
  nav.appendChild(el('span', num(count ? from + 1 : 0) + '\u2013' + num(from + count) + (feed ? '' : ' of ' + num(total)), 'dim'));
  const step = (label, to, off) => {
    const b = button(label, () => { p.page = to; state.turned = { id: id, label: label }; refresh(); }, 'small');
    b.disabled = off;
    b.dataset.turn = label;
    nav.appendChild(b);
  };
  if (last) {
    step(feed ? 'Newest' : 'First', 0, p.page === 0);
    step(feed ? 'Newer' : 'Previous', p.page - 1, p.page === 0);
    nav.appendChild(el('span', 'Page ' + num(p.page + 1) + (feed ? '' : ' of ' + num(last + 1))));
    step(feed ? 'Older' : 'Next', p.page + 1, p.page >= last);
    if (!feed) step('Last', last, p.page >= last);
  }
  // Buttons and not a drop-down list: the page is drawn again every few
  // seconds, which would close one.
  const size = el('span', 'Rows', 'pager-size dim');
  PAGE_SIZES.forEach((n) => {
    const b = button(String(n), () => {
      // The first row shown stays in view.
      const first = p.page * pageSize;
      pageSize = n;
      Object.keys(state.paging).forEach((k) => { state.paging[k].page = k === id ? Math.floor(first / n) : 0; });
      try { localStorage.setItem(ROWS_KEY, n); } catch (e) { /* not kept */ }
      refresh();
    }, 'link');
    b.disabled = n === pageSize;
    b.setAttribute('aria-label', n + ' rows on a page');
    size.appendChild(b);
  });
  nav.appendChild(size);
  return nav;
}

// After a page was turned: its top in view, and the button still under the
// finger or the keyboard.
function turned() {
  const t = state.turned;
  state.turned = null;
  const box = t && document.querySelector('[data-grid="' + t.id + '"]');
  if (!box) return;
  if (box.getBoundingClientRect().top < 0) box.scrollIntoView({ block: 'start' });
  const b = box.querySelector('[data-turn="' + t.label + '"]');
  if (b && !b.disabled) b.focus({ preventScroll: true });
}

// One page of a list the filter searches and sorts itself: the answer, with
// `remote` for grid(). `list` is the name of its rows, `usual` the order
// before anyone picks one.
async function listPage(id, path, list, needle, usual) {
  const sort = state.sort[id] || usual;
  const p = pageOf(id, [path, needle, sort && sort.key, sort && sort.down].join('\n'));
  const read = (offset, limit) => api(path + '?limit=' + limit + '&offset=' + offset
    + (needle ? '&q=' + encodeURIComponent(needle) : '')
    + (sort ? '&sort=' + sort.key + (sort.down ? '&desc=true' : '') : ''));
  let got = await read(p.page * pageSize, pageSize);
  if (!got[list].length && got.matched && p.page) {
    // The list got shorter meanwhile.
    p.page = lastPage(got.matched);
    got = await read(p.page * pageSize, pageSize);
  }
  got.remote = { total: got.matched, sorted: true, all: () => readAll((from) => read(from, 1000), list, 'matched') };
  return got;
}

// One page of a list the game server keeps, in the server's own order.
// `total` names the field that says how many there are.
async function gamePage(id, path, list, total) {
  const p = pageOf(id, path);
  const at = (offset, limit) => path + (path.indexOf('?') < 0 ? '?' : '&') + 'limit=' + limit + '&offset=' + offset;
  let got = await cachedApi(at(p.page * pageSize, pageSize));
  if (!got[list].length && got[total] && p.page) {
    p.page = lastPage(got[total]);
    got = await cachedApi(at(p.page * pageSize, pageSize));
  }
  return Object.assign({}, got, {
    remote: { total: got[total], sorted: false, all: () => readAll((from) => api(at(from, 500)), list, total) },
  });
}

async function readAll(read, list, total) {
  const rows = [];
  for (;;) {
    const part = await read(rows.length);
    part[list].forEach((r) => rows.push(r));
    if (!part[list].length || rows.length >= part[total]) return rows;
  }
}

// Fills the feed `id` with one page of its lines, newest first. `next()`
// makes the next line that matches, or gives null after the last: lines
// further back are not looked at. `key` is what they are searched by.
function showFeed(id, key, next, none) {
  const p = pageOf(id, key);
  const lines = [];
  for (let skip = p.page * pageSize; skip > 0; skip -= 1) {
    if (!next()) { p.page = 0; refresh(); return; }
  }
  let line = next();
  while (line && lines.length < pageSize) {
    lines.push(line);
    line = next();
  }
  if (!lines.length && p.page) { p.page = 0; refresh(); return; }
  const box = el('div');
  box.dataset.grid = id;
  const feed = el('div', null, 'feed');
  lines.forEach((l) => feed.appendChild(l));
  if (!lines.length) feed.appendChild(el('p', none, 'none'));
  box.appendChild(feed);
  const turn = pager(id, lines.length, null, !!line);
  if (turn) {
    const foot = el('div', null, 'table-foot');
    foot.appendChild(turn);
    box.appendChild(foot);
  }
  fill(id, box);
}

// Rows as a CSV file the browser saves as `name`-<date>.csv. A cell that a
// spreadsheet would read as a formula is quoted with a leading apostrophe.
function downloadCsv(name, rows) {
  const cell = (v) => {
    const s = String(v === undefined || v === null ? '' : v);
    const safe = /^[=+\-@\t\r]/.test(s) ? '\'' + s : s;
    return /[",\n]/.test(safe) ? '"' + safe.replace(/"/g, '""') + '"' : safe;
  };
  const blob = new Blob([rows.map((r) => r.map(cell).join(',')).join('\r\n') + '\r\n'], { type: 'text/csv' });
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob);
  a.download = name + '-' + new Date().toISOString().slice(0, 10) + '.csv';
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

function matches(needle, parts) {
  if (!needle) return true;
  needle = needle.toLowerCase();
  return parts.some((p) => p !== null && p !== undefined && String(p).toLowerCase().indexOf(needle) >= 0);
}

function tally(map) {
  const keys = Object.keys(map || {}).filter((k) => map[k] > 0).sort((a, b) => map[b] - map[a]);
  if (!keys.length) return el('p', 'None since the filter started.', 'none');
  const top = map[keys[0]];
  const box = el('div', null, 'tally');
  keys.forEach((k) => {
    box.appendChild(el('span', reason(k)));
    const bar = el('span', null, 'bar');
    const inner = el('i');
    inner.style.width = Math.max(1, Math.round((map[k] / top) * 100)) + '%';
    bar.appendChild(inner);
    box.appendChild(bar);
    box.appendChild(el('span', num(map[k]), 'n'));
  });
  return box;
}

// --------------------------------------------------------------- charts

// Brings the samples down to at most `most` buckets: the highest of each
// gauge and the sum of each count.
function buckets(samples, most) {
  const size = Math.max(1, Math.ceil(samples.length / most));
  const out = [];
  for (let i = 0; i < samples.length; i += size) {
    const part = samples.slice(i, i + size);
    const b = { unix: part[0].unix, to: part[part.length - 1].unix + 60 };
    ['connections', 'accounts'].forEach((k) => {
      b[k] = Math.max.apply(null, part.map((s) => s[k]));
    });
    ['rejected', 'violations', 'login_failures'].forEach((k) => {
      b[k] = part.reduce((sum, s) => sum + s[k], 0);
    });
    out.push(b);
  }
  return out;
}

function hhmm(unix) {
  const d = new Date(unix * 1000);
  return String(d.getHours()).padStart(2, '0') + ':' + String(d.getMinutes()).padStart(2, '0');
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

// A sample's time on a chart: the hour and minute within a day, the day (and
// the hour, when asked) past it.
function chartTime(unix, withHour) {
  if (state.minutes <= 1440) return hhmm(unix);
  const d = new Date(unix * 1000);
  const day = d.getDate() + ' ' + MONTHS[d.getMonth()];
  return withHour ? day + ' ' + hhmm(unix) : day;
}

function niceTop(n) {
  if (n <= 4) return 4;
  const power = Math.pow(10, Math.floor(Math.log10(n)));
  const lead = n / power;
  return (lead <= 1 ? 1 : lead <= 2 ? 2 : lead <= 5 ? 5 : 10) * power;
}

// Draws into `box`. `draw(g, x, y, data, w, h)` adds the marks; `read(b)` is
// the line shown when the pointer is over bucket `b`.
function chart(box, data, top, draw, read) {
  clear(box);
  if (data.length < 2) {
    box.appendChild(el('div', state.minutes <= 1440 ? 'Nothing to draw yet: a line appears after two minutes.' : 'Nothing to draw yet: the longer views fill in an hour at a time.', 'empty'));
    return;
  }
  const w = Math.max(200, box.clientWidth);
  const h = Math.max(50, box.clientHeight);
  const left = 34;
  const bottom = 16;
  const pw = w - left;
  const ph = h - bottom - 4;
  top = niceTop(top);
  const root = svg('svg', { width: w, height: h, role: 'img' });
  const x = (i) => left + (data.length === 1 ? 0 : (i / (data.length - 1)) * pw);
  const y = (v) => 4 + ph - (v / top) * ph;
  [0, 0.5, 1].forEach((f) => {
    const gy = Math.round(y(top * f)) + 0.5;
    root.appendChild(svg('line', { x1: left, x2: w, y1: gy, y2: gy, class: 'grid' }));
    const label = svg('text', { x: left - 6, y: gy + 3, 'text-anchor': 'end', class: 'axis' });
    label.textContent = num(Math.round(top * f));
    root.appendChild(label);
  });
  const ticks = Math.min(6, data.length);
  for (let t = 0; t < ticks; t += 1) {
    const i = Math.round((t / (ticks - 1)) * (data.length - 1));
    const label = svg('text', {
      x: x(i), y: h - 3, class: 'axis',
      'text-anchor': t === 0 ? 'start' : t === ticks - 1 ? 'end' : 'middle',
    });
    label.textContent = chartTime(data[i].unix, false);
    root.appendChild(label);
  }
  draw(root, x, y, data, pw, ph);
  const cursor = svg('line', { y1: 4, y2: 4 + ph, class: 'cursor', visibility: 'hidden' });
  root.appendChild(cursor);
  const readout = el('div', '', 'readout');
  root.addEventListener('mousemove', (e) => {
    const rect = root.getBoundingClientRect();
    const f = Math.min(1, Math.max(0, (e.clientX - rect.left - left) / pw));
    const i = Math.round(f * (data.length - 1));
    cursor.setAttribute('x1', x(i));
    cursor.setAttribute('x2', x(i));
    cursor.setAttribute('visibility', 'visible');
    readout.textContent = chartTime(data[i].unix, true) + '  ' + read(data[i]);
  });
  root.addEventListener('mouseleave', () => {
    cursor.setAttribute('visibility', 'hidden');
    readout.textContent = '';
  });
  box.appendChild(root);
  box.appendChild(readout);
}

function stepLine(root, x, y, data, key, cls) {
  let d = '';
  data.forEach((b, i) => {
    d += i === 0 ? 'M' + x(i) + ' ' + y(b[key]) : 'H' + x(i) + 'V' + y(b[key]);
  });
  root.appendChild(svg('path', { d: d, class: cls }));
}

function drawCharts() {
  const online = buckets(state.samples, 240);
  const topOnline = Math.max.apply(null, [1].concat(online.map((b) => Math.max(b.connections, b.accounts))));
  chart($('chart-online'), online, topOnline, (root, x, y, data) => {
    stepLine(root, x, y, data, 'connections', 'line-a');
    stepLine(root, x, y, data, 'accounts', 'line-b');
  }, (b) => b.connections + ' connections, ' + b.accounts + ' accounts');

  const trouble = buckets(state.samples, 120);
  const topTrouble = Math.max.apply(null, [1].concat(trouble.map((b) => b.rejected + b.violations + b.login_failures)));
  chart($('chart-trouble'), trouble, topTrouble, (root, x, y, data, pw) => {
    const width = Math.max(1, pw / data.length - 1);
    data.forEach((b, i) => {
      let base = 0;
      [['rejected', 'bar-c'], ['violations', 'bar-d'], ['login_failures', 'bar-e']].forEach((part) => {
        const v = b[part[0]];
        if (!v) return;
        const y1 = y(base + v);
        root.appendChild(svg('rect', {
          x: x(i) - width / 2, y: y1, width: width, height: Math.max(1, y(base) - y1), class: part[1],
        }));
        base += v;
      });
    });
  }, (b) => b.rejected + ' refused, ' + b.violations + ' violations, ' + b.login_failures + ' failed logins');
}

// ---------------------------------------------------------------- pages

function figure(label, value, unit, sub, bad) {
  const f = el('div', null, 'figure');
  f.appendChild(el('div', label, 'l'));
  const n = el('div', value, bad ? 'n bad' : 'n');
  if (unit) n.appendChild(el('small', unit));
  f.appendChild(n);
  f.appendChild(el('div', sub || ' ', 's'));
  return f;
}

function sum(map) {
  return Object.keys(map || {}).reduce((total, k) => total + map[k], 0);
}

function banDialog(kind, target) {
  ask({
    title: 'New ban',
    ok: 'Ban',
    danger: true,
    fields: [
      { name: 'kind', label: 'Ban', value: kind, options: [['address', 'An address or range'], ['account', 'An account']] },
      {
        name: 'target', label: 'Who', value: target || '', required: true,
        placeholder: '203.0.113.7, 203.0.113.0/24, or an account name',
      },
      {
        name: 'reason', label: 'Reason', placeholder: 'e.g. botting', max: 200,
        hint: 'A banned account is shown this when it tries to log in.',
      },
      {
        name: 'length', label: 'For', value: '0',
        options: [['60', '1 hour'], ['1440', '1 day'], ['10080', '7 days'], ['43200', '30 days'], ['0', 'Until lifted'], ['custom', 'Another length']],
      },
      { name: 'minutes', label: 'Minutes', type: 'number', min: 1, showIf: (v) => v.length === 'custom' },
    ],
    run: async (v) => {
      const minutes = v.length === 'custom' ? parseInt(v.minutes, 10) : parseInt(v.length, 10);
      if (v.length === 'custom' && !(minutes > 0)) throw new Error('Give the number of minutes.');
      const body = { reason: v.reason };
      if (minutes > 0) body.duration_secs = minutes * 60;
      if (v.kind === 'account') {
        body.account = v.target;
        await api('/account-bans', { method: 'POST', body: body });
      } else {
        body.target = v.target;
        await api('/bans', { method: 'POST', body: body });
      }
      toast(v.target + ' is banned.');
    },
  });
}

// ---------------------------------------------------------- game server

// The game server's own events. kind: [activity filter, tag, tone, verb].
// The kinds of bot a client can declare and the server's refusals, in the
// names TrueSRO uses.
const BOT_KINDS = { external: 'own program', 'beside-client': 'beside the client', builtin: 'built in' };
const BOT_VERDICTS = {
  refused: 'no bots are allowed',
  builtin_only: 'only the built-in bot is allowed',
  address_limit: 'too many bots from that address',
};

const SERVER_EVENTS = {
  login_refused: ['login', 'refused', 'warn', 'was refused at login by the game server'],
  kicked: ['staff', 'kick', 'warn', 'was kicked in the game'],
  chat_dropped: ['trouble', 'chat', 'warn', 'had a message dropped by the game server'],
  trade_refused: ['trouble', 'trade', 'warn', 'was refused by the game server'],
  rule_refused: ['trouble', 'rule', 'dim', 'was held back by a server rule'],
  muted: ['ban', 'mute', 'bad', 'was muted in the game'],
  unmuted: ['ban', 'unmute', 'good', 'was unmuted in the game'],
  trade_banned: ['ban', 'trade ban', 'bad', 'was banned from trading'],
  trade_unbanned: ['ban', 'trade ban', 'good', 'may trade again'],
  banned: ['ban', 'ban', 'bad', 'was banned in the game'],
  unbanned: ['ban', 'unban', 'good', 'was unbanned in the game'],
};
// Codes that say no more than the verb already did.
const SERVER_PLAIN = ['kick', 'mute', 'unmute', 'unban', 'chat_ban', 'trade_ban', 'trade_unban', 'account', 'device'];
// The game server's codes in words (TrueSRO's docs/CONTROL_API.md, "The kinds").
const SERVER_CODES = {
  blocked: 'the account is blocked',
  device_banned: 'that PC is banned',
  device_required: 'the client sent no device id',
  device_limit: 'too many accounts on that PC',
  ip_limit: 'too many accounts from the address',
  full: 'the server is full',
  inspection: 'the server is under inspection',
  already_connected: 'the account is already logged in',
  wrong_password_limit: 'too many wrong passwords',
  ban: 'the account was banned',
  device_ban: 'its PC was banned',
  protocol: 'a request out of place',
  level_min: 'level too low',
  target_level_min: 'the other player is too low a level',
  delay: 'too soon after the last one',
  blocked_skill: 'that skill is blocked',
  blocked_item: 'that item is blocked',
  blocked_job: 'that job is closed',
  job_limit_ip: 'too many job suits from the address',
  job_limit_device: 'too many job suits on that PC',
  scoped_rule: 'refused where they stood',
};
// What a refused action was, in words (rule_refused's action).
const SERVER_ACTIONS = {
  skill_use: 'using a skill', skill_learn: 'learning a skill', item_use: 'using an item',
  job_join: 'joining a job', job_suit: 'putting on a job suit',
  exchange: 'an exchange', stall: 'a stall', global_chat: 'global chat',
  trade: 'trading goods', party: 'a party', pk: 'striking a player',
  teleport_gate: 'a gate', teleport_walk_in: 'walking into a cave', teleport_scroll: 'a return scroll',
  teleport_portal: 'a portal', teleport_recall: 'a recall',
  berserk: 'going berserk', trace: 'tracing', ride: 'riding', drop: 'dropping', alchemy: 'alchemy',
  restart: 'restarting', exit: 'exiting',
};

const PUNISHMENTS ={ login: 'ban', login_inspection: 'inspection block', chat: 'mute', trade: 'trade ban' };

// name: [label, kind]. Kinds: x (a rate), level, secs, n, yes, text, as.
const RULES = {
  exp_rate: ['Experience rate', 'x'],
  party_exp_rate: ['Experience rate in a party', 'x'],
  sp_rate: ['Skill point rate', 'x0'],
  party_sp_rate: ['Skill point rate in a party', 'x0'],
  drop_item_rate: ['Drop rate', 'x'],
  gold_rate: ['Gold rate', 'x'],
  hwan_gain_factor: ['Berserk gain', 'x'],
  max_players: ['Capacity', 'n'],
  inspection: ['Inspection (only GMs log in)', 'yes'],
  max_users_per_ip: ['Accounts per address', 'n0'],
  global_chat_min_level: ['Level for global chat', 'level'],
  exchange_min_level: ['Level to exchange', 'level'],
  stall_min_level: ['Level to open a stall', 'level'],
  party_match_min_level: ['Level for party matching', 'level'],
  party_create_min_level: ['Level to form a party', 'level'],
  global_chat_delay_seconds: ['Wait between global messages', 'secs'],
  exchange_delay_seconds: ['Wait between exchange requests', 'secs'],
  stall_delay_seconds: ['Wait between stalls', 'secs'],
  logout_seconds: ['Logout countdown', 'secs'],
  logout_trade_seconds: ['Logout countdown with trade goods', 'secs'],
  max_plus: ['Highest plus', 'n'],
  level_cap: ['Level cap', 'level0'],
  server_name: ['Server name', 'name'],
  welcome_text: ['Welcome line', 'text'],
  welcome_as: ['Welcome shown as', 'as'],
  bot_policy: ['Bots that declare themselves', 'bots'],
  max_bots_per_ip: ['Declared bots per address', 'n0'],
  blocked_skills: ['Blocked skills', 'skills'],
  blocked_items: ['Blocked items', 'items'],
  blocked_jobs: ['Closed jobs', 'jobs'],
  max_jobs_per_ip: ['Job suits worn per address', 'n0'],
  max_jobs_per_device: ['Job suits worn per PC', 'n0'],
};

// The choices of a rule that is one of a few words.
const RULE_CHOICES = {
  as: [['notice', 'A notice line and banner'], ['banner', 'The big banner']],
  bots: [['allowed', 'Allowed'], ['builtin', 'Only the client’s built-in bot'], ['refused', 'Refused']],
};

function ruleLabel(name) {
  return RULES[name] ? RULES[name][0] : name.replace(/_/g, ' ');
}

function ruleValue(name, v) {
  const kind = RULES[name] ? RULES[name][1] : '';
  if (typeof v === 'boolean') return v ? 'on' : 'off';
  if (Array.isArray(v) || v === null) return v && v.length ? v.join(', ') : 'none';
  if (kind === 'x0' && v === 0) return 'follows experience';
  if (kind === 'x' || kind === 'x0') return v + 'x';
  if (kind === 'secs') return v === 0 ? 'none' : span(v);
  if (kind === 'level') return v === 0 ? 'none' : 'level ' + v;
  if (kind === 'level0') return v === 0 ? 'the level table’s own' : 'level ' + v;
  if (kind === 'n0') return v === 0 ? 'no limit' : num(v);
  if (kind === 'n') return num(v);
  if (v === '') return '(none)';
  const choice = (RULE_CHOICES[kind] || []).filter((c) => c[0] === v)[0];
  return choice ? choice[1].toLowerCase() : String(v);
}

function isoUnix(text) {
  const ms = text ? Date.parse(text) : NaN;
  return Number.isNaN(ms) ? 0 : Math.floor(ms / 1000);
}

function ruleDialog(r) {
  const kind = RULES[r.name] ? RULES[r.name][1] : '';
  const hints = {
    x: 'A multiplier: 1 is the game’s own rate, 3 is three times it. Up to 1000.',
    x0: 'A multiplier, or 0 to follow the experience rate.',
    level: '0 for no minimum.',
    level0: '0 for the level table’s own cap.',
    secs: 'In seconds. 0 for none.',
    n0: '0 for no limit.',
    bots: 'This governs bots that say they are bots. It does not detect one that hides. A change applies to bots that declare from now on.',
    text: '{name} becomes the character’s name. Empty for none.',
    name: 'As the server list shows it, at once. 1 to 64 bytes, no space at either end. Reset goes back to the name the server was started with.',
    skills: 'One a line: a skill’s id or code name. Naming any level blocks every level of it, used or learned, for GMs too. The player is told the skill is not allowed.',
    items: 'One a line: an item’s id or code name. The item cannot be used; the player is told it is unusable.',
    jobs: 'One a line: trader, thief or hunter. Nobody may join it, and those already in it cannot put its suit on.',
  };
  const list = Array.isArray(r.value) || r.value === null || ['skills', 'items', 'jobs'].indexOf(kind) >= 0;
  let field;
  if (list) {
    field = { name: 'value', label: ruleLabel(r.name), value: (r.value || []).join('\n'), lines: 8, hint: hints[kind] };
  } else if (typeof r.value === 'boolean') {
    field = { name: 'value', label: ruleLabel(r.name), value: r.value ? 'true' : 'false', options: [['true', 'On'], ['false', 'Off']] };
  } else if (RULE_CHOICES[kind]) {
    field = { name: 'value', label: ruleLabel(r.name), value: r.value, options: RULE_CHOICES[kind], hint: hints[kind] };
  } else {
    field = { name: 'value', label: ruleLabel(r.name), value: String(r.value), hint: hints[kind], max: 512 };
  }
  ask({
    title: 'Change a rule',
    text: 'The game server applies it at once: to the next kill, the next request, the next login.',
    ok: 'Change',
    fields: [field],
    run: async (v) => {
      let value = v.value;
      if (list) value = v.value.split(/[\n,]+/).map((line) => line.trim()).filter((line) => line);
      else if (typeof r.value === 'boolean') value = v.value === 'true';
      else if (typeof r.value === 'number') {
        value = Number(v.value);
        if (v.value === '' || Number.isNaN(value)) throw new Error('That is not a number.');
      }
      const body = {};
      body[r.name] = value;
      await api('/server/settings', { method: 'PATCH', body: body });
      toast(ruleLabel(r.name) + ' changed.');
    },
  });
}

// TrueSRO's live world settings (docs/CONTROL_API.md). Servers advertise
// each field independently. The game owns both the weather and the clock.
const SEASONS = [
  ['christmas', 'Christmas'], ['halloween', 'Halloween'],
  ['summer', 'Summer festival'], ['obt', 'China open beta'],
  ['newyear', 'Lunar New Year'],
];
const MAP_BUTTONS = [
  ['macro', 'Macro'], ['chest', 'Item chest'], ['server_menu', 'Server menu'],
  ['quests', 'Quests'], ['letters', 'Letters'],
];

async function saveWorld(name, value) {
  await api('/server/settings', { method: 'PATCH', body: { [name]: value } });
  toast(value === null ? 'Reset to the server setting.' : 'Saved.');
}

function worldGroup(se, name, title, actions) {
  const group = el('div', null, 'settings-group');
  const head = el('div', null, 'block-head');
  head.appendChild(el('h2', title));
  if (role === 'admin') {
    const buttons = el('div', null, 'row');
    if ((se.overrides || []).includes(name)) {
      buttons.appendChild(button('Reset', () => confirmThen('Reset ' + title.toLowerCase() + '?',
        name === 'seasonal_decorations' ? 'All seasonal decorations and their schedules return to the server defaults.' : 'This restores the setting the server started with.', 'Reset',
        () => saveWorld(name, null)), 'small'));
    }
    if (actions) actions(buttons);
    head.appendChild(buttons);
  }
  group.appendChild(head);
  return group;
}

// TrueSRO internal/settings/stacks.go. A missing key keeps each item's
// server baseline, even if two items in one category have different limits.
const STACK_CATEGORIES = [
  ['hp_potions', 'HP potions'], ['mp_potions', 'MP potions'], ['recovery', 'Other recovery items'],
  ['cures', 'Cures and pills'], ['scrolls', 'Scrolls and transport'], ['arrows', 'Arrows'],
  ['bolts', 'Bolts'], ['crates', 'Crates'], ['fireworks', 'Fireworks'],
  ['trade_goods', 'Trade goods'], ['quest_items', 'Quest items'], ['elixirs', 'Elixirs'],
  ['stones', 'Alchemy stones'], ['tablets', 'Alchemy tablets'], ['materials', 'Alchemy materials'],
  ['elements', 'Elements'], ['alchemy_other', 'Other alchemy items'], ['tickets', 'Tickets and talismans'],
  ['consumables', 'Other consumables'], ['summons', 'Summons'],
];

function stackGroup(se) {
  const sizes = se.settings.stack_sizes;
  const group = worldGroup(se, 'stack_sizes', 'Stack sizes', (buttons) => {
    buttons.appendChild(button('Set limit', () => ask({
      title: 'Stack size by category', ok: 'Save',
      text: 'Limits apply to new stacks and merges. Larger stacks already held stay intact.',
      fields: [
        { name: 'category', label: 'Category', options: STACK_CATEGORIES },
        { name: 'limit', label: 'Items per slot', type: 'number', min: 1, placeholder: 'Server baseline',
          hint: 'Enter 1 to 32,767. Clear the field to restore the individual item limits in this category.' },
      ],
      setup(inputs) {
        const sync = () => { inputs.limit.value = sizes[inputs.category.value] || ''; };
        inputs.limit.max = 32767;
        inputs.category.addEventListener('change', sync);
        sync();
      },
      async run(v) {
        const key = v.category;
        const value = Number(v.limit);
        if (v.limit && (!Number.isInteger(value) || value < 1 || value > 32767)) {
          throw new Error('Enter a whole number from 1 to 32,767.');
        }
        const latest = (await api('/server/settings')).settings.stack_sizes;
        if (!latest || latest[key] !== sizes[key]) throw new Error('This category changed. Reopen the dialog to see its current limit.');
        if (v.limit) latest[key] = value;
        else delete latest[key];
        await saveWorld('stack_sizes', Object.keys(latest).length ? latest : null);
      },
    }), 'small'));
  });
  group.appendChild(el('p', 'Only stackable items are affected. Other categories keep the server’s item limits.', 'dim'));
  const rows = STACK_CATEGORIES.filter(([key]) => sizes[key]).map(([key, label]) => ({ label, limit: sizes[key] }));
  if (rows.length) group.appendChild(grid('stack-sizes', [
    { label: 'Category', get: (r) => r.label },
    { label: 'Items per slot', get: (r) => r.limit },
  ], rows, {}));
  else group.appendChild(el('p', 'All categories use the server baseline.'));
  return group;
}

// What new players start with (TrueSRO internal/settings/gifts.go): the
// switch, and the amounts, which stay while it is off. An item is
// "CODE_NAME:count".
const GIFTS = ['new_player_gifts', 'new_account_silk', 'new_character_gold', 'new_character_items'];

function giftItems(text) {
  return text.split(/[\n,]+/).map((line) => line.trim()).filter((line) => line).map((line) => {
    const parts = line.split(/[\s:]+/).filter((part) => part);
    const count = parts.length > 1 ? Number(parts[1]) : 1;
    if (parts.length > 2 || !Number.isInteger(count) || count < 1) {
      throw new Error('"' + line + '" is not an item and a count, like ITEM_NAME:5.');
    }
    return parts[0].toUpperCase() + ':' + count;
  });
}

function giftAmount(text, what) {
  const value = text === '' ? 0 : Number(text);
  if (!Number.isInteger(value) || value < 0) throw new Error(what + ' is not a whole number.');
  return value;
}

function giftsGroup(se) {
  const now = se.settings;
  const on = now.new_player_gifts;
  const items = now.new_character_items || [];
  const same = (a, b) => GIFTS.every((name) => JSON.stringify(a[name]) === JSON.stringify(b[name]));
  const save = async (body, done) => {
    const latest = (await api('/server/settings')).settings;
    if (!same(latest, now)) throw new Error('The gifts changed. Cancel and reopen this to see them as they are.');
    await api('/server/settings', { method: 'PATCH', body: body });
    toast(done);
  };
  const group = worldGroup({ settings: now, overrides: [] }, 'new_player_gifts', 'Gifts for new players', (buttons) => {
    if ((se.overrides || []).some((name) => GIFTS.includes(name))) {
      buttons.appendChild(button('Reset', () => confirmThen('Reset the gifts for new players?',
        'This restores the switch and the amounts the server started with.', 'Reset',
        () => save(Object.fromEntries(GIFTS.map((name) => [name, null])), 'Reset to the server setting.')), 'small'));
    }
    buttons.appendChild(button('Change gifts', () => ask({
      title: 'Gifts for new players', ok: 'Save',
      text: 'They count for the next account and the next character. Nobody who already has one gets anything.',
      fields: [
        { name: 'silk', label: 'Silk for a new account', type: 'number', value: String(now.new_account_silk), hint: '0 for none.' },
        { name: 'gold', label: 'Gold for a new character', type: 'number', value: String(now.new_character_gold), hint: '0 for the server’s own start.' },
        { name: 'items', label: 'Items in a new character’s bag', value: items.join('\n'), lines: 8,
          hint: 'One a line: an item’s code name or id, a colon and how many. More than one stack takes several slots.' },
      ],
      run: (v) => save({
        new_account_silk: giftAmount(v.silk, 'The silk'),
        new_character_gold: giftAmount(v.gold, 'The gold'),
        new_character_items: giftItems(v.items),
      }, 'Saved.'),
    }), 'small'));
    const action = on ? 'Stop gifts' : 'Give gifts';
    buttons.appendChild(button(action, () => ask({
      title: action + '?', ok: action,
      text: on ? 'New accounts and characters start with nothing extra. The amounts are kept for later.'
        : 'Every new account and character gets the amounts shown here from now on.',
      run: () => save({ new_player_gifts: !on }, 'Saved.'),
    }), 'small'));
  });
  group.appendChild(el('p', on ? 'On · Every new account gets the silk, every new character the gold and the items.'
    : 'Off · New players start with nothing extra.'));
  const rows = [
    { what: 'Silk', who: 'account', count: now.new_account_silk },
    { what: 'Gold', who: 'character', count: now.new_character_gold },
  ].filter((r) => r.count).concat(items.map((entry) => {
    const [item, count] = entry.split(':');
    return { what: item, who: 'character', count: Number(count) };
  }));
  if (rows.length) {
    group.appendChild(grid('new-player-gifts', [
      { label: 'Gift', get: (r) => r.what },
      { label: 'For each new', get: (r) => r.who },
      { label: 'Amount', get: (r) => r.count, show: (r) => num(r.count) },
    ], rows, {}));
  } else group.appendChild(el('p', 'No amounts are set.', 'dim'));
  return group;
}

function durabilityGroup(se) {
  const enabled = se.settings.durability_enabled;
  const action = enabled ? 'Disable wear' : 'Enable wear';
  const group = worldGroup(se, 'durability_enabled', 'Durability', (buttons) => {
    buttons.appendChild(button(action, () => ask({
      title: action + '?', ok: action,
      text: 'Current durability stays the same. Repairs and the risk of destroying an item during reinforcement are unchanged.',
      run: () => saveWorld('durability_enabled', !enabled),
    }), 'small'));
  });
  group.appendChild(el('p', enabled
    ? 'On · Combat wears equipment and failed reinforcement can reduce maximum durability.'
    : 'Off · Combat wear and new durability flaws from failed reinforcement are disabled.'));
  return group;
}

function weatherGroup(se) {
  const enabled = se.settings.weather_enabled;
  const action = enabled ? 'Turn off' : 'Turn on';
  const group = worldGroup(se, 'weather_enabled', 'Weather', (buttons) => {
    buttons.appendChild(button(action, () => ask({
      title: action + ' weather?', ok: action,
      text: enabled ? 'The sky will stay clear.' : 'Rain and snow will come and go by region.',
      run: () => saveWorld('weather_enabled', !enabled),
    }), 'small'));
  });
  group.appendChild(el('p', enabled ? 'On · Rain and snow come and go by region.' : 'Off · Skies stay clear.'));
  return group;
}

// Preserve a saved instant when the operator leaves its displayed minute
// alone, including seconds and either occurrence of a repeated autumn hour.
function seasonTime(value, saved) {
  if (!value) throw new Error('Enter both the start and end times.');
  if (saved && localInput(Date.parse(saved) / 1000) === value) return saved;
  const d = new Date(value);
  if (!Number.isFinite(d.getTime()) || localInput(d.getTime() / 1000) !== value) {
    throw new Error('That local time does not exist. Check the date and daylight saving time.');
  }
  return d.toISOString();
}

function seasonDialog(row) {
  const current = row.saved || { set: row.key, mode: 'off' };
  const local = (s) => s ? localInput(Date.parse(s) / 1000) : '';
  ask({
    title: row.label + ' decorations', ok: 'Save',
    text: 'Times use ' + Intl.DateTimeFormat().resolvedOptions().timeZone + '. On and Off override the schedule and keep the saved dates.',
    fields: [
      { name: 'mode', label: 'Show decorations', value: current.mode,
        options: [['off', 'Off'], ['on', 'On'], ['scheduled', 'On a schedule']] },
      { name: 'start', label: 'Turn on', type: 'datetime-local', value: local(current.start) },
      { name: 'end', label: 'Turn off', type: 'datetime-local', value: local(current.end) },
    ],
    setup(inputs) {
      const sync = () => {
        for (const input of [inputs.start, inputs.end]) {
          input.disabled = inputs.mode.value !== 'scheduled';
          input.parentNode.hidden = input.disabled;
        }
      };
      inputs.mode.addEventListener('change', sync);
      sync();
    },
    async run(v) {
      const next = { ...current, mode: v.mode };
      if (v.mode === 'scheduled') {
        next.start = seasonTime(v.start, current.start);
        next.end = seasonTime(v.end, current.end);
        if (Date.parse(next.end) <= Date.parse(next.start)) throw new Error('Turn off must be later than Turn on.');
      }
      // PATCH replaces the whole array. Keep edits to other sets made
      // while this dialog was open, and flag conflicting edits to this one.
      const latest = (await api('/server/settings')).settings.seasonal_decorations;
      if (!Array.isArray(latest)) throw new Error('Seasonal decorations are unavailable. Refresh this page.');
      const i = latest.findIndex((r) => r.set === row.key);
      if (JSON.stringify(latest[i]) !== JSON.stringify(row.saved)) {
        throw new Error('This set changed while you were editing. Cancel and reopen it.');
      }
      if (i < 0) latest.push(next);
      else latest[i] = next;
      await saveWorld('seasonal_decorations', latest);
    },
  });
}

function seasonGroup(se) {
  const group = worldGroup(se, 'seasonal_decorations', 'Seasonal decorations');
  group.appendChild(el('p', 'Times in ' + Intl.DateTimeFormat().resolvedOptions().timeZone + '. The game server runs each schedule even with the panel closed.', 'dim'));
  const list = se.settings.seasonal_decorations;
  const rows = SEASONS.map(([key, label]) => ({ key, label, saved: list.find((entry) => entry.set === key) }));
  group.appendChild(grid('seasons', [
    { label: 'Set', get: (r) => r.label },
    { label: 'Mode', show: (r) => {
      const entry = r.saved;
      if (!entry || entry.mode !== 'scheduled') return entry && entry.mode === 'on' ? 'On' : 'Off';
      const now = Date.now();
      const status = now < Date.parse(entry.start) ? 'Upcoming' : now < Date.parse(entry.end) ? 'Active' : 'Ended';
      const cell = el('div', status);
      cell.appendChild(el('div', new Date(entry.start).toLocaleString() + ' – ' + new Date(entry.end).toLocaleString(), 'dim'));
      return cell;
    } },
  ], rows, {
    acts: role === 'admin' ? (r, td) => td.appendChild(button('Change', () => seasonDialog(r), 'small')) : null,
  }));
  return group;
}

// Keep empty positions and hidden buttons in the same six rows. Moving a
// button onto an occupied slot sends the other button to the vacated slot.
function minimapGrid(slots, picker) {
  const grid = el('div', null, 'minimap-grid');
  const cells = [];
  function draw() {
    cells.forEach((cell, index) => {
      const slot = index + 1;
      const owner = MAP_BUTTONS.find(([name]) => slots[name] === slot);
      cell.textContent = slot + ' · ' + (owner ? owner[1] : 'Empty');
      cell.classList.toggle('dim', !owner);
      if (picker) cell.setAttribute('aria-pressed', String(slots[picker.value] === slot));
    });
  }
  function move(slot) {
    const other = MAP_BUTTONS.find(([name]) => slots[name] === slot);
    if (other) slots[other[0]] = slots[picker.value];
    slots[picker.value] = slot;
    draw();
  }
  for (let i = 1; i <= 12; i++) {
    const cell = picker ? button('', () => move(i)) : el('div');
    cells.push(cell);
    grid.appendChild(cell);
  }
  if (picker) picker.addEventListener('change', draw);
  draw();
  return grid;
}

function minimapDialog(current) {
  const slots = { ...current };
  ask({
    title: 'Arrange minimap buttons', ok: 'Save layout',
    text: 'Choose a button, then its destination. An occupied slot swaps the two buttons.',
    fields: [{ name: 'move', label: 'Move', options: MAP_BUTTONS }],
    setup(inputs, holder) { holder.appendChild(minimapGrid(slots, inputs.move)); },
    run: () => saveWorld('minimap_buttons', slots),
  });
}

function minimapGroup(se) {
  const slots = se.settings.minimap_buttons;
  const group = worldGroup(se, 'minimap_buttons', 'Minimap buttons', (buttons) => {
    buttons.appendChild(button('Arrange', () => minimapDialog(slots), 'small'));
  });
  group.appendChild(el('p', 'The gap between columns lines up with South (S) on the minimap. Hidden buttons keep their slots.', 'dim'));
  group.appendChild(minimapGrid(slots));
  return group;
}

// TrueSRO round 934's scoped rules: a skill, an item or an action refused
// only where a rule's scope holds. The first rule that matches answers, so
// their order counts; the list is sent whole each time it changes.
const PLACE_ACTIONS = [
  ['exchange', 'Exchanges'], ['trade', 'Trade goods'], ['stall', 'Stalls'],
  ['party', 'Parties'], ['pk', 'Striking players'],
  // Round 940's.
  ['berserk', 'Going berserk'], ['trace', 'Tracing a player'], ['ride', 'Riding'], ['drop', 'Dropping items or gold'],
  ['alchemy', 'Alchemy'], ['restart', 'Restart'], ['exit', 'Exit (the countdown)'],
  // Round 936's teleports.
  ['teleport', 'Any teleport'], ['teleport_gate', 'Gates and teleport NPCs'], ['teleport_walk_in', 'Walking into a cave'],
  ['teleport_scroll', 'Return scrolls'], ['teleport_portal', 'Portals to dungeons'], ['teleport_recall', 'Answering a recall'],
];
const DAYS = [['mon', 'Mon'], ['tue', 'Tue'], ['wed', 'Wed'], ['thu', 'Thu'], ['fri', 'Fri'], ['sat', 'Sat'], ['sun', 'Sun']];

// The actions to offer: those the server's vocabulary lists (with a word
// made from the name for one this panel does not know yet), and any the
// rule already has.
function placeActions(vocab, had) {
  const known = (a) => PLACE_ACTIONS.filter((p) => p[0] === a)[0];
  const made = (a) => [a, a.charAt(0).toUpperCase() + a.slice(1).replace(/_/g, ' ')];
  if (!vocab) return PLACE_ACTIONS;
  const names = vocab.concat((had || []).filter((a) => vocab.indexOf(a) < 0));
  const order = (a) => { const i = PLACE_ACTIONS.findIndex((p) => p[0] === a); return i < 0 ? PLACE_ACTIONS.length : i; };
  return names.slice().sort((x, y) => order(x) - order(y)).map((a) => known(a) || made(a));
}

// A rule's hours and days, in words; empty when it holds at every hour.
function placeWhen(w) {
  if (!w) return '';
  const hour = (h) => (typeof h === 'number' ? String(h).padStart(2, '0') + ':00' : String(h));
  const parts = [];
  if ((w.hours || []).length) parts.push(w.hours.map((x) => hour(x[0]) + '\u2013' + hour(x[1])).join(', '));
  if ((w.days || []).length) parts.push('on ' + w.days.map((d) => { const k = String(d).slice(0, 3).toLowerCase(); return (DAYS.filter((x) => x[0] === k)[0] || [k, d])[1]; }).join(', '));
  return parts.join(' ');
}

function someOf(list, word) {
  list = list.map(String);
  if (list.length <= 1) return list.join('');
  const shown = list.length > 4 ? list.slice(0, 3).concat([(list.length - 3) + ' more']) : list;
  return shown.slice(0, -1).join(', ') + ' ' + word + ' ' + shown[shown.length - 1];
}

function placeWhat(w) {
  w = w || {};
  const parts = (w.actions || []).map((a) => ((PLACE_ACTIONS.filter((p) => p[0] === a)[0] || [a, a])[1]).toLowerCase());
  if ((w.skills || []).length) parts.push((w.skills.length === 1 ? 'the skill ' : 'the skills ') + someOf(w.skills, 'and'));
  if ((w.items || []).length) parts.push((w.items.length === 1 ? 'the item ' : 'the items ') + someOf(w.items, 'and'));
  return parts.join('; ') || 'nothing';
}

function placeWhere(w) {
  w = w || {};
  const parts = [];
  if ((w.regions || []).length) parts.push((w.regions.length === 1 ? 'region ' : 'regions ') + someOf(w.regions, 'or'));
  if ((w.zones || []).length) parts.push(someOf(w.zones.map(zoneName), 'or'));
  if ((w.worlds || []).length) parts.push('inside ' + someOf(w.worlds, 'or'));
  if (w.town === true) parts.push('in a town');
  if (w.town === false) parts.push('outside towns');
  if (w.job_mode === true) parts.push('in a job suit');
  if (w.job_mode === false) parts.push('not in a job suit');
  return parts.length ? parts.join(', and ') : 'everywhere';
}

// Where a rule's teleports arrive, as placeWhere words a place.
function placeTo(to) {
  if (!to || !Object.keys(to).length) return '';
  return placeWhere(to).replace('in a town', 'a town');
}

function placeRules(list, changed) {
  const box = el('div', null, 'settings-group');
  const head = el('div', null, 'block-head');
  head.appendChild(el('h2', 'Refused by place'));
  const save = async (next, what) => {
    await api('/server/settings', { method: 'PATCH', body: { rules: next } });
    state.capsAt = 0;
    toast(what);
    refresh();
  };
  if (role === 'admin') {
    const acts = el('span');
    if (changed) {
      acts.appendChild(button('Put back', () => confirmThen('Put these rules back?', 'They go back to what the server was started with.', 'Put back',
        async () => { await api('/server/settings', { method: 'PATCH', body: { rules: null } }); toast('Put back.'); }), 'small'));
      acts.appendChild(document.createTextNode(' '));
    }
    acts.appendChild(button('Add a rule', () => placeDialog(list, null), 'small'));
    head.appendChild(acts);
  }
  box.appendChild(head);
  box.appendChild(el('p', 'A skill, an item, an action or a teleport refused only in some places or at some hours: regions, zones or dungeons, in a town or out of one, in a job suit or not. A teleport rule can also name where it arrives. Rules are read top to bottom and the first that fits answers. GMs are not exempt, but a GM\u2019s or the panel\u2019s move, the return after death and a dungeon\u2019s exit are never refused. Learning a skill is refused under Blocked skills above.', 'dim'));
  const rows = list.map((rule, i) => ({ rule: rule, i: i }));
  box.appendChild(grid('server-places', [
    { label: '#', show: (r) => String(r.i + 1), cls: 'num' },
    { label: 'Name', show: (r) => r.rule.id, cls: 'mono' },
    { label: 'Refuses', show: (r) => placeWhat(r.rule.what) },
    {
      label: 'Where', show: (r) => {
        const from = placeWhere(r.rule.where);
        const to = placeTo(r.rule.to);
        if (!to) return from;
        return (from === 'everywhere' ? 'from anywhere' : 'from ' + from) + ', arriving ' + (to === 'everywhere' ? 'anywhere' : 'in ' + to);
      },
    },
    { label: 'When', show: (r) => placeWhen(r.rule.when) || el('span', 'always', 'dim') },
    { label: 'Says', show: (r) => r.rule.message || el('span', 'the game\u2019s own answer', 'dim') },
  ], rows, {
    none: 'No rules: nothing is refused by place.',
    acts: role === 'admin' ? (r, td) => {
      const moved = (by) => { const next = list.slice(); const it = next.splice(r.i, 1)[0]; next.splice(r.i + by, 0, it); return next; };
      if (r.i > 0) td.appendChild(button('\u2191', () => save(moved(-1), 'Moved up.'), 'small'));
      if (r.i < list.length - 1) td.appendChild(button('\u2193', () => save(moved(1), 'Moved down.'), 'small'));
      td.appendChild(button('Change', () => placeDialog(list, r.i), 'small'));
      td.appendChild(button('Remove', () => confirmThen('Remove the rule ' + r.rule.id + '?', 'What it refused is allowed again at once.', 'Remove',
        () => save(list.filter((_, i) => i !== r.i), 'Removed.')), 'small danger'));
    } : null,
  }));
  return box;
}

function placeDialog(list, index) {
  const old = index === null ? { what: {}, where: {} } : list[index];
  const what = old.what || {};
  const where = old.where || {};
  const to = old.to || {};
  const when = old.when || {};
  const vocab = state.rulesVocab && state.rulesVocab.actions;
  const clock = state.rulesVocab && state.rulesVocab.server_time;
  const tri = (v) => (v === true ? 'true' : v === false ? 'false' : '');
  const hour = (h) => (typeof h === 'number' ? String(h).padStart(2, '0') + ':00' : String(h));
  const teleportsOnly = (v) => !!v.actions && v.actions.split(',').every((a) => a.indexOf('teleport') === 0);
  const offset = clock ? clock.utc_offset_minutes : null;
  ask({
    title: index === null ? 'Refuse something in a place' : 'Change the rule ' + old.id,
    text: 'The game server applies it at once. Every place you give must hold (a region and a job suit); any entry of a list will do.',
    ok: index === null ? 'Add' : 'Change',
    fields: [
      { name: 'id', label: 'Name', value: old.id || '', required: true, max: 64, hint: 'Letters, digits and . _ : - (the events name the rule by it), e.g. safe-towns.' },
      { name: 'actions', label: 'Refuse', value: (what.actions || []).join(','), checks: placeActions(vocab, what.actions),
        hint: 'Striking players covers every fight: free PvP, a job fight, a guild war, a murder. An exchange, a party or a trace is refused if either side stands in the place. Riding covers mounting and ride scrolls. Exit refuses only the countdown: closing the game always works. What already runs (a berserk, a ride) is not ended.' },
      { name: 'skills', label: 'And the skills', value: (what.skills || []).join('\n'), lines: 3, hint: 'One a line, an id or a code name; one level stands for the whole skill. Their use is refused.' },
      { name: 'items', label: 'And the items', value: (what.items || []).join('\n'), lines: 3, hint: 'One a line, an id or a code name. Their use is refused.' },
      { name: 'regions', label: 'Standing in the regions', value: (where.regions || []).join(', '), hint: 'Region ids, as a character\u2019s page shows them; a dungeon\u2019s may be negative. Empty for any.' },
      { name: 'zones', label: 'Standing in the zones', value: (where.zones || []).join(', '), hint: 'Zone names as the Players page reads them (jangan, donwhang). Empty for any.' },
      { name: 'worlds', label: 'Standing inside the dungeons', value: (where.worlds || []).join(', '), hint: 'Instance world codes. Empty for any.' },
      { name: 'town', label: 'Standing in a town', value: tri(where.town), options: [['', 'In a town or not'], ['true', 'Only in a town'], ['false', 'Only outside towns']],
        hint: 'Needs the server\u2019s town table; without it a rule that names this never holds.' },
      { name: 'job_mode', label: 'Wearing a job suit', value: tri(where.job_mode), options: [['', 'In a job suit or not'], ['true', 'Only in a job suit'], ['false', 'Only out of one']] },
      { name: 'to_regions', label: 'Arriving in the regions', value: (to.regions || []).join(', '), showIf: teleportsOnly, hint: 'For teleports only: where they arrive. Empty for any.' },
      { name: 'to_zones', label: 'Arriving in the zones', value: (to.zones || []).join(', '), showIf: teleportsOnly },
      { name: 'to_worlds', label: 'Arriving inside the dungeons', value: (to.worlds || []).join(', '), showIf: teleportsOnly, hint: 'Instance world codes: a portal\u2019s or a party recall\u2019s.' },
      { name: 'to_town', label: 'Arriving in a town', value: tri(to.town), showIf: teleportsOnly, options: [['', 'A town or not'], ['true', 'Only into a town'], ['false', 'Only outside towns']] },
      {
        name: 'hours', label: 'Only at the hours', value: (when.hours || []).map((x) => hour(x[0]) + '-' + hour(x[1])).join(', '),
        hint: 'Like 22:00-06:00, 18-22 (from, up to but not including). Empty for every hour. On the server\u2019s clock'
          + (clock ? ' (' + clock.zone + ', UTC' + (offset < 0 ? '\u2212' : '+') + Math.floor(Math.abs(offset) / 60) + (Math.abs(offset) % 60 ? ':' + String(Math.abs(offset) % 60).padStart(2, '0') : '') + '; now ' + String(clock.now).slice(11, 16) + ')' : '') + '.',
      },
      { name: 'days', label: 'Only on the days', value: (when.days || []).map((d) => String(d).slice(0, 3).toLowerCase()).join(','), checks: DAYS, hint: 'None ticked for every day. A window past midnight belongs to the day it starts on.' },
      { name: 'message', label: 'Tell the player', value: old.message || '', max: 256, hint: 'Shown as well as the game\u2019s own answer. Empty for that alone.' },
    ],
    run: async (v) => {
      const words = (s) => s.split(/[\n,]+/).map((x) => x.trim()).filter((x) => x);
      const rule = { id: v.id, what: {}, where: {} };
      if (v.actions) rule.what.actions = v.actions.split(',');
      if (words(v.skills).length) rule.what.skills = words(v.skills);
      if (words(v.items).length) rule.what.items = words(v.items);
      if (!Object.keys(rule.what).length) throw new Error('Tick something to refuse, or name a skill or an item.');
      if (words(v.regions).length) {
        rule.where.regions = words(v.regions).map((x) => {
          const n = Number(x);
          if (!Number.isInteger(n)) throw new Error('A region is a number: ' + x);
          return n;
        });
      }
      if (words(v.zones).length) rule.where.zones = words(v.zones);
      if (words(v.worlds).length) rule.where.worlds = words(v.worlds);
      if (v.town) rule.where.town = v.town === 'true';
      if (v.job_mode) rule.where.job_mode = v.job_mode === 'true';
      if (teleportsOnly(v)) {
        const dest = {};
        if (words(v.to_regions).length) {
          dest.regions = words(v.to_regions).map((x) => {
            const n = Number(x);
            if (!Number.isInteger(n)) throw new Error('A region is a number: ' + x);
            return n;
          });
        }
        if (words(v.to_zones).length) dest.zones = words(v.to_zones);
        if (words(v.to_worlds).length) dest.worlds = words(v.to_worlds);
        if (v.to_town) dest.town = v.to_town === 'true';
        if (Object.keys(dest).length) rule.to = dest;
      }
      const windows = words(v.hours).map((x) => {
        const m = /^(\d{1,2}(?::\d{2})?)\s*-\s*(\d{1,2}(?::\d{2})?)$/.exec(x);
        if (!m) throw new Error('An hour window is like 22:00-06:00: ' + x);
        const at = (s) => (s.indexOf(':') < 0 ? s.padStart(2, '0') + ':00' : s.padStart(5, '0'));
        return [at(m[1]), at(m[2])];
      });
      if (windows.length || v.days) {
        rule.when = {};
        if (windows.length) rule.when.hours = windows;
        if (v.days) rule.when.days = v.days.split(',');
      }
      if (v.message) rule.message = v.message;
      if (list.some((r, i) => i !== index && r.id === rule.id)) throw new Error('Another rule has that name.');
      const next = list.slice();
      if (index === null) next.push(rule);
      else next[index] = rule;
      await api('/server/settings', { method: 'PATCH', body: { rules: next } });
      toast(index === null ? 'Added.' : 'Changed.');
    },
  });
}

function noticeDialog(scheduled) {
  const fields = [{ name: 'text', label: 'Text', required: true, max: 500, hint: 'Everyone in the world sees it as a notice.' }];
  if (scheduled) {
    fields.push({
      name: 'every', label: 'Every', value: '60',
      options: [['10', '10 minutes'], ['30', '30 minutes'], ['60', 'hour'], ['180', '3 hours'], ['360', '6 hours'], ['1440', 'day']],
    });
  }
  ask({
    title: scheduled ? 'Schedule a notice' : 'Send a notice',
    ok: scheduled ? 'Schedule' : 'Send',
    fields: fields,
    run: async (v) => {
      if (scheduled) {
        await api('/server/notices/schedule', { method: 'POST', body: { text: v.text, every_minutes: parseInt(v.every, 10) } });
        toast('Scheduled.');
      } else {
        const got = await api('/server/notice', { method: 'POST', body: { text: v.text } });
        toast('Sent to ' + num(got.reached) + (got.reached === 1 ? ' character.' : ' characters.'));
      }
    },
  });
}

function punishDialog(preset) {
  preset = preset || {};
  ask({
    title: 'Ban, mute or kick in the game',
    text: 'The game server does this itself, and the player is told. A PC ban keeps every account on that installed client out.',
    ok: 'Do it',
    danger: true,
    fields: [
      { name: 'action', label: 'Do', value: preset.action || 'ban', options: [['ban', 'Ban'], ['mute', 'Mute (chat)'], ['kick', 'Kick']] },
      { name: 'kind', label: 'To', value: preset.kind || 'character', options: [['character', 'A character'], ['account', 'An account'], ['device', 'A PC (ban only)']] },
      { name: 'name', label: 'Name', value: preset.name || '', required: true, max: 64, hint: 'For a PC: the device shown on the Players page.' },
      {
        name: 'length', label: 'For', value: '1440', showIf: (v) => v.action !== 'kick',
        options: [['30', '30 minutes'], ['60', '1 hour'], ['1440', '1 day'], ['10080', '7 days'], ['43200', '30 days'], ['0', 'Forever']],
      },
      { name: 'reason', label: 'Reason', max: 200, showIf: (v) => v.action !== 'kick' },
    ],
    run: async (v) => {
      const body = {};
      body[v.kind] = v.name;
      if (v.action !== 'kick') {
        const minutes = parseInt(v.length, 10);
        if (minutes > 0) body.minutes = minutes; else body.forever = true;
        if (v.reason) body.reason = v.reason;
      }
      const got = await api('/server/' + v.action, { method: 'POST', body: body });
      toast(got.message || 'Done.');
    },
  });
}

const CHANNEL_TONE ={ global: 'warn', whisper: 'good', notice: 'bad' };

function muteDialog(kind, name) {
  ask({
    title: 'New mute',
    text: 'Chat from a muted account or character is dropped. It stays connected and is not told.',
    ok: 'Mute',
    danger: true,
    fields: [
      { name: 'kind', label: 'Mute', value: kind, options: [['character', 'A character'], ['account', 'An account (all its characters)']] },
      { name: 'name', label: 'Name', value: name || '', required: true, max: 64 },
      { name: 'reason', label: 'Reason', placeholder: 'e.g. spam', max: 200, hint: 'For the other operators. The player never sees it.' },
      {
        name: 'length', label: 'For', value: '60',
        options: [['10', '10 minutes'], ['60', '1 hour'], ['1440', '1 day'], ['10080', '7 days'], ['0', 'Until lifted']],
      },
    ],
    run: async (v) => {
      const body = { kind: v.kind, name: v.name, reason: v.reason };
      const minutes = parseInt(v.length, 10);
      if (minutes > 0) body.duration_secs = minutes * 60;
      await api('/mutes', { method: 'POST', body: body });
      toast(v.name + ' is muted.');
    },
  });
}

// ------------------------------------------------------------- schedule

// The rates a rate event may change, by the game server's names.
const PLAN_RATES = [
  ['exp_rate', 'Experience rate'], ['party_exp_rate', 'Experience rate in a party'],
  ['sp_rate', 'Skill point rate'], ['party_sp_rate', 'Skill point rate in a party'],
  ['gold_rate', 'Gold rate'], ['drop_item_rate', 'Drop rate'],
];

// A time as a datetime-local input wants it, in this computer's zone.
function localInput(unix) {
  const d = new Date(unix * 1000);
  const two = (n) => String(n).padStart(2, '0');
  return d.getFullYear() + '-' + two(d.getMonth() + 1) + '-' + two(d.getDate())
    + 'T' + two(d.getHours()) + ':' + two(d.getMinutes());
}

function planWhat(p) {
  const a = p.action;
  if (a.kind === 'settings') {
    return Object.keys(a.set).map((k) => ruleLabel(k) + ' ' + ruleValue(k, a.set[k])).join(', ');
  }
  if (a.kind === 'maintenance') return 'Maintenance' + (a.kick ? ', players disconnected' : '');
  if (a.kind === 'chat_game') return 'Chat game: ' + gameName(a.game);
  if (a.kind === 'handout') {
    const h = a.handout;
    return 'Hand-out: ' + handoutWhat(h) + ' to everyone online' + (h.min_level ? ' from level ' + h.min_level : '')
      + ', one per ' + ({ device: 'PC', address: 'address', account: 'account' }[h.one_per || 'device']);
  }
  return 'Notice: ' + (p.start_text || '');
}

function gameName(id) {
  const g = (state.chatgames || []).find((x) => x.id === id);
  return g ? g.game.name : id ? 'game #' + id : '';
}

function planRepeat(days) {
  if (!days) return 'once';
  if (days === 1) return 'every day';
  if (days === 7) return 'every week';
  return 'every ' + days + ' days';
}

function planDialog(kind, preset) {
  const maintenance = kind === 'maintenance';
  const handout = kind === 'handout';
  const chatGame = kind === 'chat_game';
  const once = kind === 'notice' || handout || chatGame;
  const fields = [{
    name: 'name', label: 'Name', required: true, max: 64,
    value: maintenance ? 'Maintenance' : kind === 'settings' ? 'Double experience' : handout ? 'Weekend silk' : chatGame ? gameName(preset) : '',
    placeholder: 'What the other operators will see',
  }];
  if (kind === 'settings') {
    PLAN_RATES.forEach((r, i) => fields.push({
      name: r[0], label: r[1], value: i === 0 ? '2' : '', placeholder: 'unchanged',
      hint: i === 0 ? 'A multiplier, up to 1000. Leave a rate empty to keep it as it is.' : '',
    }));
  }
  if (maintenance) {
    fields.push({ name: 'kick', label: 'Players online', value: 'yes', options: [['yes', 'Disconnect them at the start'], ['no', 'Leave them on; only new logins wait']] });
  }
  if (kind === 'notice') {
    fields.push({ name: 'start_text', label: 'Text', required: true, max: 500, hint: 'Everyone in the world sees it as a notice.' });
  }
  if (chatGame) {
    fields.push({ name: 'game', label: 'Game', value: String(preset || ''), options: (state.chatgames || []).map((g) => [String(g.id), g.game.name]) });
  }
  if (handout) {
    handoutFields().forEach((f) => fields.push(f));
    fields.push({ name: 'start_text', label: 'Notice when it is given', max: 500, value: 'A gift for everyone online. Thanks for playing!' });
  }
  fields.push({ name: 'start', label: 'Starts', type: 'datetime-local', required: true, value: localInput((Math.floor(nowUnix() / 3600) + 1) * 3600), hint: 'In this computer\u2019s time.' });
  if (!once) {
    fields.push({ name: 'hours', label: 'Lasts, in hours', value: maintenance ? '1' : '48', hint: 'A fraction is fine: 0.5 is half an hour.' });
  }
  fields.push({ name: 'every', label: 'Repeats', value: handout ? '7' : chatGame ? '1' : '0', options: [['0', 'Once'], ['1', 'Every day'], ['7', 'Every week'], ['14', 'Every two weeks']] });
  if (!once) {
    fields.push({ name: 'warn', label: 'Warn players, minutes before', value: maintenance ? '10, 5, 1' : '30', placeholder: 'e.g. 30, 10', hint: 'Empty for no warning.' });
    fields.push({
      name: 'warn_text', label: 'Warning', max: 500, showIf: (v) => v.warn !== '',
      value: maintenance ? 'The server goes into maintenance in {minutes} minutes.' : 'Double experience starts in {minutes} minutes!',
      hint: '{minutes} becomes the minutes left.',
    });
    fields.push({ name: 'start_text', label: 'Notice at the start', max: 500, value: maintenance ? 'Maintenance has begun. See you soon!' : 'Double experience has begun!' });
    fields.push({ name: 'end_text', label: 'Notice at the end', max: 500, value: maintenance ? '' : 'Double experience is over. Thanks for playing!' });
  }
  const texts = {
    settings: 'The rates are set at the start and put back at the end as they were before it.',
    maintenance: 'Only staff log in while it runs. At the end the door opens again, unless maintenance was already on when it started.',
    notice: 'Sent once, or every time it comes round.',
    handout: 'Given to everyone in the world at that time, as Reward everyone online does. Each time it comes round is a hand-out of its own; within one, nobody gets it twice.',
    chat_game: 'The game starts at that time and ends by itself. If another game is being played then, this one does not start, and Activity says so.',
  };
  ask({
    title: { settings: 'Plan a rate event', maintenance: 'Plan maintenance', notice: 'Plan a notice', handout: 'Plan a hand-out', chat_game: 'Plan a chat game' }[kind],
    text: texts[kind],
    ok: 'Plan it',
    fields: fields,
    run: async (v) => {
      const ms = Date.parse(v.start);
      if (Number.isNaN(ms)) throw new Error('Pick when it starts.');
      const plan = { name: v.name, start_unix: Math.floor(ms / 1000) };
      if (kind === 'settings') {
        const set = {};
        PLAN_RATES.forEach((r) => {
          if (v[r[0]] === '') return;
          const n = Number(v[r[0]]);
          if (Number.isNaN(n) || n <= 0) throw new Error(r[1] + ' must be a number above 0.');
          set[r[0]] = n;
        });
        if (!Object.keys(set).length) throw new Error('Set at least one rate.');
        plan.action = { kind: 'settings', set: set };
      } else if (maintenance) {
        plan.action = { kind: 'maintenance', kick: v.kick === 'yes' };
      } else if (handout) {
        plan.action = { kind: 'handout', handout: handoutBody(v).body };
      } else if (chatGame) {
        plan.action = { kind: 'chat_game', game: Number(v.game) };
      } else {
        plan.action = { kind: 'notice' };
      }
      if (!once) {
        const hours = Number(v.hours);
        if (!(hours > 0)) throw new Error('How long it lasts must be more than 0 hours.');
        plan.duration_secs = Math.round(hours * 3600);
      }
      const every = parseInt(v.every, 10);
      if (every) plan.every_days = every;
      if (v.warn) {
        plan.warn_minutes = v.warn.split(/[\s,]+/).filter((x) => x).map((x) => {
          const n = Number(x);
          if (!Number.isInteger(n) || n <= 0) throw new Error('"' + x + '" is not a number of minutes.');
          return n;
        });
        plan.warn_text = v.warn_text;
      }
      ['start_text', 'end_text'].forEach((k) => { if (v[k]) plan[k] = v[k]; });
      await api('/schedule', { method: 'POST', body: plan });
      toast(v.name + ' is planned.');
    },
  });
}

const PLAN_STEPS = {
  warned: (e) => 'warned players: ' + (e.detail || '') + ' to go',
  started: () => 'started',
  ended: () => 'ended; what it changed is back as it was',
  missed: () => 'was missed: the filter was not running at its time',
  conflict: (e) => 'did not start: ' + e.detail + ' holds the same rules',
  failed: (e) => 'failed: ' + (e.detail || ''),
};

// ---------------------------------------------------------- automations

// What can set an automation off, in the words of the event list.
const TRIGGERS = [
  ['chat_refused', 'a chat line is blocked'],
  ['login_failed', 'a password is wrong'],
  ['login_refused', 'the filter refuses a login'],
  ['violation', 'a connection breaks a traffic rule'],
  ['rejected', 'a connection is turned away at the door'],
  ['gm_command', 'a GM command is sent'],
  ['character_entered', 'a character enters the world'],
  ['bot_declared', 'a client declares a bot'],
  ['server', 'the game server reports something'],
  ['muted', 'someone is muted'],
  ['kicked', 'a connection is kicked'],
  ['banned', 'an address is banned'],
  ['account_banned', 'an account is banned'],
];
// The game server's facts of play (TrueSRO round 921): kept as the event
// "game" with a "kind", offered here as triggers of their own.
const GAME_TRIGGERS = [
  ['game:level_up', 'a character gains a level'],
  ['game:unique_killed', 'a unique is killed'],
  ['game:unique_spawned', 'a unique appears'],
  ['game:pvp_kill', 'a player kills a player'],
  ['game:plus_reached', 'an item reaches a high plus'],
  ['game:stall_sold', 'a stall sells an item'],
  ['game:exchange_done', 'two players trade'],
];
TRIGGERS.push(...GAME_TRIGGERS, ['game', 'anything in the game']);
const ACTIONS = [
  ['', 'nothing'],
  ['alert', 'tell staff (event list and alerts)'],
  ['notice', 'send a notice to everyone in the game'],
  ['kick', 'kick'],
  ['mute', 'mute the character (or account)'],
  ['ban_account', 'ban the account'],
  ['ban_address', 'ban the address'],
  ['message', 'send the player a message'],
  ['silk', 'give (or take) silk'],
  ['item', 'give an item'],
];
const SILK_KINDS = { silk: 'silk', gift: 'gift silk', point: 'silk points' };
const SHOWN = [['system', 'as a notice line'], ['whisper', 'as a whisper'], ['banner', 'as a banner across the screen']];
const PER = [['character', 'the same character'], ['account', 'the same account'], ['address', 'the same address'], ['everyone', 'anyone']];

const RECIPES = {
  spam: {
    name: 'Mute chat spammers',
    when: { event: 'chat_refused', match: { reason: ['chat_word', 'chat_repeat', 'chat_link'] }, count: { at_least: 3, within_secs: 600, per: 'character' } },
    then: [{ kind: 'mute', minutes: 30, reason: '{count} blocked chat lines' }, { kind: 'alert', text: '{character} ({username}) muted for 30 minutes for spam' }],
    cooldown_secs: 1800,
  },
  guessers: {
    name: 'Ban password guessers',
    when: { event: 'login_failed', count: { at_least: 10, within_secs: 600, per: 'address' } },
    then: [{ kind: 'ban_address', minutes: 60, reason: '{count} wrong passwords' }, { kind: 'alert', text: '{ip} banned for an hour after {count} wrong passwords' }],
    cooldown_secs: 300,
  },
  gm: {
    name: 'Tell staff about refused GM commands',
    when: { event: 'gm_command', match: { refused: ['gm_account', 'gm_command'] }, count: { at_least: 1, within_secs: 60, per: 'account' } },
    then: [{ kind: 'alert', text: '{username} ({ip}) tried a GM command: {line}' }],
    cooldown_secs: 60,
  },
  unique: {
    name: 'Reward unique kills',
    when: { event: 'game', match: { kind: 'unique_killed', code: 'kill' }, count: { at_least: 1, within_secs: 60, per: 'character' } },
    then: [{ kind: 'silk', amount: 50, balance: 'gift', reason: 'killed {monster.name}' }, { kind: 'notice', text: '{character} has slain {monster.name}!' }],
    cooldown_secs: 0,
  },
  plus: {
    name: 'Announce high plus',
    when: { event: 'game', match: { kind: 'plus_reached' }, count: { at_least: 1, within_secs: 60, per: 'character' } },
    then: [{ kind: 'notice', text: '{character} reached +{item.plus} on {item.code}!' }],
    cooldown_secs: 0,
  },
  levels: {
    name: 'Congratulate milestone levels',
    when: { event: 'game', match: { kind: 'level_up', to: [50, 80, 100] }, count: { at_least: 1, within_secs: 60, per: 'character' } },
    then: [{ kind: 'notice', text: '{character} reached level {to}!' }, { kind: 'silk', amount: 100, balance: 'gift', reason: 'reached level {to}' }],
    cooldown_secs: 0,
  },
  pushing: {
    name: 'Tell staff who keeps pushing against a rule by place',
    when: { event: 'server', match: { kind: 'rule_refused', code: 'scoped_rule' }, count: { at_least: 10, within_secs: 600, per: 'character' } },
    then: [{ kind: 'alert', text: '{character} was refused {count} times in ten minutes (last: rule {rule}, {action})' }],
    cooldown_secs: 1800,
  },
  greet: {
    name: 'Greet each character once a day',
    when: { event: 'character_entered', count: { at_least: 1, within_secs: 60, per: 'character' } },
    then: [{ kind: 'notice', text: 'Welcome back, {character}!' }],
    cooldown_secs: 86400,
  },
};

function triggerName(event) {
  const t = TRIGGERS.find((x) => x[0] === event);
  return t ? t[1] : event.replace(/_/g, ' ');
}

// A rule's trigger as the dialog offers it, and the rest of its match.
function triggerOf(when) {
  const match = Object.assign({}, when.match || {});
  if (when.event === 'game' && typeof match.kind === 'string' && GAME_TRIGGERS.some((g) => g[0] === 'game:' + match.kind)) {
    const kind = match.kind;
    delete match.kind;
    return ['game:' + kind, match];
  }
  return [when.event, match];
}

function matchText(match) {
  return Object.keys(match || {}).map((k) => k + '=' + [].concat(match[k]).join(', ')).join('; ');
}

function parseMatch(text) {
  const out = {};
  text.split(';').map((p) => p.trim()).filter((p) => p).forEach((part) => {
    const eq = part.indexOf('=');
    if (eq < 1) throw new Error('"' + part + '": write it as field=value, or field=one, other.');
    const values = part.slice(eq + 1).split(',').map((v) => v.trim()).filter((v) => v !== '').map((v) => {
      if (v === 'true' || v === 'false') return v === 'true';
      return /^-?\d+(\.\d+)?$/.test(v) ? Number(v) : v;
    });
    if (!values.length) throw new Error('"' + part + '": no value after =.');
    out[part.slice(0, eq).trim()] = values.length === 1 ? values[0] : values;
  });
  return out;
}

function whenText(r) {
  const c = r.when.count;
  const [trigger, rest] = triggerOf(r.when);
  let s = 'When ' + triggerName(trigger);
  const m = matchText(rest);
  if (m) s += ' (' + m + ')';
  if (c && c.at_least > 1) s += ', ' + c.at_least + ' times in ' + span(c.within_secs) + ' for ' + (PER.find((p) => p[0] === c.per) || ['', c.per])[1];
  return s;
}

function actionText(a) {
  const minutes = (m) => (m ? ' for ' + span(m * 60) : ' until lifted');
  switch (a.kind) {
    case 'notice': return 'notice: ' + a.text;
    case 'alert': return 'tell staff: ' + a.text;
    case 'kick': return 'kick';
    case 'mute': return 'mute' + minutes(a.minutes);
    case 'ban_account': return 'ban the account' + minutes(a.minutes);
    case 'ban_address': return 'ban the address' + minutes(a.minutes);
    case 'message': return 'message' + (a.as && a.as !== 'system' ? ' (' + a.as + ')' : '') + ': ' + a.text;
    case 'silk': return (a.amount < 0 ? 'take ' + num(-a.amount) : 'give ' + num(a.amount)) + ' ' + SILK_KINDS[a.balance || 'silk'];
    case 'item': return 'give ' + (a.count > 1 ? a.count + ' × ' : '') + a.item + (a.plus ? ' +' + a.plus : '');
    default: return a.kind;
  }
}

function automationDialog(entry, recipe) {
  const r = entry ? entry.rule : (recipe || {
    name: '', when: { event: 'chat_refused', count: { at_least: 1, within_secs: 60, per: 'character' } }, then: [{ kind: 'alert', text: '' }], cooldown_secs: 300,
  });
  const c = r.when.count || { at_least: 1, within_secs: 60, per: 'everyone' };
  const [trigger, rest] = triggerOf(r.when);
  const fields = [
    { name: 'name', label: 'Name', required: true, max: 64, value: r.name },
    { name: 'event', label: 'When', options: TRIGGERS, value: trigger },
    {
      name: 'match', label: 'Only when', value: matchText(rest), placeholder: 'e.g. reason=chat_word, chat_link',
      hint: 'Fields the event must have, as the Activity details show them: field=value, or several values with commas; separate fields with ;. Empty for any.',
    },
    { name: 'times', label: 'How many times', value: String(c.at_least), hint: '1 is every time.' },
    { name: 'within', label: 'Within, in minutes', value: String(c.within_secs / 60), showIf: (v) => Number(v.times) > 1 },
    { name: 'per', label: 'Counted for', options: PER, value: c.per },
  ];
  [0, 1].forEach((i) => {
    const a = r.then[i] || { kind: '' };
    const n = 'do' + i;
    fields.push({ name: n, label: i ? 'Then also' : 'Then', options: i ? ACTIONS : ACTIONS.slice(1), value: a.kind });
    fields.push({
      name: n + '_minutes', label: 'For how many minutes', value: a.minutes ? String(a.minutes) : '', placeholder: 'empty: until lifted',
      showIf: (v) => ['mute', 'ban_account', 'ban_address'].includes(v[n]),
    });
    fields.push({ name: n + '_amount', label: 'How much (below 0 takes away)', value: String(a.amount || 100), showIf: (v) => v[n] === 'silk' });
    fields.push({ name: n + '_balance', label: 'Which', options: Object.keys(SILK_KINDS).map((k) => [k, SILK_KINDS[k]]), value: a.balance || 'silk', showIf: (v) => v[n] === 'silk' });
    fields.push({ name: n + '_item', label: 'Item (its id or code name)', max: 64, value: a.item || '', showIf: (v) => v[n] === 'item' });
    fields.push({ name: n + '_count', label: 'How many', value: String(a.count || 1), showIf: (v) => v[n] === 'item' });
    fields.push({ name: n + '_plus', label: 'Plus', value: String(a.plus || 0), showIf: (v) => v[n] === 'item' });
    fields.push({ name: n + '_as', label: 'Shown', options: SHOWN, value: a.as || 'system', showIf: (v) => v[n] === 'message' });
    fields.push({
      name: n + '_text', label: 'Text', max: 500, value: a.text || a.reason || '',
      showIf: (v) => v[n] && v[n] !== 'kick' && v[n] !== 'item',
      hint: i ? '' : 'For a mute, a ban or silk, the reason. {character}, {username}, {ip}, {count} and any field of the event (as {monster.name}) are filled in.',
    });
  });
  fields.push({ name: 'cooldown', label: 'Then wait, in minutes', value: String(r.cooldown_secs / 60), hint: 'Before it acts again for the same character, account or address.' });
  fields.push({ name: 'staff', label: 'Staff', value: r.spare_staff === false ? 'no' : 'yes', options: [['yes', 'Leave staff alone (maintenance accounts, allowed addresses)'], ['no', 'Treat staff like anyone']] });
  ask({
    title: entry ? 'Change ' + entry.rule.name : 'New automation',
    ok: entry ? 'Save' : 'Create',
    fields: fields,
    run: async (v) => {
      const num0 = (x, what, min) => {
        const n = Number(x);
        if (!Number.isFinite(n) || n < min) throw new Error(what + ' must be a number of at least ' + min + '.');
        return n;
      };
      const times = Math.round(num0(v.times, 'How many times', 1));
      const rule = {
        name: v.name,
        enabled: entry ? entry.rule.enabled : true,
        when: {
          event: v.event.indexOf('game:') === 0 ? 'game' : v.event,
          match: v.event.indexOf('game:') === 0 ? Object.assign({ kind: v.event.slice(5) }, parseMatch(v.match)) : parseMatch(v.match),
          count: { at_least: times, within_secs: times > 1 ? Math.round(num0(v.within, 'Within', 0.1) * 60) : 60, per: v.per },
        },
        then: [],
        cooldown_secs: Math.round(num0(v.cooldown, 'Then wait', 0) * 60),
        spare_staff: v.staff === 'yes',
      };
      [0, 1].forEach((i) => {
        const kind = v['do' + i];
        if (!kind) return;
        const text = v['do' + i + '_text'];
        const minutes = v['do' + i + '_minutes'] ? Math.round(num0(v['do' + i + '_minutes'], 'Minutes', 1)) : null;
        if (kind === 'kick') rule.then.push({ kind: kind });
        else if (kind === 'notice' || kind === 'alert') rule.then.push({ kind: kind, text: text });
        else if (kind === 'message') rule.then.push({ kind: kind, text: text, as: v['do' + i + '_as'] });
        else if (kind === 'silk') {
          const amount = Math.round(Number(v['do' + i + '_amount']));
          if (!amount) throw new Error('How much silk: a whole number, not 0.');
          rule.then.push({ kind: kind, amount: amount, balance: v['do' + i + '_balance'], reason: text });
        } else if (kind === 'item') {
          rule.then.push({
            kind: kind, item: v['do' + i + '_item'].trim(),
            count: Math.round(num0(v['do' + i + '_count'], 'How many', 1)), plus: Math.round(num0(v['do' + i + '_plus'], 'Plus', 0)),
          });
        } else rule.then.push({ kind: kind, minutes: minutes, reason: text });
      });
      if (entry) {
        await api('/automations/' + entry.id, { method: 'PUT', body: rule });
        toast(rule.name + ' is saved.');
      } else {
        await api('/automations', { method: 'POST', body: rule });
        toast(rule.name + ' is on.');
      }
    },
  });
}

// One id per dialog: the game server gives a grant once however often the
// same request is sent (TrueSRO's request_id).
function requestId() {
  return 'panel-' + Date.now().toString(36) + '-' + Math.random().toString(36).slice(2, 10);
}

function silkDialog(account) {
  const id = requestId();
  ask({
    title: 'Silk for ' + account,
    text: 'Added to the account at once, online or not. A negative amount takes away, never below 0.',
    ok: 'Change',
    fields: [
      { name: 'amount', label: 'How much', value: '100', required: true },
      { name: 'kind', label: 'Which', value: 'silk', options: Object.keys(SILK_KINDS).map((k) => [k, SILK_KINDS[k]]) },
      { name: 'reason', label: 'Why', max: 256, placeholder: 'kept in the audit trail' },
    ],
    run: async (v) => {
      const amount = Math.round(Number(v.amount));
      if (!amount || Math.abs(amount) > 1000000) throw new Error('How much: a whole number, not 0, at most 1,000,000 either way.');
      const r = await api('/server/silk', { method: 'POST', body: { account: account, amount: amount, kind: v.kind, reason: v.reason, request_id: id } });
      toast(r.duplicate ? 'Already done; nothing changed.' : account + ' now has ' + num(r.balance) + ' ' + SILK_KINDS[v.kind] + '.');
    },
  });
}

function itemDialog(characters) {
  const id = requestId();
  ask({
    title: 'Give an item',
    text: 'Put in the bag of a character in the world. If the bag is full, nothing is given.',
    ok: 'Give',
    fields: [
      { name: 'character', label: 'Character', value: characters[0], options: characters.map((c) => [c, c]) },
      { name: 'item', label: 'Item (its id or code name)', required: true, max: 64 },
      { name: 'count', label: 'How many', value: '1' },
      { name: 'plus', label: 'Plus (equipment)', value: '0' },
    ],
    run: async (v) => {
      const body = { character: v.character, item: v.item.trim(), count: Math.max(1, Math.round(Number(v.count) || 1)), request_id: id };
      const plus = Math.round(Number(v.plus) || 0);
      if (plus > 0) body.plus = plus;
      const r = await api('/server/items', { method: 'POST', body: body });
      toast(r.duplicate ? 'Already given; nothing changed.' : v.character + ' got ' + v.item.trim() + '.');
    },
  });
}

function messageDialog(characters) {
  const id = requestId();
  ask({
    title: 'Message a player',
    ok: 'Send',
    fields: [
      { name: 'character', label: 'Character', value: characters[0], options: characters.map((c) => [c, c]) },
      { name: 'as', label: 'Shown', value: 'system', options: SHOWN },
      { name: 'text', label: 'Text', required: true, max: 512 },
    ],
    run: async (v) => {
      await api('/server/message', { method: 'POST', body: { character: v.character, as: v.as, text: v.text, request_id: id } });
      toast('Sent to ' + v.character + '.');
    },
  });
}

function newAutomation() {
  ask({
    title: 'New automation',
    text: 'Start from one of these and change what you like, or from nothing.',
    ok: 'Next',
    fields: [{
      name: 'recipe', label: 'Start from', value: 'spam', options: [
        ['spam', RECIPES.spam.name], ['guessers', RECIPES.guessers.name], ['gm', RECIPES.gm.name],
        ['greet', RECIPES.greet.name + ' (needs [control])'],
        ['unique', RECIPES.unique.name + ' (needs [control])'], ['plus', RECIPES.plus.name + ' (needs [control])'],
        ['levels', RECIPES.levels.name + ' (needs [control])'],
        ['pushing', RECIPES.pushing.name + ' (needs [control])'], ['', 'Nothing'],
      ],
    }],
    run: async (v) => {
      const recipe = v.recipe ? JSON.parse(JSON.stringify(RECIPES[v.recipe])) : null;
      setTimeout(() => automationDialog(null, recipe), 0);
    },
  });
}

function confirmThen(title, text, ok, run) {
  ask({ title: title, text: text, ok: ok, danger: true, run: run });
}

const pages = {
  async characters() {
    const q = $('characters-find-name').value.trim();
    let got;
    try {
      got = await gamePage('characters', '/server/characters?q=' + encodeURIComponent(q), 'characters', 'total');
    } catch (e) {
      if (e.message === 'signed out') throw e;
      fill('characters', el('p', 'The game server did not answer: ' + e.message, 'none'));
      return;
    }
    const box = el('div');
    box.appendChild(el('p', (q ? num(got.total) + ' characters match "' + q + '".' : num(got.total) + ' characters.'), 'dim'));
    box.appendChild(grid('characters', [
      {
        label: 'Character', get: (r) => r.name,
        show: (r) => {
          const cell = el('span');
          cell.appendChild(charLink(r.name));
          if (r.online) { cell.appendChild(document.createTextNode(' ')); cell.appendChild(el('span', 'online', 'tag good')); }
          if (r.deleting) { cell.appendChild(document.createTextNode(' ')); cell.appendChild(el('span', 'being deleted', 'tag warn')); }
          return cell;
        },
      },
      { label: 'Account', get: (r) => r.account, show: (r) => playerLink(r.account) },
      { label: 'Level', get: (r) => r.level, cls: 'num' },
      { label: 'Race', get: (r) => r.race, show: (r) => (r.race === 'china' ? 'Chinese' : r.race === 'europe' ? 'European' : r.race) },
      { label: 'Guild', get: (r) => (r.guild ? r.guild.name : ''), show: (r) => guildLink(r.guild) },
    ], got.characters, { remote: got.remote, none: q ? 'No character or account by that name.' : 'No characters yet.' }));
    fill('characters', box);
  },

  async character() {
    const target = state.character;
    const enc = encodeURIComponent(state.character);
    let c;
    try {
      c = await api('/server/characters/' + enc);
    } catch (e) {
      if (e.message === 'signed out') throw e;
      if (page !== 'character' || state.character !== target) return;
      closeInspection();
      fill('character', el('p', 'The game server has no character called "' + state.character + '", or did not answer: ' + e.message, 'none'));
      return;
    }
    const quiet = (p) => p.catch((e) => { if (e.message === 'signed out') throw e; return null; });
    const [items, storage] = await Promise.all([
      can('items.read') ? quiet(cachedApi('/server/characters/' + enc + '/items')) : null,
      can('storage.read') && c.account ? quiet(cachedApi('/server/accounts/' + encodeURIComponent(c.account) + '/storage')) : null,
    ]);
    const admin = role === 'admin';
    const box = el('div');
    const head = el('div', null, 'player-head');
    head.appendChild(el('h1', c.name));
    head.appendChild(el('span', c.online ? 'in the world' : 'offline', 'tag ' + (c.online ? 'good' : 'dim')));
    if (c.dead) head.appendChild(el('span', 'dead', 'tag bad'));
    if (c.deleting_since) head.appendChild(el('span', 'being deleted', 'tag warn'));
    const acts = el('span', null, 'acts');
    acts.appendChild(button('Account', () => openPlayer(c.account)));
    acts.appendChild(button('Game log', () => openGamelog('character', c.name)));
    if (admin && can('silk')) acts.appendChild(button('Silk…', () => silkDialog(c.account)));
    if (admin && c.online && can('items')) acts.appendChild(button('Item…', () => itemDialog([c.name])));
    if (admin && c.online && can('message')) acts.appendChild(button('Message…', () => messageDialog([c.name])));
    if (admin && can('characters.write')) {
      acts.appendChild(button('Change…', () => characterDialog(c)));
      acts.appendChild(button('Move…', () => moveDialog(c.name, c.online)));
    }
    if (admin) acts.appendChild(button('Mute…', () => muteDialog('character', c.name)));
    head.appendChild(acts);
    box.appendChild(head);

    const f = factList();
    f.add('Account', playerLink(c.account));
    f.add('Level', c.level + (c.max_level > c.level ? ' (highest ' + c.max_level + ')' : '') + ', '
      + (c.race === 'china' ? 'Chinese' : c.race === 'europe' ? 'European' : c.race));
    f.add('Experience', num(c.exp));
    f.add('Skill points', num(c.sp) + (c.stat_points ? '; ' + num(c.stat_points) + ' stat points to spend' : ''));
    f.add('Strength, intellect', num(c.str) + ', ' + num(c.int));
    f.add('Life', num(c.hp) + (c.max_hp ? ' of ' + num(c.max_hp) : '') + (c.mp !== null && c.mp !== undefined ? '; mana ' + num(c.mp) + ' of ' + num(c.max_mp) : ''));
    f.add('Gold', num(c.gold));
    f.add('Silk', silkText(c.silk));
    if (c.zone) {
      const where = el('span', zoneName(c.zone) + (c.online ? '' : ' (where it was last saved)'));
      where.title = 'Region ' + c.region + ' at ' + c.x + ', ' + c.y + ', ' + c.z;
      f.add('Where', where);
    }
    f.add('Guild', c.guild ? guildLink(c.guild) : el('span', 'none', 'dim'));
    if (c.job && c.job.kind !== 'none') {
      f.add('Job', c.job.kind + ', level ' + c.job.level + (c.job.alias ? ', as ' + c.job.alias : ''));
    }
    if (c.hwan_level !== null && c.hwan_level !== undefined) {
      f.add('Title', c.hwan_level === 0 ? el('span', 'none', 'dim')
        : c.hwan_level === 255 ? (c.custom_title ? '\u201c' + c.custom_title + '\u201d (custom)' : 'custom, without text')
          : 'title level ' + c.hwan_level);
    }
    if (c.job_suit && c.job_suit !== 'none') f.add('Wearing', 'a ' + c.job_suit + '\u2019s suit');
    if (c.berserk) {
      f.add('Berserk', num(c.berserk.orbs) + ' of 5 orbs' + (c.berserk.active ? '; berserk now, ' + msLeft(c.berserk.remaining_ms) + ' left' : ''));
    } else if (c.berserk_orbs) {
      f.add('Berserk', c.berserk_orbs + ' orbs');
    }
    if (c.pk) {
      const pk = c.pk;
      const parts = [];
      if (pk.state) parts.push(pk.state === 'neutral' ? 'neutral' : pk.state);
      parts.push(num(pk.daily) + ' today, ' + num(pk.total) + ' in all');
      if (pk.penalty) parts.push('penalty ' + num(pk.penalty));
      if (pk.keeper_seconds) parts.push('kept for ' + span(pk.keeper_seconds) + ' more in the world');
      const cell = el('span', parts.join('; '));
      if (pk.state === 'murderer') cell.className = 'bad';
      f.add('Murders', cell);
    }
    const ranked = await api('/rankings?character=' + enc).catch((e) => { if (e.message === 'signed out') throw e; return null; });
    if (ranked && Object.keys(ranked.places).length) {
      const cell = el('span');
      Object.keys(BOARDS).filter((k) => ranked.places[k]).forEach((k, i) => {
        if (i) cell.appendChild(document.createTextNode(', '));
        const v = BOARDS[k].show ? BOARDS[k].show(ranked.tally) : num(BOARDS[k].value(ranked.tally));
        cell.appendChild(button('#' + ranked.places[k] + ' ' + BOARDS[k].label.toLowerCase() + ' (' + v + ')', () => { state.board = k; markBoard(); go('rankings'); }, 'link'));
      });
      f.add('Rankings', cell);
    }
    box.appendChild(f.box);
    if (c.buffs && c.buffs.length) {
      // TrueSRO round 944 ends buffs as a cancel would: the icon leaves the
      // player's bar and the stats and speed are worked out again.
      const ending = admin && c.online && can('characters.write');
      const line = ending ? el('p', null, 'dim') : null;
      if (line) line.appendChild(button('End every buff…', () => buffDialog(c.name, null), 'link'));
      box.appendChild(titled('Buffs', line, grid('char-buffs', [
        { label: 'Skill', get: (b) => b.code || String(b.skill_id), show: (b) => b.code || 'skill ' + b.skill_id, title: (b) => 'Skill id ' + b.skill_id },
        { label: 'Level', get: (b) => b.level, cls: 'num', show: (b) => String(b.level) },
        { label: 'Left', get: (b) => (b.remaining_ms === null ? Infinity : b.remaining_ms), show: (b) => msLeft(b.remaining_ms) },
      ], c.buffs, ending ? { acts: (b, td) => td.appendChild(button('End', () => buffDialog(c.name, b))) } : {})));
    }

    if (items) {
      const from = (bag) => (s) => 'characters/' + enc + '/items/' + (bag === 'equipment' && s.slot === 8 ? 'job_slot' : bag) + '/' + s.slot;
      box.appendChild(titled('Equipment', itemGrid('char-equipment', items.equipment.concat(items.job_slot || []), { named: true, none: 'Nothing worn.', take: from('equipment'), from: c.name + '\u2019s equipment' })));
      box.appendChild(titled('Bag', itemGrid('char-bag', items.inventory, { none: 'The bag is empty.', take: from('inventory'), from: c.name + '\u2019s bag' })));
      if (items.avatar && items.avatar.length) box.appendChild(titled('Avatar', itemGrid('char-avatar', items.avatar, { named: true, take: from('avatar'), from: c.name + '\u2019s avatar' })));
      (items.pets || []).forEach((p, i) => {
        box.appendChild(titled('Pet: ' + (p.name || 'unnamed') + ', level ' + p.level + (p.summoned ? ', out' : '') + (p.alive ? '' : ', dead'),
          p.items && p.items.length ? itemGrid('char-pet-' + i, p.items) : el('p', p.bag_size ? 'Its bag is empty.' : 'It has no bag.', 'none')));
      });
    }
    if (storage) box.appendChild(storageGroup('char-storage', 'Storage (every character of ' + c.account + ' shares it)', storage, 'accounts/' + encodeURIComponent(c.account) + '/storage', c.account));
    showInspection('character', target, box, { character: c, items, storage });
  },

  // TrueSRO round 936's regions: what the server knows of each, and which
  // of the rules by place hold there.
  async regions() {
    const q = $('regions-q').value.trim();
    let got;
    try {
      if (/^-?\d{1,5}$/.test(q)) {
        const one = await cachedApi('/server/regions/' + q);
        got = { count: 1, regions: [one.region], local_time: one.local_time };
      } else {
        const filter = state.regionsView === 'towns' ? '&town=true' : state.regionsView === 'occupied' ? '&occupied=true' : '';
        got = await gamePage('regions', '/server/regions' + (q ? '?q=' + encodeURIComponent(q) + filter : filter.replace('&', '?')), 'regions', 'count');
      }
    } catch (e) {
      if (e.message === 'signed out') throw e;
      fill('regions', el('p', /404/.test(e.message) || /not/.test(e.message) ? 'No region ' + q + ': ' + e.message : 'The game server did not answer: ' + e.message, 'none'));
      return;
    }
    const box = el('div');
    box.appendChild(el('p', num(got.count) + (got.count === 1 ? ' region' : ' regions')
      + '. The server\u2019s clock: ' + (got.local_time || '').replace('T', ' ').slice(0, 16) + '. A list holds the regions the town table has, those someone stands in and those a rule names.', 'dim'));
    box.appendChild(grid('regions', [
      { label: 'Region', get: (r) => r.id, cls: 'num mono', title: (r) => (r.x !== undefined ? 'Grid ' + r.x + ', ' + r.y : 'A dungeon') },
      { label: 'Zone', get: (r) => r.zone || '', show: (r) => (r.zone ? zoneName(r.zone) : el('span', '\u2013', 'dim')) },
      { label: 'Place', get: (r) => [r.continent, r.area].filter((x) => x).join(', '), show: (r) => (r.known ? [r.continent, r.area].filter((x) => x).join(', ') : el('span', 'not in the town table', 'dim')) },
      { label: 'Town', get: (r) => (r.town ? 1 : 0), show: (r) => (r.town === null || r.town === undefined ? el('span', '?', 'dim') : r.town ? el('span', 'town', 'tag good') : '') },
      {
        label: 'Fights', get: (r) => (r.pvp && r.pvp.battlefield ? 1 : 0),
        show: (r) => (!r.pvp || r.pvp.battlefield === null ? el('span', '?', 'dim') : r.pvp.battlefield ? el('span', 'allowed', 'tag warn') : el('span', 'refused', 'dim')),
        title: (r) => (r.pvp ? 'Murder ' + (r.pvp.player_killing ? 'on' : 'off') + ' on this server' : ''),
      },
      { label: 'Players', get: (r) => r.players || 0, show: (r) => (r.players ? num(r.players) : el('span', '0', 'dim')), cls: 'num' },
      {
        label: 'Rules here', get: (r) => (r.rules || []).length,
        show: (r) => {
          const cell = el('span');
          (r.rules || []).forEach((x, i) => {
            if (i) cell.appendChild(document.createTextNode(' '));
            const tag = el('span', x.id + (x.as === 'to' ? ' \u2192' : ''), 'tag asis ' + (x.now ? 'bad' : 'dim'));
            tag.title = (x.as === 'to' ? 'Holds for a teleport arriving here' : 'Holds for a character standing here')
              + (x.now ? ', now' : ', but not at this hour') + (x.needs && x.needs.length ? '; it also needs ' + x.needs.join(', ').replace('job_mode', 'a job suit') : '');
            cell.appendChild(tag);
          });
          return cell;
        },
      },
    ], got.regions, { remote: got.remote, none: q ? 'No region matches.' : 'No regions.' }));
    fill('regions', box);
  },

  async guilds() {
    const unions = state.guildsView === 'unions';
    $('guilds-find').hidden = unions;
    const q = $('guilds-find-name').value.trim();
    let got;
    try {
      got = unions
        ? (can('unions.read') ? await cachedApi('/server/unions') : null)
        : await gamePage('guilds', '/server/guilds?q=' + encodeURIComponent(q), 'guilds', 'total');
    } catch (e) {
      if (e.message === 'signed out') throw e;
      fill('guilds', el('p', 'The game server did not answer: ' + e.message, 'none'));
      return;
    }
    if (!got) {
      fill('guilds', el('p', 'The game server does not show unions (unions.read is off).', 'none'));
      return;
    }
    const box = el('div');
    if (unions) {
      box.appendChild(grid('unions', [
        { label: 'Union', get: (u) => u.id, cls: 'num' },
        { label: 'Leader', get: (u) => (u.leader ? u.leader.name : ''), show: (u) => guildLink(u.leader) },
        { label: 'Guilds', get: (u) => u.guilds.length, cls: 'num' },
        {
          label: 'Members', get: (u) => u.guilds.map((g) => g.name).join(', '),
          show: (u) => {
            const cell = el('span');
            u.guilds.forEach((g, i) => { if (i) cell.appendChild(document.createTextNode(', ')); cell.appendChild(guildLink(g)); });
            return cell;
          },
        },
      ], got.unions, { none: 'No unions.' }));
    } else {
      box.appendChild(el('p', num(got.total) + (got.total === 1 ? ' guild' : ' guilds') + (q ? ' match "' + q + '"' : '') + '.', 'dim'));
      box.appendChild(grid('guilds', [
        { label: 'Guild', get: (g) => g.name, show: (g) => guildLink(g) },
        { label: 'Level', get: (g) => g.level, cls: 'num' },
        { label: 'GP', get: (g) => g.gp, show: (g) => num(g.gp), cls: 'num' },
        { label: 'Members', get: (g) => g.members, cls: 'num' },
        { label: 'Master', get: (g) => (g.master ? g.master.name : ''), show: (g) => (g.master ? charLink(g.master.name) : el('span', '–', 'dim')) },
        { label: 'Union', get: (g) => g.union_id || 0, show: (g) => (g.union_id ? '#' + g.union_id : el('span', '–', 'dim')), cls: 'num' },
      ], got.guilds, { remote: got.remote, none: q ? 'No guild by that name.' : 'No guilds yet.' }));
    }
    fill('guilds', box);
  },

  async rankings() {
    $('rankings-reset').hidden = role !== 'admin' || state.board === 'tracker';
    if (state.board === 'tracker') {
      const got = await api('/uniques');
      const box = el('div');
      const up = got.uniques.filter((u) => u.alive.length).length;
      box.appendChild(el('p', got.uniques.length
        ? num(up) + ' of ' + num(got.uniques.length) + ' unique monsters are standing, as far as the game server has reported. A unique counts as standing from when it appears until it dies.'
        : 'No unique has appeared since the filter started listening' + (state.status.control ? '.' : '; this needs [control] set.'), 'dim'));
      box.appendChild(grid('uniques', [
        { label: 'Unique', get: (u) => u.name || u.code, title: (u) => u.code + (u.by_gm ? ': a GM spawned it; one spawned in a town is removed at once without a death, so it may not be there' : '') },
        {
          label: 'Now', get: (u) => (u.alive.length ? -u.spawned_unix : u.killed_unix),
          show: (u) => (u.alive.length
            ? el('span', (u.alive.length > 1 ? u.alive.length + ' up' : 'up') + ' for ' + span(nowUnix() - u.spawned_unix) + (u.by_gm ? ' (GM)' : ''), 'tag ' + (u.by_gm ? 'warn' : 'good'))
            : el('span', u.killed_unix ? 'dead ' + ago(u.killed_unix) : 'gone', 'dim')),
        },
        { label: 'Where', get: (u) => u.zone, show: (u) => (u.zone ? zoneName(u.zone) : el('span', '–', 'dim')), title: (u) => 'Region ' + u.region },
        {
          label: 'Last killed by', get: (u) => u.killer,
          show: (u) => {
            if (!u.killed_unix) return el('span', 'not yet', 'dim');
            if (!u.killer) return el('span', 'nobody named', 'dim');
            const cell = el('span');
            cell.appendChild(charLink(u.killer));
            if (u.party_kill) cell.appendChild(el('span', ' with a party', 'dim'));
            cell.appendChild(el('span', ', ' + ago(u.killed_unix), 'dim'));
            return cell;
          },
        },
        { label: 'Appeared', get: (u) => u.spawns, cls: 'num' },
        { label: 'Killed', get: (u) => u.kills, cls: 'num' },
      ], got.uniques, {
        acts: role === 'admin' && can('characters.write') ? (u, td) => {
          if (!u.local) return;
          td.appendChild(button('Send someone…', () => ask({
            title: 'Send a character to ' + (u.name || u.code),
            text: 'To where it ' + (u.alive.length ? 'stands' : 'last died') + ', in ' + zoneName(u.zone) + '.',
            ok: 'Next',
            fields: [{ name: 'character', label: 'Character', required: true, max: 64 }],
            run: async (v) => {
              const c = await api('/server/characters/' + encodeURIComponent(v.character));
              setTimeout(() => moveDialog(c.name, c.online, u.code), 0);
            },
          }), 'small'));
        } : null,
      }));
      box.appendChild(el('h3', 'Recent unique deaths'));
      box.appendChild(grid('unique-history', [
        { label: 'When', get: (h) => h.killed_unix, show: (h) => ago(h.killed_unix), title: (h) => new Date(h.killed_unix * 1000).toISOString() },
        { label: 'Unique', get: (h) => h.monster },
        { label: 'Where', get: (h) => h.zone, show: (h) => h.zone ? zoneName(h.zone) : '–' },
        { label: 'Killer', get: (h) => h.killer, show: (h) => h.killer ? charLink(h.killer) : 'Uncredited' },
        { label: 'Credit', get: (h) => h.party_kill ? 'Party' : h.killer ? 'Solo' : '–' },
      ], got.history || [], { none: 'No unique deaths recorded yet.' }));
      fill('rankings', box);
      return;
    }
    const got = await api('/rankings?board=' + state.board + '&limit=100');
    const b = BOARDS[got.board] || BOARDS.uniques;
    const box = el('div');
    const since = got.since_unix
      ? 'Counted since ' + stamp(got.since_unix) + ' (' + ago(got.since_unix) + ') from what the game server reports; ' + num(got.characters) + (got.characters === 1 ? ' character' : ' characters') + ' counted.'
      : 'Nothing counted yet. The counts start with the first kill, high plus or stall sale the game server reports' + (state.status.control ? '.' : ', and need [control] set.');
    box.appendChild(el('p', since + (got.dropped ? ' ' + num(got.dropped) + ' more were not counted: the rankings hold 100,000 characters.' : ''), 'dim'));
    box.appendChild(grid('rankings', [
      { label: '#', get: (r) => r.place, cls: 'num' },
      { label: 'Character', get: (r) => r.character, show: (r) => charLink(r.character) },
      { label: 'Account', get: (r) => r.account, show: (r) => (r.account ? playerLink(r.account) : el('span', '–', 'dim')) },
      { label: b.column, get: b.value, show: (r) => (b.show ? b.show(r) : num(b.value(r))), cls: 'num' },
      { label: '', show: (r) => (b.more ? b.more(r) : ''), cls: 'dim' },
      { label: 'Last counted', get: (r) => -r.last_unix, show: (r) => ago(r.last_unix), title: (r) => stamp(r.last_unix) },
    ], got.rows, { none: 'Nobody on this board yet.' }));
    fill('rankings', box);
  },

  async guild() {
    const target = state.guild;
    let g;
    try {
      g = await api('/server/guilds/' + encodeURIComponent(state.guild));
    } catch (e) {
      if (e.message === 'signed out') throw e;
      if (page !== 'guild' || state.guild !== target) return;
      closeInspection();
      fill('guild', el('p', 'The game server has no guild called "' + state.guild + '", or did not answer: ' + e.message, 'none'));
      return;
    }
    const storage = can('storage.read')
      ? await cachedApi('/server/guilds/' + g.id + '/storage').catch((e) => { if (e.message === 'signed out') throw e; return null; })
      : null;
    const box = el('div');
    const head = el('div', null, 'player-head');
    head.appendChild(el('h1', g.name));
    head.appendChild(el('span', 'level ' + g.level, 'tag dim'));
    if (role === 'admin') {
      const acts = el('span', null, 'acts');
      if (can('guilds.write')) acts.appendChild(button('Change…', () => guildDialog(g)));
      if (can('guilds.manage')) {
        acts.appendChild(button('Disband…', () => dangerDialog('Disband ' + g.name + '?',
          'The guild ends: it leaves its union, its storage and what is in it are gone, and its master takes the game\u2019s penalty. Nothing brings it back.',
          g.name, 'Disband',
          async (id) => { await api('/server/guilds/' + g.id + '?request_id=' + id, { method: 'DELETE' }); toast(g.name + ' was disbanded.'); go('guilds'); }), 'danger'));
      }
      head.appendChild(acts);
    }
    box.appendChild(head);
    const f = factList();
    f.add('Master', g.master ? charLink(g.master.name) : el('span', 'none', 'dim'));
    f.add('Guild points', num(g.gp));
    f.add('Members', num(g.members.length) + ', ' + num(g.members.filter((m) => m.online).length) + ' in the world');
    if (g.union) {
      const cell = el('span', 'union #' + g.union.id + ': ');
      g.union.guilds.forEach((u, i) => { if (i) cell.appendChild(document.createTextNode(', ')); cell.appendChild(guildLink(u)); });
      cell.appendChild(document.createTextNode(' (led by ' + (g.union.leader ? g.union.leader.name : '?') + ') '));
      if (role === 'admin' && can('unions.manage')) {
        const u = g.union;
        const leads = u.leader && u.leader.id === g.id;
        if (!leads) {
          cell.appendChild(button('make it the leader', () => {
            const id = requestId();
            confirmThen('Make ' + g.name + ' lead union #' + u.id + '?', (u.leader ? u.leader.name : 'The leader') + ' takes its place.', 'Make leader',
              async () => { await api('/server/unions/' + u.id + '/leader', { method: 'POST', body: { guild: g.id, request_id: id } }); toast(g.name + ' leads the union.'); });
          }, 'link'));
          cell.appendChild(document.createTextNode(' · '));
          cell.appendChild(button('take it out', () => {
            const id = requestId();
            confirmThen('Take ' + g.name + ' out of union #' + u.id + '?', u.guilds.length <= 2 ? 'Only one guild would be left, so the union ends.' : '', 'Take out',
              async () => { await api('/server/unions/' + u.id + '/guilds/' + g.id + '?request_id=' + id, { method: 'DELETE' }); toast(g.name + ' left the union.'); });
          }, 'link'));
          cell.appendChild(document.createTextNode(' · '));
        }
        cell.appendChild(button('end the union', () => {
          const id = requestId();
          confirmThen('End union #' + u.id + '?', 'Every guild in it leaves it.', 'End it',
            async () => { await api('/server/unions/' + u.id + '?request_id=' + id, { method: 'DELETE' }); toast('The union ended.'); });
        }, 'link'));
      }
      f.add('Union', cell);
    } else {
      f.add('Union', el('span', 'none', 'dim'));
    }
    if (g.notice && (g.notice.title || g.notice.body)) f.add('Notice', (g.notice.title ? g.notice.title + ': ' : '') + g.notice.body);
    box.appendChild(f.box);
    box.appendChild(titled('Members', grid('guild-members', [
      {
        label: 'Character', get: (m) => m.name,
        show: (m) => {
          const cell = el('span');
          cell.appendChild(charLink(m.name));
          if (m.online) { cell.appendChild(document.createTextNode(' ')); cell.appendChild(el('span', 'online', 'tag good')); }
          return cell;
        },
      },
      { label: 'Role', get: (m) => (m.role === 'master' ? 0 : 1), show: (m) => m.role + (m.nickname ? ' (' + m.nickname + ')' : '') },
      { label: 'Level', get: (m) => m.level, cls: 'num' },
      { label: 'GP given', get: (m) => m.gp_donated, show: (m) => num(m.gp_donated), cls: 'num' },
      { label: 'May', get: (m) => m.permission_names.length, show: (m) => (m.role === 'master' ? 'everything' : m.permission_names.join(', ') || el('span', '–', 'dim')) },
      { label: 'War', get: (m) => m.war_kills - m.war_deaths, show: (m) => m.war_kills + ' kills, ' + m.war_deaths + ' deaths', cls: 'num' },
    ], g.members, {
      sort: { i: 1, down: false },
      acts: role === 'admin' && can('guilds.manage') ? (m, td) => {
        if (m.role === 'master') return;
        td.appendChild(button('Make master', () => {
          const id = requestId();
          confirmThen('Make ' + m.name + ' the master of ' + g.name + '?', g.master ? g.master.name + ' becomes a member.' : '', 'Make master',
            async () => { await api('/server/guilds/' + g.id + '/master', { method: 'POST', body: { character: m.name, request_id: id } }); toast(m.name + ' leads ' + g.name + '.'); });
        }, 'small'));
        td.appendChild(button('Expel', () => {
          const id = requestId();
          confirmThen('Expel ' + m.name + ' from ' + g.name + '?', 'As the master\u2019s expel: the game\u2019s guild penalty applies.', 'Expel',
            async () => { await api('/server/guilds/' + g.id + '/members/' + encodeURIComponent(m.name) + '?request_id=' + id, { method: 'DELETE' }); toast(m.name + ' is out of ' + g.name + '.'); });
        }, 'small danger'));
      } : null,
    })));
    if (storage) box.appendChild(storageGroup('guild-storage', 'Guild storage', storage, 'guilds/' + g.id + '/storage', g.name));
    showInspection('guild', target, box, { guild: true, storage });
  },
  async overview() {
    const s = state.status;
    const st = s.stats;
    const figures = clear($('figures'));
    figures.appendChild(figure('Online', num(st.connections), '', num(st.addresses) + ' addresses'));
    figures.appendChild(figure('Logged in', num(st.accounts), '', 'accounts'));
    figures.appendChild(figure('Let in', num(st.accepted), '', 'since start'));
    figures.appendChild(figure('Turned away', num(sum(st.rejected)), '', 'at the door'));
    figures.appendChild(figure('Violations', num(sum(st.violations)), '', num(st.refused_frames) + ' frames refused'));
    figures.appendChild(figure('Logins', num(st.logins), '', num(st.login_failures) + ' wrong, ' + num(st.login_refusals) + ' refused'));
    const up = bytes(st.client_bytes).split(' ');
    figures.appendChild(figure('From players', up[0], up[1], bytes(st.server_bytes) + ' to players'));
    if (st.upstream_failures > 0) {
      figures.appendChild(figure('Server unreachable', num(st.upstream_failures), '', 'connections lost to it', true));
    }

    // What is planned and being played: the same short list a website gets.
    const next = await cachedApi('/site/events', 15000).catch((e) => { if (e.message === 'signed out') throw e; return null; });
    const coming = el('div');
    const line = (when, tagText, tagCls, parts, go) => {
      const row = el('div', null, 'line');
      row.appendChild(el('span', when, 't'));
      const cell = el('span', null, 'tagcell');
      cell.appendChild(el('span', tagText, 'tag ' + tagCls));
      row.appendChild(cell);
      const what = el('span', null, 'what');
      parts.forEach((p) => what.appendChild(typeof p === 'string' ? document.createTextNode(p) : p));
      if (go) what.appendChild(button(go[0], go[1], 'link'));
      row.appendChild(what);
      coming.appendChild(row);
    };
    if (next && next.chat_game) {
      const g = next.chat_game;
      line('now', 'playing', 'good', [el('b', g.name), g.rounds ? ', round ' + g.round + ' of ' + g.rounds + '. ' : '. '], ['See it', () => go('chatgames')]);
    }
    if (next) {
      next.planned.slice(0, 4).forEach((p) => {
        const kind = { settings: 'rates', maintenance: 'maint.', notice: 'notice', handout: 'reward', chat_game: 'game' }[p.kind] || p.kind;
        line(p.running ? 'now' : until(p.next_unix), kind, p.running ? 'warn' : 'dim', [el('b', p.name), p.running ? ', ends ' + until(p.ends_unix) : ''
          + (p.duration_secs ? ', for ' + span(p.duration_secs) : '') + (p.every_days ? ', ' + planRepeat(p.every_days) : '')]);
      });
    }
    $('coming').hidden = !coming.childNodes.length;
    fill('coming-list', coming);

    // Past a day the samples are an hour each.
    const h = await api(state.minutes <= 1440 ? '/history?minutes=' + state.minutes : '/history?hours=' + state.minutes / 60);
    state.samples = h.samples;
    drawCharts();

    const top = await api('/top?limit=10');
    fill('troubled', grid('troubled', [
      { label: 'Address', get: (r) => r.ip, cls: 'mono' },
      { label: 'Turned away', get: (r) => r.rejected, show: (r) => num(r.rejected), cls: 'num' },
      { label: 'Violations', get: (r) => r.violations, show: (r) => num(r.violations), cls: 'num' },
      { label: 'Failed logins', get: (r) => r.login_failures, show: (r) => num(r.login_failures), cls: 'num' },
      { label: 'Last', get: (r) => r.last_unix, show: (r) => ago(r.last_unix) },
      { label: '', get: (r) => (r.banned ? 1 : 0), show: (r) => (r.banned ? el('span', 'banned', 'tag') : '') },
    ], top.addresses, {
      none: 'No address has given any trouble in the last day.',
      acts: role === 'admin' ? (r, td) => {
        if (!r.banned) td.appendChild(button('Ban address…', () => banDialog('address', r.ip), 'small danger'));
      } : null,
    }));

    fill('rejected', tally(st.rejected));
    fill('violations', tally(st.violations));

    const m = s.maintenance;
    $('maintenance-state').textContent = m
      ? 'On for ' + span(nowUnix() - m.since_unix) + ', turned on by ' + m.by + (m.note ? ': "' + m.note + '"' : '') + '.'
      : 'Off. Players can log in.';
    $('maintenance-on').hidden = !!m;
    $('maintenance-kick').hidden = !!m;
    $('maintenance-note').hidden = !!m;
    $('maintenance-off').hidden = !m;

    fill('listeners', grid('listeners', [
      { label: 'Name', get: (r) => r.name },
      { label: 'Listens on', get: (r) => r.bind, cls: 'mono' },
      { label: 'Server', get: (r) => r.upstream, cls: 'mono' },
      { label: 'Reads', get: (r) => (r.mode === 'truesro' ? 'game messages' : 'nothing (relay only)') },
      { label: 'Passes the player’s address on', get: (r) => (r.proxy_header ? 'yes' : 'no') },
    ], s.listeners));
  },

  async map() {
    if (!state.status.map?.regions) return;
    if (!worldMap) worldMap = createWorldMap();
    await worldMap.refresh();
  },

  async players() {
    const needle = $('players-filter').value.trim();
    if (state.playersView === 'everyone') {
      const got = await listPage('everyone', '/records', 'records', needle);
      if (!got.remember_days) {
        $('players-count').textContent = '';
        fill('players', el('p', 'Players are not remembered: remember_players is off under [state] in the configuration.', 'none'));
        return;
      }
      $('players-count').textContent = num(got.matched) + ' of ' + num(got.total) + ' remembered';
      const MATCHED = { character: 'character', address: 'address', device: 'PC' };
      const columns = [
        { label: 'Account', key: 'account', get: (r) => r.account, show: (r) => playerLink(r.account) },
        {
          label: 'Characters', key: 'characters', get: (r) => r.characters.join(', '), cls: 'wrap',
          show: (r) => (r.characters.length ? r.characters.join(', ') : el('span', 'none yet', 'dim')),
        },
      ];
      if (needle) {
        columns.push({
          label: 'Found by', key: 'found', get: (r) => r.matched || '',
          show: (r) => (r.value ? el('span', MATCHED[r.matched] + ' ' + r.value, r.matched === 'character' ? '' : 'mono') : el('span', 'name', 'dim')),
        });
      }
      fill('players', grid('everyone', columns.concat([
        { label: 'Logins', key: 'logins', get: (r) => r.logins, show: (r) => num(r.logins), cls: 'num' },
        { label: 'Last seen', key: 'last', get: (r) => -r.last_unix, show: (r) => ago(r.last_unix), title: (r) => stamp(r.last_unix) },
        { label: 'First seen', key: 'first', get: (r) => -r.first_unix, show: (r) => ago(r.first_unix), title: (r) => stamp(r.first_unix) },
      ]), got.records, {
        remote: got.remote,
        none: needle ? 'Nobody the filter remembers matches. It searches account and character names, addresses (from the start: 198.51.100.) and PC tags.' : 'Nobody has logged in since the filter began remembering players.',
      }));
      return;
    }
    if (state.playersView === 'accounts') {
      const a = await listPage('accounts', '/accounts', 'accounts', needle);
      $('players-count').textContent = num(a.matched) + ' of ' + num(a.total);
      fill('players', grid('accounts', [
        { label: 'Account', key: 'account', get: (r) => r.account, show: (r) => playerLink(r.account) },
        { label: 'Connections', key: 'connections', get: (r) => r.sessions.length, cls: 'num' },
        { label: 'From', key: 'from', get: (r) => r.addresses.join(', '), cls: 'mono' },
      ], a.accounts, {
        remote: a.remote,
        none: 'Nobody is logged in.',
        acts: role === 'admin' ? (r, td) => {
          td.appendChild(button('Kick', () => confirmThen(
            'Kick ' + r.account + '?', 'Every connection logged in as this account is ended. It can log in again.', 'Kick',
            async () => { await api('/accounts/' + encodeURIComponent(r.account) + '/sessions', { method: 'DELETE' }); toast(r.account + ' was kicked.'); }
          ), 'small'));
          td.appendChild(button('Ban…', () => banDialog('account', r.account), 'small danger'));
        } : null,
      }));
      return;
    }
    const s = await listPage('sessions', '/sessions', 'sessions', needle, { key: 'id', down: true });
    $('players-count').textContent = num(s.matched) + ' of ' + num(s.total);
    fill('players', grid('sessions', [
      { label: '#', key: 'id', get: (r) => r.id, cls: 'num' },
      {
        label: 'Account', key: 'account', get: (r) => r.username || '',
        show: (r) => (r.username ? playerLink(r.username) : el('span', r.authenticated ? 'logged in' : 'not logged in', 'dim')),
      },
      { label: 'Character', key: 'character', get: (r) => r.character || '', show: (r) => characterCell(r, '–') },
    ].concat(gameColumns(s.game, s.states), [
      { label: 'Address', key: 'address', get: (r) => r.ip, cls: 'mono' },
      {
        label: 'Device', key: 'device', get: (r) => r.device || '', cls: 'mono',
        show: (r) => {
          if (!r.device) return el('span', '–', 'dim');
          return r.same_device > 1 ? r.device + ' ×' + r.same_device : r.device;
        },
        title: (r) => (r.device ? 'The start of the id this client sent. Connections with the same one are the same installed client.' : 'This client sent no device id.'),
      },
      { label: 'Connected', key: 'connected', get: (r) => -r.opened_unix, show: (r) => span(nowUnix() - r.opened_unix), title: (r) => stamp(r.opened_unix) },
      {
        label: 'Traffic', key: 'traffic', get: (r) => r.client_bytes + r.server_bytes, cls: 'num',
        show: (r) => bytes(r.client_bytes + r.server_bytes),
        title: (r) => 'Sent ' + bytes(r.client_bytes) + ' in ' + num(r.client_frames) + ' frames; received '
          + bytes(r.server_bytes) + ' in ' + num(r.server_frames) + ' frames',
      },
      {
        label: 'Violations', key: 'violations', get: (r) => r.violations, cls: 'num',
        show: (r) => (r.violations ? el('span', num(r.violations), 'bad') : '0'),
      },
    ]), s.sessions, {
      remote: s.remote,
      none: 'No connections.',
      sort: { key: 'id', down: true },
      acts: role === 'admin' ? (r, td) => {
        td.appendChild(button('Kick', () => confirmThen(
          'End connection #' + r.id + '?', (r.username || r.ip) + ' is disconnected and can connect again.', 'Kick',
          async () => { await api('/sessions/' + r.id, { method: 'DELETE' }); toast('Connection #' + r.id + ' was ended.'); }
        ), 'small'));
        if (r.character || r.username) {
          td.appendChild(button('Mute…', () => muteDialog(r.character ? 'character' : 'account', r.character || r.username), 'small'));
        }
        td.appendChild(button('Ban…', () => banDialog(r.username ? 'account' : 'address', r.username || r.ip), 'small danger'));
      } : null,
    }));
  },

  async bans() {
    const needle = $('bans-filter').value.trim();
    const accounts = state.bansView === 'accounts';
    $('bans-help').textContent = accounts
      ? 'A banned account is refused at login and shown the reason and when the ban ends. Names are matched without regard to case.'
      : 'A banned address or range is refused before a byte is read. Addresses in the gate’s allow list are never refused.';
    const got = await listPage('bans-' + state.bansView, accounts ? '/account-bans' : '/bans', 'bans', needle);
    const who = (r) => (accounts ? r.account : r.target);
    fill('bans', grid('bans-' + state.bansView, [
      { label: accounts ? 'Account' : 'Address', key: accounts ? 'account' : 'target', get: who, cls: accounts ? '' : 'mono' },
      { label: 'Reason', key: 'reason', get: (r) => r.reason, cls: 'wrap' },
      {
        label: 'By', key: 'by', get: (r) => r.by,
        show: (r) => (r.by === 'auto' ? el('span', 'automatic', 'tag dim') : r.by),
      },
      { label: 'Placed', key: 'placed', get: (r) => -r.created_unix, show: (r) => ago(r.created_unix), title: (r) => stamp(r.created_unix) },
      {
        label: 'Ends', key: 'ends', get: (r) => r.expires_unix || Number.MAX_SAFE_INTEGER,
        show: (r) => until(r.expires_unix), title: (r) => stamp(r.expires_unix),
      },
    ], got.bans, {
      remote: got.remote,
      none: 'No bans.',
      acts: role === 'admin' ? (r, td) => {
        td.appendChild(button('Lift', () => confirmThen(
          'Lift the ban on ' + who(r) + '?', '', 'Lift',
          async () => {
            await api(accounts
              ? '/account-bans?account=' + encodeURIComponent(r.account)
              : '/bans?target=' + encodeURIComponent(r.target), { method: 'DELETE' });
            toast('The ban on ' + who(r) + ' was lifted.');
          }
        ), 'small'));
      } : null,
    }));
  },

  async chat() {
    const needle = $('chat-filter').value.trim();
    const showMutes = state.chatView === 'mutes';
    $('chat-pause').hidden = showMutes;
    if (showMutes) {
      $('chat-help').textContent = 'A muted account or character stays connected, but nothing it types in chat reaches the server. It is not told.';
      const got = await listPage('mutes', '/mutes', 'mutes', needle);
      fill('chat', grid('mutes', [
        { label: 'Who', key: 'name', get: (r) => r.name },
        { label: 'Is', key: 'kind', get: (r) => (r.kind === 'account' ? 'an account' : 'a character') },
        { label: 'Reason', key: 'reason', get: (r) => r.reason, cls: 'wrap' },
        { label: 'By', key: 'by', get: (r) => r.by },
        { label: 'Placed', key: 'placed', get: (r) => -r.created_unix, show: (r) => ago(r.created_unix), title: (r) => stamp(r.created_unix) },
        {
          label: 'Ends', key: 'ends', get: (r) => r.expires_unix || Number.MAX_SAFE_INTEGER,
          show: (r) => until(r.expires_unix), title: (r) => stamp(r.expires_unix),
        },
      ], got.mutes, {
        remote: got.remote,
        none: 'Nobody is muted.',
        acts: role === 'admin' ? (r, td) => {
          td.appendChild(button('Lift', () => confirmThen(
            'Lift the mute on ' + r.name + '?', '', 'Lift',
            async () => {
              await api('/mutes?kind=' + r.kind + '&name=' + encodeURIComponent(r.name), { method: 'DELETE' });
              toast(r.name + ' can chat again.');
            }
          ), 'small'));
        } : null,
      }));
      return;
    }
    let logging = state.chatLogging;
    if (!state.paused) {
      const got = state.chatSeq
        ? await api('/chat?after=' + state.chatSeq + '&limit=1000')
        : await api('/chat?limit=600');
      logging = state.chatLogging = got.logging;
      if (got.lines.length) {
        state.chatLines = state.chatLines.concat(got.lines).slice(-3000);
        state.chatSeq = state.chatLines[state.chatLines.length - 1].seq;
      }
    }
    $('chat-help').textContent = !logging || !logging.public
      ? 'The chat log is off. Set log = true under [chat] in the configuration and reload to keep what players say.'
      : logging.private
        ? 'Public and private chat is being kept: the last 5,000 lines in memory.'
        : 'Public chat is being kept (the last 5,000 lines in memory). Whispers, party, guild, union and academy chat are not.';
    let i = state.chatLines.length;
    showFeed('chat', needle, () => {
      while (i > 0) {
        i -= 1;
        const c = state.chatLines[i];
        if (matches(needle, [c.character, c.account, c.ip, c.target, c.text, c.channel])) return chatLine(c);
      }
      return null;
    }, 'No chat lines.');
  },

  async player() {
    const target = state.player;
    const p = await api('/accounts/' + encodeURIComponent(state.player));
    const admin = role === 'admin';
    const box = el('div');

    const head = el('div', null, 'player-head');
    head.appendChild(el('h1', p.account));
    head.appendChild(el('span', p.online ? 'online' : 'offline', 'tag ' + (p.online ? 'good' : 'dim')));
    if (p.ban) head.appendChild(el('span', 'banned', 'tag bad'));
    if (p.mutes.length) head.appendChild(el('span', 'muted', 'tag warn'));
    const bots = p.sessions.filter((s) => s.bot);
    if (bots.length) head.appendChild(el('span', 'bot: ' + (BOT_KINDS[bots[0].bot] || bots[0].bot), 'tag warn'));
    if (admin) {
      const acts = el('span', null, 'acts');
      if (p.online) {
        acts.appendChild(button('Kick', () => confirmThen(
          'Kick ' + p.account + '?', 'Every connection logged in as this account is ended. It can log in again.', 'Kick',
          async () => { await api('/accounts/' + encodeURIComponent(p.account) + '/sessions', { method: 'DELETE' }); toast(p.account + ' was kicked.'); }
        )));
      }
      if (state.status.control) {
        const online = p.sessions.map((s) => s.character).filter((c) => c);
        acts.appendChild(button('Silk…', () => silkDialog(p.account)));
        if (online.length) {
          acts.appendChild(button('Item…', () => itemDialog(online)));
          acts.appendChild(button('Message…', () => messageDialog(online)));
        }
      }
      acts.appendChild(button('Game log', () => openGamelog('account', p.account)));
      acts.appendChild(button('Mute…', () => muteDialog('account', p.account)));
      if (p.ban) {
        acts.appendChild(button('Lift ban', () => confirmThen(
          'Lift the ban on ' + p.account + '?', '', 'Lift',
          async () => { await api('/account-bans?account=' + encodeURIComponent(p.ban.account), { method: 'DELETE' }); toast('The ban on ' + p.account + ' was lifted.'); }
        )));
      } else {
        acts.appendChild(button('Ban…', () => banDialog('account', p.account), 'danger'));
      }
      head.appendChild(acts);
    }
    box.appendChild(head);

    const known = p.online || p.record || p.events.length || p.chat.length || p.ban || p.mutes.length;
    if (!known) {
      box.appendChild(el('p', 'The filter holds nothing about an account of this name: it is not logged in, not banned or muted, it does not remember it logging in, and nothing in the activity or chat it still keeps names it.', 'none'));
      showInspection('player', target, box, {});
      return;
    }

    const list = (items, cls) => {
      if (!items.length) return el('span', 'none seen', 'dim');
      return el('span', items.join(', '), cls);
    };
    const facts = el('div', null, 'kv');
    const fact = (k, v) => {
      facts.appendChild(el('div', k, 'k'));
      const cell = el('div', null, 'v');
      cell.appendChild(typeof v === 'string' ? document.createTextNode(v) : v);
      facts.appendChild(cell);
    };
    if (p.record) {
      fact('Seen', 'first ' + stamp(p.record.first_unix) + ', last ' + (p.online ? 'now' : ago(p.record.last_unix))
        + '; ' + num(p.record.logins) + (p.record.logins === 1 ? ' login' : ' logins'));
    }
    if (can('characters.read') && p.characters.length) {
      const cell = el('span');
      p.characters.forEach((c, i) => { if (i) cell.appendChild(document.createTextNode(', ')); cell.appendChild(charLink(c)); });
      fact('Characters', cell);
    } else {
      fact('Characters', list(p.characters));
    }
    fact('Addresses', list(p.addresses, 'mono'));
    fact('Devices', list(p.devices, 'mono'));
    if (p.ban) {
      fact('Ban', 'By ' + p.ban.by + ' ' + ago(p.ban.created_unix) + ', ends ' + until(p.ban.expires_unix)
        + (p.ban.reason ? ': ' + p.ban.reason : ''));
    }
    p.mutes.forEach((m) => {
      const cell = el('span', (m.kind === 'account' ? 'The account' : 'Character ' + m.name) + ', by ' + m.by + ' '
        + ago(m.created_unix) + ', ends ' + until(m.expires_unix) + (m.reason ? ': ' + m.reason : '') + ' ');
      if (admin) {
        cell.appendChild(button('lift', () => confirmThen(
          'Lift the mute on ' + m.name + '?', '', 'Lift',
          async () => { await api('/mutes?kind=' + m.kind + '&name=' + encodeURIComponent(m.name), { method: 'DELETE' }); toast(m.name + ' can chat again.'); }
        ), 'link dim'));
      }
      fact('Muted', cell);
    });
    box.appendChild(facts);

    if (p.online) {
      const now = el('div', null, 'settings-group');
      now.appendChild(el('h2', 'Connected now'));
      now.appendChild(grid('player-sessions', [
        { label: '#', get: (r) => r.id, cls: 'num' },
        { label: 'Character', get: (r) => r.character || '', show: (r) => characterCell(r, 'not in the world') },
      ].concat(gameColumns(p.game, p.sessions.some((r) => stateTags(r.game).length)), [
        { label: 'Address', get: (r) => r.ip, cls: 'mono' },
        { label: 'Device', get: (r) => r.device || '', show: (r) => r.device || el('span', '–', 'dim'), cls: 'mono' },
        { label: 'Connected', get: (r) => -r.opened_unix, show: (r) => span(nowUnix() - r.opened_unix), title: (r) => stamp(r.opened_unix) },
        {
          label: 'Traffic', get: (r) => r.client_bytes + r.server_bytes, cls: 'num',
          show: (r) => bytes(r.client_bytes + r.server_bytes),
          title: (r) => 'Sent ' + bytes(r.client_bytes) + ', received ' + bytes(r.server_bytes),
        },
        { label: 'Violations', get: (r) => r.violations, cls: 'num', show: (r) => (r.violations ? el('span', num(r.violations), 'bad') : '0') },
      ]), p.sessions, {
        acts: admin ? (r, td) => {
          td.appendChild(button('Kick', () => confirmThen(
            'End connection #' + r.id + '?', p.account + ' is disconnected and can connect again.', 'Kick',
            async () => { await api('/sessions/' + r.id, { method: 'DELETE' }); toast('Connection #' + r.id + ' was ended.'); }
          ), 'small'));
          if (r.character) td.appendChild(button('Mute…', () => muteDialog('character', r.character), 'small'));
          td.appendChild(button('Ban address…', () => banDialog('address', r.ip), 'small danger'));
        } : null,
      }));
      box.appendChild(now);
    }

    if (p.record) {
      const seen = el('div', null, 'settings-group');
      seen.appendChild(el('h2', 'Where it played from'));
      const when = [
        { label: 'Times', get: (r) => r.times, cls: 'num' },
        { label: 'First seen', get: (r) => -r.first_unix, show: (r) => ago(r.first_unix), title: (r) => stamp(r.first_unix) },
        { label: 'Last seen', get: (r) => -r.last_unix, show: (r) => ago(r.last_unix), title: (r) => stamp(r.last_unix) },
      ];
      seen.appendChild(grid('player-addresses', [{ label: 'Address', get: (r) => r.value, cls: 'mono' }].concat(when), p.record.addresses, {
        sort: { i: 3, down: false },
        acts: admin ? (r, td) => { td.appendChild(button('Ban…', () => banDialog('address', r.value), 'small danger')); } : null,
      }));
      if (p.record.devices.length) {
        seen.appendChild(grid('player-devices', [{ label: 'PC', get: (r) => r.value, cls: 'mono', title: () => 'The start of the id the client sent.' }].concat(when), p.record.devices, { sort: { i: 3, down: false } }));
      }
      if (p.record.characters.length) {
        seen.appendChild(grid('player-characters', [{ label: 'Character', get: (r) => r.value }].concat(when), p.record.characters, {
          sort: { i: 3, down: false },
          acts: admin ? (r, td) => { td.appendChild(button('Mute…', () => muteDialog('character', r.value), 'small')); } : null,
        }));
      }
      box.appendChild(seen);

      const others = el('div', null, 'settings-group');
      others.appendChild(el('h2', 'Other accounts from the same PC or address'));
      others.appendChild(el('p', 'The same PC is a strong sign of one person (or a shared computer). The same address is weaker: a household, a net cafe or a mobile network share one, and an address may have changed hands since.', 'dim'));
      others.appendChild(grid('player-alts', [
        { label: 'Account', get: (r) => r.account, show: (r) => playerLink(r.account) },
        {
          label: 'Same PC', get: (r) => r.devices.length,
          show: (r) => (r.devices.length ? el('span', r.devices.join(', '), 'warn-text mono') : el('span', '–', 'dim')),
        },
        {
          label: 'Same address', get: (r) => r.addresses.length, cls: 'mono wrap',
          show: (r) => (r.addresses.length ? r.addresses.join(', ') : el('span', '–', 'dim')),
        },
        { label: 'Last seen', get: (r) => -r.last_unix, show: (r) => ago(r.last_unix), title: (r) => stamp(r.last_unix) },
      ], p.alts, { none: 'No other account the filter remembers logged in from these.' }));
      box.appendChild(others);
    }

    // An account can have several sessions. Only auto-select an unambiguous
    // character. The existing session links still open each one individually.
    const names = new Set(p.sessions.map(r => r.character).filter(Boolean));
    const current = state.status?.map?.inspection && p.online && names.size === 1 && can('characters.read') && can('items.read')
      ? '/server/characters/' + encodeURIComponent([...names][0]) : null;
    const quiet = (p) => p.catch(e => { if (e.message === 'signed out') throw e; return null; });
    const [character, items, storage] = await Promise.all([
      current ? quiet(cachedApi(current)) : null,
      current ? quiet(cachedApi(current + '/items')) : null,
      can('storage.read') ? quiet(cachedApi('/server/accounts/' + encodeURIComponent(p.account) + '/storage')) : null,
    ]);
    if (storage) box.appendChild(storageGroup('player-storage', 'Storage', storage, 'accounts/' + encodeURIComponent(p.account) + '/storage', p.account));

    const activity = el('div', null, 'settings-group');
    activity.appendChild(el('h2', 'Activity'));
    if (p.events.length) {
      const feed = el('div', null, 'feed');
      for (let i = p.events.length - 1; i >= 0; i -= 1) feed.appendChild(describe(p.events[i]).node);
      activity.appendChild(feed);
    } else {
      activity.appendChild(el('p', 'Nothing the filter still keeps names this account.', 'none'));
    }
    box.appendChild(activity);

    const said = el('div', null, 'settings-group');
    said.appendChild(el('h2', 'Chat'));
    if (p.chat.length) {
      const feed = el('div', null, 'feed');
      for (let i = p.chat.length - 1; i >= 0; i -= 1) feed.appendChild(chatLine(p.chat[i]));
      said.appendChild(feed);
    } else {
      said.appendChild(el('p', 'No chat lines from this account in the chat log.', 'none'));
    }
    box.appendChild(said);

    box.appendChild(el('p', 'Activity and chat are what the filter holds in memory: the last 2,000 events and 5,000 chat lines of everyone together; older activity is in the events file, when one is kept. Where an account played from is remembered across restarts'
      + (p.record ? '' : ', from when the filter began remembering players') + '.', 'dim'));
    showInspection('player', target, box, { character, items, storage, accountView: true });
  },

  async server() {
    const connected = state.status && state.status.control;
    $('server-tools').hidden = !connected;
    if (!connected) {
      const box = el('div', null, 'block');
      box.appendChild(el('h2', 'Not connected to the game server'));
      box.appendChild(el('p', 'With the game server’s control API, this page changes its rules while it runs (rates, level minimums, delays, caps), sends notices, and bans, mutes and kicks by character or by PC.'));
      box.appendChild(el('p', 'To connect it: turn the API on in the server (-control-addr and -control-token-file), put the filter’s token in a file, name both under [control] in the filter’s configuration, and restart the filter.', 'dim'));
      fill('server', box);
      return;
    }
    const [st, se, sc, bans] = await Promise.all([
      api('/server/status'), api('/server/settings'), api('/server/notices/schedule'), api('/server/bans'),
    ]);
    const box = el('div');

    const facts = el('div', null, 'kv');
    [
      ['Version', st.version],
      ['Up', span(st.uptime_seconds)],
      ['In the world', num(st.players_online) + ' characters, ' + num(st.accounts_online) + ' accounts logged in'],
      ['Capacity', num(st.capacity)],
      ['Inspection', st.inspection ? 'on: only GMs log in' : 'off'],
    ].concat(st.bot_policy === undefined ? [] : [
      ['Declared bots', num(st.bots_online || 0) + ' playing; policy: ' + ruleValue('bot_policy', st.bot_policy)],
    ]).forEach((row) => {
      facts.appendChild(el('div', row[0], 'k'));
      facts.appendChild(el('div', row[1], 'v'));
    });
    box.appendChild(facts);

    if (se.settings.stack_sizes) box.appendChild(stackGroup(se));
    if ('durability_enabled' in se.settings) box.appendChild(durabilityGroup(se));
    if ('new_player_gifts' in se.settings) box.appendChild(giftsGroup(se));
    if ('weather_enabled' in se.settings) box.appendChild(weatherGroup(se));
    const world = el('div', null, 'world-settings');
    if (Array.isArray(se.settings.seasonal_decorations)) world.appendChild(seasonGroup(se));
    if (se.settings.minimap_buttons) world.appendChild(minimapGroup(se));
    if (world.childNodes.length) box.appendChild(world);

    const rules = el('div', null, 'settings-group');
    rules.appendChild(el('h2', 'Rules'));
    rules.appendChild(el('p', se.persistent
      ? 'A change takes effect at once and is kept across a server restart.'
      : 'A change takes effect at once, and lasts until the server restarts: it has no state file to keep changes in.', 'dim'));
    const changed = se.overrides || [];
    const fields = Object.keys(se.settings).filter((name) => [
      'control_enabled_routes', 'control_disabled_routes', 'rules',
      'weather_enabled', 'seasonal_decorations', 'minimap_buttons', 'stack_sizes', 'durability_enabled', ...GIFTS,
    ].indexOf(name) < 0).map((name) => ({ name: name, value: se.settings[name], changed: changed.indexOf(name) >= 0 }));
    rules.appendChild(grid('server-rules', [
      { label: 'Rule', get: (r) => ruleLabel(r.name), title: (r) => r.name },
      { label: 'Now', show: (r) => ruleValue(r.name, r.value), cls: 'mono' },
      { label: '', show: (r) => (r.changed ? el('span', 'changed here', 'tag warn') : '') },
    ], fields, {
      acts: role === 'admin' ? (r, td) => {
        if (r.changed) {
          td.appendChild(button('Reset', () => confirmThen(
            'Put ' + ruleLabel(r.name).toLowerCase() + ' back?',
            'It goes back to what the server was started with.', 'Reset',
            async () => { const body = {}; body[r.name] = null; await api('/server/settings', { method: 'PATCH', body: body }); toast('Reset.'); }
          ), 'small'));
        }
        td.appendChild(button('Change', () => ruleDialog(r), 'small'));
      } : null,
    }));
    box.appendChild(rules);
    if ('rules' in se.settings) box.appendChild(placeRules(se.settings.rules || [], changed.indexOf('rules') >= 0));

    const groups = state.groups || {};
    if (Object.keys(groups).length) {
      const enabled = (se.settings.control_enabled_routes || []).slice();
      const disabled = (se.settings.control_disabled_routes || []).slice();
      const reach = el('div', null, 'settings-group');
      reach.appendChild(el('h2', 'What the panel may do in the game'));
      reach.appendChild(el('p', 'The game server decides which of its routes answer. Those that destroy (taking items and gold, expelling, disbanding) are off until turned on here.', 'dim'));
      const rows = Object.keys(GROUPS).filter((k) => groups[k]).map((k) => ({ key: k, g: groups[k] }));
      reach.appendChild(grid('server-groups', [
        { label: 'What', get: (r) => GROUPS[r.key][0], title: (r) => r.key },
        { label: 'State', get: (r) => r.g.state, show: (r) => el('span', GROUP_STATES[r.g.state] || r.g.state, 'tag ' + (r.g.on ? 'good' : r.g.state === 'unavailable' ? 'bad' : 'dim')) },
        { label: '', show: (r) => GROUPS[r.key][1], cls: 'dim wrap' },
      ], rows, {
        acts: role === 'admin' ? (r, td) => {
          if (r.g.state === 'unavailable') return;
          const save = async (body, what) => {
            await api('/server/settings', { method: 'PATCH', body: body });
            state.capsAt = 0;
            toast(what);
          };
          if (r.g.on) {
            td.appendChild(button('Turn off', () => confirmThen('Turn off ' + GROUPS[r.key][0].toLowerCase() + '?', 'The game server refuses it until it is turned on again; the panel hides it.', 'Turn off',
              () => (r.g.default === 'off'
                ? save({ control_enabled_routes: enabled.filter((x) => x !== r.key) }, 'Turned off.')
                : save({ control_disabled_routes: disabled.concat([r.key]) }, 'Turned off.'))), 'small'));
          } else {
            td.appendChild(button('Turn on', () => confirmThen('Turn on ' + GROUPS[r.key][0].toLowerCase() + '?', r.g.default === 'off' ? 'This can destroy what players own. Every use is in the audit trail.' : '', 'Turn on',
              () => {
                const body = {};
                if (disabled.indexOf(r.key) >= 0) body.control_disabled_routes = disabled.filter((x) => x !== r.key);
                if (r.g.default === 'off' && enabled.indexOf(r.key) < 0) body.control_enabled_routes = enabled.concat([r.key]);
                return save(body, 'Turned on.');
              }), r.g.default === 'off' ? 'small danger' : 'small'));
          }
        } : null,
      }));
      box.appendChild(reach);
    }

    const notices = el('div', null, 'settings-group');
    notices.appendChild(el('h2', 'Scheduled notices'));
    notices.appendChild(grid('server-schedule', [
      { label: 'Text', get: (r) => r.text, cls: 'wrap' },
      { label: 'Every', get: (r) => r.every_minutes, show: (r) => span(r.every_minutes * 60) },
      { label: 'Next', show: (r) => (r.next ? until(isoUnix(r.next)) : 'ended'), title: (r) => stamp(isoUnix(r.next)) },
    ], sc.schedule || [], {
      none: 'No notice is scheduled.',
      acts: role === 'admin' ? (r, td) => {
        td.appendChild(button('Remove', () => confirmThen(
          'Remove this notice?', r.text, 'Remove',
          async () => { await api('/server/notices/schedule/' + r.id, { method: 'DELETE' }); toast('Removed.'); }
        ), 'small'));
      } : null,
    }));
    box.appendChild(notices);

    const held = el('div', null, 'settings-group');
    held.appendChild(el('h2', 'Bans and mutes in the game'));
    held.appendChild(el('p', 'These are the game server’s own: they hold whichever way a player connects, and the player is told. The Bans page lists the filter’s.', 'dim'));
    const rows = (bans.accounts || []).map((p) => ({
      who: p.account, kind: PUNISHMENTS[p.type] || p.type, type: p.type, reason: p.reason, by: p.executor, end: p.end, target: { account: p.account },
    })).concat((bans.devices || []).map((d) => ({
      who: 'PC ' + d.device + (d.character ? ' (' + d.character + ')' : ''), kind: 'PC ban', type: 'device', reason: d.reason, by: d.executor, end: d.end, target: { device: d.device },
    })));
    held.appendChild(grid('server-bans', [
      { label: 'Who', get: (r) => r.who },
      { label: 'What', get: (r) => r.kind },
      { label: 'Reason', get: (r) => r.reason || '', cls: 'wrap' },
      { label: 'By', get: (r) => (r.by || '').replace(/^control:/, '') },
      { label: 'Ends', get: (r) => (r.end ? isoUnix(r.end) : Number.MAX_SAFE_INTEGER), show: (r) => until(isoUnix(r.end)), title: (r) => stamp(isoUnix(r.end)) },
    ], rows, {
      none: 'Nobody is banned or muted in the game.',
      acts: role === 'admin' ? (r, td) => {
        const undo = r.type === 'chat' ? 'unmute' : (r.type === 'login' || r.type === 'device') ? 'unban' : null;
        if (!undo) return;
        td.appendChild(button('Lift', () => confirmThen(
          'Lift the ' + r.kind + ' on ' + r.who + '?', '', 'Lift',
          async () => { const got = await api('/server/' + undo, { method: 'POST', body: r.target }); toast(got.message || 'Lifted.'); }
        ), 'small'));
      } : null,
    }));
    box.appendChild(held);
    fill('server', box);
  },

  async activity() {
    if (!state.paused) {
      const got = state.lastSeq
        ? await api('/events?after=' + state.lastSeq + '&limit=1000')
        : await api('/events?limit=600');
      if (got.events.length) {
        state.events = state.events.concat(got.events).slice(-2000);
        state.lastSeq = state.events[state.events.length - 1].seq;
      }
    }
    const needle = $('activity-filter').value.trim();
    let i = state.events.length;
    showFeed('activity', needle + JSON.stringify(state.kinds), () => {
      while (i > 0) {
        i -= 1;
        const line = describe(state.events[i]);
        if (state.kinds[line.kind] && matches(needle, [line.text])) return line.node;
      }
      return null;
    }, 'Nothing matches.');
  },

  async gamelog() {
    const query = gamelogQuery();
    const fresh = state.log && state.log.query === query;
    // A search is read again every half minute while only its first page is
    // shown, so what just happened comes in; a page further back stays put.
    if (fresh && (state.log.pages > 1 || nowUnix() - state.log.at < 30)) return;
    const got = await api('/gamelog?' + query);
    state.log = { query: query, events: got.events, next: got.next, days: got.days, pages: 1, at: nowUnix() };
    showGamelog();
  },

  async audit() {
    const got = await cachedApi('/audit?limit=1000');
    const needle = $('audit-filter').value.trim();
    const days = el('div');
    let day = '';
    let feed = null;
    const lines = got.audit.map((a) => ({ a: a, line: describe(Object.assign({}, a.event, { unix: a.unix })) }))
      .filter((x) => matches(needle, [x.a.by, x.line.text])).reverse();
    const p = pageOf('audit', needle);
    p.page = Math.min(p.page, lastPage(lines.length));
    const shown = lines.slice(p.page * pageSize, (p.page + 1) * pageSize);
    shown.forEach(({ a, line }) => {
      const date = new Date(a.unix * 1000).toLocaleDateString(undefined, { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' });
      if (date !== day) {
        day = date;
        days.appendChild(el('h2', date));
        feed = el('div', null, 'feed');
        days.appendChild(feed);
      }
      feed.appendChild(line.node);
    });
    days.dataset.grid = 'audit';
    const turn = pager('audit', shown.length, lines.length);
    if (turn) {
      const foot = el('div', null, 'table-foot');
      foot.appendChild(turn);
      days.appendChild(foot);
    }
    $('audit-count').textContent = num(lines.length) + ' of ' + num(got.audit.length);
    if (!lines.length) days.appendChild(el('p', got.audit.length ? 'Nothing matches.' : 'No operator has done anything yet.', 'none'));
    fill('audit', days);
  },

  async automations() {
    const got = await api('/automations');
    const admin = role === 'admin';
    fill('automations', grid('automations', [
      {
        label: 'Name', get: (r) => r.rule.name,
        show: (r) => {
          const cell = el('span', r.rule.name);
          if (!r.rule.enabled) { cell.appendChild(document.createTextNode(' ')); cell.appendChild(el('span', 'paused', 'tag dim')); }
          return cell;
        },
      },
      { label: 'When', show: (r) => whenText(r.rule), cls: 'wrap' },
      { label: 'Then', show: (r) => r.rule.then.map(actionText).join('; '), cls: 'wrap' },
      { label: 'Fired', get: (r) => r.fired, cls: 'num', show: (r) => num(r.fired) },
      { label: 'Last', get: (r) => -(r.last_fired_unix || 0), show: (r) => (r.last_fired_unix ? ago(r.last_fired_unix) : el('span', 'never', 'dim')), title: (r) => stamp(r.last_fired_unix) },
    ], got.automations, {
      none: 'No automations yet.' + (admin ? ' Press New automation to start from a recipe.' : ''),
      acts: admin ? (r, td) => {
        td.appendChild(button(r.rule.enabled ? 'Pause' : 'Resume', () => attempt(async () => {
          const rule = Object.assign({}, r.rule, { enabled: !r.rule.enabled });
          await api('/automations/' + r.id, { method: 'PUT', body: rule });
          toast(r.rule.name + (rule.enabled ? ' is on again.' : ' is paused.'));
        }), 'small'));
        if (r.rule.then.length <= 2) td.appendChild(button('Change', () => automationDialog(r), 'small'));
        td.appendChild(button('Remove', () => confirmThen(
          'Remove ' + r.rule.name + '?', 'What it already did stays done.', 'Remove',
          async () => { await api('/automations/' + r.id, { method: 'DELETE' }); toast('Removed.'); }
        ), 'small'));
      } : null,
    }));
  },

  async chatgames() {
    const got = await api('/chatgames');
    state.chatgames = got.games;
    const admin = role === 'admin';
    const box = el('div');
    const p = got.playing;
    if (p) {
      const now = el('div', null, 'playing');
      const head = el('div', null, 'player-head');
      head.appendChild(el('h2', p.name));
      head.appendChild(el('span', p.over ? 'over' : p.pause ? 'between rounds' : 'playing', 'tag ' + (p.over ? 'dim' : 'good')));
      if (admin && !p.over) {
        const acts = el('span', null, 'acts');
        acts.appendChild(button('End now', () => confirmThen('End ' + p.name + ' now?', 'Nobody more wins. What was won is given already.', 'End it',
          async () => { await api('/chatgames/stop', { method: 'POST' }); toast(p.name + ' was ended.'); })));
        head.appendChild(acts);
      }
      now.appendChild(head);
      const f = factList();
      f.add('Started', ago(p.started_unix) + ' by ' + p.by.replace(/^schedule: /, 'the plan '));
      if (p.kind === 'lottery') {
        f.add('To enter', el('span', p.asked, 'mono'));
        f.add('Entered', num(p.entrants));
      } else {
        f.add('Round', p.round + ' of ' + p.rounds);
        if (p.asked && !p.over) f.add(p.kind === 'trivia' ? 'Asked' : 'Guess', p.asked);
        if (p.answer && !p.over) {
          const secret = el('span', p.answer, 'mono');
          secret.title = 'Only operators see this.';
          f.add('Answer', secret);
        }
      }
      if (!p.over) f.add(p.pause ? 'Next round' : p.kind === 'lottery' ? 'Draw' : 'Round ends', until(p.ends_unix));
      f.add('Winners', p.winners.length ? p.winners.map((w) => w.character + (w.round ? ' (round ' + w.round + ')' : '')).join(', ') : el('span', 'none yet', 'dim'));
      now.appendChild(f.box);
      box.appendChild(titled(p.over ? 'Last game' : 'Now playing', now));
    }
    box.appendChild(titled('Games', grid('chatgames', [
      { label: 'Name', get: (r) => r.game.name, show: (r) => r.game.name },
      { label: 'What', show: (r) => gameWhat(r.game), cls: 'wrap' },
      { label: 'Prize', show: (r) => prizeText(r.game.prize) },
      { label: 'Made by', get: (r) => r.by, show: (r) => r.by },
    ], got.games, {
      none: 'No games yet.' + (admin ? ' Make one with the buttons above.' : ''),
      acts: admin ? (r, td) => {
        if (got.control) {
          td.appendChild(button('Start', () => confirmThen('Start ' + r.game.name + ' now?', 'Everyone in the world is told by notice.', 'Start',
            async () => { await api('/chatgames/' + r.id + '/start', { method: 'POST' }); toast(r.game.name + ' has started.'); }), 'small primary'));
          td.appendChild(button('Plan\u2026', () => planDialog('chat_game', r.id), 'small'));
        }
        td.appendChild(button('Change', () => chatGameDialog(r.game.game.kind, r), 'small'));
        td.appendChild(button('Remove', () => confirmThen('Remove ' + r.game.name + '?', 'A plan that starts it will fail when its time comes.', 'Remove',
          async () => { await api('/chatgames/' + r.id, { method: 'DELETE' }); toast('Removed.'); }), 'small'));
      } : null,
    })));
    if (!got.control) box.appendChild(el('p', 'Chat games are played through the game server\u2019s control API: set up [control] to start one.', 'none'));
    fill('chatgames', box);
  },

  async schedule() {
    const got = await api('/schedule');
    if (got.schedule.some((e) => e.plan.action.kind === 'chat_game')) {
      state.chatgames = (await cachedApi('/chatgames', 30000)).games;
    }
    const box = el('div');
    const skew = got.now_unix - nowUnix();
    if (Math.abs(skew) > 60) {
      box.appendChild(el('p', 'This computer\u2019s clock and the filter\u2019s differ by ' + span(Math.abs(skew)) + '. Plans run by the filter\u2019s clock.', 'dim'));
    }
    if (!got.control) {
      box.appendChild(el('p', 'Rate events and notices go through the game server\u2019s control API, which is not set up ([control]): only maintenance can be planned.', 'dim'));
    }
    box.appendChild(grid('schedule', [
      { label: 'Name', get: (r) => r.plan.name, show: (r) => r.plan.name },
      { label: 'What', show: (r) => planWhat(r.plan), cls: 'wrap' },
      {
        label: 'When',
        get: (r) => (r.running ? 0 : r.next_unix || Number.MAX_SAFE_INTEGER),
        show: (r) => {
          if (r.running) return el('span', 'running, ends ' + until(r.running.ends_unix), 'tag warn');
          if (r.next_unix) return stamp(r.next_unix) + ' (' + until(r.next_unix) + ')';
          return el('span', 'done', 'dim');
        },
      },
      { label: 'Lasts', show: (r) => (r.plan.duration_secs ? span(r.plan.duration_secs) : '') },
      { label: 'Repeats', show: (r) => planRepeat(r.plan.every_days) },
      { label: 'Planned by', get: (r) => r.by, show: (r) => r.by },
    ], got.schedule, {
      sort: { i: 2, down: false },
      none: 'Nothing is planned.',
      acts: role === 'admin' ? (r, td) => {
        if (r.running) {
          td.appendChild(button('Stop now', () => confirmThen(
            'Stop ' + r.plan.name + ' now?',
            'What it changed is put back now.' + (r.plan.every_days ? ' It still comes round again.' : ''), 'Stop',
            async () => { await api('/schedule/' + r.id + '/stop', { method: 'POST' }); toast('Stopped.'); }
          ), 'small'));
        }
        td.appendChild(button('Remove', () => confirmThen(
          'Remove ' + r.plan.name + '?',
          r.running ? 'It is running: what it changed is put back first.' : 'It will not run again.', 'Remove',
          async () => { await api('/schedule/' + r.id, { method: 'DELETE' }); toast('Removed.'); }
        ), 'small'));
      } : null,
    }));
    fill('schedule', box);
  },

  async traffic() {
    await loadNames();

    const got = await api('/opcodes');
    const needle = $('traffic-filter').value.trim();
    const only = $('traffic-refused').checked;
    const rows = got.opcodes.filter((r) => (!only || r.refused > 0)
      && matches(needle, [r.hex, state.names[r.opcode]]));
    fill('traffic', grid('traffic', [
      { label: 'Opcode', get: (r) => r.opcode, show: (r) => r.hex, cls: 'mono' },
      { label: 'Name', get: (r) => state.names[r.opcode] || '', show: (r) => state.names[r.opcode] || el('span', 'not named', 'dim') },
      { label: 'From players', get: (r) => r.from_client, show: (r) => num(r.from_client), cls: 'num' },
      { label: 'From the server', get: (r) => r.from_server, show: (r) => num(r.from_server), cls: 'num' },
      {
        label: 'Refused', get: (r) => r.refused, cls: 'num',
        show: (r) => (r.refused ? el('span', num(r.refused), 'bad') : '0'),
      },
    ], rows, { none: 'No messages yet.' }));
  },

  async packs() {
    const got = await api('/packs');
    fill('packs', grid('packs', [
      { label: 'Layer', get: (r) => got.packs.indexOf(r) + 1, cls: 'num' },
      { label: 'File', get: (r) => r.name },
      { label: 'Size', get: (r) => r.size, show: (r) => bytes(r.size), cls: 'num' },
      { label: 'SHA-256', get: (r) => r.sha256, cls: 'mono wrap' },
    ], got.packs, { none: 'No packs. Add a [packs] table to the configuration to give clients your own assets.' }));
  },

  async settings() {
    const got = await api('/config');
    const box = el('div');
    const editable = got.editable || [];
    const lookup = (name) => name.split('.').reduce((v, k) => (v === null || v === undefined ? undefined : v[k]), got.config);
    SETTINGS.forEach((section) => {
      const rows = section.items
        .filter((item) => editable.indexOf(item.name) >= 0 || (item.kind === 'trio' && editable.indexOf(item.name + '.limit') >= 0))
        .map((item) => Object.assign({ value: lookup(item.name) }, item));
      if (!rows.length) return;
      const group = el('div', null, 'settings-group editable');
      group.appendChild(el('h2', section.title));
      if (section.text) group.appendChild(el('p', section.text, 'dim'));
      group.appendChild(grid('', [
        { label: 'Setting', show: (r) => r.label, title: (r) => r.name },
        { label: 'Now', show: (r) => settingValue(r), cls: 'wrap' },
      ], rows, {
        acts: role === 'admin' ? (r, td) => td.appendChild(button('Change', () => settingDialog(r), 'small')) : null,
      }));
      box.appendChild(group);
    });
    if (box.firstChild) {
      const rest = el('div', null, 'settings-group');
      rest.appendChild(el('h2', 'The whole file, as it is in force'));
      rest.appendChild(el('p', 'Everything else is changed in the file itself: who may reach the filter and this panel, files and folders, the game server’s link, alerts.', 'dim'));
      box.appendChild(rest);
    }
    Object.keys(got.config).forEach((name) => {
      const value = got.config[name];
      if (value === null || value === undefined) return;
      const group = el('div', null, 'settings-group');
      group.appendChild(el('h2', '[' + name + ']'));
      group.appendChild(setting(value));
      box.appendChild(group);
    });
    clear($('settings')).appendChild(box);
  },
};

// The settings the panel changes, in the order an operator thinks of them.
// kind: n (a number), n0 (0 is no limit), opt (a number, or empty for the
// default), yes, rate, list, choice, trio (limit, window, ban: a rule that is
// off when it is not there).
const SETTINGS = [
  { title: 'Who gets in', items: [
    { name: 'gate.max_connections', label: 'Connections open at once', kind: 'n' },
    { name: 'gate.max_per_ip', label: 'Connections from one address', kind: 'n0' },
    { name: 'gate.shared', label: 'Shared addresses (net cafes, schools)', kind: 'list', hint: 'One address or range a line. Each is held to the shared limits below instead of the usual ones; a range is still counted address by address.' },
    { name: 'gate.shared_max_per_ip', label: 'Connections from one shared address', kind: 'n0' },
    { name: 'gate.connect_rate', label: 'How fast one address may connect', kind: 'rate', unit: 'connections' },
    { name: 'gate.allow', label: 'Addresses the limits and bans never apply to', kind: 'list', hint: 'One address or range a line, like 203.0.113.10 or 198.51.100.0/24.' },
    { name: 'gate.deny', label: 'Addresses never let in', kind: 'list', hint: 'One address or range a line.' },
  ] },
  { title: 'Every connection', items: [
    { name: 'session.frames', label: 'Messages a connection may send', kind: 'rate', unit: 'messages' },
    { name: 'session.bytes', label: 'Bytes a connection may send', kind: 'rate', unit: 'bytes' },
    { name: 'session.on_rate', label: 'A message past those limits', kind: 'choice', choices: [['drop', 'is dropped'], ['disconnect', 'ends the connection']] },
    { name: 'session.unlisted', label: 'A message with no rule of its own', kind: 'choice', choices: [['forward', 'is sent on'], ['drop', 'is dropped'], ['disconnect', 'ends the connection']] },
    { name: 'session.max_payload', label: 'Largest message, in bytes', kind: 'opt', none: 'the most a message can carry' },
    { name: 'session.pre_login_max_frames', label: 'Messages allowed before login', kind: 'opt', none: 'no limit' },
    { name: 'session.pre_login_timeout_secs', label: 'Seconds to log in', kind: 'opt', none: 'no limit' },
    { name: 'session.idle_timeout_secs', label: 'Seconds a connection may stay silent', kind: 'opt', none: 'no limit' },
    { name: 'session.strict_login', label: 'End a connection whose login cannot be read', kind: 'yes' },
  ] },
  { title: 'Strikes', text: 'Each refused message is a strike. Enough of them in a short time ends the connection and can ban the address, or only the account when others play from the same address.', items: [
    { name: 'strikes', label: 'Strikes', kind: 'trio', words: ['strikes', 'end the connection'] },
  ] },
  { title: 'Accounts', items: [
    { name: 'accounts.max_sessions', label: 'Logins of one account at once', kind: 'n0' },
    { name: 'accounts.max_per_ip', label: 'Accounts logged in from one address', kind: 'n0' },
    { name: 'accounts.shared_max_per_ip', label: 'Accounts logged in from one shared address', kind: 'n0' },
    { name: 'accounts.login_failures', label: 'Wrong passwords', kind: 'trio', words: ['wrong passwords', 'ban the address'] },
    { name: 'accounts.maintenance_accounts', label: 'Accounts that log in during maintenance', kind: 'list', hint: 'One account a line.' },
  ] },
  { title: 'Chat', items: [
    { name: 'chat.log', label: 'Keep public chat for the Chat page', kind: 'yes' },
    { name: 'chat.log_private', label: 'Keep whispers, party and guild chat too', kind: 'yes' },
    { name: 'chat.blocked_words', label: 'Words a line may not contain', kind: 'list', hint: 'One word or phrase a line. A line with one is dropped.' },
    { name: 'chat.max_chars', label: 'Longest line, in characters', kind: 'n0' },
    { name: 'chat.repeat', label: 'The same line, over and over', kind: 'trio', plain: true, words: ['times', 'then the line is dropped'] },
    { name: 'chat.block_links', label: 'Drop lines with a web address', kind: 'yes' },
    { name: 'chat.allowed_links', label: 'Sites that may be named all the same', kind: 'list', hint: 'One site a line, like example.org. It covers what is under it too. No http://, no path.' },
  ] },
  { title: 'GM console', items: [
    { name: 'gm.log', label: 'Note every GM command in Activity', kind: 'yes' },
    { name: 'gm.accounts', label: 'The only accounts that may send GM commands', kind: 'list', hint: 'One account a line. Empty: the game server alone decides.' },
    { name: 'gm.blocked_commands', label: 'Commands nobody may send', kind: 'list', hint: 'One command a line, with or without the slash.' },
  ] },
  { title: 'Silk per hour', text: 'Paid through the game server ([control]) to accounts with a character in the game, every so many minutes in a row. Leaving starts the count again, and so does a restart of the filter.', items: [
    { name: 'silk_per_hour.amount', label: 'Silk each time', kind: 'n0', none: 'off' },
    { name: 'silk_per_hour.balance', label: 'Paid as', kind: 'choice', choices: [['silk', 'silk'], ['gift', 'gift silk'], ['point', 'silk points']] },
    { name: 'silk_per_hour.every_minutes', label: 'Minutes in the game for each payment', kind: 'n' },
    { name: 'silk_per_hour.min_level', label: 'Lowest level that earns', kind: 'n0', none: 'any' },
    { name: 'silk_per_hour.one_per', label: 'Several accounts on one PC or address', kind: 'choice', choices: [['device', 'only one earns per PC'], ['address', 'only one earns per address'], ['account', 'each account earns']] },
    { name: 'silk_per_hour.bots', label: 'Characters running a declared bot earn too', kind: 'yes' },
  ] },
];

function settingValue(r) {
  const v = r.value;
  const none = (text) => el('span', text, 'dim');
  switch (r.kind) {
    case 'yes': return v ? 'yes' : 'no';
    case 'n': return num(v);
    case 'n0': return v ? num(v) : none(r.none || 'no limit');
    case 'opt': return v === null || v === undefined ? none(r.none) : num(v);
    case 'rate':
      return v ? num(v.burst) + ' at once, then ' + v.per_second + ' a second' : none('no limit');
    case 'list':
      return v && v.length ? v.join(', ') : none('none');
    case 'choice': {
      const picked = r.choices.filter((c) => c[0] === v)[0] || r.choices[0];
      return picked[1];
    }
    case 'trio':
      if (!v) return none('off');
      if (r.plain) return num(v.limit) + ' ' + r.words[0] + ' in ' + span(v.window_secs) + ', ' + r.words[1];
      return num(v.limit) + ' ' + r.words[0] + ' in ' + span(v.window_secs) + ' ' + r.words[1]
        + (v.ban_secs ? ' for ' + span(v.ban_secs) : r.name === 'strikes' ? ', with no ban' : ' (no ban: only counted)');
    default: return String(v);
  }
}

function settingDialog(r) {
  const whole = (text, what) => {
    const n = Number(text);
    if (text === '' || !Number.isInteger(n) || n < 0) throw new Error(what + ' must be a whole number.');
    return n;
  };
  const send = async (set, unset) => {
    const body = {};
    if (set) body.set = set;
    if (unset) body.unset = unset;
    const done = await api('/config', { method: 'PATCH', body: body });
    toast(r.label + ' changed.' + (done.warnings.length ? ' ' + done.warnings.join(' ') : ''));
  };
  const one = (value) => { const set = {}; set[r.name] = value; return set; };
  const v = r.value;
  let fields;
  let run;
  switch (r.kind) {
    case 'yes':
      fields = [{ name: 'value', label: r.label, value: v ? 'true' : 'false', options: [['true', 'Yes'], ['false', 'No']] }];
      run = (f) => send(one(f.value === 'true'));
      break;
    case 'n':
    case 'n0':
      fields = [{ name: 'value', label: r.label, value: String(v || 0), hint: r.kind === 'n0' ? '0 for ' + (r.none || 'no limit') + '.' : '' }];
      run = (f) => send(one(whole(f.value, 'It')));
      break;
    case 'opt':
      fields = [{ name: 'value', label: r.label, value: v === null || v === undefined ? '' : String(v), hint: 'Empty for ' + r.none + '.' }];
      run = (f) => (f.value === '' ? send(null, [r.name]) : send(one(whole(f.value, 'It'))));
      break;
    case 'choice':
      fields = [{ name: 'value', label: r.label, value: v || r.choices[0][0], options: r.choices }];
      run = (f) => send(one(f.value));
      break;
    case 'list':
      fields = [{ name: 'value', label: r.label, value: (v || []).join('\n'), lines: 8, hint: r.hint }];
      run = (f) => send(one(f.value.split('\n').map((line) => line.trim()).filter((line) => line)));
      break;
    case 'rate':
      fields = [
        { name: 'on', label: r.label, value: v ? 'on' : 'off', options: [['on', 'Limited'], ['off', 'No limit']] },
        { name: 'burst', label: 'At once', value: v ? String(v.burst) : '', showIf: (f) => f.on === 'on', hint: 'How many ' + r.unit + ' in one go before the limit bites.' },
        { name: 'per', label: 'Then, each second', value: v ? String(v.per_second) : '', showIf: (f) => f.on === 'on', hint: 'May be a fraction: 0.2 is one every five seconds.' },
      ];
      run = (f) => {
        if (f.on === 'off') return send(null, [r.name]);
        const per = Number(f.per);
        if (f.per === '' || Number.isNaN(per) || per <= 0) throw new Error('Each second must be a number above 0.');
        return send(one({ burst: whole(f.burst, 'At once'), per_second: per }));
      };
      break;
    case 'trio': {
      const ban = r.name === 'strikes' ? 'Then ban for, in seconds' : 'Ban the address for, in seconds';
      fields = [
        { name: 'on', label: r.label, value: v ? 'on' : 'off', options: [['on', 'On'], ['off', 'Off']] },
        { name: 'limit', label: 'How many', value: v ? String(v.limit) : '', showIf: (f) => f.on === 'on' },
        { name: 'window', label: 'Within, in seconds', value: v ? String(v.window_secs) : '', showIf: (f) => f.on === 'on' },
        { name: 'ban', label: ban, value: v ? String(v.ban_secs || 0) : '0', showIf: (f) => f.on === 'on', hint: '0 for no ban.' },
      ];
      if (r.plain) fields.pop();
      run = (f) => {
        if (f.on === 'off') return send(null, [r.name]);
        if (r.plain) return send(one({ limit: whole(f.limit, 'How many'), window_secs: whole(f.window, 'Within') }));
        const rule = { limit: whole(f.limit, 'How many'), window_secs: whole(f.window, 'Within'), ban_secs: whole(f.ban, 'The ban') };
        if (r.name !== 'strikes') return send(one(rule));
        return send({ 'strikes.limit': rule.limit, 'strikes.window_secs': rule.window_secs, 'strikes.ban_secs': rule.ban_secs });
      };
      break;
    }
    default:
      return;
  }
  ask({
    title: 'Change a setting',
    text: 'It is written to the configuration file and applies at once. The file as it was is kept beside it as a .bak.',
    ok: 'Change',
    fields: fields,
    run: run,
  });
}

const KNOWN = {
  0x0001: 'login (older clients)',
  0x0002: 'login result (older clients)',
  0x6102: 'login',
  0xA102: 'login result',
  0x000B: 'device id',
  0x00A5: 'chat',
  0x00A8: 'global chat',
  0x00F1: 'GM command',
  0x7001: 'enter world',
  0x7034: 'item operation',
  0x70B1: 'stall open',
  0xB001: 'enter world result',
  0x7007: 'character list request',
  0xB007: 'character list',
};

function scalar(v) {
  if (typeof v === 'boolean') return v ? 'yes' : 'no';
  if (Array.isArray(v)) return v.length ? v.map(scalar).join(', ') : '(none)';
  if (v !== null && typeof v === 'object') {
    return Object.keys(v).map((k) => k.replace(/_/g, ' ') + ' ' + scalar(v[k])).join(', ');
  }
  return v === null || v === undefined || v === '' ? '(not set)' : String(v);
}

function isPlain(v) {
  return v !== null && typeof v === 'object' && !Array.isArray(v);
}

function setting(value) {
  if (Array.isArray(value)) {
    if (!value.length) return el('p', '(none)', 'none');
    if (!value.every(isPlain)) return el('p', scalar(value), 'mono');
    const keys = [];
    value.forEach((row) => Object.keys(row).forEach((k) => { if (keys.indexOf(k) < 0) keys.push(k); }));
    return grid('', keys.map((k) => ({
      label: k.replace(/_/g, ' '),
      show: (r) => (k === 'opcode' && typeof r[k] === 'number' ? hex(r[k]) : r[k] === undefined || r[k] === null ? '' : scalar(r[k])),
      cls: 'mono',
    })), value);
  }
  if (!isPlain(value)) return el('p', scalar(value), 'mono');
  const wrap = el('div');
  const kv = el('div', null, 'kv');
  const later = [];
  Object.keys(value).forEach((k) => {
    const v = value[k];
    const big = (Array.isArray(v) && v.length && v.every(isPlain))
      || (isPlain(v) && Object.keys(v).some((x) => v[x] !== null && typeof v[x] === 'object'));
    if (big) { later.push(k); return; }
    kv.appendChild(el('div', k.replace(/_/g, ' '), 'k'));
    kv.appendChild(el('div', scalar(v), 'v'));
  });
  if (kv.firstChild) wrap.appendChild(kv);
  later.forEach((k) => {
    const sub = el('div', null, 'settings-sub');
    sub.appendChild(el('h2', k.replace(/_/g, ' ')));
    sub.appendChild(setting(value[k]));
    wrap.appendChild(sub);
  });
  return wrap;
}

// ------------------------------------------------------------ chat games

const GAME_KINDS = { trivia: 'Trivia', number: 'Guess the number', lottery: 'Lottery' };

function prizeText(p) {
  if (!p || (!p.silk && !p.item)) return el('span', 'none', 'dim');
  return handoutWhat(p);
}

function gameWhat(g) {
  const k = g.game;
  if (k.kind === 'trivia') return 'Trivia: ' + k.rounds + ' of ' + k.questions.length + (k.questions.length === 1 ? ' question' : ' questions') + ', ' + g.seconds + ' s each';
  if (k.kind === 'number') return 'Guess a number from ' + num(k.min) + ' to ' + num(k.max) + ', ' + k.rounds + (k.rounds === 1 ? ' round' : ' rounds') + ' of ' + g.seconds + ' s';
  return 'Lottery: type \u201c' + k.word + '\u201d within ' + span(g.seconds) + ', ' + k.winners + (k.winners === 1 ? ' winner' : ' winners');
}

// Trivia questions as an operator types them: one a line,
// "Question? | answer | another answer".
function questionsText(qs) {
  return (qs || []).map((q) => q.q + ' | ' + q.a.join(' | ')).join('\n');
}

function readQuestions(text) {
  return text.split('\n').map((l) => l.trim()).filter((l) => l).map((l, i) => {
    const parts = l.split('|').map((x) => x.trim()).filter((x) => x);
    if (parts.length < 2) throw new Error('Line ' + (i + 1) + ': write the question, then | and its answer.');
    return { q: parts[0], a: parts.slice(1) };
  });
}

function chatGameDialog(kind, entry) {
  const g = entry ? entry.game : null;
  const k = g ? g.game : {};
  const prize = g ? g.prize || {} : {};
  const fields = [{ name: 'name', label: 'Name', required: true, max: 64, value: g ? g.name : { trivia: 'Trivia', number: 'Lucky number', lottery: 'Lottery' }[kind], hint: 'Players see it in the notices.' }];
  if (kind === 'trivia') {
    fields.push({ name: 'questions', label: 'Questions', lines: 8, value: questionsText(k.questions), hint: 'One a line: the question, then | and the answers taken, e.g. "The capital of the east? | Jangan". Case, spaces and punctuation do not matter.' });
    fields.push({ name: 'rounds', label: 'Questions asked', value: String(k.rounds || 3), hint: 'Drawn at random from the list, none twice.' });
  }
  if (kind === 'number') {
    fields.push({ name: 'min', label: 'From', value: String(k.min || 1) });
    fields.push({ name: 'max', label: 'To', value: String(k.max || 100) });
    fields.push({ name: 'rounds', label: 'Rounds', value: String(k.rounds || 1) });
  }
  if (kind === 'lottery') {
    fields.push({ name: 'word', label: 'What players type to enter', value: k.word || '!lottery', max: 32 });
    fields.push({ name: 'winners', label: 'Winners', value: String(k.winners || 1), hint: 'Each account and each PC (or address) enters once.' });
  }
  fields.push({ name: 'seconds', label: kind === 'lottery' ? 'Entries open, in seconds' : 'Each round, in seconds', value: String(g ? g.seconds : kind === 'lottery' ? 300 : 60), hint: '10 to 3600.' });
  fields.push({ name: 'staff', label: 'Staff', value: g && g.staff ? 'yes' : 'no', options: [['no', 'cannot win (the maintenance accounts)'], ['yes', 'can win too, to try it out']] });
  fields.push({ name: 'what', label: 'Prize', value: prize.item ? 'item' : prize.silk || !g ? 'silk' : 'none', options: [['silk', 'Silk'], ['item', 'An item'], ['none', 'Nothing, just for fun']] });
  fields.push({ name: 'amount', label: 'How much silk', value: String(prize.silk ? prize.silk.amount : 20), showIf: (v) => v.what === 'silk' });
  fields.push({ name: 'balance', label: 'Which', value: prize.silk ? prize.silk.balance || 'silk' : 'gift', options: Object.keys(SILK_KINDS).map((x) => [x, SILK_KINDS[x]]), showIf: (v) => v.what === 'silk' });
  fields.push({ name: 'item', label: 'Item (its id or code name)', max: 64, value: prize.item ? prize.item.item : '', showIf: (v) => v.what === 'item' });
  fields.push({ name: 'count', label: 'How many', value: String(prize.item ? prize.item.count : 1), showIf: (v) => v.what === 'item' });
  fields.push({ name: 'plus', label: 'Plus (equipment)', value: String(prize.item ? prize.item.plus : 0), showIf: (v) => v.what === 'item' });
  ask({
    title: (entry ? 'Change ' : 'New ') + GAME_KINDS[kind].toLowerCase(),
    text: {
      trivia: 'A question at a time, by notice. The first to type a right answer in the chat (everyone near, or all) wins the round.',
      number: 'A number is drawn each round. The first to type it in the chat wins.',
      lottery: 'Players type the word in the chat to enter. When entries close, the winners are drawn at random and told by notice.',
    }[kind],
    ok: entry ? 'Save' : 'Make it',
    fields: fields,
    run: async (v) => {
      const whole = (x, what) => {
        const n = Number(v[x]);
        if (!Number.isInteger(n)) throw new Error(what + ' must be a whole number.');
        return n;
      };
      const game = { name: v.name, seconds: whole('seconds', 'The time'), prize: {}, staff: v.staff === 'yes' };
      if (kind === 'trivia') game.game = { kind: 'trivia', questions: readQuestions(v.questions), rounds: whole('rounds', 'Questions asked') };
      if (kind === 'number') game.game = { kind: 'number', min: whole('min', 'From'), max: whole('max', 'To'), rounds: whole('rounds', 'Rounds') };
      if (kind === 'lottery') game.game = { kind: 'lottery', word: v.word, winners: whole('winners', 'Winners') };
      if (v.what === 'silk') game.prize.silk = { amount: whole('amount', 'How much'), balance: v.balance };
      if (v.what === 'item') {
        if (!v.item) throw new Error('Name the item.');
        game.prize.item = { item: v.item, count: Math.max(1, whole('count', 'How many')), plus: Math.max(0, whole('plus', 'Plus')) };
      }
      if (entry) await api('/chatgames/' + entry.id, { method: 'PUT', body: game });
      else await api('/chatgames', { method: 'POST', body: game });
      toast(game.name + (entry ? ' is saved.' : ' is ready to play.'));
    },
  });
}

// The game log's kinds, as its search takes them.
const LOG_KINDS = [
  ['', 'All'],
  ['exchange_done', 'Trades'],
  ['stall_sold', 'Stalls'],
  ['plus_reached', 'Plus'],
  ['level_up', 'Levels'],
  ['unique_spawned,unique_killed', 'Uniques'],
  ['pvp_kill', 'Kills'],
  ['silk_granted,item_granted,message_sent,handout,silk_per_hour', 'Gifts'],
  ['character_changed,item_taken,storage_changed,guild_changed,guild_member_kicked,guild_master_changed,guild_disbanded,union_changed', 'Changes'],
  ['gm_command', 'GM'],
  ['server', 'Refusals'],
  ['character_entered', 'Entered'],
  ['chat_game', 'Chat games'],
];

function gamelogQuery() {
  const p = new URLSearchParams();
  [['character', 'gamelog-character'], ['account', 'gamelog-account'], ['q', 'gamelog-q']].forEach((f) => {
    const v = $(f[1]).value.trim();
    if (v) p.set(f[0], v);
  });
  if (state.logKind) p.set('kind', state.logKind);
  const day = $('gamelog-day').value;
  if (day) {
    // To the end of that day, in this computer's time.
    const end = Date.parse(day + 'T23:59:59');
    if (!Number.isNaN(end)) p.set('to', String(Math.floor(end / 1000)));
  }
  return p.toString();
}

// The names an event carries under one of `keys`, wherever they are.
function namesIn(v, keys, out) {
  if (Array.isArray(v)) v.forEach((x) => namesIn(x, keys, out));
  else if (v && typeof v === 'object') {
    Object.keys(v).forEach((k) => {
      if (keys.indexOf(k) >= 0) {
        if (typeof v[k] === 'string') out.push(v[k]);
        else if (Array.isArray(v[k])) v[k].forEach((x) => { if (typeof x === 'string') out.push(x); });
      }
      namesIn(v[k], keys, out);
    });
  }
  return out;
}

function showGamelog() {
  const log = state.log;
  const box = el('div');
  let day = '';
  let feed = null;
  log.events.forEach((e) => {
    const date = new Date(e.unix * 1000).toLocaleDateString(undefined, { weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' });
    if (date !== day) {
      day = date;
      box.appendChild(el('h2', date));
      feed = el('div', null, 'feed');
      box.appendChild(feed);
    }
    feed.appendChild(describe(e).node);
  });
  if (!log.events.length) {
    box.appendChild(el('p', log.days ? 'Nothing in the game log matches.' : 'The game log is off: [log] game_days is 0.', 'none'));
  }
  if (log.next) {
    box.appendChild(button('Older', async () => {
      const more = await api('/gamelog?' + log.query + (log.query ? '&' : '') + 'before=' + encodeURIComponent(log.next));
      if (state.log !== log) return;
      log.events = log.events.concat(more.events);
      log.next = more.next;
      log.pages += 1;
      showGamelog();
    }, 'older'));
  }
  $('gamelog-count').textContent = num(log.events.length) + (log.next ? '+' : '') + (log.events.length === 1 ? ' event' : ' events');
  $('gamelog-note').textContent = log.days
    ? 'Trades, stall sales, plus, levels, uniques, kills, gifts, operators\u2019 changes, GM commands, the server\u2019s refusals and characters entering the world, kept ' + num(log.days) + ' days on the filter\u2019s disk (days are UTC). Newest first.'
    : '';
  fill('gamelog', box);
}

// The game log as shown, as a CSV file.
function gamelogCsv() {
  const log = state.log;
  if (!log || !log.events.length) { toast('There is nothing to download.', true); return; }
  const uniq = (list) => list.filter((x, i) => list.indexOf(x) === i).join(' ');
  const rows = [['time', 'type', 'kind', 'characters', 'accounts', 'what']];
  log.events.forEach((e) => {
    rows.push([new Date(e.unix * 1000).toISOString(), e.type, e.kind || '',
      uniq(namesIn(e, ['character', 'party'], [])), uniq(namesIn(e, ['account', 'username', 'accounts'], [])), describe(e).text]);
  });
  downloadCsv('game-log', rows);
}

// The game log, searched for one character or account.
function openGamelog(field, name) {
  ['character', 'account', 'q'].forEach((k) => { $('gamelog-' + k).value = k === field ? name : ''; });
  $('gamelog-day').value = '';
  state.logKind = '';
  document.querySelectorAll('#gamelog-kinds button').forEach((b) => b.classList.toggle('on', b.dataset.kind === ''));
  go('gamelog');
}

// One event as a line of the feed.
// The game server's facts of play and grants (TrueSRO round 921): the tag,
// its colour, and the Activity group.
const GAME_EVENTS = {
  unique_spawned: ['unique', 'dim', 'game'],
  unique_killed: ['unique', 'good', 'game'],
  pvp_kill: ['pvp', 'warn', 'game'],
  exchange_done: ['trade', 'dim', 'game'],
  stall_sold: ['stall', 'dim', 'game'],
  plus_reached: ['plus', 'good', 'game'],
  level_up: ['level', 'dim', 'game'],
  message_sent: ['message', 'dim', 'staff'],
  silk_granted: ['silk', 'warn', 'staff'],
  item_granted: ['item', 'warn', 'staff'],
  character_changed: ['change', 'warn', 'staff'],
  item_taken: ['take', 'bad', 'staff'],
  storage_changed: ['storage', 'warn', 'staff'],
  guild_changed: ['guild', 'warn', 'staff'],
  guild_member_kicked: ['guild', 'bad', 'staff'],
  guild_master_changed: ['guild', 'warn', 'staff'],
  guild_disbanded: ['guild', 'bad', 'staff'],
  union_changed: ['union', 'warn', 'staff'],
};
const PVP_KINDS = { free_pvp: 'free PvP', job: 'job', guild_war: 'guild war', murder: 'murder' };

// A change's field in words, where the wire's name is not already plain.
const CHANGE_WORDS = {
  hwan_level: 'title',
  'pk.daily': 'murders today',
  'pk.total': 'murders in all',
  'pk.penalty': 'murder penalty',
  'pk.state': 'PvP state',
  'berserk.orbs': 'berserk orbs',
};

function changesText(changes) {
  // The buffs come as the skill ids running before and after: told by count.
  const value = (x) => (Array.isArray(x) ? (x.length ? x.length + ' running' : 'none')
    : x === '' || x === null || x === undefined ? 'none' : x);
  return (changes || []).map((c) => (CHANGE_WORDS[c.field] || String(c.field).replace(/_/g, ' ')) + ' ' + value(c.from) + ' \u2192 ' + value(c.to)).join(', ') || 'nothing';
}

function gameParts(e, who) {
  const p = (x) => who(x && x.character);
  const thing = (i) => (!i ? 'an item' : (i.count > 1 ? num(i.count) + ' × ' : '') + (i.code || 'item ' + i.id) + (i.plus ? ' +' + i.plus : ''));
  const mob = (m) => (m ? m.name || m.code : 'a unique');
  const where = e.zone ? ' in ' + zoneName(e.zone) : '';
  const by = (e.by || '').replace(/^(gm|control):/, '');
  switch (e.kind) {
    case 'unique_spawned':
      return [mob(e.monster) + ' appeared' + where + (e.code === 'gm' ? ' (spawned by a GM)' : '')];
    case 'unique_killed': {
      if (!e.killer) return [mob(e.monster) + ' died' + where + (e.code === 'gm' ? ' (killed by a GM)' : '')];
      const others = (e.party || []).filter((n) => n !== e.killer.character);
      return [p(e.killer), ' killed ' + mob(e.monster) + where + (others.length ? ' with ' + others.join(', ') : '')];
    }
    case 'pvp_kill':
      return [p(e.killer), ' killed ', p(e.victim), ' (' + (PVP_KINDS[e.code] || e.code) + ')' + where];
    case 'exchange_done': {
      const s = e.sides || [];
      const gave = (x) => [x.gold ? num(x.gold) + ' gold' : ''].concat((x.items || []).map(thing)).filter((v) => v).join(', ') || 'nothing';
      if (s.length !== 2) return ['An exchange was made'];
      return [p(s[0]), ' traded with ', p(s[1]), ': gave ' + gave(s[0]) + ', got ' + gave(s[1])];
    }
    case 'stall_sold':
      return [p(e.buyer), ' bought ' + thing(e.item) + ' from ', p(e.seller), ' for ' + num(e.price) + ' gold' + (e.code === 'stall_network' ? ' (stall network)' : '')];
    case 'plus_reached':
      return [who(e.character), ' reached ' + thing(e.item) + (e.item && e.item.adv_elixir ? ' (advanced elixir +' + e.item.adv_elixir + ')' : '')];
    case 'level_up':
      return [who(e.character), ' reached level ' + e.to + (e.to - e.from > 1 ? ' (from ' + e.from + ')' : '')];
    case 'message_sent':
      return [who(by), ' sent ', who(e.character || e.account), ' a message (' + (e.as || e.code) + ')'];
    case 'silk_granted':
      return [who(by), (e.changed < 0 ? ' took ' + num(-e.changed) + ' ' : ' gave ' + num(e.changed) + ' ') + (SILK_KINDS[e.code] || e.code) + (e.changed < 0 ? ' from ' : ' to '),
        who(e.account), ', now ' + num(e.balance) + (e.reason ? ': ' + e.reason : '')];
    case 'item_granted':
      return [who(by), ' gave ', who(e.character), ' ' + thing(e.item)];
    case 'character_changed':
      return [who(by), ' changed ', who(e.character), ': ' + changesText(e.changes) + (e.source === 'stored' ? ' (offline)' : '')];
    case 'item_taken':
      return [who(by), ' took ' + thing(e.item) + ' from ', who(e.character), '\u2019s ' + String(e.container || 'bag').replace(/_/g, ' ')];
    case 'storage_changed': {
      const whose = e.guild ? 'guild ' + e.guild.name : e.account;
      const what = e.item ? thing(e.item) : num(Math.abs(e.gold || 0)) + ' gold';
      return [who(by), (e.action === 'take' ? ' took ' + what + ' from ' : ' put ' + what + ' in '), who(whose), '\u2019s storage'];
    }
    case 'guild_changed':
      return [who(by), ' changed the guild ', who(e.guild && e.guild.name), ': ' + changesText(e.changes)];
    case 'guild_member_kicked':
      return [who(by), ' expelled ', who(e.character), ' from ', who(e.guild && e.guild.name)];
    case 'guild_master_changed':
      return [who(by), ' handed ', who(e.guild && e.guild.name), ' over: ' + changesText(e.changes)];
    case 'guild_disbanded':
      return [who(by), ' disbanded ', who(e.guild && e.guild.name)];
    case 'union_changed':
      return [who(by), (e.code === 'guild_removed' ? ' took ' : e.code === 'leader_changed' ? ' made ' : ' ended union #' + e.union_id + ' (')
        , who(e.guild && e.guild.name),
        e.code === 'guild_removed' ? ' out of union #' + e.union_id : e.code === 'leader_changed' ? ' lead union #' + e.union_id : ')'];
    default:
      return ['The game reported ' + e.kind.replace(/_/g, ' ')];
  }
}

function describe(e) {
  const who = (name) => ({ b: name || 'someone' });
  const from = (ip) => ({ m: ip });
  let kind = 'door';
  let tag = ['', 'dim'];
  let parts = [e.type];
  let bad = false;
  switch (e.type) {
    case 'session_opened':
      tag = ['open', 'dim'];
      parts = ['Connection #' + e.session + ' from ', from(e.ip)];
      break;
    case 'session_closed':
      tag = ['close', 'dim'];
      parts = ['Connection #' + e.session + ' from ', from(e.ip), ' ended after ' + span(e.seconds) + ': ' + reason(e.reason)];
      break;
    case 'rejected':
      tag = ['refused', 'warn'];
      parts = ['Turned away ', from(e.ip), ': ' + reason(e.reason)];
      break;
    case 'violation':
      kind = 'trouble'; tag = ['violation', 'bad']; bad = true;
      parts = [who(e.username || e.ip), ' sent ' + opcodeWords(e.opcode) + ': ' + reason(e.inspector || e.reason)
        + (e.action === 'disconnect' ? ', disconnected' : ', dropped')];
      break;
    case 'login':
      kind = 'login'; tag = ['login', 'good'];
      parts = [who(e.username), ' logged in from ', from(e.ip)];
      if (e.device) parts.push(', device ', { m: e.device });
      break;
    case 'login_failed':
      kind = 'login'; tag = ['wrong', 'warn'];
      parts = ['Wrong name or password for ', who(e.username), ' from ', from(e.ip)];
      break;
    case 'login_refused':
      kind = 'login'; tag = ['refused', 'warn'];
      parts = [who(e.username), ' was refused at login from ', from(e.ip), ': ' + reason(e.reason)];
      break;
    case 'character_entered':
      kind = 'login'; tag = ['enter', 'good'];
      parts = [who(e.character), ' entered the world' + (e.username ? ' (account ' + e.username + ')' : '') + ' from ', from(e.ip)];
      break;
    case 'bot_declared': {
      const what = BOT_KINDS[e.kind] || e.kind;
      const name = who(e.username || e.ip);
      kind = 'login';
      if (!e.on) {
        tag = ['bot', 'dim'];
        parts = [name, ' turned its bot off (' + what + ')'];
      } else if (e.verdict === 'accepted') {
        tag = ['bot', 'warn'];
        parts = [name, ' declared a bot (' + what + ') and the server accepted it'];
      } else {
        tag = ['bot', 'bad'];
        parts = [name, ' declared a bot (' + what + ') and the server refused it: ' + (BOT_VERDICTS[e.verdict] || e.verdict)];
      }
      break;
    }
    case 'chat_refused':
      kind = 'trouble'; tag = ['chat', 'warn'];
      parts = ['A ' + e.channel + ' chat line from ', who(e.character || e.username || e.ip), ' was dropped: ' + reason(e.reason)];
      break;
    case 'gm_command':
      kind = 'staff'; tag = ['gm', e.refused ? 'bad' : 'warn'];
      bad = !!e.refused;
      parts = [who(e.character || e.username), (e.username ? ' (account ' + e.username + ')' : '') + ' typed ', { m: e.line },
        e.refused ? ' – dropped: ' + reason(e.refused) : ''];
      break;
    case 'server': {
      const s = SERVER_EVENTS[e.kind] || ['staff', e.kind.replace(/_/g, ' '), 'dim', e.kind.replace(/_/g, ' ')];
      kind = s[0]; tag = [s[1], s[2]];
      const subject = e.character || e.account || (e.device ? 'PC ' + e.device : '') || e.ip;
      const by = (e.by || '').replace(/^(gm|control):/, '');
      const end = isoUnix(e.until);
      const punished = /^(muted|banned|trade_banned)$/.test(e.kind);
      const details = [];
      if (e.code && SERVER_PLAIN.indexOf(e.code) < 0) details.push(SERVER_CODES[e.code] || e.code.replace(/_/g, ' '));
      if (e.subject) details.push(e.subject + (e.subject_id ? ' (id ' + e.subject_id + ')' : ''));
      if (e.limit) details.push('the limit is ' + num(e.limit));
      if (e.rule) {
        const d = e.destination;
        const dest = d ? (d.world ? ' to the dungeon ' + d.world : d.zone ? ' to ' + zoneName(d.zone) : d.region ? ' to region ' + d.region : '') : '';
        details.push('rule ' + e.rule + (e.zone ? ', in ' + zoneName(e.zone) : e.region ? ', in region ' + e.region : '') + dest);
      }
      if (e.reason) details.push(e.reason);
      const held = e.kind === 'chat_dropped' ? 'the mute' : 'the trade ban';
      if (!punished && e.forever) details.push(held + ' has no end');
      if (!punished && end) details.push(held + ' ends ' + until(end));
      parts = [who(subject)];
      const aside = e.character && e.account ? 'account ' + e.account : '';
      const ip = e.ip && subject !== e.ip ? e.ip : '';
      if (aside || ip) {
        parts.push(' (' + aside + (aside && ip ? ', ' : ''));
        if (ip) parts.push(from(ip));
        parts.push(')');
      }
      parts.push(' ' + s[3]
        + (e.action ? ' (' + (SERVER_ACTIONS[e.action] || e.action.replace(/_/g, ' ')) + ')' : '')
        + (by && by !== 'server' ? ' by ' + by : '')
        + (punished && e.forever ? ' for good' : punished && end ? ' ' + until(end).replace(/^in /, 'for ') : '')
        + (details.length ? ': ' + details.join('; ') : '')
        + (e.suppressed ? ' (and ' + num(e.suppressed) + ' more like it)' : ''));
      break;
    }
    case 'game': {
      const g = GAME_EVENTS[e.kind] || [e.kind.replace(/_/g, ' '), 'dim', 'game'];
      kind = g[2]; tag = [g[0], g[1]];
      parts = gameParts(e, who);
      break;
    }
    case 'silk_per_hour':
      kind = 'game'; tag = ['silk', e.failed.length ? 'warn' : 'dim'];
      parts = ['Silk per hour paid ' + num(e.amount) + ' ' + (SILK_KINDS[e.balance] || e.balance) + ' to ' + num(e.paid) + (e.paid === 1 ? ' account' : ' accounts')
        + (e.accounts.length ? ': ' + e.accounts.slice(0, 8).join(', ') + (e.paid > 8 ? ' and ' + num(e.paid - 8) + ' more' : '') : '')
        + (e.failed.length ? '; not paid: ' + e.failed.join('; ') : '')];
      break;
    case 'handout':
      kind = 'staff'; tag = ['reward', e.failed.length ? 'warn' : 'good'];
      parts = [who(e.by), ' gave ' + e.what + ' to everyone online: ' + num(e.given) + (e.given === 1 ? ' player' : ' players')
        + (e.accounts.length ? ' (' + e.accounts.slice(0, 8).join(', ') + (e.given > 8 ? ' and ' + num(e.given - 8) + ' more' : '') + ')' : '')
        + (e.already ? '; ' + num(e.already) + ' had it already' : '')
        + (e.failed.length ? '; not given: ' + e.failed.join('; ') : '')];
      break;
    case 'chat_game': {
      kind = 'game';
      bad = e.step === 'failed';
      tag = ['game', bad ? 'bad' : e.step === 'won' || e.step === 'drawn' ? 'good' : 'dim'];
      const said = {
        started: ' started',
        won: ' was won by ',
        drawn: ' drew ',
        unanswered: ': nobody found the answer',
        ended: ' is over',
        stopped: ' was ended early',
        failed: ' could not do something',
      }[e.step] || ' ' + e.step;
      parts = ['\u201c' + e.name + '\u201d' + said];
      if (e.character) parts.push(who(e.character));
      if (e.account && e.character) parts.push(' (account ' + e.account + ')');
      if (e.detail) parts.push(': ' + e.detail);
      break;
    }
    case 'ui': {
      // A player's use of the windows the filter shows in the game.
      kind = 'game'; tag = ['in game', 'dim'];
      const names = { 'of.status': 'Uniques and events', 'of.history': 'Unique kill history', 'of.events': 'Event register', 'of.rankings': 'Rankings', 'of.titles': 'Titles', 'of.rename': 'Change name', 'of.autoequip': 'Auto-equip' };
      const name = (id) => names[id] || id;
      parts = [who(e.character), e.kind === 'teleported' ? ' arrived by teleport' : e.kind === 'ui_menu' ? ' opened ' + name(e.entry) + ' from the game\u2019s menu'
        : e.kind === 'ui_action' ? ' pressed ' + e.button + ' in ' + name(e.window)
          : ' closed ' + name(e.window)];
      break;
    }
    case 'chat_game_changed':
      kind = 'staff'; tag = ['game', 'warn'];
      parts = [who(e.by), ' ' + e.change + ' the chat game \u201c' + e.name + '\u201d'];
      break;
    case 'rankings_reset':
      kind = 'staff'; tag = ['ranks', 'warn'];
      parts = [who(e.by), ' started the rankings over (' + num(e.characters) + (e.characters === 1 ? ' character was' : ' characters were') + ' counted)'];
      break;
    case 'server_control':
      kind = 'staff'; tag = ['server', e.refused ? 'bad' : 'warn'];
      bad = !!e.refused;
      parts = [who(e.by), ' asked the game server: ', { m: e.detail }, e.refused ? ' – refused: ' + e.refused : ''];
      break;
    case 'muted':
      kind = 'ban'; tag = ['mute', 'bad'];
      parts = [(e.mute.kind === 'account' ? 'Account ' : 'Character '), who(e.mute.name), ' muted by ' + e.mute.by + ' '
        + lasting(e.mute) + (e.mute.reason ? ': ' + e.mute.reason : '')];
      break;
    case 'unmuted':
      kind = 'ban'; tag = ['lifted', 'good'];
      parts = ['Mute on ', who(e.name), ' lifted by ' + e.by];
      break;
    case 'mute_expired':
      kind = 'ban'; tag = ['expired', 'dim'];
      parts = ['Mute on ', who(e.name), ' ran out'];
      break;
    case 'banned':
      kind = 'ban'; tag = ['ban', 'bad'];
      parts = [from(e.ban.target), ' banned by ' + e.ban.by + ' ' + lasting(e.ban)
        + (e.ban.reason ? ': ' + e.ban.reason : '')];
      break;
    case 'account_banned':
      kind = 'ban'; tag = ['ban', 'bad'];
      parts = ['Account ', who(e.ban.account), ' banned by ' + e.ban.by + ' ' + lasting(e.ban)
        + (e.ban.reason ? ': ' + e.ban.reason : '')];
      break;
    case 'unbanned':
      kind = 'ban'; tag = ['lifted', 'good'];
      parts = ['Ban on ', from(e.target), ' lifted by ' + e.by];
      break;
    case 'account_unbanned':
      kind = 'ban'; tag = ['lifted', 'good'];
      parts = ['Ban on account ', who(e.account), ' lifted by ' + e.by];
      break;
    case 'ban_expired':
      kind = 'ban'; tag = ['expired', 'dim'];
      parts = ['Ban on ', from(e.target), ' ran out'];
      break;
    case 'account_ban_expired':
      kind = 'ban'; tag = ['expired', 'dim'];
      parts = ['Ban on account ', who(e.account), ' ran out'];
      break;
    case 'kicked':
      kind = 'staff'; tag = ['kick', 'warn'];
      parts = ['Connection #' + e.session + ' kicked by ' + e.by];
      break;
    case 'maintenance':
      kind = 'staff'; tag = ['maint.', 'warn'];
      parts = ['Maintenance turned ' + (e.on ? 'on' : 'off') + ' by ' + e.by
        + (e.kicked ? ', ' + e.kicked + ' disconnected' : '')];
      break;
    case 'scheduled': {
      const step = PLAN_STEPS[e.step] || (() => e.step);
      kind = 'staff';
      bad = e.step === 'failed';
      tag = ['plan', bad || e.step === 'conflict' ? 'bad' : e.step === 'missed' ? 'warn' : 'dim'];
      parts = ['Plan \u201c' + e.name + '\u201d ' + step(e)];
      break;
    }
    case 'automation': {
      const failed = (e.failed || []).length;
      kind = 'staff';
      bad = failed > 0;
      tag = ['auto', failed ? 'bad' : e.step === 'held' ? 'warn' : 'dim'];
      const who = e.character || e.account || e.ip;
      parts = [e.step === 'held'
        ? 'Automation \u201c' + e.name + '\u201d held back: automations have acted 30 times this minute'
        : 'Automation \u201c' + e.name + '\u201d' + (who ? ' on ' + who : '') + ': '
          + ((e.did || []).concat(e.text ? ['told staff \u201c' + e.text + '\u201d'] : []).join(', ') || 'nothing to do')
          + (failed ? '; could not ' + e.failed.join('; ') : '')];
      break;
    }
    case 'automation_changed':
      kind = 'staff'; tag = ['auto', 'warn'];
      parts = [e.by + ' ' + e.change + ' the automation \u201c' + e.name + '\u201d'];
      break;
    case 'schedule_changed':
      kind = 'staff'; tag = ['plan', 'warn'];
      parts = [e.by + ' ' + e.change + ' the plan \u201c' + e.name + '\u201d'];
      break;
    case 'releases_changed':
      kind = 'staff'; tag = ['release', 'warn'];
      parts = [e.by + ({ published: ' published version ' + e.detail + ' for the launcher', notices: ' changed the launcher\u2019s notices', key: ' set the key releases are signed with', key_removed: ' removed the key releases are signed with', program: ' replaced the launcher\u2019s program for ' + e.detail, built: ' built the launcher for ' + e.detail }[e.what] || ' changed the releases')];
      break;
    case 'reloaded':
      kind = 'staff'; tag = ['reload', 'dim'];
      parts = ['Configuration reloaded by ' + e.by];
      break;
    default:
      kind = 'staff';
  }
  const node = el('div', null, bad ? 'line bad' : 'line');
  const t = el('span', clock(e.unix), 't');
  t.title = stamp(e.unix);
  node.appendChild(t);
  const cell = el('span', null, 'tagcell');
  cell.appendChild(el('span', tag[0], 'tag ' + tag[1]));
  node.appendChild(cell);
  const what = el('span', null, 'what');
  let text = '';
  parts.forEach((p) => {
    if (typeof p === 'string') { what.appendChild(document.createTextNode(p)); text += p; }
    else if (p.b !== undefined) { what.appendChild(el('b', p.b)); text += p.b; }
    else { what.appendChild(el('span', p.m, 'mono')); text += p.m; }
  });
  node.appendChild(what);
  return { kind: kind, node: node, text: text };
}

// What the opcodes are called: TrueSRO's own names, then the few this panel
// words differently, then the names the operator gave in the rules.
async function loadNames() {
  if (state.names) return;
  const names = {};
  try {
    (await api('/opcodes/names')).names.forEach((n) => { names[n.opcode] = n.name; });
  } catch (e) { /* the names are a nicety */ }
  Object.assign(names, KNOWN);
  try {
    const c = await api('/config');
    (c.config.opcode || []).forEach((rule) => {
      const code = typeof rule.opcode === 'string' ? parseInt(rule.opcode, 16) : rule.opcode;
      if (rule.name && Number.isFinite(code)) names[code] = rule.name;
    });
  } catch (e) { /* the names are a nicety */ }
  state.names = names;
}

// How long a ban or a mute was placed for, whenever it is read.
function lasting(p) {
  return p.expires_unix ? 'for ' + span(Math.max(0, p.expires_unix - p.created_unix)) : 'until lifted';
}

// An opcode as a sentence shows it: its number, and its name when it has one.
function opcodeWords(code) {
  const name = state.names && state.names[code];
  return hex(code) + (name ? ' (' + name + ')' : '');
}

// One chat line of the chat log, as the chat page and an account's page show it.
function chatLine(c) {
  const line = el('div', null, c.refused ? 'line bad' : 'line');
  const t = el('span', clock(c.unix), 't');
  t.title = stamp(c.unix);
  line.appendChild(t);
  const cell = el('span', null, 'tagcell');
  cell.appendChild(el('span', c.channel, 'tag ' + (CHANNEL_TONE[c.channel] || 'dim')));
  line.appendChild(cell);
  const what = el('span', null, 'what');
  const name = el('b', c.character || c.account || c.ip);
  name.title = (c.account ? 'account ' + c.account + ', ' : '') + c.ip;
  what.appendChild(name);
  if (c.target) what.appendChild(document.createTextNode(' → ' + c.target));
  what.appendChild(document.createTextNode(': ' + c.text));
  if (c.refused) what.appendChild(el('span', '  (dropped: ' + reason(c.refused) + ')', 'dim'));
  if (role === 'admin' && (c.character || c.account)) {
    what.appendChild(document.createTextNode(' '));
    what.appendChild(button('mute', () => muteDialog(c.character ? 'character' : 'account', c.character || c.account), 'link dim'));
  }
  line.appendChild(what);
  return line;
}

// Opens the page of one account, character or guild, so that the browser's
// back button returns.
function openPage(kind, name) {
  history.pushState(null, '', '#/' + kind + '/' + encodeURIComponent(name));
  go(kind, name);
}

function openPlayer(name) {
  openPage('player', name);
}

// What the game server offers (TrueSRO's GET /v1/capabilities, round 923),
// asked again every minute; a server without the route offers none of it.
async function loadCaps() {
  if (!state.status || !state.status.control) {
    state.caps = {};
  } else if (!state.caps || Date.now() - state.capsAt > 60000) {
    try {
      const got = await api('/server/capabilities');
      state.caps = got.routes || {};
      state.groups = got.groups || {};
      state.rulesVocab = got.rules || null;
    } catch (e) {
      if (e.message === 'signed out') throw e;
      state.caps = {};
    }
    state.capsAt = Date.now();
  }
  $('nav-characters').hidden = !can('characters.read');
  $('nav-guilds').hidden = !can('guilds.read');
  $('nav-regions').hidden = !can('regions.read');
}

function can(group) {
  return !!(state.caps && state.caps[group]);
}

// A read of the game server's stores, kept a few seconds so that the page's
// refresh every three seconds does not ask the database each time.
async function cachedApi(path, ms) {
  const hit = state.cache[path];
  if (hit && Date.now() - hit.at < (ms || 10000)) return hit.data;
  const data = await api(path);
  state.cache[path] = { at: Date.now(), data: data };
  Object.keys(state.cache).forEach((k) => { if (Date.now() - state.cache[k].at > 120000) delete state.cache[k]; });
  return data;
}

function charLink(name) {
  if (!can('characters.read')) return document.createTextNode(name);
  const b = button(name, () => openPage('character', name), 'link');
  b.title = 'The character, its items and its storage';
  return b;
}

function guildLink(g) {
  if (!g) return el('span', '–', 'dim');
  if (!can('guilds.read')) return document.createTextNode(g.name);
  return button(g.name, () => openPage('guild', g.name), 'link');
}

function itemName(s) {
  return s.code + (s.plus ? ' +' + s.plus : '') + (s.adv_plus ? ' (adv. +' + s.adv_plus + ')' : '');
}

// The game server's optional route groups (TrueSRO's GET /v1/capabilities),
// in words.
const GROUPS = {
  'characters.read': ['Look at characters', 'stats, gold, silk, where they are'],
  'items.read': ['Look at items', 'what a character wears and carries, its pets'],
  'storage.read': ['Look at storage', 'an account\u2019s and a guild\u2019s'],
  'guilds.read': ['Look at guilds', 'members, notice, union'],
  'regions.read': ['Look at regions', 'towns, PvP, who stands there, which rules hold'],
  'unions.read': ['Look at unions', ''],
  message: ['Message a player', 'a notice line, a whisper or a banner'],
  silk: ['Give and take silk', ''],
  items: ['Give items', 'into a character\u2019s bag'],
  'characters.write': ['Change characters', 'level, experience, skill points, gold, stat points, title, murder record, berserk orbs, buffs, send to town'],
  'storage.write': ['Put into storage', 'items and gold'],
  'guilds.write': ['Change guilds', 'name, level, points, notice, stored gold'],
  'items.take': ['Take items and gold', 'out of bags, equipment and storage; lower gold'],
  'guilds.manage': ['Manage guilds', 'expel members, hand over, disband'],
  'unions.manage': ['Manage unions', 'take guilds out, change the leader, end unions'],
};

const GROUP_STATES = { on: 'on', disabled: 'turned off', off_by_default: 'off until turned on', unavailable: 'not available' };

// The rankings' boards: what each counts, its column, and the details beside.
const BOARDS = {
  uniques: { label: 'Unique kills', column: 'Uniques', value: (r) => r.uniques },
  kills: { label: 'Player kills', column: 'Kills', value: (r) => r.kills, more: (r) => [r.job_kills && r.job_kills + ' job', r.guild_war_kills && r.guild_war_kills + ' guild war', r.free_pvp_kills && r.free_pvp_kills + ' free PvP', r.murders && r.murders + ' murder'].filter((x) => x).join(', ') },
  job_kills: { label: 'Job kills', column: 'Job kills', value: (r) => r.job_kills },
  guild_war_kills: { label: 'Guild war', column: 'War kills', value: (r) => r.guild_war_kills },
  deaths: { label: 'Deaths', column: 'Deaths', value: (r) => r.deaths, more: (r) => (r.kills ? r.kills + ' kills' : '') },
  plus: { label: 'Highest plus', column: 'Plus', value: (r) => r.plus, show: (r) => '+' + r.plus, more: (r) => r.plus_item },
  sales: { label: 'Stall sales', column: 'Gold', value: (r) => r.sales, show: (r) => num(r.sales), more: (r) => num(r.sold) + (r.sold === 1 ? ' item' : ' items') },
};

// A container of items (equipment, bag, storage, a pet's bag) as a table.
function itemGrid(id, slots, opts) {
  opts = opts || {};
  const columns = [
    { label: 'Slot', get: (s) => s.slot, show: (s) => s.slot_name ? s.slot_name.replace(/_/g, ' ') : String(s.slot), cls: opts.named ? '' : 'num' },
    { label: 'Item', get: (s) => s.code, show: (s) => itemName(s), cls: 'mono', title: (s) => 'Item ' + s.ref_id + (s.creator ? ', made for ' + s.creator : '') },
  ];
  if (!opts.named) columns.push({ label: 'Count', get: (s) => s.count, cls: 'num' });
  columns.push(
    { label: 'Durability', get: (s) => (s.durability === null ? -1 : s.durability), show: (s) => (s.durability === null || s.durability === undefined ? el('span', '–', 'dim') : num(s.durability)), cls: 'num' },
    {
      label: 'Blue options', cls: 'mono wrap',
      get: (s) => (s.magic_options || []).length,
      show: (s) => ((s.magic_options || []).length ? s.magic_options.map((o) => (o.code || 'option ' + o.id) + ' ' + o.value).join(', ') : el('span', '–', 'dim')),
    }
  );
  return grid(id, columns, slots, { sort: { i: 0, down: false }, none: opts.none || 'Empty.', acts: opts.take && role === 'admin' && can('items.take') ? (s, td) => { td.appendChild(button('Take…', () => takeDialog(opts.take(s), s, opts.from), 'small danger')); } : null });
}

function factList() {
  const box = el('div', null, 'kv');
  return {
    box: box,
    add: (k, v) => {
      box.appendChild(el('div', k, 'k'));
      const cell = el('div', null, 'v');
      cell.appendChild(typeof v === 'string' || typeof v === 'number' ? document.createTextNode(String(v)) : v);
      box.appendChild(cell);
    },
  };
}

function titled(title, ...nodes) {
  const g = el('div', null, 'settings-group');
  g.appendChild(el('h2', title));
  nodes.forEach((n) => { if (n) g.appendChild(n); });
  return g;
}

// The same inspector can run against a site's own restricted data source.
// This adapter is private to the operator panel. Keep its token out of URLs.
let inspection = null;

function closeInspection() {
  if (inspection) inspection.view.dispose();
  inspection = null;
}

function showInspection(kind, target, box, data) {
  if (!token || page !== kind || state[kind] !== target) return;
  const c = data.character;
  if (!c || !can('characters.read') || !can('items.read')) data.items = null;
  if (data.items && (data.items.id !== c.id || data.items.name && data.items.name !== c.name)) data.items = null;
  if (!can('storage.read')) data.storage = null;
  if (!state.status?.map?.inspection || !globalThis.TrueSROInspector || (!data.items && !data.storage)) {
    closeInspection();
    fill(kind, box);
    return;
  }
  // Polling updates unrelated facts (coordinates, life, buff timers). Leave
  // the canvas, keyboard focus, open bag page and tooltip in place.
  data.character = data.items ? {
    name: c.name, ref_obj_id: c.ref_obj_id, scale: c.scale, level: c.level, race: c.race, gender: c.gender,
    str: c.str, int: c.int, gold: c.gold, buffs: c.buffs,
  } : null;
  const parts = rows => (rows || []).map(r => [r.slot, r.ref_id, r.model_item_id, r.plus, r.adv_plus]);
  const appearance = data.items && [c.name, c.ref_obj_id, c.scale, parts(data.items.equipment),
    parts(data.items.job_slot), parts(data.items.avatar)];
  const identity = JSON.stringify([kind, target, state.status.map.generation, appearance, !!data.storage]);
  if (inspection && inspection.identity === identity) {
    inspection.view.update(data);
    const host = inspection.host;
    const parent = host.parentNode;
    for (const child of Array.from(parent.children)) if (child !== host) child.remove();
    parent.prepend(box.firstChild);
    parent.append(...box.children);
    return;
  }
  closeInspection();
  const host = el('div');
  box.firstChild.after(host);
  fill(kind, box);
  const view = TrueSROInspector.mount(host, data, {
    assets: (body, signal) => api('/inspect/assets', { method: 'POST', body, signal }),
    model: (name, signal) => api('/inspect/model/' + encodeURIComponent(name), { signal }),
    backdrops: true,
    async icon(type, id, signal) {
      const response = await fetch(API + '/inspect/icon/' + type + '/' + id, {
        headers: { Authorization: 'Bearer ' + token }, cache: 'no-store', signal,
      });
      if (response.status === 401) signOut('The token was not accepted.');
      return response.ok ? response.blob() : null;
    },
  });
  inspection = { host, identity, view };
}

// `base` is the storage's path below /server/ (accounts/{name}/storage or
// guilds/{id}/storage), for giving and taking.
function storageGroup(id, title, s, base, whose) {
  if (!s) return null;
  const line = el('p', num(s.gold) + ' gold stored; ' + num(s.items.length) + ' of ' + num(s.size) + ' slots used. ', 'dim');
  if (base && role === 'admin' && can('storage.write')) {
    line.appendChild(button('Put in…', () => storageDialog(base, whose), 'link'));
  }
  return titled(title, line,
    itemGrid(id, s.items, { none: 'Nothing stored.', take: base ? (slot) => base + '/items/' + slot.slot : null, from: whose + '\u2019s storage' }));
}

// ------------------------------------------------------- game changes

// What a change answered as having moved.
function patchText(r) {
  return r.changes && r.changes.length ? changesText(r.changes) : 'nothing changed';
}

function characterDialog(c) {
  const id = requestId();
  const taking = can('items.take');
  // TrueSRO round 944's fields, offered only where the read has them: a
  // server without the title or PK store answers null for those.
  const hasTitle = c.hwan_level !== null && c.hwan_level !== undefined;
  const pk = c.pk || null;
  const orbs = c.berserk ? c.berserk.orbs : c.berserk_orbs;
  const hasOrbs = typeof orbs === 'number';
  const red = c.online && pk && pk.state && pk.state !== 'neutral';
  const fields = [
    { name: 'level', label: 'Level', value: String(c.level), hint: 'raising it gives the stat points of each new level' },
    { name: 'exp', label: 'Add experience', value: '0', hint: 'it levels up as a kill would' },
    { name: 'sp', label: 'Add skill points', value: '0' },
    { name: 'gold', label: 'Add gold', value: '0', hint: taking ? 'negative takes away' : '' },
    { name: 'stat_points', label: 'Stat points to spend', value: String(c.stat_points) },
  ];
  if (hasTitle) {
    fields.push(
      { name: 'hwan_level', label: 'Title', value: String(c.hwan_level), hint: '0 for none, 255 for a custom title' },
      { name: 'custom_title', label: 'Custom title', value: c.custom_title || '', max: 20, hint: 'up to 20 letters, digits and single spaces; writing one makes the title custom' },
    );
  }
  if (pk) {
    fields.push(
      { name: 'pk_daily', label: 'Murders today', value: String(pk.daily), hint: '0 to 15' },
      { name: 'pk_total', label: 'Murders in all', value: String(pk.total), hint: '0 to 15; murders are kept 48 hours in the world once the penalty is 0, and 0 here ends that' },
      { name: 'pk_penalty', label: 'Murder penalty', value: String(pk.penalty), hint: '0 to 200,000; above 0 the name is red' },
    );
  }
  if (red) {
    fields.push({ name: 'pk_state', label: 'PvP state: ' + pk.state, checks: [['neutral', 'Make it neutral: the penalty to 0, the red name gone']] });
  }
  if (hasOrbs) {
    fields.push({ name: 'orbs', label: 'Berserk orbs', value: String(orbs), hint: '0 to 5; at 5 the player can go berserk' + (c.berserk && c.berserk.active ? '. A berserk runs now: orbs can only go down' : '') });
  }
  ask({
    title: 'Change ' + c.name,
    text: (c.online ? 'It is in the world: the player sees each change at once, as the game shows it.' : 'It is offline: the change is waiting for it when it enters.')
      + ' Leave a box as it is to leave that alone.' + (taking ? '' : ' Taking gold away is off on the game server (items.take).'),
    ok: 'Change',
    fields: fields,
    run: async (v) => {
      const whole = (x, what, lo, hi) => {
        const n = Number(x);
        if (x === '' || !Number.isInteger(n)) throw new Error(what + ': a whole number.');
        if (lo !== undefined && (n < lo || n > hi)) throw new Error(what + ': ' + num(lo) + ' to ' + num(hi) + '.');
        return n;
      };
      const body = { request_id: id };
      const level = whole(v.level, 'Level');
      if (level !== c.level) body.level = { set: level };
      ['exp', 'sp', 'gold'].forEach((k) => { const n = whole(v[k], k === 'sp' ? 'Skill points' : k[0].toUpperCase() + k.slice(1)); if (n) body[k] = { add: n }; });
      const points = whole(v.stat_points, 'Stat points');
      if (points !== c.stat_points) body.stat_points = { set: points };
      if (hasTitle) {
        const title = whole(v.hwan_level, 'Title', 0, 255);
        const text = v.custom_title;
        if (text !== (c.custom_title || '') && text) {
          // The custom text is title 255 by itself; another number with it
          // is refused by the server, so it is refused here first.
          if (title !== 255 && title !== c.hwan_level) throw new Error('A custom title is title 255: leave Title as it was, or make it 255.');
          body.custom_title = text;
        } else if (title === 255 && !text && (c.hwan_level !== 255 || c.custom_title)) {
          throw new Error('Title 255 is the custom title: write its text, or pick another title (0 for none).');
        } else if (title !== c.hwan_level) {
          body.hwan_level = { set: title };
        }
      }
      if (pk) {
        const p = {};
        const daily = whole(v.pk_daily, 'Murders today', 0, 15);
        const total = whole(v.pk_total, 'Murders in all', 0, 15);
        const penalty = whole(v.pk_penalty, 'Murder penalty', 0, 200000);
        if (daily !== pk.daily) p.daily = { set: daily };
        if (total !== pk.total) p.total = { set: total };
        if (penalty !== pk.penalty) p.penalty = { set: penalty };
        if (red && v.pk_state === 'neutral') {
          if (penalty > 0 && p.penalty) throw new Error('Neutral means no penalty: leave the penalty at 0, or do not make it neutral.');
          delete p.penalty;
          p.state = 'neutral';
        }
        if (Object.keys(p).length) body.pk = p;
      }
      if (hasOrbs) {
        const n = whole(v.orbs, 'Berserk orbs', 0, 5);
        if (n !== orbs) body.berserk = { orbs: { set: n } };
      }
      if (Object.keys(body).length === 1) throw new Error('Nothing to change.');
      const r = await api('/server/characters/' + encodeURIComponent(c.name), { method: 'PATCH', body: body });
      toast(r.duplicate ? 'Already done; nothing changed.' : c.name + ': ' + patchText(r) + '.');
    },
  });
}

// Ends one buff, or every buff when `b` is null (TrueSRO round 944). Only
// for a character in the world: the server keeps no buffs for one out of it.
function buffDialog(name, b) {
  const id = requestId();
  const what = b ? (b.code || 'skill ' + b.skill_id) + ', level ' + b.level : null;
  ask({
    title: b ? 'End a buff on ' + name : 'End every buff on ' + name,
    text: b
      ? 'Ends ' + what + ' as if it ran out: the icon leaves the player\u2019s bar.'
      : 'Ends every buff the character has, a speed drug\u2019s too, as if each ran out. One that was the player\u2019s own does not come back when they next enter.',
    ok: b ? 'End it' : 'End them all',
    danger: !b,
    run: async () => {
      const body = { request_id: id, buffs: b ? { remove: [b.skill_id] } : { clear: true } };
      try {
        const r = await api('/server/characters/' + encodeURIComponent(name), { method: 'PATCH', body: body });
        toast(r.duplicate ? 'Already done; nothing changed.' : name + ': ' + patchText(r) + '.');
      } catch (e) {
        if (/buff_not_active/.test(e.message)) throw new Error('That buff has already ended.');
        if (/not_in_world/.test(e.message)) throw new Error(name + ' has left the world: buffs are only kept while a character is in it.');
        throw e;
      }
    },
  });
}

// Moves a character: to its return point, to another character, or to a
// unique monster. A place is the server's region-local point (TrueSRO round
// 927's `local`), sent back as it came; a server without it offers only the
// return point.
async function moveDialog(name, online, to) {
  const id = requestId();
  const uniques = can('characters.write')
    ? ((await api('/uniques').catch((e) => { if (e.message === 'signed out') throw e; return { uniques: [] }; })).uniques || []).filter((u) => u.local)
    : [];
  const where = [['town', 'Its return point (as a return scroll)'], ['character', 'Where another character is']]
    .concat(uniques.length ? [['unique', 'Where a unique is']] : []);
  ask({
    title: 'Move ' + name,
    text: online ? 'It is taken there at once, as a teleport does.' : 'It will be there when it next enters.',
    ok: 'Move',
    fields: [
      { name: 'where', label: 'To', value: to ? 'unique' : 'town', options: where },
      { name: 'character', label: 'Character', max: 64, showIf: (v) => v.where === 'character' },
      {
        name: 'unique', label: 'Unique', showIf: (v) => v.where === 'unique', value: to || (uniques[0] && uniques[0].code),
        options: uniques.map((u) => [u.code, (u.name || u.code) + (u.alive.length ? ' (standing, ' : ' (died ') + zoneName(u.zone) + ')']),
      },
    ],
    run: async (v) => {
      let position = 'town';
      let there = 'its return point';
      if (v.where === 'character') {
        if (!v.character) throw new Error('Name the character.');
        const other = await api('/server/characters/' + encodeURIComponent(v.character));
        if (!other.local) throw new Error('The game server does not say where characters are in a form it takes back; it needs TrueSRO with round 927.');
        position = other.local;
        there = other.name;
      } else if (v.where === 'unique') {
        const u = uniques.find((x) => x.code === v.unique);
        if (!u) throw new Error('Pick a unique.');
        position = u.local;
        there = u.name || u.code;
      }
      await api('/server/characters/' + encodeURIComponent(name), { method: 'PATCH', body: { position: position, request_id: id } });
      toast(name + (online ? ' was moved to ' : ' will be at ') + there + '.');
    },
  });
}

function storageDialog(base, whose) {
  const id = requestId();
  const taking = can('items.take');
  ask({
    title: 'Put in ' + whose + '\u2019s storage',
    text: 'An item, or gold. An item the storage has no room for is not given.' + (taking ? ' Negative gold takes it out.' : ''),
    ok: 'Put in',
    fields: [
      { name: 'what', label: 'What', value: 'item', options: [['item', 'An item'], ['gold', 'Gold']] },
      { name: 'item', label: 'Item (its id or code name)', max: 64, showIf: (v) => v.what === 'item' },
      { name: 'count', label: 'How many', value: '1', showIf: (v) => v.what === 'item' },
      { name: 'plus', label: 'Plus (equipment)', value: '0', showIf: (v) => v.what === 'item' },
      { name: 'gold', label: 'Gold', value: '0', showIf: (v) => v.what === 'gold' },
    ],
    run: async (v) => {
      const body = { request_id: id };
      if (v.what === 'gold') {
        const gold = Number(v.gold);
        if (!Number.isInteger(gold) || !gold) throw new Error('Gold: a whole number, not 0.');
        body.gold = gold;
      } else {
        if (!v.item) throw new Error('Name the item.');
        body.item = v.item;
        body.count = Math.max(1, Math.round(Number(v.count) || 1));
        const plus = Math.round(Number(v.plus) || 0);
        if (plus > 0) body.plus = plus;
      }
      const r = await api('/server/' + base + '/items', { method: 'POST', body: body });
      toast(r.duplicate ? 'Already done; nothing changed.' : (body.gold ? num(r.gold_after) + ' gold stored now.' : 'Put in ' + whose + '\u2019s storage.'));
    },
  });
}

// Takes an item out of a bag, equipment or storage: `path` below /server/.
function takeDialog(path, s, from) {
  const id = requestId();
  const fields = s.count > 1 ? [{ name: 'count', label: 'How many (of ' + s.count + ')', value: String(s.count) }] : [];
  ask({
    title: 'Take ' + itemName(s) + '?',
    text: 'It is taken out of ' + from + ' and is gone: nothing gives it back.',
    ok: 'Take',
    danger: true,
    fields: fields,
    run: async (v) => {
      let query = '?request_id=' + id;
      if (s.count > 1) {
        const count = Number(v.count);
        if (!Number.isInteger(count) || count < 1 || count > s.count) throw new Error('How many: 1 to ' + s.count + '.');
        if (count < s.count) query += '&count=' + count;
      }
      const r = await api('/server/' + path + query, { method: 'DELETE' });
      toast(r.duplicate ? 'Already done; nothing changed.' : 'Took ' + (r.removed ? r.removed.count + ' \u00d7 ' + r.removed.code : 'it') + '.');
    },
  });
}

function guildDialog(g) {
  const id = requestId();
  const taking = can('items.take');
  ask({
    title: 'Change the guild ' + g.name,
    text: 'Its members in the world see the change at once. Leave a box as it is to leave that alone.'
      + (taking ? '' : ' Lowering the stored gold is off on the game server (items.take).'),
    ok: 'Change',
    fields: [
      { name: 'name', label: 'Name', value: g.name, max: 12, hint: 'the game\u2019s rules: 2 to 12 letters, not another guild\u2019s' },
      { name: 'level', label: 'Level (1 to 5)', value: String(g.level) },
      { name: 'gp', label: 'Guild points', value: String(g.gp) },
      { name: 'storage_gold', label: 'Gold in the guild storage', value: String(g.storage_gold) },
      { name: 'title', label: 'Notice title', value: g.notice ? g.notice.title : '', max: 128 },
      { name: 'body', label: 'Notice', value: g.notice ? g.notice.body : '', lines: 3 },
    ],
    run: async (v) => {
      const body = { request_id: id };
      if (v.name !== g.name) body.name = v.name;
      [['level', g.level], ['gp', g.gp], ['storage_gold', g.storage_gold]].forEach((p) => {
        const n = Number(v[p[0]]);
        if (!Number.isInteger(n) || n < 0) throw new Error(p[0].replace(/_/g, ' ') + ': a whole number, 0 or more.');
        if (n !== p[1]) body[p[0]] = { set: n };
      });
      const notice = g.notice || { title: '', body: '' };
      if (v.title !== notice.title || v.body !== notice.body) {
        if (!v.title || !v.body) throw new Error('A notice needs a title and a text.');
        if (/['"]/.test(v.title + v.body)) throw new Error('The game drops a notice with \' or ".');
        body.notice = { title: v.title, body: v.body };
      }
      if (Object.keys(body).length === 1) throw new Error('Nothing to change.');
      const r = await api('/server/guilds/' + g.id, { method: 'PATCH', body: body });
      toast(r.duplicate ? 'Already done; nothing changed.' : g.name + ': ' + patchText(r) + '.');
      if (body.name) { history.replaceState(null, '', '#/guild/' + encodeURIComponent(body.name)); state.guild = body.name; }
    },
  });
}

// Silk or an item for everyone in the world at once: first who would get
// it, then the giving, under one request_id so a second click gives nothing
// more.
// The fields of a hand-out, given now or planned.
function handoutFields() {
  return [
    { name: 'what', label: 'Give', value: 'silk', options: [['silk', 'Silk'], ['item', 'An item']] },
    { name: 'amount', label: 'How much silk', value: '100', showIf: (v) => v.what === 'silk' },
    { name: 'balance', label: 'Which', value: 'gift', options: Object.keys(SILK_KINDS).map((k) => [k, SILK_KINDS[k]]), showIf: (v) => v.what === 'silk' },
    { name: 'item', label: 'Item (its id or code name)', max: 64, showIf: (v) => v.what === 'item' },
    { name: 'count', label: 'How many', value: '1', showIf: (v) => v.what === 'item' },
    { name: 'plus', label: 'Plus (equipment)', value: '0', showIf: (v) => v.what === 'item' },
    { name: 'min_level', label: 'From level', value: '0', hint: '0 for everyone' },
    { name: 'one_per', label: 'One per', value: 'device', options: [['device', 'PC (or address without one)'], ['address', 'address'], ['account', 'account: everyone']] },
    { name: 'bots', label: 'Declared bots', value: 'no', options: [['no', 'left out'], ['yes', 'get it too']] },
    { name: 'reason', label: 'Why', max: 256, placeholder: 'kept with each silk grant', showIf: (v) => v.what === 'silk' },
  ];
}

// The hand-out the fields describe, and what it gives in words.
function handoutBody(v) {
  const body = { min_level: Math.max(0, Math.round(Number(v.min_level) || 0)), one_per: v.one_per, bots: v.bots === 'yes' };
  let what;
  if (v.what === 'silk') {
    const amount = Math.round(Number(v.amount));
    if (!(amount >= 1 && amount <= 1000000)) throw new Error('How much: 1 to 1,000,000.');
    body.silk = { amount: amount, balance: v.balance };
    body.reason = v.reason;
    what = num(amount) + ' ' + SILK_KINDS[v.balance];
  } else {
    if (!v.item) throw new Error('Name the item.');
    const count = Math.max(1, Math.round(Number(v.count) || 1));
    const plus = Math.max(0, Math.round(Number(v.plus) || 0));
    body.item = { item: v.item, count: count, plus: plus };
    what = (count > 1 ? count + ' \u00d7 ' : '') + v.item + (plus ? ' +' + plus : '');
  }
  if (!body.reason) delete body.reason;
  return { body: body, what: what };
}

function handoutWhat(h) {
  if (h.silk) return num(h.silk.amount) + ' ' + (SILK_KINDS[h.silk.balance || 'silk'] || h.silk.balance);
  const i = h.item || {};
  return ((i.count || 1) > 1 ? i.count + ' \u00d7 ' : '') + i.item + (i.plus ? ' +' + i.plus : '');
}

function handoutDialog() {
  const id = requestId();
  ask({
    title: 'Reward everyone online',
    text: 'Silk goes to each account, an item into each character\u2019s bag. The next step says how many would get it before anything is given.',
    ok: 'Next',
    fields: handoutFields(),
    run: async (v) => {
      const made = handoutBody(v);
      const body = Object.assign(made.body, { request_id: id });
      const what = made.what;
      const preview = await api('/handout', { method: 'POST', body: Object.assign({ dry_run: true }, body) });
      if (!preview.would) throw new Error('Nobody in the world gets it with these choices (' + num(preview.online) + ' online).');
      setTimeout(() => confirmThen(
        'Give ' + what + ' to ' + num(preview.would) + (preview.would === 1 ? ' player?' : ' players?'),
        num(preview.online) + ' characters are in the world. ' + preview.accounts.slice(0, 12).join(', ') + (preview.would > 12 ? ' and ' + num(preview.would - 12) + ' more.' : '.'),
        'Give',
        async () => {
          const r = await api('/handout', { method: 'POST', body: body });
          toast(num(r.given) + ' got ' + r.what + (r.already ? '; ' + num(r.already) + ' had it already' : '') + (r.failures ? '; ' + num(r.failures) + ' could not: ' + r.failed.join('; ') : '') + '.', r.failures > 0);
        }
      ), 0);
    },
  });
}

// A removal that cannot be undone, confirmed by typing the name.
function dangerDialog(title, text, name, ok, run) {
  const id = requestId();
  ask({
    title: title,
    text: text,
    ok: ok,
    danger: true,
    fields: [{ name: 'name', label: 'Type ' + name + ' to confirm', required: true }],
    run: async (v) => {
      if (v.name.toLowerCase() !== name.toLowerCase()) throw new Error('That is not ' + name + '.');
      await run(id);
    },
  });
}

function silkText(silk) {
  if (!silk) return el('span', '–', 'dim');
  return num(silk.silk) + ' silk, ' + num(silk.gift) + ' gift, ' + num(silk.point) + ' points';
}

function zoneName(zone) {
  return String(zone || '').replace(/_/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase());
}

// The Level and Where columns, when the game server answered.
function gameColumns(answered, states) {
  if (!answered) return [];
  const of = (r) => r.game;
  return [
    {
      label: 'Level', key: 'level', cls: 'num',
      get: (r) => (of(r) ? of(r).level : -1),
      show: (r) => (of(r) ? String(of(r).level) : el('span', '–', 'dim')),
    },
    {
      label: 'Where', key: 'where',
      get: (r) => (of(r) ? of(r).zone : ''),
      show: (r) => (of(r) ? zoneName(of(r).zone) : el('span', '–', 'dim')),
      title: (r) => (of(r) ? 'Region ' + of(r).region + ' at ' + of(r).x + ', ' + of(r).z : ''),
    },
  ].concat(states ? [
    {
      // TrueSRO round 931: the suit worn, the PvP state, a berserk running.
      label: 'State', key: 'state',
      get: (r) => stateTags(of(r)).map((t) => t[0]).join(' '),
      show: (r) => {
        const tags = stateTags(of(r));
        if (!tags.length) return el('span', '', 'dim');
        const cell = el('span');
        tags.forEach((t, i) => {
          if (i) cell.appendChild(document.createTextNode(' '));
          cell.appendChild(el('span', t[0], 'tag ' + t[1]));
        });
        return cell;
      },
    },
  ] : []);
}

// What /players says of a player's state, as tags: [text, colour].
function stateTags(p) {
  const tags = [];
  if (!p) return tags;
  if (p.job_suit && p.job_suit !== 'none') tags.push([p.job_suit, p.job_suit === 'thief' ? 'bad' : 'warn']);
  if (p.pk_state === 'murderer') tags.push(['murderer', 'bad']);
  else if (p.pk_state === 'assaulter') tags.push(['assaulter', 'warn']);
  if (p.berserk) tags.push(['berserk', 'good']);
  return tags;
}

// A time left in milliseconds, as people read it.
function msLeft(ms) {
  return ms === null || ms === undefined ? 'no end' : span(Math.max(1, Math.round(ms / 1000)));
}

// A connection's character, with a tag when its client declared a bot the
// server accepted.
function characterCell(r, none) {
  const cell = el('span');
  cell.appendChild(r.character ? charLink(r.character) : el('span', none, 'dim'));
  if (r.bot) {
    const tag = el('span', BOT_KINDS[r.bot] || r.bot, 'tag warn');
    tag.title = 'This client told the server it runs a bot, and the server accepted it. One that hides is not detected.';
    cell.appendChild(document.createTextNode(' '));
    cell.appendChild(tag);
  }
  return cell;
}

function playerLink(name) {
  const b = button(name, () => openPlayer(name), 'link');
  b.title = 'Everything about this account';
  return b;
}

// ---------------------------------------------------------------- frame

let worldMap = null;

function frame(s) {
  const count = s.map?.regions;
  const message = count ? num(count) + ' map tiles indexed.'
    : count === null ? 'Checking local map assets…'
    : 'World map unavailable. Set [assets] dir to a folder with readable minimap tiles and reload.';
  $('nav-map').disabled = !count;
  $('nav-map').title = message;
  $('map-availability').textContent = message;
  $('map-missing').textContent = message;
  $('map-missing').hidden = !!count;
  $('map-content').hidden = !count;
  if (worldMap && s.map?.generation !== state.status?.map?.generation) worldMap.reset();
  state.status = s;
  const m = s.maintenance;
  $('state-dot').className = 'dot ' + (m ? 'warn' : 'good');
  $('state-text').textContent = m ? 'Maintenance' : 'Running';
  $('state-facts').textContent = num(s.stats.connections) + ' online · ' + num(s.stats.accounts)
    + ' logged in · up ' + span(s.stats.uptime_secs);
  $('maintenance-banner').hidden = !m;
  if (m) {
    $('maintenance-banner-text').textContent = 'Players cannot log in. Turned on by ' + m.by + ' '
      + ago(m.since_unix) + (m.note ? ': "' + m.note + '"' : '.');
  }
  $('nav-players').textContent = s.stats.connections ? num(s.stats.connections) : '';
  $('nav-chat').textContent = s.mutes ? num(s.mutes) + ' muted' : '';
  const bans = s.bans + s.account_bans;
  $('nav-bans').textContent = bans ? num(bans) : '';
  $('version').textContent = 'v' + s.version;
  $('alerts-test').hidden = role !== 'admin' || !s.alerts;
}

async function refresh() {
  if (!token) return;
  if (busy) { queued = true; return; }
  busy = true;
  try {
    frame(await api('/status'));
    await loadCaps();
    await loadNames();
    await pages[page]();
    // A page turned while this ran is not drawn yet: the next one is.
    if (!queued) turned();
    $('stale').hidden = true;
  } catch (e) {
    if (e.message !== 'signed out') {
      $('stale').hidden = false;
      $('stale').textContent = 'Not updating: ' + e.message;
      $('state-dot').className = 'dot bad';
    }
  } finally {
    busy = false;
  }
  if (queued) {
    queued = false;
    await refresh();
  }
}

// The pages about one thing, and the list each belongs to.
const ONE_OF = { player: 'players', character: 'characters', guild: 'guilds' };

function go(name, arg) {
  closeInspection();
  if (ONE_OF[name] && !arg) name = ONE_OF[name];
  page = name;
  if (ONE_OF[name]) {
    state[name] = arg;
    clear($(name));
  }
  const tab = ONE_OF[name] || name;
  document.querySelectorAll('.page').forEach((s) => { s.hidden = s.id !== 'page-' + name; });
  document.querySelectorAll('#nav button').forEach((b) => b.classList.toggle('on', b.dataset.page === tab));
  const address = ONE_OF[name] ? name + '/' + encodeURIComponent(arg) : name;
  if (location.hash.replace(/^#\/?/, '') !== address) history.replaceState(null, '', '#/' + address);
  refresh();
}

// The page the address names. The slash keeps the browser from scrolling to
// an element whose id happens to be a page's name.
function wantedPage() {
  return location.hash.replace(/^#\/?/, '').split('/')[0];
}

// What follows the page's name in the address: the account, on an account's
// page.
function wantedArg() {
  const rest = location.hash.replace(/^#\/?/, '').split('/').slice(1).join('/');
  try { return decodeURIComponent(rest); } catch (e) { return ''; }
}

function segment(id, attr, current, pick) {
  const buttons = document.querySelectorAll('#' + id + ' button');
  const mark = (value) => buttons.forEach((b) => b.classList.toggle('on', b.dataset[attr] === String(value)));
  buttons.forEach((b) => b.addEventListener('click', () => {
    mark(b.dataset[attr]);
    pick(b.dataset[attr]);
    refresh();
  }));
  mark(current);
}

function signOut(message) {
  closeInspection();
  state.cache = {};
  if (worldMap) worldMap.reset();
  state.caps = null;
  token = '';
  sessionStorage.removeItem(KEY);
  if (timer) clearInterval(timer);
  timer = null;
  if ($('ask').open) $('ask').close();
  $('shell').hidden = true;
  $('signin').hidden = false;
  $('signin-error').textContent = message || '';
  state.events = [];
  state.lastSeq = 0;
  state.chatLines = [];
  state.chatSeq = 0;
  state.names = null;
}

async function signIn() {
  let me;
  try {
    me = await api('/whoami');
  } catch (e) {
    if (e.message !== 'signed out') signOut(e.message);
    return;
  }
  if (me.role === 'site') {
    signOut('That token is a website\u2019s: it reads /api/v1/site/ only. Sign in with an operator\u2019s token.');
    return;
  }
  role = me.role;
  sessionStorage.setItem(KEY, token);
  $('who').textContent = me.name + (me.role === 'admin' ? '' : ' (read only)');
  $('signin').hidden = true;
  $('shell').hidden = false;
  document.querySelectorAll('.admin-only').forEach((n) => { n.hidden = role !== 'admin'; });
  const wanted = wantedPage();
  go(pages[wanted] ? wanted : page, wantedArg());
  timer = setInterval(() => {
    if (document.hidden || $('ask').open) return;
    if (page === 'settings') {
      // A reload can still be indexing. Update the indicator without
      // rebuilding the settings form while someone is editing it.
      if (!busy && state.status?.map?.regions === null) {
        api('/status').then(s => { if (token && page === 'settings') frame(s); }).catch(() => {});
      }
      return;
    }
    if (!busy) refresh();
  }, EVERY_MS);
}

// --------------------------------------------------------------- wiring

document.querySelectorAll('#nav button').forEach((b) => {
  b.addEventListener('click', () => go(b.dataset.page));
});

window.addEventListener('hashchange', () => {
  const wanted = wantedPage();
  if (token && pages[wanted] && (wanted !== page || (ONE_OF[wanted] && wantedArg() !== state[wanted]))) go(wanted, wantedArg());
});

segment('range', 'minutes', state.minutes, (v) => { state.minutes = parseInt(v, 10); });
segment('players-view', 'view', state.playersView, (v) => { state.playersView = v; });

$('player-back').addEventListener('click', () => go('players'));
$('player-find').addEventListener('submit', (e) => {
  e.preventDefault();
  const name = $('player-find-name').value.trim();
  if (!name) return;
  $('player-find-name').value = '';
  openPlayer(name);
});
segment('bans-view', 'view', state.bansView, (v) => { state.bansView = v; });
segment('guilds-view', 'view', state.guildsView, (v) => { state.guildsView = v; });
segment('regions-view', 'view', state.regionsView, (v) => { state.regionsView = v; });
$('server-handout').addEventListener('click', handoutDialog);
['tracker'].concat(Object.keys(BOARDS)).forEach((k) => {
  const b = el('button', k === 'tracker' ? 'Uniques now' : BOARDS[k].label);
  b.type = 'button';
  b.dataset.board = k;
  $('rankings-board').appendChild(b);
});
segment('rankings-board', 'board', state.board, (v) => { state.board = v; });
function markBoard() {
  document.querySelectorAll('#rankings-board button').forEach((b) => b.classList.toggle('on', b.dataset.board === state.board));
}
$('rankings-reset').addEventListener('click', () => confirmThen(
  'Start the rankings over?', 'Every count goes back to nothing, on every board. This cannot be undone.', 'Start over',
  async () => { await api('/rankings', { method: 'DELETE' }); toast('The rankings start over now.'); }
));
LOG_KINDS.forEach((k) => {
  const b = el('button', k[1]);
  b.type = 'button';
  b.dataset.kind = k[0];
  $('gamelog-kinds').appendChild(b);
});
segment('gamelog-kinds', 'kind', state.logKind, (v) => { state.logKind = v; });
$('gamelog-csv').addEventListener('click', gamelogCsv);
['trivia', 'number', 'lottery'].forEach((k) => $('new-' + k).addEventListener('click', () => chatGameDialog(k)));
let typing = null;
['players-filter', 'bans-filter', 'characters-find-name', 'guilds-find-name', 'regions-q', 'gamelog-character', 'gamelog-account', 'gamelog-q'].forEach((id) => {
  $(id).addEventListener('input', () => {
    clearTimeout(typing);
    typing = setTimeout(refresh, 300);
  });
});
$('character-back').addEventListener('click', () => go('characters'));
$('guild-back').addEventListener('click', () => go('guilds'));
$('character-find').addEventListener('submit', (e) => {
  e.preventDefault();
  const name = $('character-find-name').value.trim();
  if (!name) return;
  $('character-find-name').value = '';
  openPage('character', name);
});
segment('chat-view', 'view', state.chatView, (v) => { state.chatView = v; });
$('new-mute').addEventListener('click', () => muteDialog('character', ''));
$('chat-pause').addEventListener('click', () => {
  state.paused = !state.paused;
  $('chat-pause').textContent = state.paused ? 'Resume' : 'Pause';
  $('activity-pause').textContent = state.paused ? 'Resume' : 'Pause';
});

document.querySelectorAll('#activity-kinds button').forEach((b) => {
  b.classList.add('on');
  b.addEventListener('click', () => {
    state.kinds[b.dataset.kind] = !state.kinds[b.dataset.kind];
    b.classList.toggle('on', state.kinds[b.dataset.kind]);
    refresh();
  });
});

['chat-filter', 'activity-filter', 'audit-filter', 'traffic-filter'].forEach((id) => {
  $(id).addEventListener('input', refresh);
});
$('traffic-refused').addEventListener('change', refresh);
$('gamelog-day').addEventListener('change', refresh);

$('activity-pause').addEventListener('click', () => {
  state.paused = !state.paused;
  $('activity-pause').textContent = state.paused ? 'Resume' : 'Pause';
  $('chat-pause').textContent = state.paused ? 'Resume' : 'Pause';
});

$('server-notice').addEventListener('click', () => noticeDialog(false));
$('server-schedule').addEventListener('click', () => noticeDialog(true));
$('server-punish').addEventListener('click', () => punishDialog());
$('automation-new').addEventListener('click', () => newAutomation());
$('plan-rates').addEventListener('click', () => planDialog('settings'));
$('plan-maintenance').addEventListener('click', () => planDialog('maintenance'));
$('plan-notice').addEventListener('click', () => planDialog('notice'));
$('plan-handout').addEventListener('click', () => planDialog('handout'));

$('new-ban').addEventListener('click', () => banDialog(state.bansView === 'accounts' ? 'account' : 'address', ''));

let resizing = null;
window.addEventListener('resize', () => {
  clearTimeout(resizing);
  resizing = setTimeout(() => { if (page === 'overview' && token) drawCharts(); }, 150);
});

document.addEventListener('visibilitychange', () => { if (!document.hidden) refresh(); });

$('signin-form').addEventListener('submit', (e) => {
  e.preventDefault();
  token = $('token').value.trim();
  $('token').value = '';
  signIn();
});

$('signout').addEventListener('click', () => signOut(''));

async function maintenance(on, kick) {
  const body = { on: on, kick: kick, note: on ? $('maintenance-note').value.trim() : '' };
  const got = await api('/maintenance', { method: 'PUT', body: body });
  $('maintenance-note').value = '';
  toast(on
    ? 'Maintenance is on.' + (kick ? ' ' + got.kicked + ' disconnected.' : '')
    : 'Maintenance is off. Players can log in.');
}

function attempt(what) {
  what().then(refresh).catch((e) => { if (e.message !== 'signed out') toast(e.message, true); });
}

$('maintenance-on').addEventListener('click', () => attempt(() => maintenance(true, false)));
$('maintenance-off').addEventListener('click', () => attempt(() => maintenance(false, false)));
$('maintenance-kick').addEventListener('click', () => confirmThen(
  'Turn maintenance on and disconnect players?',
  'Everyone logged in who is not staff is disconnected now, and players cannot log in until it is turned off.',
  'Turn on and disconnect',
  () => maintenance(true, true)
));

$('reload').addEventListener('click', () => attempt(async () => {
  const r = await api('/reload', { method: 'POST' });
  let text = 'Reloaded.';
  if (r.restart_needed_for.length) text += ' A restart is needed for: ' + r.restart_needed_for.join(', ') + '.';
  if (r.warnings.length) text += ' ' + r.warnings.join(' ');
  $('reload-result').textContent = text;
  state.names = null;
}));

$('alerts-test').addEventListener('click', () => attempt(async () => {
  const r = await api('/alerts/test', { method: 'POST' });
  r.alerts.forEach((a) => {
    if (a.ok) toast('The alert "' + a.name + '" was delivered.');
    else toast('The alert "' + a.name + '" was not delivered: ' + a.error, true);
  });
}));

if (token) signIn(); else signOut('');

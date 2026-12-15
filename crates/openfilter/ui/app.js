// The OpenFilter panel. Everything here goes through the REST API with the
// token the operator pasted; the page holds no secret of its own. Nodes are
// built with createElement and textContent only: nothing from the wire is
// ever parsed as markup.
'use strict';

const API = 'api/v1';
const KEY = 'openfilter.token';
let token = sessionStorage.getItem(KEY) || '';
let role = 'read';
let tab = 'overview';
let timer = null;

const $ = (id) => document.getElementById(id);

function el(tag, text, cls) {
  const node = document.createElement(tag);
  if (text !== undefined && text !== null) node.textContent = String(text);
  if (cls) node.className = cls;
  return node;
}

function clear(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
}

async function api(path, options) {
  const opts = options || {};
  const headers = { Authorization: 'Bearer ' + token };
  if (opts.body) headers['Content-Type'] = 'application/json';
  const response = await fetch(API + path, {
    method: opts.method || 'GET',
    headers: headers,
    body: opts.body ? JSON.stringify(opts.body) : undefined,
    cache: 'no-store',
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
  return data;
}

function when(unix) {
  if (!unix) return '';
  return new Date(unix * 1000).toLocaleString();
}

function show(value, key) {
  if (value === null || value === undefined) return '';
  if (typeof value === 'boolean') return value ? 'yes' : 'no';
  if (key && /unix$/.test(key)) return when(value);
  if (key === 'opcode' && typeof value === 'number') {
    return '0x' + value.toString(16).toUpperCase().padStart(4, '0');
  }
  if (typeof value === 'object') return JSON.stringify(value);
  return String(value);
}

// A table of objects: one column per key, in the order first seen.
function table(rows, actions) {
  if (!rows || rows.length === 0) return el('p', 'Nothing to show.', 'muted');
  const keys = [];
  rows.forEach((row) => Object.keys(row).forEach((k) => {
    if (keys.indexOf(k) < 0) keys.push(k);
  }));
  const t = el('table');
  const head = el('tr');
  keys.forEach((k) => head.appendChild(el('th', k.replace(/_/g, ' '))));
  if (actions) head.appendChild(el('th', ''));
  t.appendChild(head);
  rows.forEach((row) => {
    const tr = el('tr');
    keys.forEach((k) => tr.appendChild(el('td', show(row[k], k))));
    if (actions) {
      const td = el('td');
      actions(row, td);
      tr.appendChild(td);
    }
    t.appendChild(tr);
  });
  return t;
}

function fill(id, node) {
  const target = $(id);
  clear(target);
  target.appendChild(node);
}

function counts(map) {
  const rows = Object.keys(map || {})
    .filter((k) => map[k] > 0)
    .map((k) => ({ reason: k.replace(/_/g, ' '), count: map[k] }));
  return table(rows);
}

function button(label, onClick) {
  const b = el('button', label);
  b.type = 'button';
  b.addEventListener('click', onClick);
  return b;
}

function notice(message) {
  $('notice').textContent = message || '';
}

const views = {
  async overview() {
    const s = await api('/status');
    const cards = $('stats');
    clear(cards);
    Object.keys(s.stats).forEach((k) => {
      const v = s.stats[k];
      if (typeof v === 'object') return;
      const card = el('div', null, 'card');
      card.appendChild(el('div', v, 'value'));
      card.appendChild(el('div', k.replace(/_/g, ' '), 'muted'));
      cards.appendChild(card);
    });
    const m = s.maintenance;
    $('maintenance-state').textContent = m
      ? 'On since ' + when(m.since_unix) + ', turned on by ' + m.by + (m.note ? ': ' + m.note : '') + '.'
      : 'Off.';
    $('maintenance-on').disabled = !!m;
    $('maintenance-kick').disabled = !!m;
    $('maintenance-off').disabled = !m;
    fill('listeners', table(s.listeners));
    fill('rejected', counts(s.stats.rejected));
    fill('violations', counts(s.stats.violations));
  },
  async sessions() {
    const s = await api('/sessions');
    fill('sessions', table(s.sessions, role === 'admin' ? (row, td) => {
      td.appendChild(button('Kick', async () => {
        await act(() => api('/sessions/' + row.id, { method: 'DELETE' }));
      }));
      if (row.ip) {
        td.appendChild(button('Ban address', async () => {
          await act(() => api('/bans', {
            method: 'POST',
            body: { target: row.ip, reason: 'banned from the panel' },
          }));
        }));
      }
      if (row.username) {
        td.appendChild(button('Ban account', async () => {
          await act(() => api('/account-bans', {
            method: 'POST',
            body: { account: row.username, reason: 'banned from the panel' },
          }));
        }));
      }
    } : null));
    const a = await api('/accounts');
    fill('accounts', table(a.accounts, role === 'admin' ? (row, td) => {
      td.appendChild(button('Kick', async () => {
        await act(() => api('/accounts/' + encodeURIComponent(row.account) + '/sessions', { method: 'DELETE' }));
      }));
    } : null));
  },
  async bans() {
    const s = await api('/bans');
    fill('bans', table(s.bans, role === 'admin' ? (row, td) => {
      td.appendChild(button('Lift', async () => {
        await act(() => api('/bans?target=' + encodeURIComponent(row.target), { method: 'DELETE' }));
      }));
    } : null));
    const a = await api('/account-bans');
    fill('account-bans', table(a.bans, role === 'admin' ? (row, td) => {
      td.appendChild(button('Lift', async () => {
        await act(() => api('/account-bans?account=' + encodeURIComponent(row.account), { method: 'DELETE' }));
      }));
    } : null));
  },
  async events() {
    const s = await api('/events?limit=300');
    fill('events', table(s.events.slice().reverse()));
  },
  async opcodes() {
    const s = await api('/opcodes');
    fill('opcodes', table(s.opcodes));
  },
  async packs() {
    const s = await api('/packs');
    fill('packs', table(s.packs));
  },
  async config() {
    const s = await api('/config');
    $('config').textContent = JSON.stringify(s.config, null, 2);
  },
};

async function act(what) {
  try {
    notice('');
    await what();
    await refresh();
  } catch (e) {
    if (e.message !== 'signed out') notice(e.message);
  }
}

async function refresh() {
  try {
    await views[tab]();
    notice('');
  } catch (e) {
    if (e.message !== 'signed out') notice(e.message);
  }
}

function select(name) {
  tab = name;
  document.querySelectorAll('.tab').forEach((s) => { s.hidden = s.id !== 'tab-' + name; });
  document.querySelectorAll('#tabs button').forEach((b) => {
    b.classList.toggle('active', b.dataset.tab === name);
  });
  refresh();
}

function signOut(message) {
  token = '';
  sessionStorage.removeItem(KEY);
  if (timer) clearInterval(timer);
  timer = null;
  $('panel').hidden = true;
  $('signout').hidden = true;
  $('who').textContent = '';
  $('signin').hidden = false;
  $('signin-error').textContent = message || '';
}

async function signIn() {
  let me;
  try {
    me = await api('/whoami');
  } catch (e) {
    if (e.message !== 'signed out') signOut(e.message);
    return;
  }
  role = me.role;
  sessionStorage.setItem(KEY, token);
  $('who').textContent = me.name + ' (' + me.role + ')';
  $('signin').hidden = true;
  $('signout').hidden = false;
  $('panel').hidden = false;
  document.querySelectorAll('.admin-only').forEach((n) => { n.hidden = role !== 'admin'; });
  select(tab);
  timer = setInterval(() => { if (tab !== 'config') refresh(); }, 3000);
}

document.querySelectorAll('#tabs button').forEach((b) => {
  b.addEventListener('click', () => select(b.dataset.tab));
});

$('signin-form').addEventListener('submit', (e) => {
  e.preventDefault();
  token = $('token').value.trim();
  $('token').value = '';
  signIn();
});

$('signout').addEventListener('click', () => signOut(''));

$('ban-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const body = { target: $('ban-target').value.trim(), reason: $('ban-reason').value.trim() };
  const minutes = parseInt($('ban-minutes').value, 10);
  if (minutes > 0) body.duration_secs = minutes * 60;
  act(async () => {
    await api('/bans', { method: 'POST', body: body });
    $('ban-form').reset();
  });
});

function maintenance(on, kick) {
  act(async () => {
    await api('/maintenance', {
      method: 'PUT',
      body: { on: on, kick: kick, note: on ? $('maintenance-note').value.trim() : '' },
    });
    $('maintenance-note').value = '';
  });
}

$('maintenance-on').addEventListener('click', () => maintenance(true, false));
$('maintenance-kick').addEventListener('click', () => maintenance(true, true));
$('maintenance-off').addEventListener('click', () => maintenance(false, false));

$('account-ban-form').addEventListener('submit', (e) => {
  e.preventDefault();
  const body = {
    account: $('account-ban-name').value.trim(),
    reason: $('account-ban-reason').value.trim(),
  };
  const minutes = parseInt($('account-ban-minutes').value, 10);
  if (minutes > 0) body.duration_secs = minutes * 60;
  act(async () => {
    await api('/account-bans', { method: 'POST', body: body });
    $('account-ban-form').reset();
  });
});

$('reload').addEventListener('click', () => {
  act(async () => {
    const r = await api('/reload', { method: 'POST' });
    let text = 'Reloaded.';
    if (r.restart_needed_for.length) {
      text += ' A restart is needed for: ' + r.restart_needed_for.join(', ') + '.';
    }
    if (r.warnings.length) text += ' ' + r.warnings.join(' ');
    $('reload-result').textContent = text;
  });
});

if (token) signIn(); else signOut('');

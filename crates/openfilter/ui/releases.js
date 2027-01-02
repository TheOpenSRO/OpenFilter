// The launcher's releases and notices: what players download, in which
// version, signed with whose key, and what the launcher tells them.
'use strict';

const SYSTEM_NAMES = {
  all: 'For every system',
  'windows-x86_64': 'Windows',
  'linux-x86_64': 'Linux',
  'macos-universal': 'macOS',
};
const KEEPS = { managed: 'as published', once: 'the player\u2019s, once it is there', launcher: 'the launcher itself' };
const UPLOADS_AT_ONCE = 3;
const PART_TRIES = 5;

// Files on their way from this browser: { group, path, file, have, state,
// why, cut }.
const sending = { queue: [], running: 0 };
// The notices as they are being written; null until they were read.
const notices = { items: null, published: null, changed: false };

const isAdmin = () => role === 'admin';
const filesOf = (n) => num(n) + (n === 1 ? ' file' : ' files');

async function waitFor(ms) {
  await new Promise((done) => setTimeout(done, ms));
}

// Sends one part, again when the connection breaks off.
async function sendPart(id, offset, blob) {
  for (let n = 1; ; n += 1) {
    let response;
    try {
      response = await fetch(API + '/releases/uploads/' + id + '?offset=' + offset, {
        method: 'PUT', headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/octet-stream' }, body: blob, cache: 'no-store',
      });
    } catch (e) {
      response = null;
    }
    if (response && response.ok) return (await response.json()).have;
    const data = response ? await response.json().catch(() => null) : null;
    const again = !response || response.status >= 500 || response.status === 429;
    if (!again || n >= PART_TRIES) throw new Error((data && data.error) || (response ? 'HTTP ' + response.status : 'the connection broke off'));
    await waitFor(500 * n);
  }
}

async function sendFile(u) {
  let id = null;
  try {
    u.state = 'sending';
    const begun = await api('/releases/uploads', { method: 'POST', body: { group: u.group, path: u.path, size: u.file.size } });
    id = begun.id;
    while (u.have < u.file.size) {
      if (u.cut) throw new Error('cancelled');
      u.have = await sendPart(id, u.have, u.file.slice(u.have, u.have + begun.part));
      showSending();
    }
    u.state = 'packing';
    showSending();
    await api('/releases/uploads/' + id, { method: 'POST' });
    for (let wait = 200; ; wait = Math.min(wait * 1.5, 3000)) {
      await waitFor(wait);
      if ((await api('/releases/uploads/' + id)).done) break;
    }
    u.state = 'done';
  } catch (e) {
    u.state = 'failed';
    u.why = e.message;
    if (id) api('/releases/uploads/' + id, { method: 'DELETE' }).catch(() => {});
  }
}

function pump() {
  while (sending.running < UPLOADS_AT_ONCE) {
    const next = sending.queue.find((u) => u.state === 'waiting');
    if (!next) break;
    sending.running += 1;
    sendFile(next).then(() => {
      sending.running -= 1;
      showSending();
      pump();
      if (!sending.running && page === 'releases') refresh();
    });
  }
  showSending();
}

// `found` is [path, file] pairs.
function send(group, found) {
  const files = found.filter((f) => !/(^|\/)(\.DS_Store|Thumbs\.db|desktop\.ini)$/i.test(f[0]));
  if (!files.length) return;
  sending.queue = sending.queue.filter((u) => u.state !== 'done' && u.state !== 'failed');
  files.forEach((f) => sending.queue.push({ group: group, path: f[0], file: f[1], have: 0, state: 'waiting', why: '', cut: false }));
  pump();
}

function showSending() {
  const box = $('releases-sending');
  if (!box) return;
  clear(box);
  const all = sending.queue;
  if (!all.length) return;
  const open = all.filter((u) => u.state === 'waiting' || u.state === 'sending' || u.state === 'packing');
  const failed = all.filter((u) => u.state === 'failed');
  const head = el('div', null, 'block-head');
  const total = all.reduce((n, u) => n + u.file.size, 0);
  const have = all.reduce((n, u) => n + (u.state === 'done' ? u.file.size : u.have), 0);
  head.appendChild(el('h2', open.length ? 'Uploading ' + num(all.length - open.length) + ' of ' + num(all.length) + ' files' : filesOf(all.length - failed.length) + ' uploaded'));
  if (open.length) {
    head.appendChild(button('Cancel', () => {
      open.forEach((u) => { u.cut = true; if (u.state === 'waiting') { u.state = 'failed'; u.why = 'cancelled'; } });
      showSending();
    }, 'small'));
  } else {
    head.appendChild(button('Close', () => { sending.queue = []; showSending(); }, 'small'));
  }
  box.appendChild(head);
  if (open.length) {
    const bar = el('progress');
    bar.max = total || 1;
    bar.value = have;
    bar.setAttribute('aria-label', 'Uploaded');
    box.appendChild(bar);
    const now = open.filter((u) => u.state !== 'waiting').map((u) => u.path + (u.state === 'packing' ? ' (being packed)' : ''));
    box.appendChild(el('p', bytes(have) + ' of ' + bytes(total) + (now.length ? ': ' + now.join(', ') : ''), 'dim'));
  }
  failed.forEach((u) => box.appendChild(el('p', u.path + ': ' + u.why, 'bad')));
}

window.addEventListener('beforeunload', (e) => {
  if (sending.running || notices.changed) e.preventDefault();
});

// Lets the operator choose files or a folder. Of a folder, what is in it is
// taken, without its own name.
function pick(group, folder) {
  const input = el('input');
  input.type = 'file';
  input.multiple = true;
  if (folder) input.webkitdirectory = true;
  input.addEventListener('change', () => {
    const files = Array.from(input.files).map((f) => [folder ? f.webkitRelativePath.split('/').slice(1).join('/') : f.name, f]);
    if (folder) { send(group, files); return; }
    ask({
      title: files.length === 1 ? 'Add ' + files[0][0] : 'Add ' + num(files.length) + ' files',
      ok: 'Upload',
      fields: [{ name: 'to', label: 'Into the folder', placeholder: 'the game\u2019s own folder', hint: 'Such as pk2. Leave it empty for files that lie beside the game.' }],
      run: async (v) => {
        const to = v.to.replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
        send(group, files.map((f) => [(to ? to + '/' : '') + f[0], f[1]]));
      },
    });
  });
  input.click();
}

// Adds the passphrase to a dialog when the key's is not kept.
function passphraseField(key) {
  return key && key.fingerprint && !key.remembers ? [{ name: 'passphrase', label: 'The signing key\u2019s passphrase', type: 'password', required: true }] : [];
}

function publishDialog(r, key) {
  const loads = Object.keys(r.download).map((s) => SYSTEM_NAMES[s] + ' ' + bytes(r.download[s]));
  let boxes;
  ask({
    title: 'Publish a release',
    text: 'Players get it the next time they open the launcher. It takes the place of ' + (r.version ? 'version ' + r.version : 'nothing: it is the first') + '.'
      + (loads.length ? ' To download, at most: ' + loads.join(', ') + '.' : '')
      + (key.fingerprint ? '' : ' It goes out unsigned.'),
    ok: 'Publish',
    fields: [{ name: 'version', label: 'Version', value: r.next_patch || !r.version ? r.next_version : '', placeholder: r.next_version, required: true }].concat(passphraseField(key)),
    setup: (inputs) => { boxes = inputs; },
    run: async (v) => {
      const body = { version: v.version };
      if (boxes.passphrase) body.passphrase = boxes.passphrase.value;
      const got = await api('/releases/publish', { method: 'POST', body: body });
      toast('Version ' + got.version + ' is published.');
    },
  });
}

function generateKeyDialog(hasKey) {
  let boxes;
  ask({
    title: 'Generate a signing key',
    text: 'OpenFilter creates a new OpenPGP key for this download only. Save the file and its passphrase separately.'
      + (hasKey ? ' Your current key stays active. Changing it later requires new launchers.' : ' Choose Add a key to use the downloaded file.'),
    ok: 'Generate and download',
    fields: [
      { name: 'algorithm', label: 'Key type', options: [['p384', 'ECC P-384 (default)'], ['p256', 'ECC P-256'], ['ed25519', 'Ed25519']] },
      { name: 'word', label: 'New passphrase', type: 'password', required: true, hint: 'Choose a long, unique passphrase. You need it to use the key.' },
      { name: 'again', label: 'Confirm passphrase', type: 'password', required: true },
    ],
    setup: (inputs) => {
      boxes = inputs;
      boxes.word.autocomplete = boxes.again.autocomplete = 'new-password';
      $('ask').addEventListener('close', () => {
        boxes.word.value = boxes.again.value = '';
      }, { once: true });
    },
    run: async (v) => {
      const passphrase = boxes.word.value;
      if (!passphrase.trim()) throw new Error('Enter a passphrase.');
      if (passphrase !== boxes.again.value) throw new Error('The passphrases do not match.');
      const key = await api('/releases/key/generate', { method: 'POST', body: { algorithm: v.algorithm, passphrase } });
      saveText('openfilter-private-' + key.fingerprint.slice(-16) + '.asc', key.private);
      toast(hasKey ? 'Keep the download safe. Your active key is unchanged.' : 'Choose Add a key and select the downloaded .asc file to start signing.');
    },
  });
}

function keyDialog() {
  let boxes;
  ask({
    title: 'Signing key',
    text: 'Choose the private .asc file from Generate a key or export your own OpenPGP key in ASCII armor. It is kept on the filter\u2019s machine and never shown again.'
      + (location.protocol === 'https:' || /^(localhost|127\.|\[::1\])/.test(location.hostname) ? '' : ' This panel was opened without HTTPS: on a network you do not trust, others can read the key on its way.'),
    ok: 'Use this key',
    fields: [
      { name: 'file', label: 'The key\u2019s file', type: 'file', required: true },
      { name: 'passphrase', label: 'Its passphrase', type: 'password' },
      { name: 'remember', label: 'The passphrase', options: [['no', 'Ask me each time I publish (safer)'], ['yes', 'Keep it on the filter\u2019s machine']] },
    ],
    setup: (inputs) => { boxes = inputs; },
    run: async (v) => {
      const body = { private: await boxes.file.files[0].text(), passphrase: boxes.passphrase.value, remember: v.remember === 'yes' };
      await api('/releases/key', { method: 'PUT', body: body });
      toast('Releases are signed with this key from now on.');
    },
  });
}

function saveText(name, text) {
  const a = el('a');
  a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

function change(path, body, said) {
  return api('/releases/' + path, { method: 'POST', body: body || {} })
    .then(() => { if (said) toast(said); refresh(); })
    .catch((e) => { if (e.message !== 'signed out') toast(e.message, true); });
}

// The settings that tell the game which server to connect to.
function serverLines(name, address, port) {
  const text = (s) => "'" + s.replace(/'/g, "''") + "'";
  return 'servers:\n  ' + text(name) + ':\n    type: truesro\n    gateway: { address: ' + text(address) + ', port: ' + port + ' }\n';
}

function serverDialog(r) {
  ask({
    title: 'The address players connect to',
    text: 'It goes into setting/config.yaml, which every player gets with the release. The login screen then shows your server by its name.',
    ok: 'Add it to the release',
    fields: [
      { name: 'name', label: 'Name on the login screen', value: r.name, max: 40, required: true },
      { name: 'address', label: 'Address of the game server', placeholder: 'play.example.org', required: true, hint: 'How players reach this filter from outside, without the port.' },
      { name: 'port', label: 'Port', value: '15779', required: true },
    ],
    run: async (v) => {
      const address = v.address.trim();
      const port = Number(v.port);
      if (!/^([A-Za-z0-9.-]+|[0-9A-Fa-f:.]+)$/.test(address)) throw new Error('This is no address: a name such as play.example.org, or an IP address.');
      if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('The port is a number from 1 to 65535.');
      send('all', [['setting/config.yaml', new File([serverLines(v.name.trim(), address, port)], 'config.yaml')]]);
    },
  });
}

// What a game that comes from here alone would lack.
function lacks(r) {
  const has = (path) => r.groups.some((g) => g.files.some((f) => f.path.toLowerCase() === path));
  const out = [];
  if (!r.groups.some((g) => g.start)) return out;
  if (!has('setting/config.yaml')) {
    const p = el('p', 'The game doesn\u2019t know your server yet: there is no setting/config.yaml in the release. ', 'warn-text');
    if (isAdmin()) p.appendChild(button('Set the address', () => serverDialog(r), 'small'));
    out.push(p);
  }
  if (has('pk2/media.pk2') && !has('pk2/sro_client.exe')) {
    out.push(el('p', 'The game takes its mouse pointers from sro_client.exe, which is not in the release. Add yours to the folder pk2.', 'dim'));
  }
  return out;
}

function releaseGroup(r, g) {
  const box = el('div', null, 'block release-group');
  const head = el('div', null, 'block-head');
  const size = g.files.reduce((n, f) => n + f.size, 0);
  head.appendChild(el('h2', SYSTEM_NAMES[g.group]));
  if (isAdmin()) {
    const acts = el('div', null, 'row');
    acts.appendChild(button('Add files', () => pick(g.group, false), 'small'));
    acts.appendChild(button('Add a folder', () => pick(g.group, true), 'small'));
    head.appendChild(acts);
  }
  box.appendChild(head);
  if (g.files.length) {
    const line = el('p', filesOf(g.files.length) + ', ' + bytes(size) + '. ', 'dim');
    if (g.group !== 'all') {
      line.appendChild(document.createTextNode(g.start ? 'The launcher starts ' : 'Choose the program the launcher starts.'));
      if (g.start) line.appendChild(el('span', g.start, 'mono'));
    }
    box.appendChild(line);
  }
  box.appendChild(grid('release-' + g.group, [
    { label: 'File', get: (f) => f.path, show: (f) => el('span', f.path, 'mono'), cls: 'wrap' },
    { label: 'Size', get: (f) => f.size, show: (f) => bytes(f.size), cls: 'num' },
    { label: 'Kept', get: (f) => f.kind, show: (f) => KEEPS[f.kind] || f.kind },
    { label: '', get: (f) => f.state || '', show: (f) => (f.state ? el('span', f.state, 'tag ' + (f.state === 'new' ? 'good' : 'warn')) : '') },
  ], g.files, {
    none: g.group === 'all' ? 'No files. Archives such as pk2 go here: every system gets them.' : 'No files. Players on ' + SYSTEM_NAMES[g.group] + ' get nothing until there are some.',
    acts: isAdmin() ? (f, td) => {
      td.appendChild(button('Change', () => ask({
        title: f.path,
        ok: 'Save',
        fields: [{ name: 'kind', label: 'The launcher keeps it', value: f.kind, options: Object.keys(KEEPS).map((k) => [k, KEEPS[k]]) }]
          .concat(g.group !== 'all' && g.start !== f.path ? [{ name: 'start', label: 'The launcher starts it', options: [['no', 'No'], ['yes', 'Yes: it is the game']] }] : []),
        run: async (v) => {
          if (v.kind !== f.kind) await api('/releases/kind', { method: 'POST', body: { group: g.group, path: f.path, kind: v.kind } });
          if (v.start === 'yes') await api('/releases/start', { method: 'POST', body: { group: g.group, path: f.path } });
        },
      }), 'small'));
      td.appendChild(button('Remove', () => change('remove', { group: g.group, path: f.path }), 'small'));
    } : null,
  }));
  if (g.removed.length) {
    const some = g.removed.slice(0, 8).join(', ') + (g.removed.length > 8 ? ' and ' + num(g.removed.length - 8) + ' more' : '');
    box.appendChild(el('p', 'Deleted at players with the next release: ' + some, 'warn-text'));
  }
  if (isAdmin()) {
    box.addEventListener('dragover', (e) => { e.preventDefault(); box.classList.add('over'); });
    box.addEventListener('dragleave', (e) => { if (!box.contains(e.relatedTarget)) box.classList.remove('over'); });
    box.addEventListener('drop', async (e) => {
      e.preventDefault();
      box.classList.remove('over');
      const entries = Array.from(e.dataTransfer.items).map((i) => i.webkitGetAsEntry()).filter(Boolean);
      const found = [];
      for (const entry of entries) await unfold(entry, '', found);
      send(g.group, found);
    });
  }
  return box;
}

// What was dropped: files, and folders with what is in them under their names.
async function unfold(entry, before, found) {
  if (entry.isFile) {
    found.push([before + entry.name, await new Promise((ok, no) => entry.file(ok, no))]);
    return;
  }
  const reader = entry.createReader();
  for (;;) {
    const some = await new Promise((ok, no) => reader.readEntries(ok, no));
    if (!some.length) return;
    for (const inner of some) await unfold(inner, before + entry.name + '/', found);
  }
}

const NO_RELEASES = 'Releases are off. Add a [releases] table to the configuration file and restart the filter: then the launcher\u2019s files can be published here.';

pages.releases = async function releases() {
  const got = await api('/releases');
  const r = got.releases;
  const key = got.key;
  const box = el('div');
  if (!r) {
    fill('releases', el('p', NO_RELEASES, 'none'));
    return;
  }
  const figures = el('div', null, 'figures');
  figures.appendChild(figure('Players have', r.version || 'nothing', '', r.published ? 'since ' + stamp(r.published) : 'no release yet'));
  figures.appendChild(figure('Next version', r.next_version, '', r.next_patch ? 'counts up by itself' : 'you choose it each time'));
  const most = Math.max(0, ...Object.values(r.download));
  figures.appendChild(figure('To download', bytes(most), '', r.version ? 'at most, for somebody who is up to date' : 'for a new player, before packing'));
  box.appendChild(figures);

  if (isAdmin()) {
    const bar = el('div', null, 'toolbar');
    const publish = button('Publish\u2026', () => publishDialog(r, key), 'primary');
    const why = !r.name ? 'Give the server a name first.' : !key.fingerprint && !key.allow_unsigned ? 'Add a signing key first.' : !Object.keys(r.download).length ? 'Add the game\u2019s files first.' : !r.changed ? 'Nothing has changed since the last release.' : '';
    publish.disabled = !!why;
    bar.appendChild(publish);
    if (r.design_changed) bar.appendChild(el('span', 'The launcher\u2019s look has changed.', 'dim'));
    if (r.changed && r.version) bar.appendChild(button('Undo all changes', () => confirmThen('Undo all changes?', 'The next release goes back to what players have now. Files you uploaded since then have to be uploaded again.', 'Undo', () => api('/releases/undo', { method: 'POST', body: {} }))));
    bar.appendChild(button('Take files from the server\u2019s folder', () => confirmThen(
      'Take files from the server\u2019s folder?',
      'For large files: put them into ' + r.incoming + ' on the filter\u2019s machine, in the folder all, windows-x86_64, linux-x86_64 or macos-universal. They are taken into the next release and deleted there.',
      'Take them', async () => { const n = await api('/releases/incoming', { method: 'POST' }); toast(filesOf(n.files) + ' to take in.'); },
    )));
    if (why) bar.appendChild(el('span', why, 'dim'));
    box.appendChild(bar);
  }
  if (r.task) box.appendChild(el('p', 'Taking in files from the server\u2019s folder, ' + num(r.task.done) + ' of ' + num(r.task.of) + ' done: ' + r.task.what, 'warn-text'));
  if (r.incoming_error) box.appendChild(el('p', r.incoming_error, 'bad'));
  if (!r.task && !sending.running) lacks(r).forEach((p) => box.appendChild(p));
  // What another browser left half sent keeps a release from going out.
  if (!sending.running) {
    r.uploads.forEach((u) => {
      const p = el('p', u.path + ' is being uploaded from another window (' + bytes(u.have) + ' of ' + bytes(u.size) + '). ', 'dim');
      if (isAdmin()) p.appendChild(button('Cancel it', () => api('/releases/uploads/' + u.id, { method: 'DELETE' }).then(refresh).catch((e) => toast(e.message, true)), 'link'));
      box.appendChild(p);
    });
  }

  const setup = el('div', null, 'settings-group');
  setup.appendChild(el('h2', 'Server and signing'));
  const rows = [
    { what: 'The server\u2019s name', now: r.name || 'none yet', act: 'Change', run: () => ask({ title: 'The server\u2019s name', ok: 'Save', fields: [{ name: 'name', label: 'Name', value: r.name, max: 40, required: true, hint: 'Players see it in the launcher and at the bottom left of the login screen.' }], run: (v) => api('/releases/settings', { method: 'POST', body: { name: v.name } }) }) },
    { what: 'Version', now: r.next_patch ? 'the last number counts up by itself' : 'chosen at each release', act: r.next_patch ? 'Choose it each time' : 'Count up by itself', run: () => change('settings', { next_patch: !r.next_patch }) },
    { what: 'Signing key', now: key.fingerprint ? key.fingerprint.replace(/(.{4})(?=.)/g, '$1 ') + (key.remembers ? ' (passphrase kept)' : ' (passphrase asked each time)') : key.allow_unsigned ? 'none: releases go out unsigned' : 'none yet', mono: !!key.fingerprint, act: key.fingerprint ? 'Replace' : 'Add a key', run: keyDialog, key: true },
  ];
  setup.appendChild(grid('', [
    { label: 'Setting', show: (x) => x.what },
    { label: 'Now', show: (x) => el('span', x.now, x.mono ? 'mono' : ''), cls: 'wrap' },
  ], rows, {
    acts: (x, td) => {
      if (x.key && key.public) td.appendChild(button('Save the public key', () => saveText('signing-key.asc', key.public), 'small'));
      if (!isAdmin()) return;
      td.appendChild(button(x.act, x.run, 'small'));
      if (x.key) {
        const make = button('Generate a key', () => generateKeyDialog(!!key.fingerprint), 'small');
        td.appendChild(make);
        if (!window.isSecureContext) {
          make.disabled = true;
          td.appendChild(el('span', 'Open the panel over HTTPS or on localhost to generate a key.', 'dim'));
        }
      }
      if (x.key && key.fingerprint) td.appendChild(button('Remove', () => confirmThen('Remove the signing key?', 'Nothing can be published until there is a key again. Launchers take only releases signed with a key they were built with, so keep a copy of this one.', 'Remove', () => api('/releases/key', { method: 'DELETE' })), 'small'));
    },
  }));
  box.appendChild(setup);
  r.groups.forEach((g) => box.appendChild(releaseGroup(r, g)));
  fill('releases', box);
  showSending();
};

// ------------------------------------------------------------- notices

// The tags the launcher knows, as OpenLauncher reads them: <br>, <b> and
// <font color=...>. Others are left out; what is no tag stays.
function noticeNodes(text) {
  const root = el('div');
  let at = root;
  const open = [];
  const put = (t) => { if (t) at.appendChild(document.createTextNode(t)); };
  const entities = { '&lt;': '<', '&gt;': '>', '&amp;': '&', '&quot;': '"', '&nbsp;': '\u00a0' };
  const words = (t) => t.replace(/&(lt|gt|amp|quot|nbsp);/g, (e) => entities[e]);
  let last = 0;
  const tags = /<(\/?)([a-z][a-z0-9]*)\b([^<>]*)>/gi;
  for (let m = tags.exec(text); m; m = tags.exec(text)) {
    put(words(text.slice(last, m.index)));
    last = tags.lastIndex;
    const name = m[2].toLowerCase();
    if (name === 'br') at.appendChild(el('br'));
    if (name !== 'b' && name !== 'font') continue;
    if (!m[1]) {
      const node = el(name === 'b' ? 'b' : 'span');
      const color = /color\s*=\s*["']?([#\w]+)/i.exec(m[3]);
      if (color) node.style.color = /^[0-9a-f]{6}$/i.test(color[1]) ? '#' + color[1] : color[1];
      at.appendChild(node);
      open.push([name, at]);
      at = node;
    } else if (open.length && open[open.length - 1][0] === name) {
      at = open.pop()[1];
    }
  }
  put(words(text.slice(last)));
  return root;
}

function launcherNoticeDialog(index) {
  const had = index === null ? { title: '', date: isoDay(new Date()), text: '' } : notices.items[index];
  ask({
    title: index === null ? 'New notice' : 'Change a notice',
    ok: 'Done',
    fields: [
      { name: 'title', label: 'Headline', value: had.title, max: 200, required: true },
      { name: 'date', label: 'Date', value: had.date, max: 40, hint: 'Shown as you write it.' },
      { name: 'text', label: 'Text', value: had.text.replace(/<br\s*\/?>\n?/gi, '\n'), lines: 9 },
    ],
    setup: (inputs, holder) => {
      const text = inputs.text;
      const tools = el('div', null, 'row notice-tools');
      const wrap = (before, after) => {
        const [a, b] = [text.selectionStart, text.selectionEnd];
        text.setRangeText(before + text.value.slice(a, b) + after, a, b, 'end');
        text.focus();
        text.dispatchEvent(new Event('input'));
      };
      const color = el('input');
      color.type = 'color';
      color.value = '#ff3030';
      color.setAttribute('aria-label', 'Colour');
      tools.appendChild(button('Bold', () => wrap('<b>', '</b>'), 'small'));
      tools.appendChild(button('Colour', () => wrap('<font color="' + color.value + '">', '</font>'), 'small'));
      tools.appendChild(color);
      holder.appendChild(tools);
      const shown = el('div', null, 'notice-preview');
      const draw = () => clear(shown).appendChild(noticeNodes(text.value.replace(/\n/g, '<br>')));
      text.addEventListener('input', draw);
      draw();
      holder.appendChild(shown);
    },
    run: async (v) => {
      const item = { title: v.title, date: v.date, text: v.text.replace(/\r?\n/g, '<br>') };
      if (index === null) notices.items.unshift(item);
      else notices.items[index] = item;
      notices.changed = true;
    },
  });
}

function isoDay(d) {
  const two = (n) => String(n).padStart(2, '0');
  return d.getFullYear() + '-' + two(d.getMonth() + 1) + '-' + two(d.getDate());
}

pages.notices = async function launcherNotices() {
  const got = await api('/releases');
  if (!got.releases) {
    fill('notices', el('p', NO_RELEASES, 'none'));
    return;
  }
  if (!notices.changed) {
    const now = await api('/releases/notices');
    notices.items = now.notices;
    notices.published = now.published;
  }
  const key = got.key;
  const box = el('div');
  if (isAdmin()) {
    const bar = el('div', null, 'toolbar');
    const ready = key.fingerprint || key.allow_unsigned;
    const publish = button('Publish the notices\u2026', () => {
      let boxes;
      ask({
        title: 'Publish the notices',
        text: 'Launchers show them from now on. No new release is needed.',
        ok: 'Publish',
        fields: passphraseField(key),
        setup: (inputs) => { boxes = inputs; },
        run: async () => {
          const body = { notices: notices.items };
          if (boxes.passphrase) body.passphrase = boxes.passphrase.value;
          await api('/releases/notices', { method: 'PUT', body: body });
          notices.changed = false;
          toast('The notices are published.');
        },
      });
    }, 'primary');
    publish.disabled = !notices.changed || !ready;
    bar.appendChild(publish);
    bar.appendChild(button('New notice', () => launcherNoticeDialog(null)));
    if (notices.changed) bar.appendChild(button('Undo my changes', () => { notices.changed = false; refresh(); }));
    bar.appendChild(el('span', !ready ? 'Add a signing key on the Releases page first.' : notices.changed ? 'Not published yet.' : notices.published ? 'Published ' + stamp(notices.published) + '.' : 'None published yet.', notices.changed ? 'warn-text' : 'dim'));
    box.appendChild(bar);
  }
  if (!notices.items.length) box.appendChild(el('p', 'No notices.', 'none'));
  notices.items.forEach((n, i) => {
    const item = el('div', null, 'block notice-item');
    const head = el('div', null, 'block-head');
    const title = el('h2', n.title);
    head.appendChild(title);
    if (isAdmin()) {
      const acts = el('div', null, 'row');
      const move = (by) => {
        const [x] = notices.items.splice(i, 1);
        notices.items.splice(i + by, 0, x);
        notices.changed = true;
        refresh();
      };
      const up = button('\u2191', () => move(-1), 'small');
      up.setAttribute('aria-label', 'Move up');
      up.disabled = i === 0;
      const down = button('\u2193', () => move(1), 'small');
      down.setAttribute('aria-label', 'Move down');
      down.disabled = i === notices.items.length - 1;
      acts.appendChild(up);
      acts.appendChild(down);
      acts.appendChild(button('Change', () => launcherNoticeDialog(i), 'small'));
      acts.appendChild(button('Delete', () => { notices.items.splice(i, 1); notices.changed = true; refresh(); }, 'small'));
      head.appendChild(acts);
    }
    item.appendChild(head);
    if (n.date) item.appendChild(el('p', n.date, 'dim'));
    const text = el('div', null, 'notice-preview');
    text.appendChild(noticeNodes(n.text));
    item.appendChild(text);
    box.appendChild(item);
  });
  fill('notices', box);
};

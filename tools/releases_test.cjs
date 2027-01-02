// Browser regression for the launcher's releases and notices. From the repo
// root, with Playwright and its Chromium installed, run
// node tools/releases_test.cjs. All requests go to fixtures.
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { chromium } = require('playwright');

const PART = 1000;
const WORD = ' two words ';
const key = { fingerprint: null, public: null, remembers: false, allow_unsigned: false };
const group = (name) => ({ group: name, start: '', files: [], removed: [] });
const releases = {
  name: '', next_patch: true, version: null, published: null, next_version: '1.0.0', changed: true, download: {},
  groups: ['all', 'windows-x86_64', 'linux-x86_64', 'macos-universal'].map(group), task: null, uploads: [], incoming: '/srv/incoming', incoming_error: null,
};
let notices = { notices: [], published: null };
const uploads = {};
const asked = [];
let dropped = false;

function answer(method, url, body) {
  const at = url.pathname.replace('/api/v1', '');
  if (at === '/status') return { stats: {} };
  if (at === '/opcodes/names') return { names: [] };
  if (at === '/whoami') return { role: 'admin', name: 'Operator' };
  if (at === '/releases' && method === 'GET') return { releases, key };
  asked.push([method, at, at.startsWith('/releases/uploads/') ? null : body && JSON.parse(body)]);
  const sent = asked[asked.length - 1][2];
  if (at === '/releases/key/generate') return { private: 'ENCRYPTED BACKUP', fingerprint: 'CDEF'.repeat(10) };
  if (at === '/releases/settings') Object.assign(releases, sent);
  if (at === '/releases/key' && method === 'PUT') { key.fingerprint = 'AB12'.repeat(10); key.public = 'PUBLIC'; key.remembers = sent.remember; }
  if (at === '/releases/uploads') { const id = 'u' + Object.keys(uploads).length; uploads[id] = { sent, data: '', polls: 0 }; return { id, part: PART }; }
  const upload = uploads[at.split('/')[3]];
  if (upload && method === 'PUT') {
    // The first answer gets lost: the same part comes again.
    if (!dropped) { dropped = true; return null; }
    assert.equal(Number(url.searchParams.get('offset')), upload.data.length);
    upload.data += body;
    return { have: upload.data.length };
  }
  if (upload && method === 'GET') {
    upload.polls += 1;
    if (upload.polls < 2) return { done: false };
    const g = releases.groups.find((x) => x.group === upload.sent.group);
    g.files.push({ path: upload.sent.path, size: upload.sent.size, kind: 'managed', state: 'new' });
    if (g.group !== 'all') { g.start = upload.sent.path; releases.download[g.group] = 3500; }
    return { done: true };
  }
  if (at === '/releases/publish') { releases.version = sent.version; releases.next_version = '2.0.1'; releases.changed = false; releases.published = 1; return { version: sent.version }; }
  if (at === '/releases/notices' && method === 'GET') return notices;
  if (at === '/releases/notices') notices = { notices: sent.notices, published: 2 };
  return {};
}

async function main() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'releases-'));
  const shots = process.env.SHOTS;
  fs.writeFileSync(path.join(dir, 'Data.pk2'), 'd'.repeat(2500));
  fs.writeFileSync(path.join(dir, 'Game.exe'), 'g'.repeat(1000));
  fs.writeFileSync(path.join(dir, 'key.asc'), 'PRIVATE');
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1200, height: 1000 } });
  page.setDefaultTimeout(8000);
  const errors = [];
  page.on('pageerror', (e) => { errors.push(e.message); console.error(e.message); });
  await page.route('**/*', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (['/', '/app.css'].includes(url.pathname)) return route.fulfill({ path: 'crates/openfilter/ui' + (url.pathname === '/' ? '/index.html' : url.pathname) });
    if (url.pathname === '/app.js') {
      const js = ['model', 'inspector-stats', 'inspector', 'app', 'releases', 'designer', 'map'].map((n) => fs.readFileSync('crates/openfilter/ui/' + n + '.js', 'utf8')).join('\n');
      return route.fulfill({ contentType: 'text/javascript', body: js });
    }
    const json = answer(request.method(), url, request.postData());
    return json ? route.fulfill({ json }) : route.abort('connectionreset');
  });
  await page.addInitScript(() => sessionStorage.setItem('openfilter.token', 'fixture'));
  if (process.env.SHOTS) page.on('console', (m) => console.log(m.text()));
  await page.goto('https://panel.invalid/#/releases');
  const main = page.locator('#page-releases');
  const dialog = page.locator('#ask');
  const publish = main.getByRole('button', { name: 'Publish\u2026' });
  await main.getByText('Give the server a name first.').waitFor();
  assert(await publish.isDisabled());
  await main.getByRole('button', { name: 'Change' }).click();
  await dialog.getByLabel('Name').fill('Jade Road');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await main.getByText('Add a signing key first.').waitFor();
  await main.getByRole('button', { name: 'Generate a key' }).click();
  assert.equal(await dialog.getByLabel('Key type').inputValue(), 'p384');
  assert.deepEqual(await dialog.locator('select option').evaluateAll(options => options.map(o => o.value)), ['p384', 'p256', 'ed25519']);
  await dialog.getByLabel('New passphrase').fill(WORD);
  await dialog.getByLabel('Confirm passphrase').fill('mismatch');
  const generate = dialog.getByRole('button', { name: 'Generate and download' });
  await generate.click();
  await dialog.getByText('The passphrases do not match.').waitFor();
  assert(!asked.some(a => a[1].startsWith('/releases/key')));
  await dialog.getByLabel('Confirm passphrase').fill(WORD);
  const downloaded = page.waitForEvent('download');
  await generate.click();
  const file = await downloaded;
  assert.equal(file.suggestedFilename(), 'openfilter-private-CDEFCDEFCDEFCDEF.asc');
  assert.equal(fs.readFileSync(await file.path(), 'utf8'), 'ENCRYPTED BACKUP');
  await dialog.waitFor({state: 'hidden'});
  assert.deepEqual(asked.find(a => a[1] === '/releases/key/generate')[2], {algorithm: 'p384', passphrase: WORD});
  assert(!asked.some(a => a[1] === '/releases/key'));
  assert(await publish.isDisabled());
  await main.getByRole('button', { name: 'Add a key' }).click();
  await dialog.getByLabel('The key\u2019s file').setInputFiles(path.join(dir, 'key.asc'));
  await dialog.getByLabel('Its passphrase').fill(WORD);
  await dialog.getByRole('button', { name: 'Use this key' }).click();
  await main.getByText('Add the game\u2019s files first.').waitFor();
  const sent = asked.find((a) => a[1] === '/releases/key');
  assert.deepEqual(sent[2], { private: 'PRIVATE', passphrase: WORD, remember: false });

  const add = async (n, file, to) => {
    const chosen = page.waitForEvent('filechooser');
    await main.getByRole('button', { name: 'Add files' }).nth(n).click();
    await (await chosen).setFiles(path.join(dir, file));
    await dialog.getByLabel('Into the folder').fill(to);
    await dialog.getByRole('button', { name: 'Upload' }).click();
  };
  assert.equal(await main.getByText('know your server').count(), 0);
  await add(0, 'Data.pk2', '/pk2/');
  await main.locator('#release-all, #releases').getByText('pk2/Data.pk2').first().waitFor();
  await add(1, 'Game.exe', '');
  await main.getByText('The launcher starts Game.exe').waitFor();
  assert.deepEqual(Object.values(uploads).map((u) => [u.sent.group, u.sent.path, u.data.length]), [['all', 'pk2/Data.pk2', 2500], ['windows-x86_64', 'Game.exe', 1000]]);
  // A game from here alone has to be told its server, and gets its settings.
  await main.getByText('The game doesn\u2019t know your server yet').waitFor();
  if (shots) await page.screenshot({ path: shots + '/releases.png', fullPage: true });
  await main.getByRole('button', { name: 'Set the address' }).click();
  await dialog.getByLabel('Name on the login screen').fill("Jade's Road");
  await dialog.getByLabel('Address of the game server').fill('http://play.example.org');
  await dialog.getByRole('button', { name: 'Add it to the release' }).click();
  await dialog.getByText('This is no address').waitFor();
  await dialog.getByLabel('Address of the game server').fill('play.example.org');
  if (shots) await page.screenshot({ path: shots + '/server.png' });
  await dialog.getByRole('button', { name: 'Add it to the release' }).click();
  await main.getByText('setting/config.yaml', { exact: true }).waitFor();
  const written = Object.values(uploads).pop();
  assert.deepEqual([written.sent.group, written.sent.path], ['all', 'setting/config.yaml']);
  assert.equal(written.data, "servers:\n  'Jade''s Road':\n    type: truesro\n    gateway: { address: 'play.example.org', port: 15779 }\n");
  assert.equal(await main.getByText('know your server').count(), 0);

  await publish.click();
  assert.equal(await dialog.getByLabel('Version').inputValue(), '1.0.0');
  await dialog.getByLabel('Version').fill('2.0.0');
  await dialog.getByLabel('The signing key\u2019s passphrase').fill(WORD);
  if (shots) await page.screenshot({ path: shots + '/publish.png' });
  await dialog.getByRole('button', { name: 'Publish' }).click();
  await main.getByText('Nothing has changed since the last release.').waitFor();
  assert.deepEqual(asked.find((a) => a[1] === '/releases/publish')[2], { version: '2.0.0', passphrase: WORD });

  // Notices: written, looked at, put in order and published.
  await page.getByRole('button', { name: 'Launcher notices' }).click();
  const news = page.locator('#page-notices');
  for (const title of ['Older', 'Newer']) {
    await news.getByRole('button', { name: 'New notice' }).click();
    await dialog.getByLabel('Headline').fill(title);
    await dialog.getByLabel('Text').fill('one\ntwo <i>x</i> a < b');
    await dialog.getByLabel('Text').selectText();
    await dialog.getByRole('button', { name: 'Bold' }).click();
    assert.equal(await dialog.locator('.notice-preview b').innerText(), 'one\ntwo x a < b');
    if (shots && title === 'Newer') await page.screenshot({ path: shots + '/notice.png' });
    await dialog.getByRole('button', { name: 'Done' }).click();
    await news.getByRole('heading', { name: title }).waitFor();
  }
  await news.getByText('Not published yet.').waitFor();
  await news.getByRole('button', { name: 'Move down' }).first().click();
  // What is being written outlives the page's own refresh.
  await page.waitForTimeout(3500);
  assert.deepEqual(await news.locator('h2').allInnerTexts(), ['Older', 'Newer']);
  if (shots) await page.screenshot({ path: shots + '/notices.png' });
  await news.getByRole('button', { name: 'Publish the notices\u2026' }).click();
  await dialog.getByLabel('The signing key\u2019s passphrase').fill(WORD);
  await dialog.getByRole('button', { name: 'Publish' }).click();
  await news.getByText(/^Published /).waitFor();
  assert.deepEqual(notices.notices.map((n) => [n.title, n.text]), [['Older', '<b>one<br>two <i>x</i> a < b</b>'], ['Newer', '<b>one<br>two <i>x</i> a < b</b>']]);
  // A script in a notice stays text.
  const html = await page.evaluate(() => noticeNodes('<script>x()</script><img src=x onerror=y()><font color="red" onclick=z()>r</font>').innerHTML);
  assert.equal(html, 'x()<span style="color: red;">r</span>');
  assert.deepEqual(errors, []);
  await browser.close();
  fs.rmSync(dir, { recursive: true });
  console.log('releases: ok');
}

main().catch((e) => { console.error(e); process.exit(1); });

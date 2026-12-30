// Browser regression for lists with pages. From the repo root, with
// Playwright and its Chromium installed, run node tools/paging_test.cjs.
// All requests go to fixtures: 10,000 connections, and no list may be asked
// for whole.
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright');

const COUNT = 10000;
const NOW = Math.floor(Date.now() / 1000);
let sessions = Array.from({ length: COUNT }, (_, i) => ({
  id: i + 1, listener: 'game', ip: '198.51.100.' + (i % 250), port: 4000, opened_unix: NOW - i, authenticated: true,
  username: 'user' + (i + 1), character: 'Char' + (i + 1), device: 'd' + (i >> 1), same_device: 2, bot: null,
  client_frames: 1, client_bytes: 10, server_frames: 1, server_bytes: i, violations: 0,
  game: { level: i % 100, zone: i % 2 ? 'jangan' : 'west_field', region: 1, x: 1, z: 2, job_suit: 'none', pk_state: '', berserk: false },
}));
const characters = Array.from({ length: 1234 }, (_, i) => ({ name: 'Hero' + i, account: 'a' + i, level: i % 100, race: 'china', guild: null, online: false }));
const bans = Array.from({ length: 30 }, (_, i) => ({ target: '203.0.113.' + i, reason: 'flood', by: 'auto', created_unix: NOW, expires_unix: null }));
const lines = Array.from({ length: 260 }, (_, i) => ({ seq: i + 1, unix: NOW, channel: 'all', character: 'Char1', account: 'user1', ip: '198.51.100.1', target: '', text: 'line ' + (i + 1) }));

async function main() {
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1200, height: 700 }, acceptDownloads: true });
  page.setDefaultTimeout(8000);
  const errors = [];
  const asked = [];
  page.on('pageerror', (e) => errors.push(e.message));
  let slow = 0;
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    const path = url.pathname.replace('/api/v1', '');
    const q = Object.fromEntries(url.searchParams);
    if (['/', '/app.css'].includes(url.pathname)) return route.fulfill({ path: 'crates/openfilter/ui' + (url.pathname === '/' ? '/index.html' : url.pathname) });
    if (url.pathname === '/app.js') {
      const js = ['model', 'inspector-stats', 'inspector', 'app', 'map'].map((n) => fs.readFileSync('crates/openfilter/ui/' + n + '.js', 'utf8')).join('\n');
      return route.fulfill({ contentType: 'text/javascript', body: js });
    }
    asked.push(path + url.search);
    const cut = (all) => all.slice(+q.offset || 0, (+q.offset || 0) + (+q.limit || all.length));
    let body = {};
    if (path === '/whoami') body = { role: 'admin', name: 'Operator' };
    else if (path === '/status') body = { control: true, version: '0', stats: { connections: COUNT, accounts: COUNT, uptime_secs: 1 }, bans: 0, account_bans: 0, mutes: 0 };
    else if (path === '/opcodes/names') body = { names: [] };
    else if (path === '/config') body = { config: {} };
    else if (path === '/server/capabilities') body = { routes: { 'characters.read': true, 'guilds.read': true, 'regions.read': true } };
    else if (path === '/sessions') {
      if (slow) await new Promise((r) => setTimeout(r, slow));
      let rows = sessions.filter((s) => !q.q || (s.username + ' ' + s.game.zone).includes(q.q));
      const by = { id: (s) => s.id, level: (s) => s.game.level }[q.sort];
      rows = rows.slice().sort((a, b) => (by(a) - by(b)) * (q.desc ? -1 : 1));
      body = { sessions: cut(rows), matched: rows.length, total: sessions.length, game: true, states: false };
    } else if (path === '/server/characters') body = { characters: cut(characters), count: cut(characters).length, total: characters.length };
    else if (path === '/bans') body = { bans: cut(bans), matched: bans.length, total: bans.length };
    else if (path === '/chat') body = { lines: q.after ? [] : lines, logging: { public: true, private: true } };
    return route.fulfill({ json: body });
  });
  await page.addInitScript(() => sessionStorage.setItem('openfilter.token', 'fixture'));
  await page.goto('https://panel.invalid/#/players');

  const rows = page.locator('#players tbody tr');
  const first = rows.first().locator('td').first();
  const pager = page.locator('#players .pager');
  const press = (name) => pager.getByRole('button', { name, exact: true }).click();
  const shows = (id) => page.waitForFunction((want) => document.querySelector('#players tbody td')?.textContent === want, String(id));

  await shows(10000);
  assert.equal(await rows.count(), 100);
  assert.match(await pager.innerText(), /1–100 of 10,000/);
  assert.match(await pager.innerText(), /Page 1 of 100/);
  assert.match(await rows.first().innerText(), /d4999 ×2/);
  assert.equal(await pager.getByRole('button', { name: 'Previous' }).isDisabled(), true);

  await press('Next');
  await shows(9900);
  assert.ok(await page.evaluate(() => document.querySelector('#players [data-grid]').getBoundingClientRect().top >= -1), 'the top of the new page is in view');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.turn), 'Next');
  await press('Last');
  await shows(100);
  assert.equal(await pager.getByRole('button', { name: 'Next' }).isDisabled(), true);

  // The list got shorter: the last page there is, not an empty one.
  sessions = sessions.slice(5000);
  await shows(5100);
  assert.match(await pager.innerText(), /Page 50 of 50/);

  // A column's order is of the whole list, and starts at the first page.
  await page.locator('#players th', { hasText: 'Level' }).click();
  await page.waitForFunction(() => /Page 1 of 50/.test(document.querySelector('#players .pager').innerText));
  assert.ok(asked.some((a) => /sort=level&desc=true/.test(a) && /offset=0/.test(a)));
  assert.equal(await rows.first().locator('td').nth(3).innerText(), '99');
  // So does a search.
  await press('Next');
  await page.locator('#players-filter').fill('jangan');
  await page.waitForFunction(() => /1–100 of 2,500/.test(document.querySelector('#players .pager').innerText));
  assert.equal(await page.locator('#players-count').innerText(), '2,500 of 5,000');

  // The file holds every row that matches.
  const [file] = await Promise.all([page.waitForEvent('download'), page.locator('#players').getByRole('button', { name: 'Download CSV' }).click()]);
  const csv = fs.readFileSync(await file.path(), 'utf8').trim().split('\r\n');
  assert.equal(csv.length, 2501);
  assert.equal(new Set(csv).size, 2501);

  // A page turned while an answer is on its way counts, and its top comes
  // into view.
  slow = 400;
  await page.locator('#players-filter').fill('');
  await page.waitForFunction(() => /of 5,000/.test(document.querySelector('#players .pager').innerText));
  await page.evaluate(() => {
    refresh();
    scrollTo(0, document.body.scrollHeight);
    document.querySelector('#players [data-turn="Next"]').click();
  });
  await page.waitForFunction(() => /Page 2 of 50/.test(document.querySelector('#players .pager').innerText));
  await page.waitForFunction(() => {
    const top = document.querySelector('#players [data-grid]').getBoundingClientRect().top;
    return top >= -1 && document.activeElement.dataset.turn === 'Next';
  });
  slow = 0;

  await pager.getByRole('button', { name: '250 rows on a page' }).click();
  await page.waitForFunction(() => document.querySelectorAll('#players tbody tr').length === 250);

  if (process.env.SHOT) { await page.evaluate(() => scrollTo(0, document.body.scrollHeight)); await page.screenshot({ path: process.env.SHOT }); }

  // The game server's own list, in its own order.
  await page.locator('#nav button[data-page="characters"]').click();
  const heroes = page.locator('#characters');
  await heroes.getByText('Hero249', { exact: true }).waitFor();
  assert.equal(await heroes.locator('th.sortable').count(), 0);
  await heroes.getByRole('button', { name: 'Last', exact: true }).click();
  await heroes.getByText('Hero1233', { exact: true }).waitFor();
  assert.equal(await heroes.locator('tbody tr').count(), 234);

  // A short list has no pager.
  await page.locator('#nav button[data-page="bans"]').click();
  await page.locator('#bans tbody tr').first().waitFor();
  assert.equal(await page.locator('#bans tbody tr').count(), 30);
  assert.equal(await page.locator('#bans .pager').count(), 0);

  // A feed runs from newer to older.
  await page.locator('#nav button[data-page="chat"]').click();
  await page.locator('#chat').getByText('line 260').waitFor();
  await page.locator('#chat').getByRole('button', { name: 'Older', exact: true }).click();
  await page.waitForFunction(() => /11–260|251–260/.test(document.querySelector('#chat .pager').innerText));
  assert.equal(await page.locator('#chat').getByRole('button', { name: 'Older', exact: true }).isDisabled(), true);

  const whole = asked.filter((a) => /^\/(sessions|accounts|bans|account-bans|mutes|records|server\/(characters|guilds|regions|players))(\?|$)/.test(a) && !/[?&]limit=\d+/.test(a));
  assert.deepEqual(whole, [], 'a list was asked for whole');
  assert.deepEqual(errors, []);
  await browser.close();
  console.log('Paging passed');
}

main().catch((e) => { console.error(e); process.exit(1); });

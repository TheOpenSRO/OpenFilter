// Browser fixtures only. Run with node tools/inspector_test.cjs from the repository root.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright');

const ui = 'crates/openfilter/ui/';
const bundle = files => files.map(file => fs.readFileSync(ui + file, 'utf8')).join('\n');
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64');
const row = (slot, ref_id, count = 1) => ({ slot, ref_id, count, code: 'ITEM_' + ref_id });
const player = {
  name: 'Test', account: 'account', ref_obj_id: 8, gold: 700, level: 10, race: 'china',
  buffs: [{ skill_id: 7, code: 'SKILL_7', level: 3, remaining_ms: 5000 }],
};
const items = {
  equipment: [{ ...row(6, 1), plus: 7, adv_plus: 1, durability: 52, variance: '31',
    magic_options: [{ code: 'MATTR_STR', value: 4 }], sockets: [{ slot: 0, stone: 4, level: 1 }] }],
  job_slot: [row(8, 2)], avatar: [row(4, 3)], inventory: [row(31, 5, 20), row(49, 6)],
  bag_size: 50, pets: [{ name: 'Companion', level: 5, items: [row(27, 5, 44), row(28, 5, 45)], bag_size: 30 }],
};
const catalog = {
  items: {
    1: { icon: true, name: 'Sword', type: 'Blade', seal: 'Seal of Star', level: 45, degree: 5, equipment: true,
      magic_ranges: { MATTR_STR: [1, 5] }, stats: [
        { label: 'Attack', format: 'int', range: [10, 20], high: [30, 40], inc: 2, group: 0 },
        { label: 'Durability', format: 'durability', range: [60, 70], group: 1 },
      ] },
    2: { icon: true, name: 'Suit' }, 3: { icon: true, name: 'Hat', avatar_slot: 0 },
    4: { icon: true, name: 'Stone' }, 5: { icon: true, name: 'Potion' },
    6: { name: '<b>Missing art</b>', icon: false },
  },
  skills: { 7: { name: 'Guard', icon: true } },
};

async function check(browser) {
  const page = await browser.newPage({ viewport: { width: 1200, height: 900 } });
  const errors = [], calls = [];
  let available = true, model = true;
  page.setDefaultTimeout(4000);
  page.on('pageerror', err => errors.push(err.message));
  const fixtures = {
    '/whoami': { role: 'admin', name: 'Operator' },
    '/status': { stats: {}, control: true, map: { inspection: true, regions: 0, generation: 'a' } },
    '/server/capabilities': { routes: { 'characters.read': true, 'items.read': true, 'storage.read': true,
      'guilds.read': true, 'items.take': true, 'storage.write': true } },
    '/server/characters/Test': player, '/server/characters/Test/items': items,
    '/server/accounts/account/storage': { items: [row(29, 5, 90), row(30, 5, 91), row(149, 5, 95)], size: 150, gold: 500 },
    '/server/guilds/Test': { name: 'Test', id: 1, members: [], level: 1 },
    '/server/guilds/1/storage': { items: [row(29, 5, 38), row(30, 5, 39)], size: 60, gold: 200 },
    '/accounts/account': { account: 'account', online: true, events: [], mutes: [], characters: ['Test'],
      sessions: [{ character: 'Test', id: 1, opened_unix: 1000 }], addresses: [], devices: [], chat: [] },
    '/rankings': { places: {} },
  };
  await page.route('**/*', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/') return route.fulfill({ path: ui + 'index.html' });
    if (path === '/app.css') return route.fulfill({ contentType: 'text/css', body: bundle(['app.css', 'inspector.css']) });
    if (path === '/app.js') return route.fulfill({ contentType: 'text/javascript',
      body: bundle(['app.js', 'inspector-stats.js', 'inspector.js', 'map.js']) });
    const key = path.replace('/api/v1', '');
    if (key.startsWith('/inspect/')) {
      calls.push(key);
      assert.equal(req.headers().authorization, 'Bearer fixture');
      assert.ok(!req.url().includes('fixture'));
      if (!available) return route.fulfill({ status: 404 });
      if (key === '/inspect/assets') {
        const batch = req.postDataJSON();
        assert.ok(batch.items.length + batch.skills.length <= 256);
        if (batch.items.includes(1)) assert.ok(batch.items.includes(4));
        return route.fulfill({ json: catalog });
      }
      if (key === '/inspect/model/Test') return route.fulfill({ status: model ? 200 : 404, json: {} });
      return route.fulfill({ contentType: 'image/png', body: png });
    }
    return route.fulfill({ json: fixtures[key] || {} });
  });
  await page.addInitScript(() => {
    sessionStorage.setItem('openfilter.token', 'fixture');
    window.disposed = 0;
    window.TrueSROModel = { mount(host) {
      host.append(document.createElement('canvas'));
      return () => { window.disposed++; };
    } };
  });
  await page.goto('https://panel.invalid/#/character/Test');
  const view = page.locator('.oi-view');
  const tip = view.locator('.oi-tip');
  await view.locator('.oi-has-item').first().waitFor();
  await page.evaluate(() => clearInterval(timer));
  assert.equal(await view.locator('.oi-sheet .oi-cell').count(), 18);
  assert.equal(await view.locator('.oi-costume .oi-cell').first().getAttribute('aria-label'), 'Hat · Hat');
  const cells = view.locator('.oi-grid .oi-cell');
  async function checkGrid(columns, rows, pages, locked = 0) {
    assert.equal(await cells.count(), columns * rows);
    assert.equal(await view.locator('.oi-page').count(), pages);
    assert.equal(await view.locator('.oi-grid .oi-locked').count(), locked);
    assert.deepEqual(await cells.evaluateAll(list => [
      new Set(list.map(c => c.offsetLeft)).size,
      new Set(list.map(c => c.offsetTop)).size,
    ]), [columns, rows]);
  }
  await checkGrid(4, 8, 2);
  assert.match(await cells.last().getAttribute('aria-label'), /^Inventory 32 ·/);
  assert.equal(await view.locator('.oi-count').textContent(), '20');
  const sword = view.getByRole('button', { name: /Weapon/ });
  await sword.hover();
  await tip.waitFor();
  const lines = await tip.innerText();
  for (const line of ['Sword (+8)', 'Seal of Star', 'Attack 36 ~ 56 (+100%)', 'Durability 52/60',
    'Str 4 Increase (+75%)', 'Stone Lv1']) assert.ok(lines.includes(line), lines);
  assert.equal(await tip.locator('.oi-red').innerText(), 'Required level 45');
  await page.keyboard.press('Escape');
  assert.equal(await tip.isVisible(), false);
  await view.getByRole('button', { name: 'Page 2' }).click();
  await checkGrid(4, 8, 2, 14);
  assert.equal(await cells.first().getAttribute('title'), 'Inventory 33');
  assert.match(await cells.nth(17).getAttribute('aria-label'), /^Inventory 50 ·/);
  await view.locator('.oi-grid button').focus();
  assert.ok((await tip.textContent()).includes('<b>Missing art</b>'));
  assert.equal(await tip.locator('b').count(), 0);
  player.gold += 50;
  player.buffs[0].remaining_ms -= 1000;
  await page.evaluate(() => refresh());
  assert.equal(await view.locator('.oi-money').innerText(), '750 Gold');
  assert.equal(await page.evaluate(() => document.activeElement.classList.contains('oi-cell')), true);
  assert.equal(calls.filter(x => x.startsWith('/inspect/model')).length, 1);
  const select = name => view.getByRole('button', { name, exact: true }).click();
  await select('Companion');
  await checkGrid(7, 4, 2);
  assert.equal(await cells.last().locator('.oi-count').textContent(), '44');
  await select('Page 2');
  await checkGrid(7, 4, 2, 26);
  assert.equal(await cells.first().locator('.oi-count').textContent(), '45');
  await select('Storage');
  await checkGrid(6, 5, 5);
  assert.equal(await cells.last().locator('.oi-count').textContent(), '90');
  await select('Page 2');
  assert.equal(await cells.first().locator('.oi-count').textContent(), '91');
  await cells.first().hover();
  assert.ok((await tip.innerText()).includes('Potion'));
  await select('Page 5');
  assert.equal(await cells.last().locator('.oi-count').textContent(), '95');
  await view.getByRole('button', { name: /Buff · Guard/ }).hover();
  assert.ok((await tip.innerText()).includes('Level 3'));
  await view.locator('.oi-has-skill').waitFor();
  assert.ok(calls.includes('/inspect/icon/skill/7'));
  assert.equal(await page.getByText('Take…').first().isVisible(), true);
  await page.setViewportSize({ width: 360, height: 720 });
  assert.ok(await view.evaluate(v => v.getBoundingClientRect().right <= innerWidth));
  await page.evaluate(() => go('guild', 'Test'));
  await page.locator('#guild .oi-count').waitFor();
  assert.equal(await page.evaluate(() => disposed), 1);
  await checkGrid(6, 5, 2);
  assert.equal(await cells.last().locator('.oi-count').textContent(), '38');
  await select('Page 2');
  await checkGrid(6, 5, 2);
  assert.equal(await cells.first().locator('.oi-count').textContent(), '39');
  assert.equal(await cells.last().getAttribute('title'), 'Guild storage 60');
  assert.equal(await view.locator('.oi-model').count(), 0);
  fixtures['/status'].map.inspection = false;
  await page.evaluate(() => refresh());
  assert.equal(await view.count(), 0);
  fixtures['/status'].map.inspection = true;
  fixtures['/status'].map.generation = 'b';
  await page.evaluate(() => refresh());
  await page.locator('#guild .oi-count').waitFor();
  await page.evaluate(() => go('player', 'account'));
  await page.locator('#player .oi-sheet').waitFor();
  assert.equal(await view.locator('.oi-title').first().textContent(), 'Test');
  await page.evaluate(() => go('character', 'Test'));
  await view.waitFor();
  fixtures['/status'].map.generation = 'c';
  await page.evaluate(() => { TrueSROModel.mount = () => null; return refresh(); });
  await page.locator('#character .oi-flat').waitFor();
  assert.equal(await view.locator('.oi-count').textContent(), '20');
  items.inventory[0].count = 17;
  const before = calls.length;
  await page.evaluate(() => { state.cache = {}; return refresh(); });
  assert.equal(await view.locator('.oi-count').textContent(), '17');
  assert.equal(calls.length, before);
  await page.evaluate(() => { state.caps = { 'characters.read': true }; return refresh(); });
  assert.equal(await view.count(), 0);
  assert.ok(await page.locator('#character .kv').isVisible());
  await page.evaluate(() => { state.caps = { 'characters.read': true, 'items.read': true }; });
  model = false;
  const model404 = page.waitForResponse(r => r.url().endsWith('/inspect/model/Test') && r.status() === 404);
  await page.evaluate(() => refresh());
  await model404;
  assert.equal(await view.count(), 0);
  available = false;
  const assets404 = page.waitForResponse(r => r.url().endsWith('/inspect/assets') && r.status() === 404);
  await page.evaluate(() => go('character', 'Test'));
  await assets404;
  assert.equal(await view.count(), 0);
  assert.ok(await page.getByText('ITEM_1', { exact: false }).first().isVisible());
  assert.deepEqual(errors, []);
  console.log('Character and guild inspection passed');
}

(async () => {
  const browser = await chromium.launch();
  try { await check(browser); } finally { await browser.close(); }
})();

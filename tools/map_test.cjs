// Chromium fixtures for the operator map. No archives or live game required.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { chromium } = require('playwright');

async function check(browser) {
  const page = await browser.newPage({ viewport: { width: 1200, height: 820 } });
  const errors = [];
  page.on('pageerror', err => errors.push(err.message));
  page.setDefaultTimeout(5000);
  const ui = 'crates/openfilter/ui/';
  let enabled = true, support = true, mobRequests = 0, tiles = 0;
  const region = (42 << 8) + 18;
  const fixtures = {
    '/api/v1/whoami': { role: 'read', name: 'Reader' },
    '/api/v1/map': { regions: [region, region + 1] },
    '/api/v1/server/players': { players: [
      { name: 'North', level: 2, zone: 'hill', local: { region, x: 960, z: 1440 } },
      { name: 'East', level: 3, zone: 'field', bot: 'external', local: { region: region + 1, x: 960, z: 480 } },
      { name: 'Dungeon', local: { region: 32769, x: 100, z: 50 } },
      { name: 'Instance', local: null },
    ] },
    '/api/v1/server/monsters': {
      species: [{ name: 'Wolf', rank: 0, code: 'W' }, { name: 'Fox', rank: 4, code: 'F' }],
      mobs: [[10, 0, region, 200, 300], [11, 1, region, 300, 400]],
    },
  };
  await page.route('**/*', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/' || path === '/app.css') return route.fulfill({ path: ui + (path === '/' ? 'index.html' : 'app.css') });
    if (path === '/app.js') return route.fulfill({ contentType: 'text/javascript',
      body: ['app.js', 'map.js'].map(name => fs.readFileSync(ui + name, 'utf8')).join('\n') });
    if (path === '/api/v1/status') return route.fulfill({ json: { stats: {}, control: true,
      map: { regions: enabled ? 2 : 0, generation: String(enabled) } } });
    if (path === '/api/v1/server/capabilities') return route.fulfill({ json: { routes: { 'monsters.read': support } } });
    if (path === '/api/v1/server/monsters') mobRequests++;
    if (path.startsWith('/api/v1/map/tiles/')) {
      assert.equal(req.headers().authorization, 'Bearer fixture');
      tiles++;
      return route.fulfill({ contentType: 'image/png', body: Buffer.from(
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64') });
    }
    return route.fulfill({ json: fixtures[path] || {} });
  });
  await page.addInitScript(() => sessionStorage.setItem('openfilter.token', 'fixture'));
  await page.goto('https://panel.invalid/#/map');
  const counts = text => page.waitForFunction(t => document.getElementById('map-count').textContent.includes(t), text);
  await counts('2 players · 2 outside');
  assert.equal(mobRequests, 0);
  assert.equal(await page.isChecked('#map-mobs'), false);
  const canvas = page.locator('#map-canvas');
  const box = await canvas.boundingBox();
  const x = box.x + box.width / 2, y = box.y + box.height / 2;
  await page.mouse.move(x - 128 * 0.94, y - 64 * 0.94);
  await page.locator('#map-inspect').filter({ hasText: 'North' }).waitFor();
  assert.ok(tiles >= 2);
  await page.selectOption('#map-kind', 'bot');
  await counts('1 player');
  await page.selectOption('#map-follow', 'East');
  await page.mouse.move(x, y);
  await page.locator('#map-inspect').filter({ hasText: 'East' }).waitFor();
  await page.mouse.wheel(0, -120);
  await page.mouse.down();
  await page.mouse.move(x + 90, y + 5, { steps: 4 });
  await page.mouse.up();
  assert.equal(await page.inputValue('#map-follow'), '');
  await page.click('#map-fit');
  await page.check('#map-mobs');
  await counts('2 mobs');
  await page.selectOption('#map-rank', '4');
  await counts('1 mob');
  await page.fill('#map-species', 'Wolf');
  await counts('0 mobs');
  await page.fill('#map-search', 'North');
  await counts('0 players');
  support = false;
  await page.setViewportSize({ width: 390, height: 850 });
  await page.reload();
  await counts('2 players');
  assert.equal(await page.isDisabled('#map-mobs'), true);
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  enabled = false;
  await page.evaluate(() => refresh());
  await page.locator('#map-missing').waitFor();
  assert.equal(await page.isDisabled('#nav-map'), true);
  assert.equal(await canvas.isVisible(), false);
  assert.deepEqual(errors, []);
  console.log('World map passed');
}

(async () => {
  const browser = await chromium.launch();
  try { await check(browser); } finally { await browser.close(); }
})();

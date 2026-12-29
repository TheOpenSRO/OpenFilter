// Browser regression for the embedded Game server page. From the repo root,
// with Playwright and its Chromium installed, run node tools/world_settings_test.cjs.
// All requests go to fixtures. No game, panel or saved settings are needed.
'use strict';

const assert = require('node:assert/strict');
const { chromium } = require('playwright');

async function check(browser) {
  const page = await browser.newPage({ timezoneId: 'America/New_York', viewport: { width: 390, height: 850 } });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));
  const defaults = { macro: 1, chest: 2, server_menu: 3, quests: 4, letters: 5 };
  const settings = { stack_sizes: {}, durability_enabled: true, weather_enabled: true, minimap_buttons: defaults, seasonal_decorations: [], exp_rate: 2, hwan_gain_factor: 1,
    new_player_gifts: true, new_account_silk: 500, new_character_gold: 0, new_character_items: ['ITEM_A:20', 'ITEM_B:1'] };
  const patches = [];
  let role = 'admin';
  await page.route('**/*', async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (['/', '/app.css', '/app.js'].includes(path)) {
      return route.fulfill({ path: 'crates/openfilter/ui' + (path === '/' ? '/index.html' : path) });
    }
    if (req.method() === 'PATCH') {
      assert.equal(path, '/api/v1/server/settings');
      const patch = req.postDataJSON();
      patches.push(patch);
      Object.assign(settings, patch);
      if (settings.stack_sizes === null) settings.stack_sizes = {};
      if (settings.minimap_buttons === null) settings.minimap_buttons = defaults;
    }
    const fixtures = {
      '/api/v1/whoami': { role, name: 'Operator' },
      '/api/v1/status': { control: true, stats: {} },
      '/api/v1/uniques': { uniques: [], history: [
        { monster: 'Dawn Beast', zone: 'hills', killer: 'Aria', party_kill: true, killed_unix: 100 },
        { monster: 'Dawn Beast', zone: '', killer: '', party_kill: false, killed_unix: 80 },
      ] },
      '/api/v1/opcodes/names': { names: [] },
      '/api/v1/config': { config: {} },
      '/api/v1/server/settings': { settings, overrides: Object.keys(settings), persistent: true },
    };
    await route.fulfill({ json: fixtures[path] || {} });
  });
  await page.addInitScript(() => sessionStorage.setItem('openfilter.token', 'fixture'));
  await page.goto('https://panel.invalid/#/server');
  const server = page.locator('#server');
  await server.getByText("Berserk gain", { exact: true }).waitFor();
  const dialog = page.locator('#ask');
  const open = async (text) => server.getByRole('button', { name: text, exact: true }).click();
  const submit = async () => {
    await page.locator('#ask-ok').click();
    await dialog.waitFor({ state: 'hidden' });
  };
  await open('Set limit');
  const stack = dialog.locator('input[type=number]');
  await stack.fill('32768');
  await page.locator('#ask-ok').click();
  assert.equal(patches.length, 0);
  await stack.fill('5000');
  settings.stack_sizes.bolts = 300;
  await submit();
  assert.deepEqual(patches.pop(), { stack_sizes: { hp_potions: 5000, bolts: 300 } });
  await server.getByText('HP potions', { exact: true }).waitFor();
  await open('Set limit');
  await dialog.locator('select').selectOption('bolts');
  assert.equal(await stack.inputValue(), '300');
  await stack.fill('');
  await submit();
  assert.deepEqual(patches.pop(), { stack_sizes: { hp_potions: 5000 } });
  await server.locator('.settings-group').filter({ hasText: 'Stack sizes' }).getByText('Reset', { exact: true }).click();
  await submit();
  assert.deepEqual(patches.pop(), { stack_sizes: null });
  await open('Disable wear');
  await submit();
  assert.deepEqual(patches.pop(), { durability_enabled: false });
  await open('Enable wear');
  await submit();
  assert.deepEqual(patches.pop(), { durability_enabled: true });
  const gifts = server.locator('.settings-group').filter({ hasText: 'Gifts for new players' });
  assert.match(await gifts.innerText(), /On ·[\s\S]*Silk[\s\S]*500[\s\S]*ITEM_A[\s\S]*20/);
  assert.doesNotMatch(await gifts.innerText(), /Gold\s/);
  await open('Change gifts');
  const giftItems = dialog.locator('textarea');
  assert.equal(await giftItems.inputValue(), 'ITEM_A:20\nITEM_B:1');
  await dialog.locator('input[type=number]').last().fill('1000000');
  for (const wrong of ['ITEM_A:x', 'ITEM_A:0', 'ITEM A 5']) {
    await giftItems.fill(wrong);
    await page.locator('#ask-ok').click();
    await page.locator('#ask-error').filter({ hasText: wrong }).waitFor();
  }
  assert.equal(patches.length, 0);
  await giftItems.fill('item_a: 25000\nITEM_B 5\n\nITEM_C');
  await submit();
  assert.deepEqual(patches.pop(), { new_account_silk: 500, new_character_gold: 1000000, new_character_items: ['ITEM_A:25000', 'ITEM_B:5', 'ITEM_C:1'] });
  await gifts.getByText('25,000', { exact: true }).waitFor();
  await open('Stop gifts');
  settings.new_account_silk = 7;
  await page.locator('#ask-ok').click();
  await page.locator('#ask-error').filter({ hasText: /changed/ }).waitFor();
  assert.equal(patches.length, 0);
  settings.new_account_silk = 500;
  await submit();
  assert.deepEqual(patches.pop(), { new_player_gifts: false });
  await gifts.getByText(/^Off ·/).waitFor();
  await open('Give gifts');
  await submit();
  assert.deepEqual(patches.pop(), { new_player_gifts: true });
  await gifts.getByText('Reset', { exact: true }).click();
  await submit();
  assert.deepEqual(patches.pop(), { new_player_gifts: null, new_account_silk: null, new_character_gold: null, new_character_items: null });
  await open('Turn off');
  await submit();
  assert.deepEqual(patches.pop(), { weather_enabled: false });
  await open('Turn on');
  await submit();
  assert.deepEqual(patches.pop(), { weather_enabled: true });
  const lanterns = server.locator('tr').filter({ hasText: 'Lunar New Year' });
  assert.match(await lanterns.innerText(), /Off/);
  await lanterns.getByText('Change').click();
  await dialog.locator('select').selectOption('scheduled');
  const windowInputs = dialog.locator('[type="datetime-local"]');
  await windowInputs.first().fill('2030-02-01T12:00');
  await windowInputs.last().fill('2030-02-02T12:00');
  await submit();
  assert.deepEqual(patches.pop(), { seasonal_decorations: [
    { set: 'newyear', mode: 'scheduled', start: '2030-02-01T17:00:00.000Z', end: '2030-02-02T17:00:00.000Z' },
  ] });
  settings.seasonal_decorations = [];
  const xmas = server.locator('tr').filter({ hasText: 'Christmas' });
  await xmas.getByText('Change').click();
  await dialog.locator('select').selectOption('scheduled');
  const dates = dialog.locator('[type="datetime-local"]');
  await dates.first().fill('2030-03-10T02:30');
  await dates.last().fill('2030-03-10T04:00');
  await page.locator('#ask-ok').click();
  assert.match(await page.locator('#ask-error').innerText(), /does not exist/);
  await dates.first().fill('2030-03-10T04:00');
  await page.locator('#ask-ok').click();
  assert.match(await page.locator('#ask-error').innerText(), /later/);
  assert.equal(patches.length, 0);
  // Save across the spring change, and preserve another operator's edit.
  await dates.first().fill('2030-03-10T01:30');
  const summer = { set: 'summer', mode: 'on' };
  settings.seasonal_decorations = [summer];
  await submit();
  const saved = { set: 'christmas', mode: 'scheduled', start: '2030-03-10T06:30:00.000Z', end: '2030-03-10T08:00:00.000Z' };
  assert.deepEqual(patches.pop(), { seasonal_decorations: [summer, saved] });
  await xmas.getByText('Change').click();
  assert.equal(await dates.first().inputValue(), '2030-03-10T01:30');
  await dialog.locator('select').selectOption('off');
  await submit();
  assert.deepEqual(patches.pop(), { seasonal_decorations: [summer, { ...saved, mode: 'off' }] });
  // Changes to the same set need a fresh review before the operator saves.
  await xmas.getByText('Change').click();
  await dialog.locator('select').selectOption('on');
  settings.seasonal_decorations = [summer, saved];
  await page.locator('#ask-ok').click();
  await page.locator('#ask-error').filter({ hasText: /changed while you were editing/ }).waitFor();
  assert.equal(patches.length, 0);
  await page.locator('#ask-cancel').click();
  await open('Arrange');
  const cells = dialog.locator('.minimap-grid button');
  assert.equal(await cells.count(), 12);
  await cells.nth(1).click();
  assert.match(await cells.first().innerText(), /Item chest/);
  await dialog.locator('select').selectOption('letters');
  await cells.last().click();
  assert.match(await cells.nth(4).innerText(), /Empty/);
  await submit();
  assert.deepEqual(patches.pop(), { minimap_buttons: { ...defaults, macro: 2, chest: 1, letters: 12 } });
  await server.locator('.settings-group').filter({ hasText: 'Minimap buttons' }).getByText('Reset').click();
  await submit();
  assert.deepEqual(patches.pop(), { minimap_buttons: null });
  role = 'read';
  await page.reload();
  await server.locator('.minimap-grid').waitFor();
  assert.equal(await server.locator('.minimap-grid button').count(), 0);
  assert.equal(await server.getByRole('button', { name: /^(Set limit|Change gifts|Stop gifts|Give gifts|Enable wear|Disable wear|Change|Turn on|Turn off|Arrange|Reset)$/ }).count(), 0);
  delete settings.minimap_buttons;
  delete settings.durability_enabled;
  delete settings.weather_enabled;
  delete settings.stack_sizes;
  for (const name of ['new_player_gifts', 'new_account_silk', 'new_character_gold', 'new_character_items']) delete settings[name];
  delete settings.seasonal_decorations;
  await page.reload();
  await server.getByRole('heading', { name: 'Rules', exact: true }).waitFor();
  assert.doesNotMatch(await server.innerText(), /Stack sizes|Gifts for new players|Seasonal decorations|Minimap buttons|Durability|Weather/);
  await page.goto('https://panel.invalid/#/rankings');
  const tracker = page.locator('#rankings');
  await tracker.getByText('Recent unique deaths').waitFor();
  assert.equal(await tracker.getByText('Dawn Beast', { exact: true }).count(), 2);
  await tracker.getByText('Party', { exact: true }).waitFor();
  await tracker.getByText('Uncredited', { exact: true }).waitFor();
  assert.equal(await page.locator('#rankings-reset').isVisible(), false);
  assert.deepEqual(errors, []);
  console.log('World settings passed');
}

(async () => {
  const browser = await chromium.launch();
  try { await check(browser); } finally { await browser.close(); }
})();

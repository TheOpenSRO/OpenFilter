// Browser regression for the launcher's designer. From the repo root, with
// Playwright and its Chromium installed, run node tools/designer_test.cjs.
// All requests go to fixtures.
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');

const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const hash = (c) => c.repeat(96);
const style = { font: 'arial', size: 13, color: '#ffffff', shadow: '#00000000', align: 'left', stretch: 1 };
const first = () => ({
  format: 1, size: [600, 400], pictures: { ground: { hash: hash('a'), size: PNG.length } }, fonts: {},
  elements: [
    { id: 'ground', at: [0, 0, 600, 400], type: 'picture', picture: 'ground', fit: 'fill' },
    { id: 'title', at: [20, 20, 120, 20], type: 'text', text: '{name} <b>x</b>', style },
    { id: 'long', at: [20, 60, 60, 16], type: 'text', text: 'far too many words for this place', style },
    { id: 'start', at: [450, 350, 100, 30], type: 'button', action: 'start', text: { en: 'Start', de: 'Los' }, style, normal: { paint: { fill: '#202020' } }, over: { paint: { fill: '#404040' } } },
    { id: 'exit', at: [300, 350, 100, 30], type: 'button', action: 'exit', text: 'Exit', style, normal: {} },
    { id: 'bar', at: [20, 380, 400, 10], when: 'working', type: 'progress', of: 'all', back: {}, bar: { fill: '#ff0000' } },
  ],
});
const look = { design: first(), published: true, addresses: [], authorities: false, certificate: false, programs: {}, built: {}, client: true };
let startWindow = { size: [400, 148], seconds: 2, pictures: [] };
const key = {};
const asked = [];
let refuse = false;
let role = 'admin';

function answer(method, url, body) {
  const at = url.pathname.replace('/api/v1', '');
  if (at === '/status') return { stats: {} };
  if (at === '/opcodes/names') return { names: [] };
  if (at === '/whoami') return { role, name: 'Operator' };
  if (at === '/releases/notices') return { notices: [{ title: 'News', date: '2027-02-03', text: '<b>Hello</b>' }], published: 1 };
  if (at === '/releases') return { releases: { name: 'Jade Road', version: null, next_version: '1.0.0' }, key };
  if (at === '/releases/design' && method === 'GET') return { look: JSON.parse(JSON.stringify(look)), start_window: startWindow };
  if (at === '/releases/design/files') return { hash: hash('b'), size: body.length, size_px: [1, 1] };
  const binary = at.startsWith('/releases/programs/') || at === '/releases/launcher/icon';
  asked.push([method, at, binary || !body ? null : JSON.parse(body)]);
  const sent = asked[asked.length - 1][2];
  if (at === '/releases/design') { if (refuse) return null; look.design = sent; }
  if (at === '/releases/design/look') look.design = first();
  if (at === '/releases/launcher/icon') look.icon = body && body.length ? 'ab'.repeat(32) : null;
  if (at === '/releases/launcher') Object.assign(look, { addresses: sent.addresses });
  if (at === '/releases/programs') { look.programs_version = '1.2.3'; return { version: '1.2.3' }; }
  if (at.startsWith('/releases/programs/')) look.programs[at.split('/')[3]] = { size: body.length, at: 1 };
  if (at === '/releases/launcher/build') { look.built = { 'linux-x86_64': { name: 'Jade Road Launcher', at: 2 } }; return { built: ['linux-x86_64'] }; }
  if (at === '/releases/start-window') startWindow = sent;
  return {};
}

async function open(browser) {
  const page = await browser.newPage({ viewport: { width: 1300, height: 1000 } });
  page.setDefaultTimeout(8000);
  page.on('pageerror', (e) => { page.failed = e; console.error(e.message); });
  await page.route('**/*', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.protocol === 'blob:') return route.continue();
    if (['/', '/app.css'].includes(url.pathname)) return route.fulfill({ path: 'crates/openfilter/ui' + (url.pathname === '/' ? '/index.html' : url.pathname) });
    if (url.pathname === '/app.js') {
      const js = ['model', 'inspector-stats', 'inspector', 'app', 'releases', 'designer', 'map'].map((n) => fs.readFileSync('crates/openfilter/ui/' + n + '.js', 'utf8')).join('\n');
      return route.fulfill({ contentType: 'text/javascript', body: js });
    }
    if (url.pathname.includes('/design/files/') || (url.pathname.endsWith('/launcher/icon') && request.method() === 'GET')) return route.fulfill({ contentType: 'image/png', body: PNG });
    const json = answer(request.method(), url, request.postDataBuffer());
    return json ? route.fulfill({ json }) : route.fulfill({ status: 400, json: { error: 'the design has no Exit button' } });
  });
  await page.addInitScript(() => sessionStorage.setItem('openfilter.token', 'fixture'));
  await page.goto('https://panel.invalid/#/design');
  await page.locator('.d-window').waitFor();
  return page;
}

async function main() {
  const browser = await chromium.launch();
  const page = await open(browser);
  const main_ = page.locator('#page-design');
  const dialog = page.locator('#ask');
  const stage = page.locator('#design-stage');
  const sides = page.locator('#design-properties');
  const saved = () => main_.getByText('Saved. Players see it').waitFor();
  const at = (id) => page.evaluate((i) => designer.design.elements.find((e) => e.id === i).at, id);
  const drag = async (fx, fy, tx, ty) => {
    const r = await stage.boundingBox();
    await page.mouse.move(r.x + fx, r.y + fy);
    await page.mouse.down();
    await page.mouse.move(r.x + tx, r.y + ty, { steps: 4 });
    await page.mouse.up();
  };

  // A text is a text, and one that is too long stays in its place.
  await stage.getByText('Jade Road <b>x</b>').waitFor();
  const long = stage.locator('[data-id="long"] .d-words');
  assert.equal(Math.round(parseFloat(await long.evaluate((n) => n.style.fontSize)) * 10) / 10, 8.7);
  assert(await long.locator('.d-cut').count());

  // Moved, resized, and both taken back.
  await drag(350, 365, 250, 265);
  assert.deepEqual(await at('exit'), [200, 250, 100, 30]);
  await drag(300, 280, 320, 300);
  assert.deepEqual(await at('exit'), [200, 250, 120, 50]);
  await stage.press('ControlOrMeta+z');
  await stage.press('ControlOrMeta+z');
  assert.deepEqual(await at('exit'), [300, 350, 100, 30]);
  await stage.press('ControlOrMeta+Shift+z');
  assert.deepEqual(await at('exit'), [200, 250, 100, 30]);
  await stage.press('Shift+ArrowUp');
  assert.deepEqual(await at('exit'), [200, 240, 100, 30]);
  await saved();
  assert.deepEqual(look.design.elements.find((e) => e.id === 'exit').at, [200, 240, 100, 30]);

  // A click that trembles is no move.
  await drag(500, 365, 501, 366);
  assert.deepEqual(await at('start'), [450, 350, 100, 30]);
  await sides.getByLabel('Words, Deutsch').fill('Auf geht\u2019s');
  await sides.getByLabel('Words, Deutsch').press('Tab');
  await page.waitForTimeout(50);
  assert(await sides.getByLabel('Words, Espa\u00f1ol').evaluate((n) => n === document.activeElement));
  await main_.getByLabel('in', { exact: true }).selectOption('de');
  await stage.getByText('Auf geht\u2019s').waitFor();
  await main_.getByLabel('in', { exact: true }).selectOption('en');

  // Parts that are not to be seen now are found in the list.
  assert.equal(await stage.locator('[data-id="bar"]').count(), 0);
  await main_.getByRole('button', { name: 'bar', exact: true }).click();
  await stage.locator('[data-id="bar"]').waitFor();

  // What the server refuses is said, and not lost.
  refuse = true;
  await main_.getByRole('button', { name: 'exit', exact: true }).click();
  await stage.press('Delete');
  await main_.getByText('Not saved: the design has no Exit button').waitFor();
  refuse = false;
  await stage.press('ControlOrMeta+z');
  await saved();

  // A picture of one's own.
  const picture = page.waitForEvent('filechooser');
  await main_.getByLabel('Add a part').selectOption('picture');
  await (await picture).setFiles({ name: 'My Logo.png', mimeType: 'image/png', buffer: PNG });
  await main_.locator('.d-layer.on', { hasText: 'picture' }).waitFor();
  await saved();
  assert.equal(look.design.elements[look.design.elements.length - 1].picture, 'my_logo');
  assert.deepEqual(look.design.pictures.my_logo, { hash: hash('b'), size: PNG.length });

  // Every kind of part can be added and has its properties.
  for (const kind of ['text', 'button', 'box', 'progress', 'headlines', 'article', 'language', 'languages', 'choice', 'switch']) {
    await main_.getByLabel('Add a part').selectOption(kind);
    await sides.getByRole('button', { name: 'Delete' }).waitFor();
  }
  await stage.getByText('02.03 News').waitFor();
  assert.equal(await stage.locator('.d-article b').innerText(), 'Hello');
  // A name may reach out of its cell, as in the launcher.
  assert.equal(await stage.getByText('Deutsch').evaluate((n) => getComputedStyle(n.closest('.d-part').parentNode).overflow), 'visible');
  await saved();
  if (process.env.SHOTS) await page.screenshot({ path: process.env.SHOTS + '/designer.png', fullPage: true });

  // The launcher.
  await main_.getByRole('row', { name: 'Where it finds releases' }).getByRole('button', { name: 'Change' }).click();
  await dialog.getByLabel('Addresses').fill('https://patch.example.org');
  await dialog.getByRole('button', { name: 'Save' }).click();
  await main_.getByText('https://patch.example.org').waitFor();
  // The lines for the launcher that comes with the game.
  const lines = main_.getByRole('button', { name: 'Use the launcher of the game' });
  await lines.click();
  assert.equal(await dialog.getByLabel('Lines for config.yaml').inputValue(), "launcher:\n  address: 'https://patch.example.org'\n  key: signing-key.asc\n");
  await dialog.getByText('once you have set one').waitFor();
  await dialog.getByRole('button', { name: 'Close' }).click();
  Object.assign(key, { public: 'PUBLIC KEY' });
  Object.assign(look, { addresses: ['https://a.example', 'https://b.example'], certificate: true });
  await page.reload();
  await lines.click();
  assert.equal(await dialog.getByLabel('Lines for config.yaml').inputValue(),
    "launcher:\n  address:\n    - 'https://a.example'\n    - 'https://b.example'\n  key: signing-key.asc\n  certificate: launcher.pem\n  certificateKey: launcher-key.pem\n");
  const saved_ = page.waitForEvent('download');
  await dialog.getByRole('button', { name: 'Save the public key' }).click();
  assert.equal((await saved_).suggestedFilename(), 'signing-key.asc');
  // The icon: a picture of one's own, and the usual one again.
  const icon = page.waitForEvent('filechooser');
  await main_.getByAltText('OpenLauncher\u2019s icon').waitFor();
  await main_.getByRole('row', { name: 'Icon' }).getByRole('button', { name: 'Change' }).click();
  await (await icon).setFiles({ name: 'i.png', mimeType: 'image/png', buffer: PNG });
  await main_.getByAltText('Your icon').waitFor();
  if (process.env.SHOTS) await page.screenshot({ path: process.env.SHOTS + '/icon.png', fullPage: true });
  await main_.getByRole('button', { name: 'Use the usual one' }).click();
  await main_.getByAltText('OpenLauncher\u2019s icon').waitFor();

  const program = page.waitForEvent('filechooser');
  await main_.getByRole('button', { name: 'Add the program' }).nth(1).click();
  await (await program).setFiles({ name: 'openlauncher', mimeType: 'application/octet-stream', buffer: Buffer.from('program') });
  await main_.getByRole('button', { name: 'Replace the program' }).waitFor();
  await main_.getByRole('button', { name: 'Build the launcher' }).click();
  await main_.getByText('Jade Road Launcher').waitFor();

  await main_.getByRole('button', { name: 'Get OpenLauncher\u2019s programs' }).click();
  await main_.getByText('The programs are OpenLauncher 1.2.3.').waitFor();

  // The start window.
  const more = page.waitForEvent('filechooser');
  await main_.getByRole('button', { name: 'Add pictures\u2026' }).last().click();
  await (await more).setFiles({ name: 'a.png', mimeType: 'image/png', buffer: PNG });
  await main_.getByAltText('Picture 1').waitFor();
  assert.deepEqual(startWindow, { size: [400, 148], seconds: 2, pictures: [{ hash: hash('b'), size: PNG.length }] });

  // And from the beginning.
  await main_.getByRole('button', { name: 'Take the look from my client\u2026' }).click();
  await dialog.getByLabel('Your website').fill('https://example.org/');
  await dialog.getByRole('button', { name: 'Replace the look' }).click();
  await main_.locator('.d-layer', { hasText: 'picture' }).waitFor({ state: 'detached' });
  assert.deepEqual(asked.find((a) => a[1] === '/releases/design/look')[2], { from: 'client', home: 'https://example.org/' });
  assert.deepEqual(await at('exit'), [300, 350, 100, 30]);

  // Who may only look changes nothing.
  role = 'viewer';
  const before = asked.length;
  const other = await open(browser);
  const r = await other.locator('#design-stage').boundingBox();
  await other.mouse.move(r.x + 350, r.y + 365);
  await other.mouse.down();
  await other.mouse.move(r.x + 200, r.y + 200, { steps: 3 });
  await other.mouse.up();
  await other.keyboard.press('Delete');
  assert.deepEqual(await other.evaluate(() => designer.design.elements.find((e) => e.id === 'exit').at), [300, 350, 100, 30]);
  assert.equal(await other.locator('#page-design').getByRole('button', { name: 'Build the launcher' }).count(), 0);
  assert.deepEqual(asked.slice(before).filter((a) => a[0] !== 'GET'), []);
  assert(!page.failed && !other.failed);
  await browser.close();
  console.log('designer: ok');
}

main().catch((e) => { console.error(e); process.exit(1); });

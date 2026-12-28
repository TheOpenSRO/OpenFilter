// Exercise the renderer without any external archives. The asymmetric
// mesh and its texture are generated here so rotation changes the pixels.
'use strict';
const assert = require('node:assert/strict');
const { chromium } = require('playwright');

async function test() {
  const browser = await chromium.launch({
    args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
  });
  try {
    const page = await browser.newPage({ reducedMotion: 'reduce' });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    await page.addScriptTag({ path: 'crates/openfilter/ui/model.js' });
    assert.ok(await page.evaluate(() => {
      const host = document.createElement('div');
      document.body.append(host);
      host.style.cssText = "width:176px;height:318px;background:#101722";
      const tile = document.createElement('canvas');
      tile.width = tile.height = 2;
      const ctx = tile.getContext('2d');
      ctx.fillStyle = '#0066ff';
      ctx.fillRect(0, 0, 2, 2);
      const part = {
        texture: 0, positions: [-4, 3, 0, 1, 3, 0, 1, 16, 1],
        indices: [0, 1, 2], normals: [0, 0, 1, 0, 0, 1, 0, 0, 1], uvs: [0, 0, 1, 0, 1, 1],
        glow_texture: 0, glow_c1: [0, 0, 0.1], glow_c2: [0, 0, 0.3], glow_speed: [1, 1],
        glow_period: 2, glow_mul: 1, glow_signed: false,
      };
      if (OpenSROModel.mount(host, {parts: []}) !== null) return false;
      window.mountSeal = (withEffect, seal = true) => {
        const record = new Float32Array([
          3, 0, 0, 0, 0, 3, 0, 0, 0, 0, 3, 0,
          1, 1, 1, 1, 0, 0, 1, 1,
        ]);
        const track = {
          data: btoa(String.fromCharCode(...new Uint8Array(record.buffer))),
          ends: [0, 1], texture: 0, rgb: 1, alpha: withEffect ? 1 : 0, add: true, billboard: true,
        };
        const clip = {
          holders: [[1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 3, 9, 1, 1]],
          tracks: [track], frame_ms: 50, seal,
        };
        window.cleanup = OpenSROModel.mount(host, {
          parts: [{ ...part, glow_period: 0 }], textures: [tile.toDataURL().split(',')[1]],
          particles: [clip],
        });
      };
      window.cleanup = OpenSROModel.mount(host, {
        parts: [part], textures: [tile.toDataURL().split(',')[1]],
      });
      return !!cleanup;
    }));
    const canvas = page.locator('canvas');
    await canvas.press("Home");
    const front = await canvas.screenshot();
    await canvas.press('ArrowRight');
    assert.notDeepEqual(await canvas.screenshot(), front);
    await canvas.press('Home');
    assert.deepEqual(await canvas.screenshot(), front);
    const { x, y, width } = await canvas.boundingBox();
    await page.mouse.move(x + 2, y + 2);
    await page.mouse.down();
    await page.mouse.move(x + width / 2 + 2, y + 2);
    await page.mouse.up();
    assert.notDeepEqual(await canvas.screenshot(), front);
    await page.evaluate(() => { cleanup(); cleanup(); });
    assert.equal(await canvas.count(), 0);
    await page.evaluate(() => mountSeal(false));
    await canvas.press("Home");
    const base = await canvas.screenshot();
    await page.evaluate(() => { cleanup(); mountSeal(true); });
    await canvas.press("Home");
    const sealed = await canvas.screenshot();
    assert.notDeepEqual(sealed, base);
    await canvas.press('ArrowLeft');
    assert.notDeepEqual(await canvas.screenshot(), sealed);
    await canvas.press('Home');
    assert.deepEqual(await canvas.screenshot(), sealed);
    assert.equal(await canvas.evaluate(c => c.getContext('webgl2').getError()), 0);
    await page.evaluate(() => { cleanup(); mountSeal(true, false); });
    await canvas.press('Home');
    assert.notDeepEqual(await canvas.screenshot(), sealed, 'Enhancement particles retain full brightness');
    await page.evaluate(() => cleanup());
    assert.equal(await canvas.count(), 0);
    assert.deepEqual(errors, []);
    console.log('Inspector WebGL rotation, keyboard reset, effect and cleanup passed.');
  } finally {
    await browser.close();
  }
}
test().catch(err => { console.error(err); process.exitCode = 1; });

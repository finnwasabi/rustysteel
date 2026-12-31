// Browser regression: node --experimental-websocket apps/rustysteel-ui/web-test/capture-focus.qa.mjs D:/RustySteelCaptureUxPreview
// Uses a fresh, isolated Chrome profile and only the synthetic Capture fixture.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
const out = resolve(process.argv[2] || 'capture-focus-qa');
const chrome = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
await mkdir(out, { recursive: true });
const profile = await mkdtemp(join(out, 'qa-profile-'));
const proc = spawn(chrome, ['--headless=new', '--disable-gpu', '--disable-extensions', '--no-first-run',
  '--no-default-browser-check', '--allow-file-access-from-files', '--hide-scrollbars',
  '--remote-debugging-port=0', '--user-data-dir=' + profile, 'about:blank'], { windowsHide: true, stdio: 'ignore' });
const delay = ms => new Promise(r => setTimeout(r, ms));
const until = async f => {
  for (let i = 0; i < 100; i++) {
    try { const result = await f(); if (result) return result; } catch {}
    await delay(100);
  }
  throw Error('Timed out waiting for the synthetic browser fixture');
};
let ws;
try {
  const port = await until(async () => Number((await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).split(/\r?\n/)[0]));
  const target = await until(async () => (await (await fetch('http://127.0.0.1:' + port + '/json/list')).json()).find(t => t.type === 'page'));
  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((done, fail) => { ws.addEventListener('open', done, { once: true }); ws.addEventListener('error', fail, { once: true }); });
  let id = 0;
  const pending = new Map();
  ws.addEventListener('message', e => {
    const m = JSON.parse(e.data);
    if (m.id && pending.has(m.id)) {
      const [done, fail] = pending.get(m.id);
      pending.delete(m.id);
      m.error ? fail(Error(JSON.stringify(m.error))) : done(m.result);
    }
  });
  const call = (method, params = {}) => new Promise((done, fail) => {
    const n = ++id;
    pending.set(n, [done, fail]);
    ws.send(JSON.stringify({ id: n, method, params }));
  });
  const evaluate = async expression => (await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })).result.value;
  await call('Page.enable');
  await call('Emulation.setDeviceMetricsOverride', { width: 540, height: 760, deviceScaleFactor: 1, mobile: false });
  for (const theme of ['dark', 'light']) {
    for (const active of [false, true]) {
      const label = theme + '-' + (active ? 'stop' : 'start');
      const fixture = new URL('./capture-fixture.html', import.meta.url);
      fixture.search = new URLSearchParams({ theme, active: active ? '1' : '0', lang: 'en' });
      await call('Page.navigate', { url: fixture.href });
      await until(() => evaluate("!!document.querySelector('.capture-picker:popover-open .capture-video-action')"));
      // Move mouse well outside the dropdown and use real keyboard input to set
      // keyboard modality. Tab from the trigger must focus the primary action.
      await call('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 10, y: 10 });
      await evaluate("document.querySelector('.capture-status').focus()");
      await call('Input.dispatchKeyEvent', { type: 'rawKeyDown', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
      await call('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
      await until(() => evaluate("document.activeElement?.matches('.capture-video-action:focus-visible')"));
      const measure = await evaluate(`(() => {
        const b = document.querySelector('.capture-video-action'), pop = b.closest('.capture-picker');
        const s = getComputedStyle(b), p = getComputedStyle(pop);
        const ctx = document.createElement('canvas').getContext('2d', { colorSpace: 'srgb' });
        function rgb(value) {
          ctx.clearRect(0, 0, 1, 1); ctx.fillStyle = value; ctx.fillRect(0, 0, 1, 1);
          return [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3);
        }
        const lum = color => rgb(color).map(x => x/255).map(x => x <= .04045 ? x/12.92 : ((x+.055)/1.055)**2.4)
          .reduce((sum, x, i) => sum + x * [.2126, .7152, .0722][i], 0);
        const ratio = (a, b) => (Math.max(lum(a), lum(b))+.05)/(Math.min(lum(a), lum(b))+.05);
        return { focus: b.matches(':focus-visible'), hover: b.matches(':hover'), fg: s.color, bg: s.backgroundColor,
          contrast: ratio(s.color,s.backgroundColor), outline: s.outlineStyle, width: parseFloat(s.outlineWidth),
          outlineContrast: ratio(s.outlineColor,p.backgroundColor) };
      })()`);
      console.log(label, JSON.stringify(measure));
      const shot = await call('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false, fromSurface: true });
      await writeFile(join(out, 'focus-' + label + '.png'), Buffer.from(shot.data, 'base64'));
      assert.equal(measure.focus, true, label);
      assert.equal(measure.hover, false, label);
      assert.ok(measure.contrast >= 4.5, label + ' text contrast: ' + measure.contrast);
      assert.equal(measure.outline, 'solid', label);
      assert.ok(measure.width >= 2 && measure.outlineContrast >= 3, label + ' focus outline');
    }
  }
} finally {
  ws?.close();
  proc.kill();
}

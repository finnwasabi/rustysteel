// Exercise the real controls and refresh loop with a small stand-in for the window.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { fake, restart } from './host.mjs';

restart();
function element(tag) {
  const e = Object.assign(fake(), { tag, children: [], hidden: false, disabled: false, held: 0 });
  e.append = (...items) => e.children.push(...items);
  e.replaceChildren = (...items) => { e.children = items; };
  e.contains = () => false;
  e.querySelectorAll = () => descendants(e).filter(c => ['button', 'select', 'input'].includes(c.tag));
  return e;
}
const descendants = e => e.children.flatMap(c => typeof c === 'string' ? [] : [c, ...descendants(c)]);
const button = element('button'), page = element('section'), toasts = element('div');
document.createElement = element;
document.createElementNS = (_, tag) => element(tag);
document.querySelector = () => button;
document.getElementById = id => ({ headset: page, toasts })[id] ?? fake();
const { rail, show } = await import('../web/headset.js');
const { state, refresh } = await import('../web/ui.js');
const device = () => ({
  name: 'Headset', link: 'online', firmware: null, locked: null, battery: 25, spare: null,
  values: { auto_off: 5, mic_light: 6, bluetooth_at_start: 1, call_sound: 1, screen_brightness: 10, screen_dim: 3, home_screen: 0, wireless_mode: 0 },
});
const controls = () => page.querySelectorAll();
const control = name => controls().find(c => c.ariaLabel === name);

test('the connection line shows only the first firmware part', () => {
  page.hidden = false;
  state.status = { headset: { ...device(), firmware: '0000.003.082 · 0001.031.000 · 0002.002.001 · 0002.001.000' } };
  show();
  assert.ok(descendants(page).flatMap(e => e.children).includes(' · Firmware 0000.003.082'));
});

test('the rail follows the base station and leaves an unavailable page', () => {
  const go = name => { localStorage.page = name; page.hidden = true; };
  state.status = {};
  localStorage.page = 'headset';
  rail(go);
  assert.equal(button.hidden, true);
  assert.equal(localStorage.page, 'sonar');
  state.status.headset = device();
  rail(go);
  assert.equal(button.hidden, false);
  assert.equal(localStorage.page, 'sonar');
  page.hidden = false;
  state.status.headset = null;
  rail(go);
  assert.equal(button.hidden, true);
  assert.equal(page.hidden, true);
});

test('both timers use device steps, and a low or unknown battery has words', () => {
  page.hidden = false;
  state.status = { headset: device() };
  show();
  for (const name of ['Switch off after', 'Dim after']) {
    assert.deepEqual(control(name).children.map(o => o.textContent), ['Never', '1 minute', '5 minutes', '10 minutes', '15 minutes', '30 minutes', '60 minutes']);
  }
  const words = descendants(page).flatMap(e => e.children);
  assert.ok(words.includes('Low · 25%'));
  assert.ok(words.includes('No battery'));
  Object.assign(state.status.headset, { link: 'offline', battery: null, spare_known: false });
  show();
  assert.equal(descendants(page).flatMap(e => e.children).filter(w => w === 'Unknown').length, 2);
  state.status.headset.spare_known = true;
  show();
  assert.ok(descendants(page).flatMap(e => e.children).includes('No battery'));
  Object.assign(state.status.headset, { battery: 75, spare: 37.5 });
  show();
  const gauges = descendants(page).filter(e => e.className === 'cells');
  assert.deepEqual(gauges.map(g => g.children.length), [8, 8]);
  assert.deepEqual(gauges.map(g => g.children.filter(c => c.className === 'full').length), [6, 3]);
  const readings = descendants(page).flatMap(e => e.children);
  assert.ok(readings.includes('75%') && readings.includes('38%'));
});

test('only screen controls work when off, and neither lock allows a change', () => {
  page.hidden = false;
  const h = device();
  state.status = { headset: h };
  h.link = 'offline';
  show();
  assert.deepEqual(controls().filter(c => !c.disabled).map(c => c.ariaLabel || c.children[0]), ['Screen brightness', 'Dim after', 'Detailed', 'Simple']);
  h.link = 'charging';
  show();
  assert.equal(control('Microphone light').disabled, false);
  h.values.auto_off = null;
  show();
  assert.equal(control('Microphone light').disabled, true);
  assert.equal(control('Screen brightness').disabled, false);
  h.link = 'online';
  h.locked = 'unfamiliar';
  h.values.mic_light = null;
  show();
  assert.ok(controls().length && controls().every(c => c.disabled));
  assert.equal(control('Microphone light'), undefined);
  Object.assign(h, { link: 'offline', battery: null, values: {} });
  show();
  const words = descendants(page).flatMap(e => e.children);
  assert.ok(words.includes('Connection unknown') && !words.includes('Off'));
  h.locked = 'gg';
  show();
  assert.equal(controls().length, 0);
  assert.deepEqual(descendants(page.children[0]).map(e => e.textContent), [h.name]);
});

function host(write) {
  page.hidden = false;
  const headset = device();
  window.__TAURI__.core.invoke = async (_, { request }) => {
    if (request.type === 'get_config') return { config: {} };
    if (request.type === 'status') return { status: { update: {}, headset: structuredClone(headset) } };
    return write(request, headset);
  };
  return refresh();
}

test('a refused change restores the device value and reports the reason', async t => {
  t.mock.method(globalThis, 'setTimeout', () => {});
  let sent;
  await host(r => { sent = r; return { type: 'error', message: 'Try again.' }; });
  const toggle = control('Bluetooth at startup');
  toggle.checked = false;
  await toggle.onchange();
  assert.deepEqual(sent, { type: 'set_headset', setting: 'bluetooth_at_start', value: 0 });
  assert.equal(control('Bluetooth at startup').checked, true);
  assert.ok(descendants(toasts).some(e => e.textContent === 'Try again.'));
});

test('a poll during a drag leaves the slider alone and only the latest edit follows', async () => {
  const sent = [];
  let release;
  await host(async (r, h) => {
    sent.push(r.value);
    if (sent.length === 1) await new Promise(done => { release = done; });
    h.values[r.setting] = r.value;
    return {};
  });
  const slider = control('Screen brightness');
  for (const value of [7, 6, 5]) { slider.valueAsNumber = value; slider.oninput(); }
  await refresh();
  assert.equal(control('Screen brightness'), slider);
  release();
  await new Promise(done => setImmediate(done));
  assert.deepEqual(sent, [7, 5]);
  assert.equal(control('Screen brightness').value, 5);
});

test('a different readback replaces the requested brightness', async () => {
  await host((r, h) => { h.values[r.setting] = 4; return {}; });
  const slider = control('Screen brightness');
  slider.valueAsNumber = 8;
  await slider.oninput();
  await new Promise(done => setImmediate(done));
  assert.equal(control('Screen brightness').value, 4);
});

// The real ui.js and voice.js, on a small page without a window.
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './page-hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./page-hooks.mjs', import.meta.url);
const { page, runTimers, tick } = await import('./page.mjs');
const { boost, change, choose, decibels, durable, follow, latest, refresh, segments, settled, slider, toggle } = await import('../web/ui.js');
const { check } = await import('../web/voice.js');

const refuse = () => ({ type: 'error', message: 'disk full' });
const save = v => change(c => { c.general.on = v; });
beforeEach(async () => {
  page.config = { general: { on: false }, sound: { mic_boost: 0, inputs: [], excluded_inputs: [] } };
  page.status = {};
  page.answers = {};
  page.requests = [];
  await refresh();
});

test('a failed save does not invert what the refresh has already put right', async () => {
  page.answers.set_config = refuse;
  const box = follow(toggle('On', false, save), c => c.general.on);
  box.checked = true;
  await box.onchange();
  assert.equal(box.checked, false);
});

test('a failed save keeps a newer value from elsewhere, even when it is the one that was tried', async () => {
  page.answers.set_config = () => { page.config.general.on = true; return refuse(); };
  const box = follow(toggle('On', false, save), c => c.general.on);
  box.checked = true;
  await box.onchange();
  assert.equal(box.checked, true);
});

test('a toggle that follows nothing goes back by itself, also after two quick changes', async () => {
  page.answers.set_config = refuse;
  const box = toggle('On', false, save);
  box.checked = true;
  await box.onchange();
  assert.equal(box.checked, false);
  box.checked = true;
  const first = box.onchange();
  box.checked = false;
  await Promise.all([first, box.onchange()]);
  assert.equal(box.checked, false);
});

test('settled waits for the newest value of a coalesced save', async () => {
  const sent = [], release = [];
  const send = latest(v => new Promise(done => { sent.push(v); release.push(done); }));
  for (const v of [1, 2, 3]) send(v);
  let done = false;
  const end = settled().then(() => { done = true; });
  await tick();
  assert.equal(done, false);
  release[0]();
  await tick();
  assert.deepEqual(sent, [1, 3]);
  assert.equal(done, false);
  release[1]();
  await end;
});

test('settled waits for a check and for the change that comes after it', async () => {
  page.answers.set_config = ({ config }) => { page.config = config; return {}; };
  let valid;
  durable((async () => {
    await new Promise(done => { valid = done; });
    await change(c => { c.general.folder = 'D:\\Clips'; });
  })());
  let done = false;
  const end = settled().then(() => { done = true; });
  await tick();
  assert.equal(done, false);
  valid();
  await end;
  assert.equal(page.config.general.folder, 'D:\\Clips');
});

test('a tracked failure reaches its caller and does not hold up closing', async () => {
  await assert.rejects(durable(Promise.reject(Error('no'))), /no/);
  await settled();
});

const leave = on => dispatchEvent(new CustomEvent('away', { detail: on }));
const actions = () => page.requests.filter(r => r.type === 'mic').map(r => r.action);
/// The microphone test on the page, and how it goes away again
async function microphone(t) {
  const mic = { listening: false, recorded: 0 };
  page.status = { sound: { mic } };
  page.answers.inputs ??= () => ({ inputs: [['usb', 'USB mic']] });
  page.answers.mic ??= ({ action }) => { mic.listening = action === 'listen'; return {}; };
  const box = check();
  t.after(async () => { box.isConnected = false; leave(false); await tick(); });
  runTimers();
  await tick();
  return { box, mic, listen: box.querySelector('input') };
}

test('hearing yourself ends when the window is minimised, and does not come back with it', async t => {
  const { mic, listen } = await microphone(t);
  listen.checked = true;
  await listen.onchange();
  assert.equal(mic.listening, true);
  leave(true);
  await tick();
  assert.equal(mic.listening, false);
  assert.equal(listen.checked, false);
  leave(false);
  await tick();
  assert.deepEqual(actions(), ['listen', 'deafen']);
});

test('hearing yourself that is still being switched on ends too', async t => {
  let release;
  page.answers.mic = ({ action }) => {
    const act = () => { page.status.sound.mic.listening = action === 'listen'; return {}; };
    return action === 'listen' ? new Promise(done => { release = () => done(act()); }) : act();
  };
  const { mic, listen } = await microphone(t);
  listen.checked = true;
  const pending = listen.onchange();
  await tick();
  runTimers();
  await tick();
  assert.equal(listen.checked, true, 'an old status must not take the change back');
  leave(true);
  await tick();
  release();
  await pending;
  await tick();
  assert.deepEqual(actions(), ['listen', 'deafen']);
  assert.equal(mic.listening, false);
  assert.equal(listen.checked, false);
});

test('a microphone list that failed is asked for again only with its button', async t => {
  page.answers.inputs = refuse;
  const { box } = await microphone(t);
  for (let i = 0; i < 3; i++) { runTimers(); await tick(); }
  assert.equal(page.requests.filter(r => r.type === 'inputs').length, 1);
  page.answers.inputs = () => ({ inputs: [['usb', 'USB mic']] });
  box.querySelectorAll('button').find(b => b.textContent === 'Try again').onclick();
  await tick();
  assert.match(box.querySelector('select').textContent, /USB mic/);
  assert.deepEqual(actions(), []);
});

test('returning to the microphone page refreshes its list once, without a new polling loop', async t => {
  const { box } = await microphone(t);
  page.answers.inputs = () => ({ inputs: [['usb', 'USB mic'], ['new', 'New microphone']] });
  leave(true);
  await tick();
  leave(false);
  await tick();
  assert.match(box.querySelector('select').textContent, /New microphone/);
  for (let i = 0; i < 3; i++) { runTimers(); await tick(); }
  assert.equal(page.requests.filter(r => r.type === 'inputs').length, 2);
});

test('hiding the microphone page does not deafen an unrelated candidate sample', async t => {
  const { mic } = await microphone(t);
  mic.candidate = {};
  mic.playing = true;
  runTimers();
  await tick();
  leave(true);
  await tick();
  assert.deepEqual(actions(), []);
});

test('followed and boost sliders snap back on a failed save and accept typed units while refusing non-numbers', async () => {
  page.answers.set_config = refuse;
  const s = follow(slider({ least: 0, most: 100, step: 1, value: 20, label: 'Level', write: v => `${v}%`, oninput: v => change(c => { c.general.level = v; }) }), c => c.general.level);
  const b = boost();
  page.config.general.level = 20;
  await refresh();
  s.value = '80';
  s.oninput();
  b.value = '15';
  b.oninput();
  await settled();
  assert.equal(s.valueAsNumber, 20);
  assert.equal(b.valueAsNumber, 0);

  // Double-clicking output accepts numbers with optional units and refuses Infinity, NaN, and text without a number
  const typedValues = [];
  const u = slider({ least: -12, most: 12, step: 0.5, value: 0, label: 'Gain', write: decibels, oninput: v => typedValues.push(v) });
  const typeInto = (sl, raw) => { sl.out.ondblclick(); const f = sl.out.firstElementChild; f.value = raw; f.onblur(); };
  typeInto(u, '+6 dB');
  assert.equal(u.valueAsNumber, 6);
  typeInto(u, '3,5 dB');
  assert.equal(u.valueAsNumber, 3.5);
  typeInto(u, 'Infinity');
  assert.equal(u.valueAsNumber, 3.5);
  typeInto(u, 'NaN');
  assert.equal(u.valueAsNumber, 3.5);
  typeInto(u, 'dB');
  assert.equal(u.valueAsNumber, 3.5);
  typeInto(u, '');
  assert.equal(u.valueAsNumber, 3.5);
  assert.deepEqual(typedValues, [6, 3.5]);

  const pctValues = [];
  const p = slider({ least: 0, most: 100, step: 1, value: 20, label: 'Pct', write: v => `${v}%`, oninput: v => pctValues.push(v) });
  typeInto(p, '45%');
  assert.equal(p.valueAsNumber, 45);
  typeInto(p, '60 %');
  assert.equal(p.valueAsNumber, 60);
  typeInto(p, 'abc');
  assert.equal(p.valueAsNumber, 60);
  assert.deepEqual(pctValues, [45, 60]);

  // Background refresh does not clobber a slider while actively held or while typing into its output
  const realNow = Date.now;
  try {
    s.held = realNow() - 2000;
    s.out.ondblclick();
    page.config.general.level = 60;
    await refresh();
    assert.ok(s.out.firstElementChild, 'refresh destroyed the typed input');
    s.out.firstElementChild.onkeydown({ key: 'Escape', preventDefault() {}, stopPropagation() {} });
    s.matches = sel => sel === ':active';
    await refresh();
    assert.equal(s.valueAsNumber, 20, 'refresh moved an actively dragged slider');
    s.matches = () => false;
    await refresh();
    assert.equal(s.valueAsNumber, 60);
  } finally { Date.now = realNow; }
});

test('choose and segments keep the latest selection when an earlier change fails', async () => {
  const resolvers = [];
  const next = () => new Promise(r => resolvers.push(r));
  const sel = choose('Mode', [['a', 'A'], ['b', 'B'], ['c', 'C']], 'a', next);
  sel.value = 'b';
  const p1 = sel.onchange();
  sel.value = 'c';
  const p2 = sel.onchange();
  resolvers[0](false);
  await p1;
  assert.equal(sel.value, 'c');
  resolvers[1](true);
  await p2;
  assert.equal(sel.value, 'c');

  const segResolvers = [];
  const seg = segments('Part', [['a', 'A'], ['b', 'B'], ['c', 'C']], 'a', () => new Promise(r => segResolvers.push(r)));
  const s1 = seg.children[1].onclick();
  const s2 = seg.children[2].onclick();
  segResolvers[0](false);
  await s1;
  assert.equal(seg.children[2].ariaPressed, true);
  segResolvers[1](true);
  await s2;
  assert.equal(seg.children[2].ariaPressed, true);
});

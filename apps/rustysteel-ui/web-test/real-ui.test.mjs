// The real ui.js and voice.js, on a small page without a window.
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './page-hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./page-hooks.mjs', import.meta.url);
const { page, runTimers, tick } = await import('./page.mjs');
const { change, durable, follow, latest, refresh, settled, toggle } = await import('../web/ui.js');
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
test('leaving the microphone tab hushes Hear yourself at once and stops idle polling', async t => {
  const { box, mic, listen } = await microphone(t);
  listen.checked = true;
  await listen.onchange();
  assert.equal(mic.listening, true);

  box.checkVisibility = () => false;
  box.sync();
  await tick();
  assert.equal(mic.listening, false);
  assert.equal(listen.checked, false);

  const count = page.requests.length;
  for (let i = 0; i < 3; i++) { runTimers(); await tick(); }
  assert.equal(page.requests.length, count, 'hidden mic test kept polling');

  box.checkVisibility = () => true;
  box.sync();
  await tick();
  assert.ok(page.requests.length > count, 'returning to mic tab did not resume polling');
});

test('a failed Hear yourself request reverts the toggle even if status also fails', async t => {
  const { listen } = await microphone(t);
  page.answers.mic = refuse;
  page.answers.status = refuse;
  listen.checked = true;
  await listen.onchange();
  assert.equal(listen.checked, false);
});

test('microphone problems show in full as an alert without rewriting unchanged text, and link to Audio settings', async t => {
  const routes = [];
  const onGo = e => routes.push(e.detail);
  addEventListener('go', onGo);
  t.after(() => removeEventListener('go', onGo));

  const { box, mic } = await microphone(t);
  const problemRow = box.children.find(c => c.className === 'check-problem');
  const news = box.children.find(c => c.className === 'dim');
  assert.equal(news.role, undefined, 'status line must not have a live region role');
  assert.equal(problemRow.hidden, true);
  assert.equal(box.children.some(c => c.className === 'check-hint'), false);

  const settingsButton = problemRow.querySelector('button');
  page.status.source = { own: false };
  mic.problem = 'Exclusive mode failed (0x8889000A)';
  runTimers();
  await tick();
  const alert = problemRow.querySelector('p');
  assert.equal(problemRow.hidden, false);
  assert.equal(!!settingsButton.hidden, false);
  assert.equal(news.hidden, true);
  assert.equal(alert.role, 'alert');
  assert.match(alert.textContent, /Exclusive mode failed/);
  const writes = alert.writes;

  // Repeated polling with the same problem must not rewrite the alert text.
  for (let i = 0; i < 3; i++) { runTimers(); await tick(); }
  assert.equal(alert.writes, writes);

  page.status.source = { own: true };
  runTimers();
  await tick();
  assert.equal(!!settingsButton.hidden, false, 'Audio settings button must stay visible with own channels');

  settingsButton.onclick();
  assert.deepEqual(routes, [{ page: 'settings', section: 'audio' }]);

  mic.problem = null;
  runTimers();
  await tick();
  assert.equal(problemRow.hidden, true);
  assert.equal(news.hidden, false);
});

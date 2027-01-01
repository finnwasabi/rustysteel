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

test('an echo reference failure is a warning, not a broken microphone', async t => {
  const { box, mic } = await microphone(t);
  const warning = box.children.find(c => c.className === 'check-problem');
  const news = box.children.find(c => c.className === 'dim');
  assert.equal(warning.hidden, true);
  mic.echo_reference_failed = true;
  mic.recording = true;
  mic.recorded = 2;
  runTimers();
  await tick();
  assert.equal(warning.hidden, false);
  assert.match(warning.querySelector('p').textContent, /echo cancellation/);
  assert.equal(news.hidden, false);
  assert.match(news.textContent, /2.0/);
  mic.problem = 'Unplugged';
  runTimers();
  await tick();
  assert.match(warning.querySelector('p').textContent, /Unplugged/);
  mic.problem = null;
  mic.echo_reference_failed = false;
  runTimers();
  await tick();
  assert.equal(warning.hidden, true);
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
    assert.equal(s.valueAsNumber, 60, 'Escape should show latest external value');
    page.config.general.level = 80;
    s.matches = sel => sel === ':active';
    await refresh();
    assert.equal(s.valueAsNumber, 60, 'refresh moved an actively dragged slider');
    s.matches = () => false;
    await refresh();
    assert.equal(s.valueAsNumber, 80);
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

test('untouched, cancelled, or refused typed slider input sends nothing and shows the latest external value', async () => {
  page.answers.set_config = ({ config }) => { page.config = config; return {}; };
  page.config.general.level = 20;
  page.config.sound.mic_boost = 5;
  page.config.sound.chat_mix = 0.2;
  await refresh();

  const s = follow(slider({ least: 0, most: 100, step: 1, value: 20, label: 'Level', write: v => `${v}%`, oninput: v => change(c => { c.general.level = v; }) }), c => c.general.level);
  const b = boost();
  // Mirror sonar.js ChatMix sync with a numeric slider to test the same sync contract
  let mixExternal = 0.2;
  const m = slider({ least: -1, most: 1, step: 0.02, zero: 0, value: 0.2, label: 'ChatMix', write: v => `${Math.round(v * 100)}%`, oninput: v => change(c => { c.sound.chat_mix = v; }) });
  const syncMix = () => { if (Date.now() - (m.held || 0) > 600 && m.matches?.(':active') !== true && (m.typing === true || m.valueAsNumber !== mixExternal)) m.set(mixExternal); };

  const realNow = Date.now;
  try {
    s.held = b.held = m.held = realNow() - 2000;

    // 1. Untouched blur after external update: followed slider
    s.out.ondblclick();
    page.config.general.level = 60;
    await refresh();
    assert.ok(s.out.firstElementChild, 'refresh must keep the open editor');
    const setsBefore = page.requests.filter(r => r.type === 'set_config').length;
    s.out.firstElementChild.onblur();
    await settled();
    assert.equal(page.requests.filter(r => r.type === 'set_config').length, setsBefore, 'untouched blur sent a write');
    assert.equal(s.valueAsNumber, 60, 'untouched blur did not show latest external value');
    assert.equal(page.config.general.level, 60);

    // 2. Untouched Enter after external update: boost slider
    b.out.ondblclick();
    page.config.sound.mic_boost = 18;
    await refresh();
    const boostSetsBefore = page.requests.filter(r => r.type === 'set_config').length;
    b.out.firstElementChild.onkeydown({ key: 'Enter', preventDefault() {}, stopPropagation() {} });
    await settled();
    assert.equal(page.requests.filter(r => r.type === 'set_config').length, boostSetsBefore, 'untouched Enter on boost sent a write');
    assert.equal(b.valueAsNumber, 18, 'untouched Enter on boost did not show latest external value');
    assert.equal(page.config.sound.mic_boost, 18);

    // 3. Untouched blur after external update: ChatMix slider
    m.out.ondblclick();
    mixExternal = 0.6;
    syncMix();
    const mixSetsBefore = page.requests.filter(r => r.type === 'set_config').length;
    m.out.firstElementChild.onblur();
    await settled();
    assert.equal(page.requests.filter(r => r.type === 'set_config').length, mixSetsBefore, 'untouched blur on ChatMix sent a write');
    assert.equal(m.valueAsNumber, 0.6, 'untouched blur on ChatMix did not show latest external value');

    // 4. Escape after typing + external update (including external update back to 0)
    s.out.ondblclick();
    s.out.firstElementChild.value = '95';
    page.config.general.level = 0;
    await refresh();
    s.out.firstElementChild.onkeydown({ key: 'Escape', preventDefault() {}, stopPropagation() {} });
    await settled();
    assert.equal(s.valueAsNumber, 0, 'Escape did not show latest external value 0');

    // 5. Refused text after external update
    b.out.ondblclick();
    b.out.firstElementChild.value = 'Infinity';
    page.config.sound.mic_boost = 12;
    await refresh();
    b.out.firstElementChild.onblur();
    await settled();
    assert.equal(b.valueAsNumber, 12, 'refused text did not show latest external value');

    // 6. External update to 80 and then back to the old value 0 while still typing
    s.out.ondblclick();
    page.config.general.level = 80;
    await refresh();
    page.config.general.level = 0;
    await refresh();
    s.out.firstElementChild.onblur();
    await settled();
    assert.equal(s.valueAsNumber, 0, 'returning external update was not tracked while typing');

    // 7. Actually changing the text still commits the user edit over an external update
    s.out.ondblclick();
    page.config.general.level = 40;
    await refresh();
    s.out.firstElementChild.value = '75%';
    s.out.firstElementChild.onblur();
    await settled();
    assert.equal(s.valueAsNumber, 75);
    assert.equal(page.config.general.level, 75);

    // 8. Explicitly re-entering the same value via input event counts as a real edit
    s.held = realNow() - 2000;
    s.out.ondblclick();
    page.config.general.level = 30;
    await refresh();
    s.out.firstElementChild.oninput();
    s.out.firstElementChild.onblur();
    await settled();
    assert.equal(s.valueAsNumber, 75);
    assert.equal(page.config.general.level, 75);

    // 9. A failed prior save completing while the editor is open updates the fallback shown on Escape
    let failPrior;
    page.answers.set_config = () => new Promise(resolve => { failPrior = () => { page.config.general.level = 15; resolve(refuse()); }; });
    s.value = '90';
    s.oninput();
    await tick();
    s.out.ondblclick();
    failPrior();
    await settled();
    assert.ok(s.out.firstElementChild, 'failed save must not destroy the open editor');
    s.out.firstElementChild.onkeydown({ key: 'Escape', preventDefault() {}, stopPropagation() {} });
    await settled();
    assert.equal(s.valueAsNumber, 15);
  } finally { Date.now = realNow; }
});

test('preset operation barriers run after confirmation and before the actual IPC', async t => {
  const { reset, remove, copy, toFile } = await import('../web/presets.js');
  const createElement = document.createElement;
  document.createElement = tag => {
    const node = createElement(tag);
    if (tag === 'dialog') {
      node.showModal = () => {};
      node.close = () => node.onclose?.();
    }
    return node;
  };
  t.after(() => { document.createElement = createElement; delete globalThis.showSaveFilePicker; });
  const selected = {id:'ordered-test',name:'Ordered test'};
  let release, calls=0, written;
  const order = action => {
    calls++;
    return new Promise((resolve,reject)=>{ release=()=>Promise.resolve().then(action).then(resolve,reject); });
  };
  const click = label => {
    const dialog = document.body.querySelectorAll('dialog').at(-1);
    dialog.querySelectorAll('button').find(b=>b.textContent===label).onclick();
  };
  page.requests.length=0;
  const cancelled=reset(selected,order);
  assert.equal(calls,0);
  click('Cancel');
  await cancelled;
  assert.equal(calls,0);
  assert.deepEqual(page.requests,[]);
  runTimers();
  for (const [fn,label,type] of [[reset,'Reset preset','reset_preset'],[remove,'Delete preset','delete_preset'],[copy,'Create preset','copy_preset']]) {
    page.requests.length=0;
    page.answers[type]=()=>({id:'new-copy'});
    const before=calls, work=fn(selected,order);
    assert.equal(calls,before);
    click(label);
    await tick();
    assert.equal(calls,before+1);
    assert.deepEqual(page.requests,[]);
    await release();
    await work;
    assert.equal(page.requests[0].type,type);
    assert.equal(page.requests[0].id,selected.id);
    runTimers();
  }
  page.requests.length=0;
  globalThis.showSaveFilePicker=async()=>({name:'ordered.json',createWritable:async()=>({write:async s=>{written=s;},close:async()=>{}})});
  page.answers.get_preset=()=>({data:{test:true}});
  const work=toFile(selected,order);
  await tick();
  assert.deepEqual(page.requests,[]);
  await release();
  await work;
  assert.equal(page.requests[0].type,'get_preset');
  assert.equal(page.requests[0].id,selected.id);
  assert.equal(JSON.parse(written).data.test,true);
});
test('review an obsolete preset-list response after invalidation cannot refill cache', async () => {
  const { presets, forget }=await import('../web/presets.js');
  forget();let old;
  page.answers.presets=()=>new Promise(r=>{old=r;});
  const stale=presets(1);
  forget();
  page.answers.presets=()=>({presets:[{id:'A'},{id:'N'}]});
  assert.deepEqual((await presets(1)).map(p=>p.id),['A','N']);
  old({presets:[{id:'A'}]});
  await stale;
  assert.deepEqual((await presets(1)).map(p=>p.id),['A','N']);
});

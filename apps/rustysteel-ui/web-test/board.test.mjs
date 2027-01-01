// Real board.js, share.js, ui.js and i18n.js on a small DOM stub.
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import module from 'node:module';
import * as hooks from './page-hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./page-hooks.mjs', import.meta.url);

class El {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.dataset = {};
    this.style = { setProperty() {} };
    this.className = '';
    this.classList = {
      _s: new Set(),
      add(...a) { a.forEach(x => this._s.add(x)); },
      remove(...a) { a.forEach(x => this._s.delete(x)); },
      toggle(x, v) { if (v === undefined) this._s.has(x) ? this._s.delete(x) : this._s.add(x); else v ? this._s.add(x) : this._s.delete(x); },
      contains(x) { return this._s.has(x); },
    };
    this.hidden = false;
    this.disabled = false;
    this._words = '';
  }
  get firstChild() { return this.children[0]; }
  get textContent() { return this._words + this.children.map(c => c.textContent ?? c).join(''); }
  set textContent(v) { this.children = []; this._words = String(v); }
  get valueAsNumber() { return Number(this.value); }
  append(...all) {
    for (const c of all) {
      if (c instanceof El) { c.remove(); c.parent = this; }
      if (c !== undefined && c !== null && c !== false) this.children.push(c);
    }
  }
  prepend(...all) { const rest = this.children; this.children = []; this.append(...all); this.children.push(...rest); }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this); this.parent = undefined; }
  replaceChildren(...all) { for (const c of [...this.children]) if (c instanceof El) c.remove(); this.children = []; this._words = ''; this.append(...all); }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
  closest() { return null; }
  matches() { return false; }
  addEventListener() {}
  removeEventListener() {}
  showPopover() {}
  hidePopover() {}
  querySelectorAll(sel) {
    const out = [];
    const walk = n => {
      for (const c of n.children) {
        if (!(c instanceof El)) continue;
        if (sel === 'button' && c.tag === 'button') out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
  querySelector() { return null; }
  focus() { document.activeElement = this; }
}

const body = new El('body'), ids = new Map();
const winListeners = [];
globalThis.document = Object.assign(new EventTarget(), {
  body,
  documentElement: new El('html'),
  activeElement: body,
  hidden: false,
  fonts: { load: () => Promise.resolve([]) },
  createElement: tag => new El(tag),
  getElementById(id) { if (!ids.has(id)) { const e = new El('div'); e.id = id; ids.set(id, e); } return ids.get(id); },
  querySelector: () => null,
  querySelectorAll: () => [],
});
globalThis.addEventListener = (type, fn, capture = false) => winListeners.push({ type, fn, capture: !!capture });
globalThis.removeEventListener = (type, fn, capture = false) => {
  const i = winListeners.findIndex(l => l.type === type && l.fn === fn && l.capture === !!capture);
  if (i >= 0) winListeners.splice(i, 1);
};
globalThis.dispatchEvent = ev => { fireWin(ev); return true; };
const fireWin = ev => {
  let stopped = false;
  ev.stopImmediatePropagation = () => { stopped = true; };
  for (const cap of [true, false]) {
    for (const l of [...winListeners]) {
      if (stopped) return;
      if (l.type === ev.type && l.capture === cap) l.fn(ev);
    }
  }
};
globalThis.localStorage = {};

const timers = [];
globalThis.setTimeout = (f, ms) => { const entry = { id: timers.length + 1, f, ms, active: true }; timers.push(entry); return entry.id; };
globalThis.clearTimeout = id => { const t = timers.find(x => x.id === id); if (t) t.active = false; };
const lastTimer = () => [...timers].reverse().find(t => t.active && t.ms <= 500);

const mock = {
  config: null,
  status: null,
  askHandler: null,
  dropped: [],
  requests: [],
};
globalThis.window = {
  __TAURI__: {
    core: {
      async invoke(cmd, data, opts) {
        if (cmd === 'drop_sound') {
          mock.dropped.push(opts.headers.name);
          return { sounds: [{ id: 'dropped1', name: 'Boom', seconds: 1.5, volume: 1, key: '' }], failed: [] };
        }
        if (cmd !== 'ask') return {};
        const req = data.request;
        mock.requests.push(req);
        if (req.type === 'get_config') return { config: structuredClone(mock.config), revision: 1 };
        if (req.type === 'set_config') { mock.config = req.config; return { type: 'ok' }; }
        if (req.type === 'status') return { status: structuredClone(mock.status) };
        if (mock.askHandler) return mock.askHandler(req);
        return { playing: [], used: false };
      },
    },
  },
};

// Load Vietnamese locale before importing board.js and share.js so localized labels are exercised.
const catalog = JSON.parse(await readFile(new URL('../web/locales.json', import.meta.url), 'utf8'));
const { chooseLanguage, t: tr } = await import('../web/i18n.js');
chooseLanguage(catalog, 'vi');

const { refresh, state } = await import('../web/ui.js');
const board = await import('../web/board.js');
await import('../web/share.js');

const tick = async () => { for (let i = 0; i < 6; i++) await new Promise(r => setImmediate(r)); };
const pageEl = () => document.getElementById('board');
const pad0 = () => pageEl().children.find(c => c.tag === 'ul')?.children[0];
const newsEl = () => pageEl().children[0]?.children.find(c => c.className?.includes('news'));
const haltEl = () => pageEl().children[0]?.querySelectorAll('button').find(b => b.textContent === tr('board.stop', 'Stop'));

const TEXT_OFF = tr('board.switch_the_channels_on_in_audio_so_that_others_hear_this', 'Switch the channels on in Audio, so that others hear this');
const TEXT_USED = tr('board.your_microphone_is_in_use_others_hear_this', 'Your microphone is in use, others hear this');
const TEXT_UNUSED = tr('board.microphone_was_idle_at_last_check_use_only_for_you_to_play_privately', 'Microphone was idle at last check. Use Only for you to play privately');
const TEXT_UNKNOWN = tr('board.could_not_check_microphone_status', 'Could not check microphone status');

const setupState = async (askHandler = null) => {
  mock.config = {
    general: {},
    capture: { save_hotkey: '', hotkey: '', desktop_hotkey: '', mic_hotkey: '' },
    sound: {
      master_up: '', master_down: '', master_mute: '', next_output: '', previous_output: '',
      game: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
      mic: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
      chat: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
      media: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
      aux: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
      voice: { key: '' },
      profiles: { desktop_key: '', games: [] },
    },
    board: { mic: 1, own: 1, even: false, overlap: false, stop_key: '', sounds: [{ id: 's1', name: 'Airhorn', seconds: 2, volume: 1, key: '' }] },
  };
  mock.status = { sound: { output: 'out' } };
  mock.askHandler = askHandler;
  mock.dropped.length = 0;
  mock.requests.length = 0;
  timers.length = 0;
  document.hidden = false;
  pageEl().hidden = true;
  dispatchEvent(new CustomEvent('away', { detail: false }));
  await refresh();
  pageEl().hidden = false;
};

const openIdle = async () => {
  mock.askHandler = async () => ({ playing: [], used: false });
  board.show();
  await tick();
  timers.length = 0;
  mock.requests.length = 0;
};

beforeEach(async () => {
  await setupState();
});

// Keep this first so no good board status answer has ever arrived yet.
test('failure before first answer shows neutral text and keeps Stop available until idle', async () => {
  let rejectFirst;
  mock.askHandler = () => new Promise((_, rej) => { rejectFirst = rej; });
  board.show();
  // Before the first poll settles, do not claim either active or inactive microphone.
  assert.equal(newsEl().textContent, '');
  assert.notEqual(newsEl().textContent, TEXT_USED);
  assert.notEqual(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().disabled, false, 'Stop counts as available until a current good answer says idle');

  rejectFirst('status failed');
  await tick();
  assert.equal(haltEl().disabled, false, 'Stop stays available when status fails');
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.notEqual(TEXT_UNKNOWN, TEXT_USED);
  assert.notEqual(TEXT_UNKNOWN, TEXT_UNUSED);
  assert.equal(lastTimer().ms, 500);

  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await tick();
  assert.equal(haltEl().disabled, true);
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('failure after an idle answer switches to neutral text and keeps Stop available', async () => {
  await openIdle();
  assert.equal(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().disabled, true);

  mock.askHandler = async () => { throw 'status failed'; };
  board.show();
  await tick();
  assert.equal(haltEl().disabled, false, 'Stop must be available when status is unknown');
  assert.equal(newsEl().textContent, TEXT_UNKNOWN, 'idle text must become neutral on failed poll');
  assert.equal(lastTimer().ms, 500);

  // Also when a mic consumer was active without soundboard playback
  mock.askHandler = async () => ({ playing: [], used: true });
  lastTimer().f();
  await tick();
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(haltEl().disabled, true);

  mock.askHandler = async () => { throw 'status failed'; };
  lastTimer().f();
  await tick();
  assert.equal(haltEl().disabled, false, 'Stop must be available when status becomes unknown');
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(lastTimer().ms, 500);
});

test('known shared playback, failed status polls, and recovery keep Stop enabled and show neutral text', async () => {
  await openIdle();
  mock.askHandler = async () => ({ playing: [['s1', 0.5]], used: true });
  board.show();
  await tick();

  assert.equal(pad0().classList.contains('on'), true);
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(lastTimer().ms, 50);

  // Several failed polls in a row: lights clear, polling slows to 500ms, text is neutral, Stop stays enabled
  mock.askHandler = async () => { throw 'status failed'; };
  for (let i = 0; i < 3; i++) {
    lastTimer().f();
    await tick();
    assert.equal(pad0().classList.contains('on'), false, 'pad light must clear on error');
    assert.equal(haltEl().disabled, false, 'Stop must stay enabled while playback state is unknown');
    assert.equal(newsEl().textContent, TEXT_UNKNOWN, 'failed poll must show neutral text');
    assert.equal(lastTimer().ms, 500, 'polling must back off to 500ms');
  }

  // Recovery while still playing restores lights and 50ms poll
  mock.askHandler = async () => ({ playing: [['s1', 0.8]], used: true });
  lastTimer().f();
  await tick();
  assert.equal(pad0().classList.contains('on'), true);
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(lastTimer().ms, 50);

  // Recovery with nothing playing confirms idle and disables Stop
  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await tick();
  assert.equal(pad0().classList.contains('on'), false);
  assert.equal(haltEl().disabled, true);
  assert.equal(newsEl().textContent, TEXT_UNUSED);
  assert.equal(lastTimer().ms, 500);
});

test('Stop works while status polls keep failing and only a good idle answer disables it', async () => {
  await openIdle();
  mock.askHandler = async () => ({ playing: [['s1', 0.4]], used: true });
  board.show();
  await tick();
  assert.equal(haltEl().disabled, false);

  mock.askHandler = async req => {
    if (req.type === 'stop_sounds') return {};
    throw 'status failed';
  };
  lastTimer().f();
  await tick();
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  // Press Stop while status polls still fail: stop_sounds succeeds, Stop stays enabled until status confirms idle
  haltEl().onclick();
  await tick();
  assert.ok(mock.requests.some(r => r.type === 'stop_sounds'));
  assert.equal(haltEl().disabled, false, 'Stop must remain available until status confirms no playback');
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(lastTimer().ms, 500);

  // Good idle answer finally disables Stop
  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await tick();
  assert.equal(haltEl().disabled, true);
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('starting a sound while status is unknown keeps Stop enabled and ignores a stale idle poll', async () => {
  await openIdle();
  mock.askHandler = async () => { throw 'status failed'; };
  board.show();
  await tick();
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  // A failed play_sound leaves status unknown and Stop available
  pad0().children[0].onclick();
  await tick();
  assert.equal(haltEl().disabled, false, 'unknown status keeps Stop available after a failed play_sound');

  // A successful play_sound while status polls fail keeps Stop enabled and blocks a stale idle poll from clearing it
  let resolveStalePoll;
  mock.askHandler = req => {
    if (req.type === 'play_sound') return Promise.resolve({});
    if (!resolveStalePoll) return new Promise(r => { resolveStalePoll = r; });
    return Promise.reject('status failed');
  };
  lastTimer().f();
  pad0().children[0].onclick();
  await tick();
  resolveStalePoll({ playing: [], used: false });
  await tick();
  assert.ok(mock.requests.some(r => r.type === 'play_sound' && r.id === 's1'));
  assert.equal(haltEl().disabled, false, 'Stop must remain enabled after starting a sound while status is unknown');
  assert.equal(pad0().classList.contains('on'), false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(lastTimer().ms, 500);

  // A good idle answer disables Stop again
  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await tick();
  assert.equal(haltEl().disabled, true);
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('leaving and reopening the page after failure, late older polls, and switched-off channels', async () => {
  await openIdle();
  // Known playback -> failed poll -> leave page -> reopen -> answer
  mock.askHandler = async () => ({ playing: [['s1', 0.5]], used: true });
  board.show();
  await tick();
  mock.askHandler = async () => { throw 'status failed'; };
  lastTimer().f();
  await tick();

  pageEl().hidden = true;
  lastTimer().f();
  await tick();

  let resolveReopen;
  mock.askHandler = () => new Promise(r => { resolveReopen = r; });
  pageEl().hidden = false;
  board.show();
  // While the reopen answer is pending, status resets to pending and Stop stays enabled
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, '');
  resolveReopen({ playing: [], used: false });
  await tick();
  assert.equal(haltEl().disabled, true, 'reopen idle answer disables Stop');
  assert.equal(newsEl().textContent, TEXT_UNUSED);
  assert.equal(lastTimer().ms, 500);

  // A late older poll resolving after a newer poll fails must not overwrite the neutral unknown state
  let resolveOld, rejectNewer;
  mock.askHandler = async () => ({ playing: [['s1', 0.5]], used: true });
  board.show();
  await tick();
  mock.askHandler = () => new Promise(r => { resolveOld = r; });
  board.show();
  mock.askHandler = () => new Promise((_, rej) => { rejectNewer = rej; });
  board.show();
  rejectNewer('status failed');
  await tick();
  resolveOld({ playing: [['s1', 0.3]], used: true });
  await tick();
  assert.equal(pad0().classList.contains('on'), false, 'late older poll must not overwrite newer failure');
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(haltEl().disabled, false);
  assert.equal(lastTimer().ms, 500);

  // Reopen answer succeeding while an even older poll rejects late must keep the newer good state
  let rejectOld, resolveFresh;
  mock.askHandler = () => new Promise((_, rej) => { rejectOld = rej; });
  board.show();
  mock.askHandler = () => new Promise(r => { resolveFresh = r; });
  board.show();
  resolveFresh({ playing: [['s1', 0.6]], used: true });
  await tick();
  rejectOld('late error');
  await tick();
  assert.equal(pad0().classList.contains('on'), true, 'late older rejection must not overwrite newer good status');
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(haltEl().disabled, false);
  assert.equal(lastTimer().ms, 50);

  // Switched-off channels keep priority over unknown status, and turning them back on restores neutral text
  mock.askHandler = async () => { throw 'status failed'; };
  lastTimer().f();
  await tick();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  mock.status = { sound: null };
  await refresh();
  assert.equal(newsEl().textContent, TEXT_OFF, 'channels-off notice must take priority while status is unknown');

  mock.status = { sound: { output: 'out' } };
  await refresh();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN, 'neutral text returns when channels turn back on while polls fail');
});

test('dropping sound files works in Vietnamese and non-board pages still block dropped files', async () => {
  await openIdle();
  let prevented = false;
  const dt = { types: ['Files'], dropEffect: '', files: [{ name: 'boom.wav', size: 100, arrayBuffer: async () => new ArrayBuffer(4) }] };
  fireWin({ type: 'dragover', dataTransfer: dt, preventDefault() { prevented = true; } });
  assert.equal(prevented, true, 'board must accept Files dragover in Vietnamese');
  assert.equal(dt.dropEffect, 'copy');

  prevented = false;
  fireWin({ type: 'drop', dataTransfer: dt, preventDefault() { prevented = true; } });
  await tick();
  assert.equal(prevented, true, 'board must accept Files drop in Vietnamese');
  assert.deepEqual(mock.dropped, ['boom.wav']);

  pageEl().hidden = true;
  prevented = false;
  dt.dropEffect = '';
  fireWin({ type: 'dragover', dataTransfer: dt, preventDefault() { prevented = true; } });
  assert.equal(prevented, true, 'window drop guard must block Files in Vietnamese');
  assert.equal(dt.dropEffect, 'none');
});

test('removing an already-gone sound does not throw', async () => {
  await openIdle();
  const moreBtn = pad0().children[1];
  moreBtn.onclick();
  const pop = document.body.children.at(-1);
  const removeBtn = pop.querySelectorAll('button').find(b => b.className.includes('bad'));

  mock.config.board.sounds = [];
  await refresh();
  removeBtn.onclick();
  await tick();
});

const settle = async () => { for (let i = 0; i < 10; i++) await tick(); };
const clickRemove = () => {
  pad0().children[1].onclick();
  const pop = document.body.children.at(-1);
  pop.querySelectorAll('button').find(b => b.className.includes('bad')).onclick();
};
const inOrder = steps => {
  const wrong = [];
  mock.askHandler = async req => {
    const step = steps.shift();
    if (!step) {
      wrong.push(`no answer left for ${req.type}`);
      assert.fail(`no answer left for ${req.type}`);
    }
    if (req.type !== step.type) {
      wrong.push(`expected ${step.type}, got ${req.type}`);
      assert.equal(req.type, step.type, `expected ${step.type}, got ${req.type}`);
    }
    if (step.id && req.id !== step.id) {
      wrong.push(`expected id ${step.id}, got ${req.id}`);
      assert.equal(req.id, step.id);
    }
    if (step.error) throw step.error;
    if (step.wait) return step.wait(req);
    return step.reply ?? {};
  };
  return wrong;
};

test('last sound, play, failed poll, then remove sends stop_sound and keeps Stop until idle', async () => {
  await openIdle();
  const steps = [];
  const wrong = inOrder(steps);

  steps.push({ type: 'play_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [['s1', 0.2]], used: true } });
  pad0().children[0].onclick();
  await settle();
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_USED);

  steps.push({ type: 'board', error: 'status failed' });
  lastTimer().f();
  await settle();
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.notEqual(newsEl().textContent, TEXT_USED);
  assert.notEqual(newsEl().textContent, TEXT_UNUSED);

  steps.push({ type: 'stop_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', error: 'status failed' });
  clickRemove();
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 1, 'remove must not call play_sound when status is unknown');
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'), 'remove must send stop_sound by ID');
  assert.equal(mock.requests.some(r => r.type === 'stop_sounds'), false, 'remove must not stop other sounds');
  assert.equal(mock.config.board.sounds.length, 0);
  assert.equal(haltEl().hidden, false, 'Stop must stay while the list is empty and playback may remain');
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(steps.length, 0);
  assert.ok(lastTimer(), 'polling must continue after the removal');

  steps.push({ type: 'board', reply: { playing: [], used: false } });
  lastTimer().f();
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(haltEl().hidden, true, 'Stop leaves when a good answer says nothing plays and the list is empty');
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('last sound remove after a failed poll still removes when stop_sound is refused', async () => {
  await openIdle();
  const steps = [];
  const wrong = inOrder(steps);

  steps.push({ type: 'play_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [['s1', 0.3]], used: true } });
  pad0().children[0].onclick();
  await settle();

  steps.push({ type: 'board', error: 'status failed' });
  lastTimer().f();
  await settle();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  steps.push({ type: 'stop_sound', id: 's1', error: 'cannot stop' });
  steps.push({ type: 'board', error: 'status failed' });
  clickRemove();
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 1);
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.equal(mock.config.board.sounds.length, 0, 'the sound is still removed when stopping is refused');
  assert.equal(haltEl().hidden, false, 'Stop stays until a good answer says nothing plays');
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(steps.length, 0);

  steps.push({ type: 'board', reply: { playing: [], used: false } });
  lastTimer().f();
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(haltEl().hidden, true);
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('last sound that already ended is not started again when removed after a failed poll', async () => {
  await openIdle();
  const steps = [];
  const wrong = inOrder(steps);

  steps.push({ type: 'play_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [['s1', 0.4]], used: true } });
  pad0().children[0].onclick();
  await settle();

  steps.push({ type: 'board', error: 'status failed' });
  lastTimer().f();
  await settle();
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  let answerStop;
  steps.push({ type: 'stop_sound', id: 's1', wait: () => new Promise(r => { answerStop = r; }) });
  steps.push({ type: 'board', reply: { playing: [], used: false } });
  clickRemove();
  await settle();
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 1, 'must not start a sound that may already have ended');
  assert.equal(mock.config.board.sounds.length, 1, 'removal waits for stop_sound');
  assert.equal(haltEl().hidden, false);
  assert.equal(haltEl().disabled, false);
  answerStop({});
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 1);
  assert.equal(mock.requests.some(r => r.type === 'stop_sounds'), false);
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.equal(mock.config.board.sounds.length, 0);
  assert.equal(haltEl().hidden, true, 'nothing is playing, so Stop leaves with the empty list');
  assert.equal(newsEl().textContent, TEXT_UNUSED);
  assert.ok(lastTimer(), 'polling must continue after the removal');
  assert.equal(steps.length, 0);
});

test('a sound started and removed before the first answer is stopped without play_sound', async () => {
  await openIdle();
  const steps = [];
  const wrong = inOrder(steps);

  let answerPlayLook;
  steps.push({ type: 'play_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', wait: () => new Promise(r => { answerPlayLook = r; }) });
  pad0().children[0].onclick();
  await settle();
  assert.equal(haltEl().disabled, false);
  assert.equal(haltEl().hidden, false);

  steps.push({ type: 'stop_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [], used: false } });
  clickRemove();
  await settle();
  answerPlayLook({ playing: [], used: false });
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 1, 'remove must never send play_sound');
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'), 'remove must stop the sound by ID');
  assert.equal(mock.config.board.sounds.length, 0);
  assert.equal(haltEl().hidden, true);
  assert.equal(steps.length, 0);
});

test('remove still stops and removes when a newer look runs during stop_sound', async () => {
  await openIdle();
  const steps = [];
  const wrong = inOrder(steps);

  steps.push({ type: 'play_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [['s1', 0.2]], used: true } });
  pad0().children[0].onclick();
  await settle();

  steps.push({ type: 'board', error: 'status failed' });
  lastTimer().f();
  await settle();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  let answerStop, answerLook;
  steps.push({ type: 'stop_sound', id: 's1', wait: () => new Promise(r => { answerStop = r; }) });
  clickRemove();
  await settle();
  steps.push({ type: 'board', wait: () => new Promise(r => { answerLook = r; }) });
  board.show();
  await settle();
  steps.push({ type: 'board', reply: { playing: [], used: false } });
  answerStop({});
  await settle();
  answerLook({ playing: [['s1', 0.4]], used: true });
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 1, 'remove must not send play_sound');
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.equal(mock.config.board.sounds.length, 0);
  assert.ok(lastTimer(), 'polling must continue after removal');
  assert.equal(haltEl().hidden, true);
  assert.equal(steps.length, 0);
});

test('an open menu on an empty list keeps its place when the sound ends', async () => {
  await openIdle();
  mock.askHandler = async req => {
    if (req.type === 'play_sound') return {};
    if (req.type === 'stop_sound') return {};
    return { playing: [['s1', 0.5]], used: true };
  };
  pad0().children[0].onclick();
  await settle();
  mock.askHandler = async () => { throw 'status failed'; };
  lastTimer().f();
  await settle();
  mock.askHandler = async req => {
    if (req.type === 'board') throw 'status failed';
    if (req.type === 'stop_sound') return {};
    return {};
  };
  clickRemove();
  await settle();
  assert.equal(mock.config.board.sounds.length, 0);
  assert.equal(haltEl().hidden, false);

  const head = pageEl().children[0];
  const menuBtn = head.querySelectorAll('button').find(b => b.ariaLabel === tr('board.soundboard_menu', 'Soundboard menu'));
  menuBtn.onclick();
  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await settle();
  assert.equal(pageEl().children[0], head, 'the open menu must keep its place when Stop hides');
  assert.equal(haltEl().hidden, true);
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('remove waits for a click that is still stopping the sound and does not start it again', async () => {
  await openIdle();
  const steps = [];
  const wrong = inOrder(steps);

  steps.push({ type: 'play_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [['s1', 0.2]], used: true } });
  pad0().children[0].onclick();
  await settle();
  assert.equal(pad0().classList.contains('on'), true);

  let answerStop;
  steps.push({ type: 'play_sound', id: 's1', wait: () => new Promise(r => { answerStop = r; }) });
  pad0().children[0].onclick();
  await settle();
  clickRemove();
  await settle();
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 2, 'remove must wait for the click that is still on its way');
  assert.equal(mock.requests.filter(r => r.type === 'stop_sound').length, 0, 'remove must wait before sending stop_sound');
  assert.equal(mock.config.board.sounds.length, 1);

  steps.push({ type: 'board', reply: { playing: [], used: true } });
  steps.push({ type: 'stop_sound', id: 's1', reply: {} });
  steps.push({ type: 'board', reply: { playing: [], used: false } });
  answerStop({});
  await settle();
  assert.deepEqual(wrong, []);
  assert.equal(mock.requests.filter(r => r.type === 'play_sound').length, 2, 'remove must not send play_sound again after the click already stopped it');
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.equal(mock.config.board.sounds.length, 0);
  assert.ok(lastTimer(), 'polling must continue after the removal');
  assert.equal(steps.length, 0);
});

const beforeConfig = async (answer) => {
  const rejections = [];
  const onReject = reason => rejections.push(reason);
  process.on('unhandledRejection', onReject);
  try {
    mock.askHandler = async () => ({ playing: [], used: false });
    board.show();
    await tick();
    state.config = undefined;
    state.status = undefined;
    mock.askHandler = answer;
    mock.requests.length = 0;
    timers.length = 0;
    pageEl().hidden = false;
    board.show();
    await tick();
    await new Promise(r => setImmediate(r));
    assert.deepEqual(rejections, [], 'status before config must not throw');
    assert.ok(lastTimer(), 'the next poll must still be scheduled');
    await refresh();
    await tick();
    assert.deepEqual(rejections, [], 'loading the config must not throw');
  } finally {
    process.off('unhandledRejection', onReject);
  }
};

test('status before config with nothing playing still polls and draws after the config arrives', async () => {
  await beforeConfig(async () => ({ playing: [], used: false }));
  assert.equal(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().hidden, false);
  assert.equal(haltEl().disabled, true);
  assert.equal(pad0().classList.contains('on'), false);
  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await tick();
  assert.equal(newsEl().textContent, TEXT_UNUSED);
});

test('status before config with a sound playing still polls and makes Stop usable after the config arrives', async () => {
  await beforeConfig(async () => ({ playing: [['s1', 0.4]], used: true }));
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(haltEl().hidden, false);
  assert.equal(haltEl().disabled, false);
  assert.equal(pad0().classList.contains('on'), true);
  mock.askHandler = async req => {
    if (req.type === 'stop_sounds') return {};
    return { playing: [['s1', 0.5]], used: true };
  };
  haltEl().onclick();
  await tick();
  assert.ok(mock.requests.some(r => r.type === 'stop_sounds'));
});

test('failed status before config still polls and shows unknown text after the config arrives', async () => {
  await beforeConfig(async () => { throw 'status failed'; });
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.notEqual(newsEl().textContent, TEXT_USED);
  assert.notEqual(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().hidden, false);
  assert.equal(haltEl().disabled, false);
  mock.askHandler = async () => { throw 'status failed'; };
  lastTimer().f();
  await tick();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(haltEl().disabled, false);
});

const padAt = i => pageEl().children.find(c => c.tag === 'ul')?.children[i];
const openOptions = (i = 0) => {
  padAt(i).children[1].onclick();
  return document.body.children.at(-1);
};
const clickPrivatePlay = (i = 0) => {
  const pop = openOptions(i);
  pop.querySelectorAll('button').find(b => b.textContent === tr('board.only_for_you', 'Only for you')).onclick();
};
const clickRemoveAt = (i = 0) => {
  const pop = openOptions(i);
  pop.querySelectorAll('button').find(b => b.className.includes('bad')).onclick();
};

const fakeEngine = () => {
  const active = new Map();
  const everToMic = new Set();
  const engine = {
    active,
    everToMic,
    failBoard: false,
    onPlay: null,
    onBoard: null,
    handler: async req => {
      if (req.type === 'play_sound') {
        if (active.has(req.id)) {
          active.delete(req.id);
        } else {
          if (!mock.config.board.sounds.some(n => n.id === req.id)) throw 'this sound is not on the soundboard';
          if (!mock.config.board.overlap) active.clear();
          const toMic = !req.quiet;
          active.set(req.id, { toMic });
          if (toMic) everToMic.add(req.id);
        }
        if (engine.onPlay) return engine.onPlay(req);
        return {};
      }
      if (req.type === 'stop_sound') {
        active.delete(req.id);
        return {};
      }
      if (req.type === 'stop_sounds') {
        active.clear();
        return {};
      }
      if (req.type === 'board') {
        if (engine.failBoard) throw 'status failed';
        const reply = { playing: [...active.keys()].map(id => [id, 0.5]), used: true };
        if (engine.onBoard) return engine.onBoard(reply);
        return reply;
      }
      return {};
    },
  };
  mock.askHandler = engine.handler;
  return engine;
};

test('concurrent removes with a held private play never send play_sound or route to the microphone', async () => {
  await openIdle();
  const engine = fakeEngine();
  let releasePlay;
  engine.onPlay = () => {
    engine.onPlay = null;
    return new Promise(r => { releasePlay = r; });
  };

  const pop = openOptions(0);
  const onlyYou = pop.querySelectorAll('button').find(b => b.textContent === tr('board.only_for_you', 'Only for you'));
  const removeBtn = pop.querySelectorAll('button').find(b => b.className.includes('bad'));

  onlyYou.onclick();
  await settle();
  assert.equal(engine.active.has('s1'), true);
  assert.equal(engine.active.get('s1').toMic, false);

  // Trigger Remove twice while the private play request is still unresolved.
  removeBtn.onclick();
  removeBtn.onclick();
  await settle();
  assert.equal(mock.config.board.sounds.length, 1, 'remove must wait for the held private play');
  assert.equal(mock.requests.filter(r => r.type === 'stop_sound').length, 0);

  releasePlay({});
  await settle();

  const plays = mock.requests.filter(r => r.type === 'play_sound');
  assert.equal(plays.length, 1, 'remove must never send play_sound');
  assert.equal(plays[0].quiet, true, 'only the initial private play_sound may be sent');
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'), 'remove must stop the sound by ID');
  assert.equal(engine.active.size, 0, 'sound must be stopped after removal');
  assert.equal(engine.everToMic.size, 0, 'private playback must never reach the microphone');
  assert.equal(mock.config.board.sounds.length, 0);
  assert.equal(haltEl().hidden, true);
});

test('playback ending between a status answer and stop on remove never starts the sound again', async () => {
  // Case 1: sound ends right after the status reply returned before stopping.
  await openIdle();
  const engine = fakeEngine();
  clickPrivatePlay(0);
  await settle();
  assert.equal(engine.active.get('s1')?.toMic, false);

  let endAfterNextBoard = true;
  engine.onBoard = reply => {
    if (endAfterNextBoard) {
      endAfterNextBoard = false;
      engine.active.delete('s1');
    }
    return reply;
  };
  clickRemoveAt(0);
  await settle();

  const plays1 = mock.requests.filter(r => r.type === 'play_sound');
  assert.equal(plays1.length, 1, 'remove must not send play_sound when playback ends after status');
  assert.equal(plays1[0].quiet, true);
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.equal(engine.active.size, 0, 'sound must stay stopped');
  assert.equal(engine.everToMic.size, 0, 'ended private playback must never start into the microphone');
  assert.equal(mock.config.board.sounds.length, 0);

  // Case 2: sound ends right after a status poll before Remove is clicked.
  await setupState();
  await openIdle();
  const engine2 = fakeEngine();
  clickPrivatePlay(0);
  await settle();
  assert.equal(engine2.active.get('s1')?.toMic, false);
  engine2.active.delete('s1');

  clickRemoveAt(0);
  await settle();

  const plays2 = mock.requests.filter(r => r.type === 'play_sound');
  assert.equal(plays2.length, 1, 'remove must not send play_sound after playback already ended');
  assert.equal(plays2[0].quiet, true);
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.equal(engine2.active.size, 0);
  assert.equal(engine2.everToMic.size, 0);
  assert.equal(mock.config.board.sounds.length, 0);
});

test('removing one sound after a failed poll does not stop another playing sound', async () => {
  await openIdle();
  mock.config.board.overlap = true;
  mock.config.board.sounds.push({ id: 's2', name: 'Bell', seconds: 2, volume: 1, key: '' });
  await refresh();
  const engine = fakeEngine();

  padAt(0).children[0].onclick();
  padAt(1).children[0].onclick();
  await settle();
  assert.deepEqual([...engine.active.keys()].sort(), ['s1', 's2']);

  engine.failBoard = true;
  lastTimer().f();
  await settle();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  clickRemoveAt(0);
  await settle();
  assert.equal(mock.requests.some(r => r.type === 'stop_sounds'), false, 'remove must not send stop_sounds');
  assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
  assert.deepEqual([...engine.active.keys()], ['s2'], 'the other sound must keep playing');
  assert.deepEqual(mock.config.board.sounds.map(s => s.id), ['s2']);

  engine.failBoard = false;
  lastTimer().f();
  await settle();
  assert.equal(padAt(0).classList.contains('on'), true);
  assert.equal(haltEl().disabled, false);
});

test('remove waits only for in-flight plays of that sound, not another sound', async () => {
  await openIdle();
  mock.config.board.overlap = true;
  mock.config.board.sounds.push({ id: 's2', name: 'Bell', seconds: 2, volume: 1, key: '' });
  await refresh();
  const engine = fakeEngine();

  let releaseOther;
  engine.onPlay = req => (req.id === 's2' ? new Promise(r => { releaseOther = r; }) : {});
  try {
    padAt(1).children[0].onclick();
    await settle();
    assert.equal(engine.active.has('s2'), true);

    clickRemoveAt(0);
    await settle();
    assert.ok(mock.requests.some(r => r.type === 'stop_sound' && r.id === 's1'));
    assert.deepEqual(mock.config.board.sounds.map(s => s.id), ['s2'], 'removing s1 must not wait on s2');
    assert.equal(engine.active.has('s2'), true, 's2 must keep playing');
  } finally {
    releaseOther?.({});
    await settle();
  }
  assert.equal(engine.active.has('s2'), true);
});

test('reopening after idle while another app starts the mic stays pending and never promises private playback', async () => {
  await openIdle();
  assert.ok(newsEl().textContent.includes(tr('board.only_for_you', 'Only for you')), 'idle text must point to Only for you');
  assert.equal(haltEl().disabled, true);

  // Leave page while another app starts using the microphone.
  pageEl().hidden = true;
  let resolveReopen;
  mock.askHandler = () => new Promise(r => { resolveReopen = r; });

  pageEl().hidden = false;
  board.show();
  assert.equal(newsEl().textContent, '', 'pending reopen must clear stale idle status');
  assert.notEqual(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().disabled, false, 'Stop must count as available while reopen status is pending');

  resolveReopen({ playing: [], used: true });
  await tick();
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(haltEl().disabled, true);
});

test('external hotkey while away followed by failed polls on reopen keeps Stop available', async () => {
  await openIdle();
  assert.equal(haltEl().disabled, true);

  const engine = fakeEngine();
  // Leave page, then simulate an external global hotkey starting s1 without the page knowing.
  pageEl().hidden = true;
  engine.active.set('s1', { toMic: true });

  let rejectReopen;
  engine.onBoard = () => new Promise((_, rej) => { rejectReopen = rej; });
  pageEl().hidden = false;
  board.show();
  assert.equal(newsEl().textContent, '');
  assert.equal(haltEl().disabled, false, 'Stop must be available while reopen status is pending');

  engine.onBoard = null;
  engine.failBoard = true;
  rejectReopen('status failed');
  await tick();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(haltEl().disabled, false, 'Stop must stay available when status is unknown after idle');

  // Stop still works while polling fails and clears the hotkey playback.
  haltEl().onclick();
  await settle();
  assert.ok(mock.requests.some(r => r.type === 'stop_sounds'));
  assert.equal(engine.active.size, 0, 'Stop must silence the externally started sound');
  assert.equal(haltEl().disabled, false, 'Stop stays available until a current good idle answer arrives');

  engine.failBoard = false;
  lastTimer().f();
  await settle();
  assert.equal(haltEl().disabled, true);
});

test('a late idle answer from before reopening does not clear pending status or disable Stop', async () => {
  await openIdle();

  let resolveBeforeLeave;
  mock.askHandler = () => new Promise(r => { resolveBeforeLeave = r; });
  board.show();

  // Leave page; external hotkey starts a sound and mic becomes active.
  pageEl().hidden = true;
  let resolveAfterReopen;
  mock.askHandler = () => new Promise(r => { resolveAfterReopen = r; });
  pageEl().hidden = false;
  board.show();

  // The pre-reopen idle answer arrives late and must be ignored.
  resolveBeforeLeave({ playing: [], used: false });
  await tick();
  assert.equal(newsEl().textContent, '', 'late pre-reopen answer must not overwrite pending status');
  assert.equal(haltEl().disabled, false, 'late pre-reopen idle answer must not disable Stop');

  resolveAfterReopen({ playing: [['s1', 0.3]], used: true });
  await tick();
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(pad0().classList.contains('on'), true);
  assert.equal(haltEl().disabled, false);
});

test('resuming window visibility without changing page resets status to pending and keeps Stop available', async () => {
  // Case 1: away true -> false (minimised window restored while on Soundboard).
  await openIdle();
  const engine = fakeEngine();
  dispatchEvent(new CustomEvent('away', { detail: true }));
  engine.active.set('s1', { toMic: true });

  let rejectResume;
  engine.onBoard = () => new Promise((_, rej) => { rejectResume = rej; });
  dispatchEvent(new CustomEvent('away', { detail: false }));
  assert.equal(newsEl().textContent, '', 'window resume must reset stale idle text to pending');
  assert.equal(haltEl().disabled, false, 'Stop must be available on window resume until confirmed idle');

  engine.onBoard = null;
  engine.failBoard = true;
  rejectResume('status failed');
  await tick();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(haltEl().disabled, false, 'failed poll on window resume must keep Stop available');

  haltEl().onclick();
  await settle();
  assert.equal(engine.active.size, 0);
  engine.failBoard = false;
  lastTimer().f();
  await settle();
  assert.equal(haltEl().disabled, true);

  // Case 2: document.hidden true -> false (visibilitychange while on Soundboard).
  document.hidden = true;
  document.dispatchEvent(new Event('visibilitychange'));
  let resolveVisible;
  mock.askHandler = () => new Promise(r => { resolveVisible = r; });
  document.hidden = false;
  document.dispatchEvent(new Event('visibilitychange'));
  assert.equal(newsEl().textContent, '', 'visibility resume must reset stale idle text to pending');
  assert.equal(haltEl().disabled, false, 'Stop must be available on visibility resume until confirmed idle');

  resolveVisible({ playing: [], used: true });
  await tick();
  assert.equal(newsEl().textContent, TEXT_USED);
  assert.equal(haltEl().disabled, true);
});

test('empty board does not flash Stop while pending normally, but shows Stop if status fails', async () => {
  mock.config.board.sounds = [];
  await refresh();
  await openIdle();
  assert.equal(haltEl().hidden, true);

  pageEl().hidden = true;
  let resolveNormal;
  mock.askHandler = () => new Promise(r => { resolveNormal = r; });
  pageEl().hidden = false;
  board.show();
  assert.equal(haltEl().hidden, true, 'empty idle board must not flash Stop while pending');
  resolveNormal({ playing: [], used: false });
  await tick();
  assert.equal(haltEl().hidden, true);

  pageEl().hidden = true;
  let rejectFailed;
  mock.askHandler = () => new Promise((_, rej) => { rejectFailed = rej; });
  pageEl().hidden = false;
  board.show();
  rejectFailed('status failed');
  await tick();
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.equal(haltEl().hidden, false, 'empty board must show Stop when status polling fails');
  assert.equal(haltEl().disabled, false);

  mock.askHandler = async () => ({ playing: [], used: false });
  lastTimer().f();
  await tick();
  assert.equal(haltEl().hidden, true);
});

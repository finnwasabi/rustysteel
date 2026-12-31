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

const { refresh } = await import('../web/ui.js');
const board = await import('../web/board.js');
await import('../web/share.js');

const tick = async () => { for (let i = 0; i < 6; i++) await new Promise(r => setImmediate(r)); };
const pageEl = () => document.getElementById('board');
const pad0 = () => pageEl().children.find(c => c.tag === 'ul')?.children[0];
const newsEl = () => pageEl().children[0]?.children.find(c => c.className?.includes('news'));
const haltEl = () => pageEl().children[0]?.querySelectorAll('button').find(b => b.textContent === tr('board.stop', 'Stop'));

const TEXT_OFF = tr('board.switch_the_channels_on_in_audio_so_that_others_hear_this', 'Switch the channels on in Audio, so that others hear this');
const TEXT_USED = tr('board.your_microphone_is_in_use_others_hear_this', 'Your microphone is in use, others hear this');
const TEXT_UNUSED = tr('board.no_program_records_your_microphone_now_so_only_you_hear_this', 'No program records your microphone now, so only you hear this');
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
test('failure before first answer shows neutral text and keeps Stop disabled', async () => {
  let rejectFirst;
  mock.askHandler = () => new Promise((_, rej) => { rejectFirst = rej; });
  board.show();
  // Before the first poll settles, do not claim either active or inactive microphone.
  assert.notEqual(newsEl().textContent, TEXT_USED);
  assert.notEqual(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().disabled, true);

  rejectFirst('status failed');
  await tick();
  assert.equal(haltEl().disabled, true);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
  assert.notEqual(TEXT_UNKNOWN, TEXT_USED);
  assert.notEqual(TEXT_UNKNOWN, TEXT_UNUSED);
  assert.equal(lastTimer().ms, 500);
});

test('failure while nothing was playing switches to neutral text and keeps Stop disabled', async () => {
  await openIdle();
  assert.equal(newsEl().textContent, TEXT_UNUSED);
  assert.equal(haltEl().disabled, true);

  mock.askHandler = async () => { throw 'status failed'; };
  board.show();
  await tick();
  assert.equal(haltEl().disabled, true, 'Stop stays disabled when nothing was playing');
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
  assert.equal(haltEl().disabled, true);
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

test('starting a sound while status is unknown enables Stop until a good idle answer arrives', async () => {
  await openIdle();
  mock.askHandler = async () => { throw 'status failed'; };
  board.show();
  await tick();
  assert.equal(haltEl().disabled, true);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);

  // A failed play_sound leaves Stop disabled
  pad0().children[0].onclick();
  await tick();
  assert.equal(haltEl().disabled, true, 'failed play_sound must not enable Stop');

  // A successful play_sound while status polls fail enables Stop and blocks a stale idle poll from clearing it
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
  assert.equal(haltEl().disabled, false, 'Stop must enable after starting a sound while status is unknown');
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
  // While the reopen answer is pending, status stays neutral and Stop stays enabled
  assert.equal(haltEl().disabled, false);
  assert.equal(newsEl().textContent, TEXT_UNKNOWN);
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

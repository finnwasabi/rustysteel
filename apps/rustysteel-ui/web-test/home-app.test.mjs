// Real home.js, app.js, presets.js, ui.js and i18n.js on a small DOM stub.
import { afterEach, beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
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
    this.hidden = false;
    this.disabled = false;
    this.inert = false;
    this.open = false;
    this._popoverOpen = false;
    this._words = '';
    this._detached = false;
  }
  get isConnected() { return this.parent ? this.parent.isConnected : !this._detached; }
  get firstChild() { return this.children[0]; }
  get textContent() { return this._words + this.children.map(c => c.textContent ?? c).join(''); }
  set textContent(v) { this.children = []; this._words = String(v); }
  get valueAsNumber() { return Number(this.value); }
  setAttribute(k, v) { this[k] = v; }
  addEventListener() {}
  removeEventListener() {}
  append(...all) {
    for (const c of all) {
      if (c instanceof El) { c.remove(); c.parent = this; c._detached = false; }
      if (c !== undefined && c !== null && c !== false) this.children.push(c);
    }
  }
  prepend(...all) { const rest = this.children; this.children = []; this.append(...all); this.children.push(...rest); }
  appendChild(c) { this.append(c); return c; }
  remove() {
    if (this.contains(document.activeElement)) document.activeElement = document.body;
    if (this.parent) { this.parent.children = this.parent.children.filter(c => c !== this); this._detached = true; }
    this.parent = undefined;
  }
  replaceChildren(...all) {
    for (const c of [...this.children]) if (c instanceof El) c.remove();
    this.children = [];
    this._words = '';
    this.append(...all);
  }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
  closest(sel) { for (let e = this; e; e = e.parent) if (e.tag === sel) return e; return null; }
  matches(sel) { return sel === ':popover-open' ? this._popoverOpen : false; }
  showPopover() { this._popoverOpen = true; }
  hidePopover() { this._popoverOpen = false; }
  showModal() { this.open = true; }
  close() { this.open = false; this.onclose?.(); }
  focus() { document.activeElement = this; }
  select() {}
  scrollIntoView() {}
  querySelectorAll(sel) {
    const out = [];
    const walk = n => {
      for (const c of n.children) {
        if (!(c instanceof El)) continue;
        if (sel === 'button' && c.tag === 'button') out.push(c);
        else if (sel === 'h2' && c.tag === 'h2') out.push(c);
        else if (sel === 'h3' && c.tag === 'h3') out.push(c);
        else if (sel === 'input' && c.tag === 'input') out.push(c);
        else if (sel === '.games button' && c.tag === 'button' && n.className === 'games') out.push(c);
        else if (sel === 'button, input, select, [tabindex]' && (['button', 'input', 'select'].includes(c.tag) || c.tabIndex !== undefined)) out.push(c);
        else if (sel === '[aria-pressed=true]' && c.ariaPressed === true) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}

const body = new El('body'), main = new El('main'), ids = new Map();
const events = new EventTarget();
globalThis.document = Object.assign(new EventTarget(), {
  body,
  documentElement: new El('html'),
  activeElement: body,
  hidden: false,
  createElement: tag => new El(tag),
  createElementNS: (_, tag) => new El(tag),
  getElementById(id) {
    if (id === 'viewer') return null;
    if (!ids.has(id)) { const e = new El('div'); e.id = id; ids.set(id, e); }
    return ids.get(id);
  },
  querySelector(sel) {
    if (sel === 'main') return main;
    if (sel.includes('dialog[open]')) return body.children.find(c => c.tag === 'dialog' && c.open) ?? null;
    return null;
  },
  querySelectorAll: () => [],
});
for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) globalThis[k] = events[k].bind(events);
globalThis.localStorage = { page: 'constructor' };
globalThis.CustomEvent ??= class extends Event { constructor(n, o = {}) { super(n); this.detail = o.detail; } };

const timers = [], intervals = [];
globalThis.setTimeout = (f, ms) => { const entry = { id: timers.length + 1, f, ms, active: true }; timers.push(entry); return entry.id; };
globalThis.clearTimeout = id => { const t = timers.find(x => x.id === id); if (t) t.active = false; };
globalThis.setInterval = (f, ms) => { const entry = { id: intervals.length + 1, f, ms, active: true }; intervals.push(entry); return entry.id; };
globalThis.clearInterval = id => { const t = intervals.find(x => x.id === id); if (t) t.active = false; };

let urlSeq = 0;
const revoked = [];
globalThis.URL = {
  createObjectURL: () => `blob:icon-${++urlSeq}`,
  revokeObjectURL: u => { revoked.push(u); },
};

const makeConfig = (games = [
  { name: 'Game A', exe: 'C:/games/a.exe', preset: 'p1', key: '' },
  { name: 'Game B', exe: 'C:/games/b.exe', preset: 'p1', key: '' },
]) => ({
  general: { theme: '', welcomed: true },
  capture: { enabled: false, save_hotkey: '', hotkey: '', desktop_hotkey: '', mic_hotkey: '' },
  sound: {
    master_up: '', master_down: '', master_mute: '', next_output: '', previous_output: '',
    game: { preset: 'p1', up: '', down: '', mute: '', next_output: '', previous_output: '' },
    mic: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
    chat: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
    media: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
    aux: { up: '', down: '', mute: '', next_output: '', previous_output: '' },
    voice: { on: false, key: '' },
    profiles: { enabled: true, desktop: 'p1', desktop_key: '', games },
  },
  board: { stop_key: '', sounds: [] },
});

const backend = {
  config: makeConfig(),
  revision: 1,
  status: { profile: '' },
  handlers: {},
  requests: [],
};

globalThis.window = {
  __TAURI__: {
    core: {
      async invoke(cmd, data) {
        if (cmd === 'program_icon') return new Uint8Array([1, 2, 3]);
        if (cmd !== 'ask') return {};
        const req = data.request;
        backend.requests.push(req);
        if (backend.handlers[req.type]) return backend.handlers[req.type](req);
        if (req.type === 'get_config') return { config: structuredClone(backend.config), revision: backend.revision };
        if (req.type === 'set_config') { backend.config = structuredClone(req.config); backend.revision++; return { type: 'ok' }; }
        if (req.type === 'status') return { status: structuredClone(backend.status) };
        if (req.type === 'presets') return { presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] };
        if (req.type === 'games') return { games: [{ name: 'Game C', exe: 'C:/games/c.exe' }] };
        return {};
      },
    },
  },
};

const { refresh, settled } = await import('../web/ui.js');
const { forget } = await import('../web/presets.js');
const home = await import('../web/home.js');
const app = await import('../web/app.js');
const startupPage = localStorage.page;
const startupSonarHidden = document.getElementById('sonar').hidden;
await app.ready;

const tick = async () => { for (let i = 0; i < 8; i++) await new Promise(r => setImmediate(r)); };
const homeEl = () => document.getElementById('home');
const toasts = () => document.getElementById('toasts').children.map(t => t.querySelector('h3')?.textContent ?? '');
const panelTitle = () => homeEl().querySelectorAll('h2')[0]?.textContent;
const gameBtn = name => homeEl().querySelectorAll('.games button').find(b => b.textContent.includes(name));
const removeBtn = name => homeEl().querySelectorAll('button').find(b => b.ariaLabel === `Remove ${name}`);
const openDialogs = () => body.children.filter(c => c.tag === 'dialog' && c.open);
const confirmDialog = (d = openDialogs().at(-1)) => d.querySelectorAll('button').find(b => b.textContent !== 'Cancel').onclick();
const cancelDialog = (d = openDialogs().at(-1)) => d.querySelectorAll('button').find(b => b.textContent === 'Cancel').onclick();

const pending = [];
const defer = () => {
  let resolve, reject, done = false;
  const promise = new Promise((res, rej) => {
    resolve = v => { if (!done) { done = true; res(v); } };
    reject = e => { if (!done) { done = true; rej(e); } };
  });
  pending.push(() => resolve({ type: 'ok', presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }], config: structuredClone(backend.config), revision: backend.revision }));
  return { promise, resolve, reject };
};

afterEach(async () => {
  backend.handlers = {};
  for (const d of openDialogs()) cancelDialog(d);
  while (pending.length) pending.shift()();
  await settled();
  await tick();
});

beforeEach(async () => {
  await settled();
  for (const d of [...body.children]) if (d.tag === 'dialog') d.remove();
  document.getElementById('toasts').replaceChildren();
  backend.config = makeConfig();
  backend.revision = 1;
  backend.status = { profile: '' };
  backend.handlers = {};
  backend.requests.length = 0;
  revoked.length = 0;
  forget();
  document.hidden = false;
  dispatchEvent(new CustomEvent('away', { detail: false }));
  homeEl().hidden = true;
  await refresh();
  homeEl().hidden = false;
  homeEl().replaceChildren();
  // Establish a clean Desktop view so each test starts from a known selection and recovered load state.
  home.show();
  await tick();
  gameBtn('Desktop').onclick();
  await tick();
  document.getElementById('toasts').replaceChildren();
  backend.requests.length = 0;
  revoked.length = 0;
});

test('Home recovers on the next refresh after a failed preset list load and reports repeated failures only once', async () => {
  forget();
  homeEl().replaceChildren();
  let failuresLeft = 3;
  backend.handlers.presets = async () => {
    if (failuresLeft-- > 0) throw 'backend busy';
    return { presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] };
  };
  home.show();
  await tick();
  assert.equal(homeEl().children.length, 0, 'failed first load leaves page empty');
  assert.deepEqual(toasts(), ['Profiles not loaded'], 'first failure reports one error toast');

  // Two more failing refreshes must retry quietly without repeating the toast
  await refresh();
  await tick();
  await refresh();
  await tick();
  assert.deepEqual(toasts(), ['Profiles not loaded'], 'repeated preset failures must not spam toasts');

  // Next refresh succeeds and renders Home
  await refresh();
  await tick();
  assert.ok(homeEl().children.length > 0, 'Home must recover on next refresh after failure');
});

test('a late preset response from an earlier profile click or before leaving Home never overwrites the newer view', async () => {
  // Click Game A while its presets() call hangs, then click Game B which resolves immediately
  forget();
  let resolveA;
  let calls = 0;
  backend.handlers.presets = () => {
    calls++;
    if (calls === 1) return new Promise(r => { resolveA = r; });
    return Promise.resolve({ presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] });
  };

  gameBtn('Game A').onclick();
  gameBtn('Game B').onclick();
  await tick();
  assert.equal(panelTitle(), 'Game B');

  // Now Game A's stale presets() resolves late
  resolveA({ presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] });
  await tick();
  assert.equal(panelTitle(), 'Game B', 'stale draw must not overwrite Game B');

  // Start another draw and leave Home before presets() resolves
  forget();
  let resolveHidden;
  backend.handlers.presets = () => new Promise(r => { resolveHidden = r; });
  homeEl().replaceChildren();
  home.show();
  homeEl().hidden = true;
  resolveHidden({ presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] });
  await tick();
  assert.equal(homeEl().children.length, 0, 'hidden Home must not be redrawn by a late response');
});

test('a failed profile removal keeps the game selected, and a successful removal revokes its icon object URL', async () => {
  gameBtn('Game A').onclick();
  await tick();
  assert.equal(panelTitle(), 'Game A');

  // Fail the removal
  backend.handlers.set_config = async () => ({ type: 'error', message: 'disk full' });
  const failRun = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await failRun;
  await tick();
  assert.equal(panelTitle(), 'Game A', 'failed remove must keep Game A selected');
  assert.equal(revoked.length, 0);

  // Now succeed the removal
  delete backend.handlers.set_config;
  const okRun = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await okRun;
  await tick();
  assert.equal(panelTitle(), 'Desktop');
  assert.equal(revoked.length, 1, 'removed game icon object URL must be revoked');
});

const holdSave = () => {
  let apply, answer;
  backend.handlers.set_config = ({ config }) => {
    const d = defer();
    apply = () => { backend.config = structuredClone(config); backend.revision++; };
    answer = () => d.resolve({ type: 'ok' });
    return d.promise;
  };
  return { apply: () => apply(), answer: () => { apply(); answer(); } };
};

test('selecting Game B while Game A is being removed keeps Game B', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const asking = removeBtn('Game A').onclick();
  await tick();
  gameBtn('Game B').onclick();
  await tick();
  confirmDialog();
  await asking;
  await tick();
  assert.equal(panelTitle(), 'Game B');

  backend.config = makeConfig();
  await refresh();
  await tick();
  gameBtn('Game A').onclick();
  await tick();
  const release = holdSave();
  const saving = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await tick();
  gameBtn('Game B').onclick();
  await tick();
  homeEl().hidden = true;
  homeEl().hidden = false;
  home.show();
  await tick();
  release.answer();
  await saving;
  await tick();
  assert.equal(panelTitle(), 'Game B');
});

test('Remove asks about the profile on the panel while another profile is loading', async () => {
  gameBtn('Game A').onclick();
  await tick();
  forget();
  const waiting = defer();
  backend.handlers.presets = () => waiting.promise;
  gameBtn('Game B').onclick();
  const run = removeBtn('Game A').onclick();
  await tick();
  assert.equal(openDialogs()[0].querySelector('h2').textContent, 'Remove Game A?');
  confirmDialog();
  waiting.resolve({ presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] });
  delete backend.handlers.presets;
  await run;
  await tick();
  assert.deepEqual(backend.config.sound.profiles.games.map(g => g.exe), ['C:/games/b.exe']);
  assert.equal(panelTitle(), 'Game B');
});

test('a refresh after the save, before its answer, still keeps a newer choice', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const release = holdSave();
  const run = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await tick();
  gameBtn('Game B').onclick();
  await tick();
  release.apply();
  await refresh();
  await tick();
  assert.equal(panelTitle(), 'Game B');
  release.answer();
  await run;
  await tick();
  assert.equal(panelTitle(), 'Game B');
});

test('a rejected preset load is silent when Home is hidden or the draw is old', async () => {
  forget();
  const hidden = defer();
  backend.handlers.presets = () => hidden.promise;
  home.show();
  homeEl().hidden = true;
  hidden.reject('ipc closed');
  await tick();
  assert.deepEqual(toasts(), []);

  homeEl().hidden = false;
  delete backend.handlers.presets;
  home.show();
  await tick();
  forget();
  const stale = defer();
  let calls = 0;
  backend.handlers.presets = () => ++calls === 1 ? stale.promise : Promise.resolve({ presets: [{ id: 'p1', name: 'Flat', curve: [0, 0] }] });
  gameBtn('Game A').onclick();
  gameBtn('Game B').onclick();
  await tick();
  stale.reject('stale failure');
  await tick();
  assert.deepEqual(toasts(), []);

  forget();
  const back = defer();
  backend.handlers.presets = () => back.promise;
  gameBtn('Game A').onclick();
  gameBtn('Game B').onclick();
  back.reject('overtaken failure');
  await tick();
  assert.deepEqual(toasts(), []);
});

test('a preset load failure after a good removal is shown like any other draw and does not throw on focus', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const release = holdSave();
  const rem = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await tick();
  forget();
  backend.handlers.presets = async () => { throw 'presets offline'; };
  homeEl().replaceChildren();
  document.activeElement = document.body;
  release.answer();
  await rem;
  await tick();
  assert.deepEqual(toasts(), ['Profiles not loaded']);
  delete backend.handlers.presets;
  await refresh();
  await tick();
  assert.equal(panelTitle(), 'Desktop');

  backend.config = makeConfig();
  delete backend.handlers.set_config;
  await refresh();
  await tick();
  document.getElementById('toasts').replaceChildren();
  gameBtn('Game A').onclick();
  await tick();
  const again = holdSave();
  const hidden = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await tick();
  forget();
  backend.handlers.presets = async () => { throw 'presets offline'; };
  homeEl().hidden = true;
  homeEl().replaceChildren();
  document.activeElement = document.body;
  again.answer();
  await hidden;
  await tick();
  assert.deepEqual(toasts(), []);
});

const startAdd = async () => {
  const run = homeEl().querySelectorAll('.games button').find(b => b.className === 'add').onclick();
  await tick();
  openDialogs()[0].querySelectorAll('button').find(b => b.textContent.includes('Game C')).onclick();
  await tick();
  openDialogs()[0].querySelectorAll('button').find(b => b.textContent.includes('Flat')).onclick();
  await tick();
  return { run };
};

test('adding Game C keeps Game A after an A, B, A roundtrip during the save', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const save = holdSave();
  const { run } = await startAdd();
  gameBtn('Game B').onclick();
  await tick();
  gameBtn('Game A').onclick();
  await tick();
  save.answer();
  await run;
  await tick();
  assert.equal(panelTitle(), 'Game A');
});

test('a click on the already chosen profile during an add keeps that profile', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const save = holdSave();
  const { run } = await startAdd();
  gameBtn('Game A').onclick();
  await tick();
  save.answer();
  await run;
  await tick();
  assert.equal(panelTitle(), 'Game A');
});

test('a removal that finishes during an add still selects the new game', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const saves = [];
  backend.handlers.set_config = ({ config }) => {
    const d = defer();
    saves.push(() => { backend.config = structuredClone(config); backend.revision++; d.resolve({ type: 'ok' }); });
    return d.promise;
  };
  const rem = removeBtn('Game A').onclick();
  await tick();
  confirmDialog();
  await tick();
  const add = startAdd();
  await tick();
  saves.shift()();
  await rem;
  await tick();
  const { run } = await add;
  saves.shift()();
  await run;
  await tick();
  assert.equal(panelTitle(), 'Game C');
});

test('without a profile click, a successful add still selects the new game', async () => {
  gameBtn('Game A').onclick();
  await tick();
  const save = holdSave();
  const { run } = await startAdd();
  await refresh();
  await tick();
  homeEl().hidden = true;
  homeEl().hidden = false;
  home.show();
  await tick();
  save.answer();
  await run;
  await tick();
  assert.equal(panelTitle(), 'Game C');
});

test('a failed add keeps the current profile, and a hotkey field survives a removed profile', async () => {
  gameBtn('Game A').onclick();
  await tick();
  backend.handlers.set_config = async () => ({ type: 'error', message: 'cannot save' });
  const addFail = homeEl().querySelectorAll('.games button').find(b => b.className === 'add').onclick();
  await tick();
  openDialogs()[0].querySelectorAll('button').find(b => b.textContent.includes('Game C')).onclick();
  await tick();
  openDialogs()[0].querySelectorAll('button').find(b => b.textContent.includes('Flat')).onclick();
  await addFail;
  await tick();
  assert.equal(panelTitle(), 'Game A');

  delete backend.handlers.set_config;
  gameBtn('Game B').onclick();
  await tick();
  const keyField = homeEl().querySelectorAll('input').find(i => i.className === 'keys');
  backend.config.sound.profiles.games = backend.config.sound.profiles.games.filter(g => g.exe !== 'C:/games/b.exe');
  await refresh();
  await tick();
  assert.doesNotThrow(() => keyField.onblur());
});

test('an inherited page name such as constructor opens Audio at startup, in go, and after lost', async () => {
  assert.equal(startupPage, 'sonar');
  assert.equal(startupSonarHidden, false);
  let protoShown = false;
  try {
    Object.prototype.show = () => { protoShown = true; };
    app.go('constructor');
    assert.equal(localStorage.page, 'sonar');
    assert.equal(protoShown, false);
    localStorage.page = 'constructor';
    dispatchEvent(new CustomEvent('lost', { detail: false }));
    assert.equal(protoShown, false);
  } finally {
    delete Object.prototype.show;
  }
});

test('app.go falls back to sonar for an unknown page and does not stack overlapping interval refreshes', async () => {
  assert.doesNotThrow(() => app.go('unknown-page'));
  assert.equal(localStorage.page, 'sonar');
  assert.equal(document.getElementById('sonar').hidden, false);

  let releaseConfig;
  let configCalls = 0;
  backend.handlers.get_config = () => {
    configCalls++;
    const d = defer();
    releaseConfig = () => d.resolve({ config: structuredClone(backend.config), revision: backend.revision });
    return d.promise;
  };
  const tickInterval = intervals.find(x => x.ms === 2000).f;
  tickInterval();
  tickInterval();
  assert.equal(configCalls, 1);
  releaseConfig();
  await tick();
  tickInterval();
  assert.equal(configCalls, 2);
  releaseConfig();
  await tick();
});

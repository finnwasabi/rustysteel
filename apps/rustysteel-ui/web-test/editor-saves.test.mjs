import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';

// Minimal DOM & Tauri mock for real moments.js, editor.js, share.js, playback.js
class El {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.dataset = {};
    this.style = { setProperty() {}, removeProperty() {} };
    this.className = '';
    this.classList = {
      _s: new Set(),
      add(...a) { a.forEach(x => this._s.add(x)); },
      remove(...a) { a.forEach(x => this._s.delete(x)); },
      toggle(x, v) { if (v === undefined) this._s.has(x) ? this._s.delete(x) : this._s.add(x); else v ? this._s.add(x) : this._s.delete(x); },
      contains(x) { return this._s.has(x); },
    };
    this.isConnected = true;
    this.hidden = false;
    this.disabled = false;
    this.inert = false;
    this.paused = true;
    this.currentTime = 0;
    this.duration = 30;
    this.clientWidth = 800;
    this.clientHeight = 450;
    this.listeners = new Map();
    this.attributes = {};
  }
  get firstChild() { return this.children[0]; }
  get lastChild() { return this.children[this.children.length - 1]; }
  append(...all) {
    for (const c of all) {
      if (c instanceof El) { c.remove(); c.parent = this; }
      if (c !== undefined && c !== null && c !== false) this.children.push(c);
    }
  }
  prepend(...all) { const rest = this.children; this.children = []; this.append(...all); this.children.push(...rest); }
  appendChild(c) { this.append(c); return c; }
  after(...all) {
    if (!this.parent) return;
    const i = this.parent.children.indexOf(this);
    for (const c of all) if (c instanceof El) { c.remove(); c.parent = this.parent; }
    this.parent.children.splice(i + 1, 0, ...all);
  }
  before(...all) {
    if (!this.parent) return;
    const i = this.parent.children.indexOf(this);
    for (const c of all) if (c instanceof El) { c.remove(); c.parent = this.parent; }
    this.parent.children.splice(i, 0, ...all);
  }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this); this.parent = undefined; this.isConnected = false; }
  replaceChildren(...all) { for (const c of [...this.children]) if (c instanceof El) c.remove(); this.children = []; this.append(...all); }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
  closest(sel) { for (let e = this; e; e = e.parent) if (matchSel(e, sel)) return e; return null; }
  addEventListener(k, f) { if (!this.listeners.has(k)) this.listeners.set(k, new Set()); this.listeners.get(k).add(f); }
  removeEventListener(k, f) { this.listeners.get(k)?.delete(f); }
  removeAttribute(k) { delete this.attributes[k]; if (k === 'src') this.src = ''; }
  pause() { this.paused = true; this.onpause?.(); }
  play() { this.paused = false; this.onplay?.(); return Promise.resolve(); }
  load() {}
  focus() { document.activeElement = this; }
  matches() { return false; }
  requestVideoFrameCallback() { return 0; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 800, height: 450 }; }
  getContext() { return { clearRect() {}, fillRect() {}, drawImage() {}, measureText: () => ({ width: 40 }), strokeText() {}, fillText() {}, save() {}, restore() {}, scale() {}, translate() {}, beginPath() {}, roundRect() {}, fill() {}, stroke() {}, clip() {}, getImageData: () => ({ data: new Uint8Array(4) }) }; }
  querySelectorAll(sel) {
    const out = [];
    const walk = node => {
      for (const c of node.children) {
        if (!(c instanceof El)) continue;
        if (matchSel(c, sel)) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] ?? null; }
}
function matchSel(el, sel) {
  return sel.split(',').some(part => {
    const s = part.trim();
    if (s.startsWith('.')) return el.className.split(/\s+/).includes(s.slice(1)) || el.classList.contains(s.slice(1));
    if (s.startsWith('#')) return el.id === s.slice(1);
    if (s.startsWith('[')) {
      const m = s.match(/^\[data-id="(.+)"\]$/);
      if (m) return el.dataset.id === m[1];
      return false;
    }
    return el.tag === s;
  });
}

const body = new El('body'), main = new El('main'), ids = new Map();
const events = new EventTarget();
globalThis.document = Object.assign(new EventTarget(), {
  body,
  documentElement: new El('html'),
  activeElement: body,
  hidden: false,
  fonts: { load: () => Promise.resolve([]) },
  createElement: tag => new El(tag),
  getElementById(id) {
    if (id === 'viewer') return main.querySelector('#viewer');
    if (!ids.has(id)) { const e = new El('div'); e.id = id; ids.set(id, e); }
    return ids.get(id);
  },
  querySelector: sel => sel === 'main' ? main : body.querySelector(sel),
  querySelectorAll: () => [],
});
for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) globalThis[k] = events[k].bind(events);
globalThis.localStorage = {};
globalThis.ResizeObserver = class { observe() {} disconnect() {} };
globalThis.MutationObserver = class { observe() {} disconnect() {} };
globalThis.IntersectionObserver = class { observe() {} unobserve() {} disconnect() {} };
globalThis.requestAnimationFrame = () => 1;
globalThis.cancelAnimationFrame = () => {};
globalThis.fetch = async () => ({ ok: false, status: 404 });
globalThis.CustomEvent ??= class extends Event { constructor(n, o = {}) { super(n); this.detail = o.detail; } };

const timers = new Map();
let nextTimer = 0;
globalThis.setTimeout = (f, ms) => { const id = ++nextTimer; timers.set(id, { f, ms }); return id; };
globalThis.clearTimeout = id => { timers.delete(id); };
const flushTimers = () => { const list = [...timers.values()]; timers.clear(); for (const t of list) t.f(); };

const ctxLog = { closes: 0 };
globalThis.AudioContext = class {
  constructor() { this.state = 'running'; this.currentTime = 0; this.destination = {}; }
  resume() { return Promise.resolve(); }
  close() { ctxLog.closes++; return ctxLog.closes > 1 ? Promise.reject(new Error('already closed')) : Promise.resolve(); }
  getOutputTimestamp() { return { contextTime: 0, performanceTime: 0 }; }
};
globalThis.GainNode = class { constructor() { this.gain = { setTargetAtTime() {} }; } connect(n) { return n; } };
globalThis.WaveShaperNode = class { connect(n) { return n; } };

const mock = {
  invokes: [],
  toasts: [],
  dialogs: 0,
  menus: [],
  editHandler: null,
  tracksHandler: null,
  exportHandler: null,
};
globalThis.window = { __TAURI__: { core: { Channel: function () {}, invoke: async (cmd, args) => mock.invokes.push([cmd, args]) } } };

const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const stubMap = {
  './icons.js': 'export const icon = () => "";',
  './auto.js': 'export const rules = () => {};',
  './capture-controls.js': 'export const captureStatusButton = () => document.createElement("button"), refreshCapturePicker = () => {}, setRecordingEnabled = () => {};',
  './ui.js': `
    const M = globalThis.__MOCK__;
    export const $ = id => document.getElementById(id);
    export const make = (tag, { icon, data, css, ...props } = {}, ...children) => {
      const e = document.createElement(tag);
      Object.assign(e, props);
      Object.assign(e.dataset, data);
      e.append(...children.filter(c => c !== undefined && c !== null && c !== false));
      return e;
    };
    export const text = (cls, ...t) => make('span', { className: cls }, ...t);
    export const square = (name, label, onclick, cls = 'square') => make('button', { ariaLabel: label, title: label, onclick, className: cls });
    export const redraw = (box, ...c) => box.replaceChildren(...c);
    export const slider = o => { const s = make('input', { type: 'range', value: o.value }); s.set = v => { s.value = v; }; s.out = make('output'); return s; };
    export const choose = (l, o, v, cb) => make('select', { value: v, onchange: () => cb(v) });
    export const segments = (l, o, v, cb) => make('div', { className: 'segments' });
    export const search = () => make('input', { type: 'search' });
    export const toggle = () => make('input', { type: 'checkbox' });
    export const hotkey = () => make('input');
    export const keycaps = () => make('span');
    export const empty = () => make('div');
    export const popover = () => null;
    export const shutPopup = () => {};
    export const menu = (a, items) => { M.menus.push(items); };
    export const dialog = (cls, build) => { M.dialogs++; return Promise.resolve(); };
    export const question = async () => true;
    export const once = f => f;
    export const onRefresh = () => {};
    export const change = async () => true;
    export const ask = async () => ({});
    export const thrift = () => 1;
    export const readable = e => String(e);
    export const unseen = () => false;
    export const durable = w => w;
    export const state = { config: { capture: { clip_seconds: 60, height: 1080, fps: 60, bitrate_kbps: 20000, codec: 'h264', save_hotkey: '', auto: { enabled: false } } }, status: {} };
    export const toast = (title, detail, bad) => { M.toasts.push({ title, detail, bad: !!bad }); };
    export const fail = what => e => { M.toasts.push({ title: what, detail: String(e), bad: true }); };
    export const invoke = async (cmd, args) => {
      M.invokes.push([cmd, args]);
      if (cmd === 'edit_clip') return M.editHandler ? M.editHandler(args) : undefined;
      if (cmd === 'clip_tracks') return M.tracksHandler ? M.tracksHandler(args) : { width: 1920, height: 1080, seconds: 30, sounds: ['Game'] };
      if (cmd === 'clip_details') return { seconds: 30, height: 1080, fps: 60 };
      if (cmd === 'export_clip') return M.exportHandler ? M.exportHandler(args) : { id: 'made1', name: 'out.mp4', seconds: 10, bytes: 1000 };
      if (cmd === 'clips') return { folder: 'C:/clips', clips: [], free: 1e10, total: 1e11, memory: 2e9 };
      return {};
    };
  `,
};
globalThis.__MOCK__ = mock;

module.registerHooks({
  resolve(specifier, context, nextResolve) {
    if (WEB.test(context.parentURL ?? '') && specifier in stubMap) {
      return { url: `data:text/javascript,${encodeURIComponent(stubMap[specifier])}`, shortCircuit: true };
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    return nextLoad(url, WEB.test(url) ? { ...context, format: 'module' } : context);
  },
});

const moments = await import('../web/moments.js');
const editor = await import('../web/editor.js');
const share = await import('../web/share.js');
const { playback } = await import('../web/playback.js');

const tick = () => new Promise(r => setImmediate(r));

beforeEach(() => {
  mock.invokes.length = 0;
  mock.toasts.length = 0;
  mock.dialogs = 0;
  mock.menus.length = 0;
  mock.editHandler = null;
  mock.tracksHandler = null;
  mock.exportHandler = null;
  timers.clear();
  main.replaceChildren();
  document.getElementById('moments').inert = false;
  document.getElementById('gone').hidden = true;
  ctxLog.closes = 0;
});

test('concurrent clip edits run in order so an older save never overwrites a newer one', async () => {
  const c = { id: 'clip1', name: 'Game__2026-12-30__10-00-00', time: Date.now(), size: 1000, edit: {} };
  const gates = [];
  mock.editHandler = args => new Promise(resolve => gates.push({ args, resolve }));

  const p1 = moments.edit(c, { edit: { from: 2 } });
  const p2 = moments.edit(c, { edit: { from: 8 } });
  await tick();

  // Only the first edit should be in flight; the second waits so it cannot race or be overwritten.
  assert.equal(gates.length, 1);
  assert.equal(gates[0].args.what.edit.from, 2);
  gates[0].resolve();
  await p1;
  await tick();

  assert.equal(gates.length, 2);
  assert.equal(gates[1].args.what.edit.from, 8);
  gates[1].resolve();
  await p2;

  assert.equal(c.edit.from, 8);
});

test('saving a trim waits for an in-flight edit and retries after a failed save; failed description reverts', async () => {
  const c = { id: 'clip2', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', description: 'old note', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  assert.ok(viewer);

  // Trigger a trim via 'i' key at 5s
  const video = viewer.querySelector('video');
  video.currentTime = 5;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });

  // Fire debounce so edit_clip starts and stays in flight
  let resolveEdit;
  mock.editHandler = () => new Promise(r => { resolveEdit = r; });
  flushTimers();
  await tick();
  assert.ok(resolveEdit, 'debounced save should be in flight');

  // Click "Save trim" while edit_clip is still in flight
  const saveTrimBtn = viewer.querySelectorAll('button').find(b => b.children.includes('Save trim'));
  let exportedFrom;
  mock.exportHandler = args => { exportedFrom = args.job.parts[0].from; return { id: 'trim1', name: 'trim.mp4', seconds: 25, bytes: 500 }; };
  const clickDone = saveTrimBtn.onclick();
  await tick();
  // Export must NOT have started before the in-flight edit finished
  assert.equal(exportedFrom, undefined);
  mock.editHandler = null;
  resolveEdit();
  await clickDone;
  assert.equal(exportedFrom, 5);

  // Failed save on trim must be retried on next Save trim
  video.currentTime = 7;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });
  let attempts = 0;
  mock.editHandler = args => { if (args.id === c.id) { attempts++; if (attempts === 1) return Promise.reject('disk full'); } };
  flushTimers();
  await tick();
  assert.equal(attempts, 1);
  assert.equal(c.edit.from, 5); // failed save did not mutate c.edit

  exportedFrom = undefined;
  await saveTrimBtn.onclick();
  assert.equal(attempts, 2, 'flush must retry the failed save');
  assert.equal(exportedFrom, 7);

  // Failed description save must keep the user's text and retry when leaving
  const about = viewer.querySelector('textarea');
  about.value = 'long unsaved draft';
  let descAttempts = 0;
  mock.editHandler = args => {
    if ('description' in args.what) {
      descAttempts++;
      if (descAttempts === 1) return Promise.reject('disk full');
    }
  };
  await about.onchange();
  assert.equal(about.value, 'long unsaved draft', 'refused description save must keep the user text');
  viewer.leave();
  await tick();
  assert.equal(descAttempts, 2, 'leaving must retry the refused description save');
  assert.equal(c.description, 'long unsaved draft');
});

test('refused flush stops Save trim, Share and Export; late text answers do not overwrite newer typing', async () => {
  const c = { id: 'clip-refuse', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', title: '', tags: [], description: '', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');

  // Make a trim, refuse all edit_clip saves -> Save trim, Share, Export must all stop without running
  video.currentTime = 4;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });
  mock.editHandler = () => Promise.reject('read-only');
  let exported = 0;
  mock.exportHandler = () => { exported++; return { id: 'x', name: 'x.mp4', seconds: 10, bytes: 100 }; };

  const saveTrimBtn = viewer.querySelectorAll('button').find(b => b.children.includes('Save trim'));
  const shareBtn = viewer.querySelectorAll('button').find(b => b.children.includes('Share clip'));
  const moreBtn = viewer.querySelectorAll('button').find(b => b.ariaLabel === 'More');

  await saveTrimBtn.onclick();
  assert.equal(exported, 0, 'Save trim must stop when flush is refused');
  await shareBtn.onclick();
  assert.equal(mock.dialogs, 0, 'Share must stop when flush is refused');
  moreBtn.onclick();
  const exportItem = mock.menus.at(-1).find(item => item && item[0] === 'Export');
  await exportItem[2]();
  assert.equal(mock.dialogs, 0, 'Export must stop when flush is refused');

  // Late title / tags / description save answers must not overwrite what the user typed since then
  const inputs = viewer.querySelectorAll('input').filter(i => i.type === 'text');
  const titleInput = inputs[0], tagsInput = inputs[1], aboutInput = viewer.querySelector('textarea');
  let resolveTitle, resolveTags, resolveAbout;
  mock.editHandler = args => new Promise(r => {
    if ('title' in args.what) resolveTitle = r;
    else if ('tags' in args.what) resolveTags = r;
    else if ('description' in args.what) resolveAbout = r;
    else r();
  });

  titleInput.value = 'First title';
  const pTitle = titleInput.onchange();
  tagsInput.value = 'ace';
  const pTags = tagsInput.onchange();
  aboutInput.value = 'First desc';
  const pAbout = aboutInput.onchange();
  await tick();

  // User types newer text before the older saves return
  titleInput.value = 'Second title';
  tagsInput.value = 'ace, clutch';
  aboutInput.value = 'Second desc';

  resolveTitle();
  await pTitle;
  resolveTags();
  await pTags;
  resolveAbout();
  await pAbout;

  assert.equal(titleInput.value, 'Second title', 'late title answer must not overwrite newer typing');
  assert.equal(tagsInput.value, 'ace, clutch', 'late tags answer must not overwrite newer typing');
  assert.equal(aboutInput.value, 'Second desc', 'late description answer must not overwrite newer typing');

  mock.editHandler = null;
  viewer.leave();
});

test('leaving editor while disconnected keeps moments inert, undo-all after leaving still offers Bring them back, and refused undo keeps pending edits', async () => {
  const c = { id: 'clip3', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit: { from: 4 } };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');

  // Make a pending edit, then try Undo all edits when edit_clip is refused -> pending edit must still be saved on leave
  video.currentTime = 6;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });
  const moreBtn = viewer.querySelectorAll('button').find(b => b.ariaLabel === 'More');
  moreBtn.onclick();
  const undoRefused = mock.menus.at(-1).find(item => item && item[0] === 'Undo all edits');
  mock.editHandler = () => Promise.reject('busy');
  await undoRefused[2]();

  // Leaving now must still save the pending trim (from: 6)
  mock.editHandler = null;
  viewer.leave();
  await moments.saved();
  assert.equal(c.edit.from, 6, 'refused undo must not drop pending edits waiting to be saved');

  // Reopen clip, run Undo all edits, and leave while it is in flight
  await editor.play(c);
  const viewer2 = document.getElementById('viewer');
  const moreBtn2 = viewer2.querySelectorAll('button').find(b => b.ariaLabel === 'More');
  let resolveUndo;
  mock.editHandler = () => new Promise(r => { resolveUndo = r; });
  moreBtn2.onclick();
  const undoItem = mock.menus.at(-1).find(item => item && item[0] === 'Undo all edits');
  const undoDone = undoItem[2]();
  await tick();

  // Simulate lost connection and user leaving the editor before undo finishes
  document.getElementById('gone').hidden = false;
  viewer2.leave();
  assert.equal(document.getElementById('moments').inert, true, 'moments must stay inert while #gone is visible');

  mock.toasts.length = 0;
  resolveUndo();
  await undoDone;
  assert.equal(document.getElementById('viewer'), null, 'undo finishing after leave must not reopen the editor');
  assert.ok(mock.toasts.some(t => t.title === 'Edits undone'), 'undo finishing after leave must still offer Bring them back toast');
});

test('share and export refuse a deleted clip even when its duration was cached', async () => {
  const c = { id: 'clip-deleted', name: 'Game__2026-12-30__10-00-00', time: Date.now(), size: 1000, edit: {} };
  const d = await moments.details(c.id);
  assert.equal(d.seconds, 30);

  // Now the file is deleted externally
  mock.tracksHandler = () => Promise.reject('file not found');
  await share.share(c, d.seconds);
  await share.exportClip(c, d.seconds);

  assert.equal(mock.dialogs, 0, 'neither Share nor Export dialog should open for a missing file');
  assert.equal(mock.toasts.filter(t => t.bad).length, 2);
});

test('closing playback twice does not reject AudioContext.close', () => {
  const video = new El('video');
  const p = playback(video, 'http://clip.localhost/sound/c1', 1);
  p.close();
  p.close();
  flushTimers();
  assert.equal(ctxLog.closes, 1);
});

test('a change made while Save trim waits for the save exports once with the newest edit', async () => {
  const c = { id: 'clip-mid', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');

  // Trim at 4s and click Save trim; first edit_clip pauses in flight
  video.currentTime = 4;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });
  let resolveFirst;
  const savedFroms = [];
  let exports = 0, exportedFrom;
  mock.editHandler = args => {
    if (args.id !== c.id) return;
    savedFroms.push(args.what.edit.from);
    if (savedFroms.length === 1) return new Promise(r => { resolveFirst = r; });
  };
  mock.exportHandler = args => {
    exports++;
    exportedFrom = args.job.parts[0].from;
    return { id: 'trim-mid', name: 'trim.mp4', seconds: 22, bytes: 500 };
  };

  const saveTrimBtn = viewer.querySelectorAll('button').find(b => b.children.includes('Save trim'));
  const clickDone = saveTrimBtn.onclick();
  await tick();
  assert.ok(resolveFirst, 'first save should be in flight');

  // User changes the trim to 8s while Save trim is waiting for the first save
  video.currentTime = 8;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });

  resolveFirst();
  await clickDone;

  assert.deepEqual(savedFroms, [4, 8], 'both edits must be saved in order before export');
  assert.equal(exports, 1, 'trim must be exported exactly once');
  assert.equal(exportedFrom, 8, 'export must use the newest edit');
  viewer.leave();
});

test('leaving right after refused title, tags, description and edit queues all four before moments.saved ends', async () => {
  const c = { id: 'clip-all4', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', title: '', tags: [], description: '', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');
  const inputs = viewer.querySelectorAll('input').filter(i => i.type === 'text');
  const titleInput = inputs[0], tagsInput = inputs[1], aboutInput = viewer.querySelector('textarea');

  // Refuse all four saves first
  mock.editHandler = () => Promise.reject('disk full');
  video.currentTime = 5;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });
  flushTimers();
  titleInput.value = 'New title';
  tagsInput.value = 'clutch';
  aboutInput.value = 'Great play';
  await Promise.all([titleInput.onchange(), tagsInput.onchange(), aboutInput.onchange(), moments.saved()]);

  // Now allow saves (async IPC), leave immediately (synchronous), and await moments.saved()
  const sent = [];
  mock.editHandler = args => new Promise(r => setImmediate(() => { sent.push(Object.keys(args.what)[0]); r(); }));
  viewer.leave();
  await moments.saved();

  assert.deepEqual(sent.sort(), ['description', 'edit', 'tags', 'title'], 'all four refused fields must be handed over on leave');
  assert.equal(c.edit.from, 5);
  assert.equal(c.title, 'New title');
  assert.deepEqual(c.tags, ['clutch']);
  assert.equal(c.description, 'Great play');
});

test('a save refused on the second round stops the action with one message and keeps the pending change', async () => {
  const c = { id: 'clip-r2', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');

  video.currentTime = 3;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });

  let resolveFirst, round = 0, exports = 0;
  mock.editHandler = args => {
    if (args.id !== c.id) return;
    round++;
    if (round === 1) return new Promise(r => { resolveFirst = r; });
    if (round === 2) return Promise.reject('read-only');
  };
  mock.exportHandler = () => { exports++; return { id: 'trim-r2', name: 'trim.mp4', seconds: 20, bytes: 500 }; };

  const saveTrimBtn = viewer.querySelectorAll('button').find(b => b.children.includes('Save trim'));
  const clickDone = saveTrimBtn.onclick();
  await tick();

  // Change trim to 9s during round 1; round 2 will be refused
  video.currentTime = 9;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });
  resolveFirst();
  await clickDone;

  assert.equal(exports, 0, 'action must stop when second-round save is refused');
  assert.equal(mock.toasts.filter(t => t.bad).length, 1, 'exactly one error message must be shown');
  assert.equal(c.edit.from, 3, 'refused second round must not overwrite c.edit');

  // Next flush (on leave) retries and saves the pending 9s edit
  mock.editHandler = null;
  viewer.leave();
  await moments.saved();
  assert.equal(c.edit.from, 9, 'pending second-round edit must be kept and saved on next flush');
});

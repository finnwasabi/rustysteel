import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './editor-saves-hooks.mjs';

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
  clipsHandler: null,
  dialogHandler: null,
  preparedHandler: null,
  dragHandler: null,
  deleteHandler: null,
};
globalThis.window = { __TAURI__: { core: { Channel: function () {}, invoke: async (cmd, args) => mock.invokes.push([cmd, args]) } } };

globalThis.__MOCK__ = mock;

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./editor-saves-hooks.mjs', import.meta.url);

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
  mock.clipsHandler = null;
  mock.dialogHandler = mock.preparedHandler = mock.dragHandler = mock.deleteHandler = null;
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

  // One write at a time, and it takes what is wanted last, so an older value is never written after a newer one.
  assert.equal(gates.length, 1);
  assert.equal(gates[0].args.what.edit.from, 8);
  gates[0].resolve();
  assert.deepEqual([await p1, await p2], [true, true]);
  assert.equal(gates.length, 1, 'nothing is left to write');
  assert.equal(c.edit.from, 8);
});

test('saving a trim waits for an in-flight edit and retries after a failed save; failed description reverts', async () => {
  const c = { id: 'clip2', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', description: 'old note', edit: {} };
  moments.library.clips = [c];
  // The list has what the library has.
  mock.clipsHandler = () => listOf(...moments.library.clips)();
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
  const gates = [];
  mock.editHandler = () => new Promise(r => gates.push(r));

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

  for (let i = 0; i < 10; i++) { gates.shift()?.(); await tick(); }
  await Promise.all([pTitle, pTags, pAbout]);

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
  mock.editHandler = args => new Promise(r => setImmediate(() => { sent.push(Object.keys(args.what).sort()); r(); }));
  viewer.leave();
  await moments.saved();

  assert.deepEqual(sent, [['description', 'edit', 'tags', 'title']], 'all four refused fields must be handed over on leave, in one write');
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

test('leaving while Save trim waits for a succeeding save still makes the trim once', async () => {
  const c = { id: 'clip-leave-trim', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');

  video.currentTime = 6;
  viewer.onkeydown({ key: 'i', target: viewer, preventDefault() {} });

  let resolveSave, exports = 0, exportedFrom;
  mock.editHandler = args => {
    if (args.id !== c.id) return;
    return new Promise(r => { resolveSave = r; });
  };
  mock.exportHandler = args => {
    exports++;
    exportedFrom = args.job.parts[0].from;
    return { id: 'trim-leave', name: 'trim.mp4', seconds: 24, bytes: 500 };
  };

  const saveTrimBtn = viewer.querySelectorAll('button').find(b => b.children.includes('Save trim'));
  const clickDone = saveTrimBtn.onclick();
  await tick();
  assert.ok(resolveSave, 'save should be in flight');

  // User closes/leaves the editor while Save trim is waiting for the save
  viewer.leave();
  resolveSave();
  await clickDone;

  assert.equal(exports, 1, 'trim must still be made once when the in-flight save succeeds after leave');
  assert.equal(exportedFrom, 6);
});

// Each write waits until the test answers it, in the order the test wants.
const writes = [];
const gate = () => {
  writes.length = 0;
  mock.editHandler = args => new Promise((ok, no) => {
    const w = { ...args, done: false };
    w.ok = () => { w.done = true; ok(); };
    w.no = () => { w.done = true; no(new Error('disk full')); };
    writes.push(w);
  });
};
const settle = async () => { for (let i = 0; i < 6; i++) await tick(); };
const answerAll = async () => { for (let i = 0; i < 30; i++) { writes.find(w => !w.done)?.ok(); await tick(); } };
const fresh = id => ({ id, name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', title: '', tags: [], description: '', edit: {} });
const open = async c => {
  await editor.play(c);
  const v = document.getElementById('viewer'), video = v.querySelector('video'), button = label => v.querySelectorAll('button').find(b => b.ariaLabel === label || b.children.includes(label));
  return {
    v, button,
    trim: (side, t) => { video.currentTime = t; v.onkeydown({ key: side === 'from' ? 'i' : 'o', target: v, preventDefault() {}, stopPropagation() {} }); },
    // Where the trim starts, as this editor has it
    start: () => { button('Go to start').onclick(); return video.currentTime; },
    menu: item => { mock.menus.length = 0; button('More').onclick(); return mock.menus.at(-1).find(x => x && x[0] === item)[2](); },
  };
};
const near = (a, b) => Math.abs(a - b) < 1e-3;

test('trim start 5, leave while its save runs, reopen and set the end: the second write keeps the start', async () => {
  const c = fresh('d-reopen');
  moments.library.clips = [c];
  gate();
  let o = await open(c);
  o.trim('from', 5);
  o.v.leave();
  await tick();
  assert.equal(writes.length, 1);
  o = await open(c);
  assert.equal(o.start(), 5, 'it shows the start that is still being saved');
  o.trim('to', 12);
  flushTimers();
  writes[0].ok();
  await settle();
  assert.equal(writes.length, 2);
  assert.equal(writes[1].what.edit.from, 5);
  assert.ok(near(writes[1].what.edit.to, 12 + 1 / 60));
  await answerAll();
  o.v.leave();
  await answerAll();
  assert.equal(writes.length, 2);
});

test('an older write is refused and the Undo after it saved: leaving does not write the old trim again', async () => {
  const c = fresh('d-undo');
  moments.library.clips = [c];
  gate();
  const o = await open(c);
  o.trim('from', 6);
  flushTimers();
  await tick();
  const undone = o.menu('Undo all edits');
  await tick();
  writes[0].no();
  await settle();
  assert.equal(writes.length, 2);
  assert.deepEqual(writes[1].what.edit, {});
  writes[1].ok();
  await undone;
  await settle();
  document.getElementById('viewer').leave();
  await answerAll();
  await moments.saved();
  assert.equal(writes.length, 2, 'no third write');
  assert.deepEqual(c.edit, {});
});

test('leave and reopen after a refused save: the trim is shown again and saved when the clip is left', async () => {
  const c = fresh('d-refused');
  moments.library.clips = [c];
  gate();
  let o = await open(c);
  o.trim('from', 5);
  o.v.leave();
  await tick();
  writes[0].no();
  await settle();
  o = await open(c);
  assert.equal(o.start(), 5);
  o.v.leave();
  await settle();
  assert.equal(writes.length, 2);
  assert.equal(writes[1].what.edit.from, 5);
  await answerAll();
  assert.equal(c.edit.from, 5);
});

test('two clips edited in turn each keep their own change when the first save is refused', async () => {
  const a = fresh('d-turn-a'), b = fresh('d-turn-b');
  moments.library.clips = [a, b];
  gate();
  let o = await open(a);
  o.trim('from', 5);
  o.v.leave();
  o = await open(b);
  o.trim('from', 3);
  o.v.leave();
  await tick();
  writes[0].no();
  await settle();
  assert.deepEqual([writes[1].id, writes[1].what.edit.from, Object.keys(writes[1].what)], ['d-turn-b', 3, ['edit']]);
  await answerAll();
  o = await open(a);
  assert.equal(o.start(), 5);
  o.v.leave();
  await answerAll();
  assert.deepEqual([a.edit.from, b.edit.from], [5, 3]);
});

test('a refused title is saved with the next trim, and a refused trim with the next title', async () => {
  const c = fresh('d-order');
  moments.library.clips = [c];
  gate();
  const o = await open(c), title = o.v.querySelectorAll('input').find(i => i.ariaLabel === 'Title');
  title.value = 'Ace';
  title.onchange();
  o.trim('from', 4);
  flushTimers();
  await tick();
  writes[0].no();
  await settle();
  assert.deepEqual(Object.keys(writes[1].what).sort(), ['edit', 'title']);
  writes[1].ok();
  await settle();
  assert.deepEqual([c.title, c.edit.from], ['Ace', 4]);

  o.trim('from', 6);
  flushTimers();
  title.value = 'Clutch';
  title.onchange();
  await tick();
  writes[2].no();
  await settle();
  assert.deepEqual(Object.keys(writes[3].what).sort(), ['edit', 'title']);
  writes[3].ok();
  await settle();
  assert.deepEqual([c.title, c.edit.from], ['Clutch', 6]);
  o.v.leave();
  await answerAll();
  assert.equal(writes.length, 4);
});

test('a refused Undo keeps the edits, also in an editor opened meanwhile, and saves them later', async () => {
  const c = fresh('d-undo-refused');
  moments.library.clips = [c];
  gate();
  let o = await open(c);
  o.trim('from', 6);
  const undone = o.menu('Undo all edits');
  await tick();
  o.v.leave();
  o = await open(c);
  assert.equal(o.start(), 0, 'while the Undo runs, it is what is wanted');
  writes[0].no();
  await undone;
  await settle();
  const now = document.getElementById('viewer');
  assert.equal(now.clip, c);
  now.querySelectorAll('button').find(b => b.ariaLabel === 'Go to start').onclick();
  assert.equal(now.querySelector('video').currentTime, 6, 'the edits are shown again');
  now.leave();
  await answerAll();
  assert.equal(c.edit.from, 6);
});

test('a clip deleted with a waiting change and a save on its way is not written again', async () => {
  const c = fresh('d-deleted');
  moments.library.clips = [c];
  gate();
  const o = await open(c);
  o.trim('from', 5);
  flushTimers();
  await tick();
  o.trim('from', 7);
  await o.menu('Delete');
  writes[0].no();
  await settle();
  assert.equal(writes.length, 1, 'the waiting change is not written for a deleted clip');
  await moments.saved();
  assert.equal(writes.length, 1, 'and the refused one is not tried again');
  document.getElementById('viewer')?.leave();
});

test('closing the window saves a waiting change and tries a refused one once more', async () => {
  const a = fresh('d-close-a'), b = fresh('d-close-b');
  moments.library.clips = [a, b];
  gate();
  let o = await open(a);
  o.trim('from', 5);
  o.v.leave();
  await tick();
  writes[0].no();
  await settle();
  o = await open(b);
  o.trim('from', 3);
  // As the window does when it closes
  document.getElementById('viewer').leave();
  const done = moments.saved();
  await answerAll();
  await done;
  assert.deepEqual([a.edit.from, b.edit.from], [5, 3]);
});

test('Save trim makes the file once when its texts and settings cannot be written, and offers to write only them again', async () => {
  const c = fresh('d-trim');
  c.edit = { from: 2 };
  c.title = 'Ace';
  moments.library.clips = [c];
  mock.clipsHandler = listOf(c, { id: 'trim-made', name: 'trim', path: 'C:/clips/trim.mp4', time: c.time });
  const notes = [];
  mock.editHandler = args => { if (args.id === 'trim-made') { notes.push(args.what); if (notes.length === 1) return Promise.reject(new Error('disk full')); } };
  let files = 0;
  mock.exportHandler = () => { files++; return { id: 'trim-made', name: 'trim.mp4', seconds: 20, bytes: 500 }; };
  const o = await open(c);
  mock.invokes.length = 0;
  await o.button('Save trim').onclick();
  const partly = mock.toasts.find(t => t.title === 'The trim is saved, but not its texts and settings');
  assert.ok(partly?.bad && partly.action, 'it says what was not written, and offers to try again');
  assert.ok(!mock.toasts.some(t => t.title === 'Trim saved'));
  assert.ok(mock.invokes.some(([cmd]) => cmd === 'clips'), 'the list is asked again, so the new clip appears');
  await partly.action[1]();
  assert.equal(files, 1, 'no second file');
  assert.equal(notes.length, 2);
  assert.equal(notes[1].title, 'Ace, trimmed');
  assert.ok(mock.toasts.some(t => t.title === 'Trim saved'));
  o.v.leave();
});

test('a clip the player can play but whose details cannot be read is shared as a file, and export says why not', async () => {
  const c = fresh('d-imported');
  moments.library.clips = [c];
  mock.clipsHandler = () => ({ folder: 'C:/clips', clips: [{ id: c.id, name: c.name, path: c.path, time: c.time, size: 1 }], free: 1e10, total: 1e11, memory: 2e9 });
  mock.tracksHandler = () => Promise.reject('unknown format');
  await share.share(c, 12);
  assert.equal(mock.dialogs, 1, 'the file itself can be shared');
  await share.exportClip(c, 12);
  assert.equal(mock.dialogs, 1);
  assert.ok(mock.toasts.some(t => t.title === 'This clip cannot be exported'));
  await share.share(c, 0);
  assert.equal(mock.dialogs, 1, 'not when the player cannot play it either');
  assert.ok(mock.toasts.some(t => t.title === 'This clip cannot be read'));
});

// A share is one more line in the list of shares, not a value that takes the place of the older one.
const sites = c => (c.shared || []).map(s => s.site);
test('two shares made while a save runs are both written, once each and in order', async () => {
  const c = fresh('d-share-busy');
  moments.library.clips = [c];
  gate();
  const busy = moments.edit(c, { starred: true });
  await tick();
  const a = moments.edit(c, { shared: 'a' }), b = moments.edit(c, { shared: 'b' });
  assert.deepEqual(sites(moments.wanted(c)), ['a', 'b'], 'while they wait they are shown as shares');
  await answerAll();
  assert.deepEqual([await busy, await a, await b], [true, true, true]);
  assert.deepEqual(writes.map(w => w.what.shared), [undefined, 'a', 'b']);
  assert.deepEqual(sites(c), ['a', 'b']);
});

test('a refused share is written again before the next one, and neither twice', async () => {
  const c = fresh('d-share-refused');
  moments.library.clips = [c];
  gate();
  const a = moments.edit(c, { shared: 'a' });
  await tick();
  writes[0].no();
  assert.equal(await a, false);
  assert.deepEqual(sites(moments.wanted(c)), ['a'], 'the refused share still waits');
  const b = moments.edit(c, { shared: 'b' });
  await answerAll();
  assert.equal(await b, true);
  assert.deepEqual(writes.map(w => w.what.shared), ['a', 'a', 'b']);
  assert.deepEqual(sites(c), ['a', 'b']);
  assert.equal(await moments.settle(c), true, 'nothing is left to write');
  assert.equal(writes.length, 3);
});

// A refused Undo puts the old edits back only where no newer change came after it.
const undoThenNewer = async (c, queued) => {
  moments.library.clips = [c];
  gate();
  let o = await open(c);
  o.trim('from', 6);
  o.v.leave();
  await tick();
  writes[0].ok();
  await settle();
  o = await open(c);
  const undo = o.menu('Undo all edits');
  await tick();
  assert.deepEqual(writes[1].what, { edit: {} });
  o.v.leave();
  o = await open(c);
  o.trim('from', 9);
  if (queued) flushTimers();
  const viewer = document.getElementById('viewer');
  await tick();
  writes[1].no();
  await undo;
  await settle();
  return { o, viewer };
};
test('a refused Undo does not put the old trim over a newer one that is already on its way', async () => {
  const c = fresh('d-undo-queued');
  const { o } = await undoThenNewer(c, true);
  await answerAll();
  assert.ok(!writes.slice(2).some(w => near(w.what.edit?.from ?? 0, 6)), 'the old trim is not written again');
  assert.ok(near(c.edit.from, 9));
  assert.ok(near(o.start(), 9));
  o.v.leave();
});
test('a refused Undo does not put the old trim over a newer one that waits for its moment', async () => {
  const c = fresh('d-undo-waiting');
  const { o, viewer } = await undoThenNewer(c, false);
  assert.equal(document.getElementById('viewer'), viewer, 'the editor with the newer trim stays as it is');
  assert.ok(near(moments.wanted(c).edit.from, 9));
  o.v.leave();
  await answerAll();
  assert.ok(!writes.slice(2).some(w => near(w.what.edit?.from ?? 0, 6)), 'the old trim is not written again');
  assert.ok(near(c.edit.from, 9));
});

// A draft is for one recording. The list may miss a clip for a moment, and a new file may take its place.
const listOf = (...clips) => () => ({ folder: 'C:/clips', clips: clips.map(({ id, name, path, time, title, edit }) => ({ id, name, path, time, title, edit, size: 1 })), free: 1e10, total: 1e11, memory: 2e9 });
test('a refused title is not given to a new recording that takes the place of its clip', async () => {
  const c = fresh('d-replaced');
  moments.library.clips = [c];
  gate();
  const sent = moments.edit(c, { title: 'Old title' });
  await tick();
  writes[0].no();
  await sent;
  mock.clipsHandler = listOf();
  await moments.load();
  mock.clipsHandler = listOf({ ...c, time: c.time + 60000 });
  await moments.load();
  const now = moments.library.clips.find(x => x.id === c.id);
  assert.notEqual(moments.wanted(now).title, 'Old title');
  await moments.saved();
  await answerAll();
  assert.equal(writes.length, 1, 'the old title is not written to the new file');
});
test('a refused title waits while the list misses its clip or fails, and is written with the next save once the clip is back', async () => {
  const c = fresh('d-missed');
  moments.library.clips = [c];
  gate();
  const sent = moments.edit(c, { title: 'Kept' });
  await tick();
  writes[0].no();
  await sent;
  mock.clipsHandler = () => Promise.reject('busy');
  await moments.load().catch(() => {});
  mock.clipsHandler = listOf();
  await moments.load();
  const closing = moments.saved();
  await settle();
  assert.equal(writes.length, 1, 'nothing is written for a clip that is not in the list');
  await closing;
  mock.clipsHandler = listOf(c);
  await moments.load();
  const again = moments.saved();
  await answerAll();
  await again;
  assert.equal(writes.length, 2);
  assert.equal(writes[1].what.title, 'Kept');
  assert.equal(moments.library.clips.find(x => x.id === c.id).title, 'Kept');
});

// What waits is saved before Share or Export opens, also from the list.
test('Share and Export from the list save a waiting trim first, and do not open when it is refused', async () => {
  const c = fresh('d-list-share');
  c.edit = { from: 2 };
  moments.library.clips = [c];
  gate();
  const sent = moments.edit(c, { edit: { from: 5 } });
  await tick();
  writes[0].no();
  await sent;
  const shared = share.share(c, 30);
  await tick();
  assert.equal(mock.dialogs, 0, 'not with the old trim');
  assert.equal(writes.length, 2);
  writes[1].no();
  await shared;
  assert.equal(mock.dialogs, 0, 'not when the trim cannot be saved');
  const exported = share.exportClip(c, 30);
  await tick();
  writes[2].ok();
  await exported;
  assert.equal(mock.dialogs, 1);
  assert.equal(c.edit.from, 5);
});

// Save trim: trying the texts and settings again does not put back what was changed since.
test('Try again after Save trim writes only what was not changed since', async () => {
  const c = fresh('d-trim-again');
  c.edit = { from: 2 };
  c.title = 'Ace';
  moments.library.clips = [c];
  const made = { ...fresh('trim-new'), name: 'trim' };
  mock.clipsHandler = listOf(c, made);
  const notes = [];
  mock.editHandler = args => { if (args.id === made.id) { notes.push(args.what); if (notes.length === 1) return Promise.reject(new Error('disk full')); } };
  mock.exportHandler = () => ({ id: made.id, name: made.name, seconds: 20, bytes: 500 });
  const o = await open(c);
  await o.button('Save trim').onclick();
  const partly = mock.toasts.find(t => t.title === 'The trim is saved, but not its texts and settings');
  const clip = moments.library.clips.find(x => x.id === made.id);
  await moments.edit(clip, { title: 'New title' });
  await partly.action[1]();
  assert.ok(!notes.slice(1).some(w => w.title === 'Ace, trimmed'), 'the old title is not put back');
  assert.equal(clip.title, 'New title');
  assert.deepEqual(notes.map(w => w.title), ['Ace, trimmed', 'New title'], 'the rename writes what still waited, and nothing is left to try again');
  o.v.leave();
});

// A draft goes once all of it is saved, so a long session does not keep a note for every clip it touched.
test('drafts go once saved: many clips saved, loaded and left, and removed or replaced ones', async () => {
  const v8 = await import('node:v8'), vm = await import('node:vm');
  v8.setFlagsFromString('--expose-gc');
  const gc = vm.runInNewContext('gc');
  const refs = [];
  await (async () => {
    for (let round = 0; round < 3; round++) {
      const batch = Array.from({ length: 100 }, (_, i) => fresh(`d-many-${round}-${i}`));
      mock.clipsHandler = listOf(...batch);
      await moments.load();
      refs.push(...moments.library.clips.map(c => new WeakRef(c)));
      for (const [i, c] of moments.library.clips.entries()) await moments.edit(c, { title: `t${i}`, starred: true });
      batch.length = 0;
      mock.clipsHandler = listOf();
      await moments.load();
    }
    for (let i = 0; i < 3; i++) {
      const c = fresh(`d-left-${i}`);
      refs.push(new WeakRef(c));
      moments.library.clips = [c];
      const o = await open(c);
      o.trim('from', 3);
      o.v.leave();
      await moments.saved();
    }
    // Refused, then the clip is removed; and refused, then another file takes its place.
    const gone = fresh('d-many-gone'), replaced = fresh('d-many-replaced');
    refs.push(new WeakRef(gone), new WeakRef(replaced));
    moments.library.clips = [gone, replaced];
    mock.editHandler = () => Promise.reject('disk full');
    await moments.edit(gone, { title: 'x' });
    await moments.edit(replaced, { title: 'y' });
    mock.editHandler = null;
    moments.forget(gone);
    mock.clipsHandler = listOf({ ...replaced, time: replaced.time + 60000 });
    await moments.load();
  })();
  mock.clipsHandler = listOf();
  await moments.load();
  main.replaceChildren();
  document.activeElement = undefined;
  timers.clear();
  mock.toasts.length = 0;
  mock.menus.length = 0;
  mock.invokes.length = 0;
  for (let i = 0; i < 4; i++) { await tick(); gc(); }
  assert.deepEqual(refs.map(r => r.deref()?.id).filter(Boolean), [], 'no clip is kept by a draft');
});

// Save trim: the new file is ours, so its texts are written also when the list does not know it yet.
const trimOf = async (first, lists) => {
  first.edit = { from: 2 };
  first.title = 'Ace';
  // The app has a list from before.
  mock.clipsHandler = listOf(first);
  await moments.load();
  const c = moments.library.clips.find(x => x.id === first.id);
  const made = { id: `${c.id}-t`, name: 'trim', path: 'C:/clips/trim.mp4', time: c.time + 5000 };
  const notes = [];
  mock.exportHandler = () => ({ id: made.id, name: made.name, seconds: 20, bytes: 500 });
  const o = await open(c);
  // The list after the file was made
  mock.clipsHandler = lists(made);
  return { o, made, notes };
};
const said = title => mock.toasts.filter(t => t.title === title).length;
test('Save trim writes the texts of the new file when the list fails once', async () => {
  const c = fresh('d-trim-nolist');
  const { o, made, notes } = await trimOf(c, () => () => Promise.reject('busy'));
  mock.editHandler = args => { if (args.id === made.id) notes.push(args.what); };
  await o.button('Save trim').onclick();
  assert.deepEqual(notes.map(w => w.title), ['Ace, trimmed'], 'written without a list');
  assert.equal(said('Trim saved'), 1);
  o.v.leave();
});
test('Save trim keeps refused texts while the list misses the new file, a rename wins, and Try again says the truth', async () => {
  const c = fresh('d-trim-late');
  const { o, made, notes } = await trimOf(c, () => listOf(c));
  let refuse = true;
  mock.editHandler = args => { if (args.id === made.id) { notes.push({ ...args.what, refused: refuse }); if (refuse) return Promise.reject(new Error('disk full')); } };
  await o.button('Save trim').onclick();
  assert.deepEqual(notes.map(w => w.title), ['Ace, trimmed'], 'tried once, also without the file in the list');
  assert.equal(said('Trim saved'), 0);
  const partly = mock.toasts.find(t => t.title === 'The trim is saved, but not its texts and settings');
  assert.ok(partly?.action);
  // Now the list has the new file, with its time: what waits for it is kept.
  mock.clipsHandler = listOf(c, made);
  await moments.load();
  const clip = moments.library.clips.find(x => x.id === made.id);
  assert.equal(moments.wanted(clip).title, 'Ace, trimmed', 'not dropped when the file is seen');
  refuse = false;
  await moments.edit(clip, { title: 'New title' });
  assert.equal(notes.at(-1).title, 'New title');
  await partly.action[1]();
  assert.ok(!notes.slice(1).some(w => w.title === 'Ace, trimmed'), 'the rename wins');
  assert.equal(clip.title, 'New title');
  assert.equal(said('Trim saved'), 1, 'said once, after the texts were written');
  o.v.leave();
});
test('Try again after Save trim does not say Trim saved when nothing of it was written', async () => {
  const c = fresh('d-trim-never');
  const { o, made, notes } = await trimOf(c, made => listOf(c));
  mock.editHandler = args => { if (args.id === made.id) { notes.push(args.what); return Promise.reject(new Error('disk full')); } };
  await o.button('Save trim').onclick();
  mock.clipsHandler = listOf(c, made);
  await moments.load();
  const partly = mock.toasts.find(t => t.title === 'The trim is saved, but not its texts and settings');
  await partly.action[1]();
  assert.equal(said('Trim saved'), 0, 'not said while nothing was written');
  assert.equal(notes.length, 2);
  assert.equal(notes[1].title, 'Ace, trimmed');
  o.v.leave();
});

// What is held back for a clip that is not in the list is said once.
test('Save trim, Share and Export say once that the clip is gone when it is not in the list', async () => {
  const c = fresh('d-held');
  moments.library.clips = [c];
  mock.clipsHandler = listOf(c);
  await moments.load();
  const clip = moments.library.clips.find(x => x.id === c.id);
  gate();
  const o = await open(clip);
  o.trim('from', 4);
  mock.clipsHandler = listOf();
  await moments.load();
  let files = 0;
  mock.exportHandler = () => { files++; return { id: 'x', name: 'x', seconds: 1, bytes: 1 }; };
  await o.button('Save trim').onclick();
  assert.equal(said('This clip is gone'), 1, 'Save trim says it, once');
  assert.equal(files, 0);
  await share.share(clip, 30);
  await share.exportClip(clip, 30);
  assert.equal(said('This clip is gone'), 3, 'Share and Export from the list say it too');
  assert.equal(mock.dialogs, 0);
  assert.equal(writes.length, 0, 'nothing is written');
  o.v.leave();
});

// A clip is one recording: its ID with its file time. A new file with the same ID is another one, and gets nothing of the old.
const replacement = c => ({ ...c, time: c.time + 60000, title: '', edit: undefined });
const listed = async c => { mock.clipsHandler = listOf(c); await moments.load(); return moments.library.clips.find(x => x.id === c.id); };
test('an editor open on a clip whose file was replaced writes nothing to the new recording', async () => {
  const first = fresh('r-viewer');
  const c = await listed(first);
  gate();
  const o = await open(c);
  o.trim('from', 6);
  flushTimers();
  await answerAll();
  assert.equal(writes.length, 1);
  assert.equal(writes[0].what.edit.from, 6);
  const now = await listed(replacement(first));
  assert.notEqual(now, c, 'the new recording is another object');
  assert.equal(c.time, first.time, 'the old object keeps its recording');
  assert.equal(said('This clip is gone'), 1, 'the open editor says it');
  assert.equal(document.getElementById('viewer'), null, 'and closes');
  // Whatever the old editor still does
  o.trim('to', 9);
  flushTimers();
  await answerAll();
  assert.equal(writes.length, 1, 'nothing is written to the new recording');
  assert.equal(moments.wanted(now).edit, undefined);
});
test('Try again after Save trim says the clip is gone when a new file took the place of the trim', async () => {
  for (const late of [false, true]) {
    mock.toasts.length = 0;
    const c = fresh(`r-trim-${late}`);
    // With `late` the list has the new file only after the first try, and then its time is taken.
    const { o, made, notes } = await trimOf(c, made => late ? listOf(c) : listOf(c, made));
    mock.editHandler = args => { if (args.id === made.id) { notes.push(args.what); return Promise.reject(new Error('disk full')); } };
    await o.button('Save trim').onclick();
    const partly = mock.toasts.find(t => t.title === 'The trim is saved, but not its texts and settings');
    if (late) { mock.clipsHandler = listOf(c, made); await moments.load(); }
    mock.clipsHandler = listOf(c, replacement(made));
    await moments.load();
    mock.editHandler = args => { if (args.id === made.id) notes.push(args.what); };
    await partly.action[1]();
    assert.equal(notes.length, 1, 'nothing is written to the new file');
    assert.equal(said('Trim saved'), 0, 'not said when nothing of it was written');
    assert.equal(said('This clip is gone'), 1);
    o.v.leave();
  }
});
test('Undo, Bring them back, Share, Export, Save trim, a title and Delete after the file was replaced do nothing to the new one and say so', async () => {
  // Bring them back, offered before the new file came
  const one = fresh('r-back');
  one.edit = { from: 3 };
  const b = await listed(one);
  gate();
  const ob = await open(b);
  const undone = ob.menu('Undo all edits');
  await answerAll();
  await undone;
  const back = mock.toasts.find(t => t.title === 'Edits undone');
  assert.ok(back?.action);
  document.getElementById('viewer').leave();
  // Undo with its write on its way when the new file comes
  const first = fresh('r-all');
  first.edit = { from: 3 };
  mock.clipsHandler = listOf(one, first);
  await moments.load();
  const c = moments.library.clips.find(x => x.id === first.id);
  gate();
  mock.toasts.length = 0;
  const o = await open(c);
  const undo = o.menu('Undo all edits');
  await tick();
  assert.equal(writes.length, 1);
  mock.clipsHandler = listOf(replacement(one), replacement(first));
  await moments.load();
  assert.equal(said('This clip is gone'), 1, 'the open editor says it');
  writes[0].ok();
  await undo;
  await settle();
  assert.equal(said('Edits undone'), 0, 'nothing of the new one was undone');
  await back.action[1]();
  let files = 0;
  mock.exportHandler = () => { files++; return { id: 'x', name: 'x', seconds: 1, bytes: 1 }; };
  await share.share(c, 30);
  await share.exportClip(c, 30);
  await share.saveTrim(c);
  assert.equal(await moments.edit(c, { title: 'Old' }), false);
  mock.invokes.length = 0;
  assert.equal(await moments.discard(c), false);
  assert.ok(!mock.invokes.some(([cmd]) => cmd === 'delete_clip'), 'the new file is not deleted');
  assert.equal(said('This clip is gone'), 7, 'each one says it, once');
  assert.equal(writes.length, 1, 'nothing more is written');
  assert.equal(files, 0, 'no file is made from the new recording with the old edits');
  assert.equal(mock.dialogs, 0);
  // The new recording itself can be shared.
  await share.share(moments.library.clips.find(x => x.id === first.id), 30);
  assert.equal(mock.dialogs, 1);
});
test('a trim, a star and a title keep the recording: the editor stays open on the same object', async () => {
  const first = fresh('r-same');
  const c = await listed(first);
  const o = await open(c);
  o.trim('from', 4);
  flushTimers();
  await settle();
  await moments.edit(c, { starred: true });
  await moments.edit(c, { title: 'Ace' });
  // What edit_clip writes are notes beside the file: its time stays.
  mock.clipsHandler = listOf({ ...first, title: 'Ace', edit: { from: 4 } });
  await moments.load();
  assert.equal(moments.library.clips.find(x => x.id === c.id), c);
  assert.equal(document.getElementById('viewer')?.clip, c);
  assert.equal(said('This clip is gone'), 0);
  o.v.leave();
});

// Files given to other programs: drag, copy, folder, site, prepared files and exports. Nothing of a clip goes out once its file
// is another recording, also when that is found out while a lookup is on its way.
globalThis.devicePixelRatio ??= 1;
globalThis.matchMedia ??= () => ({ matches: false });
globalThis.getComputedStyle ??= () => ({ color: '#fff', fontFamily: 'sans-serif' });
const held = () => { let open; const p = new Promise(r => { open = r; }); return { p, open }; };
const sent = cmd => mock.invokes.filter(([c]) => c === cmd).length;
const tile = () => { const box = new El('article'), shot = new El('div'), button = new El('button'); box.className = 'clip'; shot.className = 'shot'; shot.append(new El('img')); box.append(shot, button); return { box, shot, e: { preventDefault() {}, currentTarget: button, clientX: 0, clientY: 0 } }; };
const one = { width: 1920, height: 1080, seconds: 30, sounds: ['Game'] }, two = { ...one, sounds: ['Game', 'Mic'] };
/// A Share dialog that stays open: raw file, Original size, even loudness off
const sharing = async c => {
  Object.assign(localStorage, { site: 'youtube', even: '0' });
  let d;
  mock.dialogHandler = x => { d = x; };
  const done = share.share(c, 30);
  for (let i = 0; i < 10 && !d; i++) await tick();
  const button = label => d.box.querySelectorAll('button').find(b => b.children.includes(label));
  return { d, button, card: d.box.querySelector('.print'), slot: d.box.querySelector('.place'), end: async () => { d.close(); await done; delete localStorage.site; delete localStorage.even; } };
};
test('a drag that waits for the tracks while the file is replaced gives nothing to Windows and says so once', async () => {
  const first = fresh('x-drag');
  const c = await listed(first);
  const t = held();
  mock.tracksHandler = () => t.p;
  const { box, shot, e } = tile();
  const going = share.grabClip(c)(e);
  await tick();
  await listed(replacement(first));
  t.open(one);
  await going;
  assert.equal(sent('drag_clip'), 0, 'not dragged');
  assert.equal(said('This clip is gone'), 1);
  assert.ok(!shot.classList.contains('away'), 'the card is back');
  assert.ok(box);
});
test('Copy file in an open Share dialog gives nothing once the file was replaced, and says so once', async () => {
  const first = fresh('x-copy');
  const c = await listed(first);
  const s = await sharing(c);
  await listed(replacement(first));
  await s.button('Copy file').onclick();
  await settle();
  assert.equal(sent('copy_clip'), 0, 'not copied');
  assert.equal(said('Clip copied'), 0);
  assert.equal(said('This clip is gone'), 1);
  assert.equal(sent('edit_clip'), 0, 'no share is noted');
  await s.end();
});
test('a prepared file that comes back after the file was replaced is not dragged', async () => {
  const first = fresh('x-prepared');
  const c = await listed(first);
  mock.tracksHandler = () => two;
  const p = held();
  mock.preparedHandler = () => p.p;
  const { shot, e } = tile();
  const going = share.grabClip(c)(e);
  for (let i = 0; i < 5; i++) await tick();
  await listed(replacement(first));
  p.open({ id: 'prep1', bytes: 10 });
  await going;
  assert.equal(sent('drag_clip'), 0);
  assert.equal(said('This clip is gone'), 1);
  assert.ok(!shot.classList.contains('away'));
});
test('the card of an open Share dialog, Show in folder and Open the site give nothing once the file was replaced', async () => {
  const first = fresh('x-card');
  const c = await listed(first);
  const s = await sharing(c);
  await listed(replacement(first));
  await s.card.ondragstart({ preventDefault() {}, clientX: 0, clientY: 0 });
  assert.ok(!s.slot.classList.contains('out'), 'the card is back in its place');
  await s.button('Show in folder').onclick();
  s.button('Open YouTube').onclick();
  await settle();
  assert.equal(sent('drag_clip') + sent('reveal_clip') + sent('open_site'), 0);
  assert.equal(said('Dropped. Drag it again for another place.'), 0);
  assert.equal(said('This clip is gone'), 3, 'once for each');
  assert.equal(sent('edit_clip'), 0);
  await s.end();
});
test('an export whose texts wait for the tracks while the file is replaced makes nothing', async () => {
  const first = fresh('x-export');
  first.edit = { items: [{ text: 'Ace', style: 'plain', size: 0.1, from: 0, to: 5, x: 0.5, y: 0.5 }] };
  const c = await listed(first);
  let looks = 0;
  const t = held();
  mock.tracksHandler = () => ++looks === 1 ? one : t.p;
  let files = 0;
  mock.exportHandler = () => { files++; return { id: 'e1', name: 'e', seconds: 1, bytes: 1 }; };
  mock.dialogHandler = ({ close }) => close('0');
  const going = share.exportClip(c, 30);
  for (let i = 0; i < 10 && looks < 2; i++) await tick();
  assert.equal(looks, 2, 'the texts ask for the size of the video');
  await listed(replacement(first));
  t.open(one);
  await going;
  assert.equal(files, 0);
  assert.equal(said('This clip is gone'), 1);
  assert.equal(said('Clip exported'), 0);
});
test('an export that ends after the file was replaced is not offered', async () => {
  const first = fresh('x-exported');
  const c = await listed(first);
  const x = held();
  mock.exportHandler = () => x.p;
  mock.dialogHandler = ({ close }) => close('0');
  const going = share.exportClip(c, 30);
  for (let i = 0; i < 10 && !sent('export_clip'); i++) await tick();
  await listed(replacement(first));
  x.open({ id: 'e2', name: 'e', seconds: 1, bytes: 1 });
  await going;
  assert.equal(said('Clip exported'), 0);
  assert.equal(said('This clip is gone'), 1);
});
test('a montage whose one clip is replaced while another is looked at makes nothing, and says so once', async () => {
  const a = fresh('x-mont-a'), b = fresh('x-mont-b');
  mock.clipsHandler = listOf(a, b);
  await moments.load();
  const ca = moments.library.clips.find(x => x.id === a.id), cb = moments.library.clips.find(x => x.id === b.id);
  const t = held();
  mock.tracksHandler = ({ id }) => id === b.id ? t.p : one;
  let files = 0;
  mock.exportHandler = () => { files++; return { id: 'm1', name: 'm', seconds: 1, bytes: 1 }; };
  mock.dialogHandler = ({ cls, close }) => close(true);
  const going = share.montage([ca, cb]);
  for (let i = 0; i < 20 && !mock.invokes.some(([cmd, args]) => cmd === 'clip_tracks' && args.id === b.id); i++) await tick();
  mock.clipsHandler = listOf(replacement(a), b);
  await moments.load();
  t.open(one);
  await going;
  assert.equal(files, 0);
  assert.equal(said('This clip is gone'), 1);
});
test('Open file location, Open, a screenshot and Balance voices of an old clip call nothing', async () => {
  const first = fresh('x-folder');
  const c = await listed(first);
  mock.tracksHandler = () => two;
  const o = await open(c);
  await settle();
  const menuOf = () => { mock.menus.length = 0; o.button('More').onclick(); return mock.menus.at(-1); };
  const items = menuOf(), snap = o.button('Take a screenshot'), balance = o.button('Balance voices');
  // The editor closes when the list shows the new file. What was on the screen a moment before still says no.
  await listed(replacement(first));
  assert.equal(said('This clip is gone'), 1);
  mock.invokes.length = 0;
  await moments.reveal(c);
  await items.find(x => x && x[0] === 'Open')[2]();
  globalThis.OffscreenCanvas ??= class { constructor(w, h) { this.width = w; this.height = h; } getContext() { return { drawImage() {}, getImageData: () => ({ data: new Uint8Array(4), width: 1, height: 1 }) }; } };
  await snap.onclick();
  balance.onclick();
  await settle();
  assert.deepEqual(mock.invokes.map(([cmd]) => cmd).filter(cmd => ['reveal_clip', 'open_clip', 'snapshot', 'clip_loudness'].includes(cmd)), []);
  assert.equal(said('This clip is gone'), 5, 'once for each');
  assert.ok(!mock.toasts.some(t => t.title === 'Not balanced' || t.title === 'No screenshot'));
});
test('a clip that is not replaced is still dragged and copied, and the share is noted', async () => {
  const first = fresh('x-normal');
  const c = await listed(first);
  const { e } = tile();
  await share.grabClip(c)(e);
  assert.equal(sent('drag_clip'), 1);
  assert.equal(mock.invokes.find(([cmd]) => cmd === 'drag_clip')[2].headers.id, c.id);
  const s = await sharing(c);
  await s.button('Copy file').onclick();
  await settle();
  assert.equal(sent('copy_clip'), 1);
  assert.equal(said('Clip copied'), 1);
  assert.deepEqual(mock.invokes.filter(([cmd]) => cmd === 'edit_clip').map(([, a]) => a.what.shared), ['youtube']);
  // A new file of Save trim, without a time yet, can be dragged too.
  const made = { id: 'x-no-time', name: 'trim' };
  await share.grabClip(made)(tile().e);
  assert.equal(sent('drag_clip'), 2);
  assert.equal(said('This clip is gone'), 0);
  await s.end();
});
test('Share to and Export in the menu of an old tile look nothing up', async () => {
  const first = fresh('x-tile');
  await listed(first);
  const grid = document.getElementById('moments').querySelector('.clips');
  mock.menus.length = 0;
  grid.querySelector('[data-id="x-tile"]').querySelectorAll('button').find(b => b.ariaLabel?.startsWith('More for')).onclick();
  const items = mock.menus.at(-1);
  assert.ok(items, 'the menu of the tile');
  await listed(replacement(first));
  mock.invokes.length = 0;
  await items.find(x => x && x[0] === 'Share to...')[2]();
  await items.find(x => x && x[0] === 'Export')[2]();
  assert.equal(sent('clip_details'), 0);
  assert.equal(mock.dialogs, 0);
  assert.equal(said('This clip is gone'), 2);
});

// A delete that ends after another file took the place of the clip finishes only for the clip that was deleted.
const review = await import('../web/review.js');
const pending = () => { let ok, no; const p = new Promise((a, b) => { ok = a; no = b; }); return { p, ok, no }; };
const bar = () => document.getElementById('moments').querySelector('.choosing') || body.querySelector('.choosing') || main.querySelector('.choosing');
const tileOf = id => document.getElementById('moments').querySelector('.clips').querySelector(`[data-id="${id}"]`);
/// Starts a delete of A that waits, lists B at its place, and leaves a refused title of B waiting for a retry.
const deleteWhileReplaced = async (id, start) => {
  const first = fresh(id);
  const a = await listed(first);
  const d = pending();
  mock.deleteHandler = () => d.p;
  const going = start(a, first);
  for (let i = 0; i < 20 && !sent('delete_clip'); i++) await tick();
  assert.equal(sent('delete_clip'), 1, 'the delete is on its way');
  const b = await listed(replacement(first));
  gate();
  const titled = moments.edit(b, { title: 'New' });
  await tick();
  writes[0].no();
  await titled;
  await moments.details(b.id);
  return { a, b, d, going };
};
const bStays = async b => {
  assert.equal(moments.wanted(b).title, 'New', 'the waiting title of B stays');
  assert.ok(moments.library.clips.includes(b), 'B stays in the list');
  mock.invokes.length = 0;
  await moments.details(b.id);
  assert.equal(sent('clip_details'), 0, 'the length of B is still known');
  const closing = moments.saved();
  await answerAll();
  await closing;
  assert.deepEqual([writes.at(-1).id, writes.at(-1).what.title], [b.id, 'New'], 'and its title is written');
};
test('a delete that ends after a new file took the place of the clip leaves the new one and its waiting title', async () => {
  const { b, d, going } = await deleteWhileReplaced('y-del', a => moments.discard(a));
  d.ok();
  assert.equal(await going, true);
  assert.equal(said('Clip deleted'), 1);
  await bStays(b);
});
test('a bulk delete that ends after a new file took the place of a clip leaves the new one', async () => {
  const { b, d, going } = await deleteWhileReplaced('y-bulk', async a => {
    tileOf(a.id).querySelectorAll('button').find(x => x.className === 'tick').onclick();
    return bar().querySelectorAll('button').find(x => x.children.includes('Delete')).onclick();
  });
  d.ok();
  await going;
  assert.equal(said('1 clip deleted'), 1);
  await bStays(b);
});
test('a delete after a game that ends after a new file took the place of the clip leaves the new one', async () => {
  const { b, d, going } = await deleteWhileReplaced('y-review', (a, first) => {
    mock.state.status.review = [first.path];
    mock.dialogHandler = ({ box }) => {
      const keep = box.querySelectorAll('input').find(i => i.ariaLabel?.startsWith('Keep'));
      keep.checked = false;
      keep.onchange();
      box.querySelectorAll('button').find(x => x.className.includes('main')).onclick();
    };
    return review.review();
  });
  d.ok();
  await going;
  mock.state.status.review = undefined;
  assert.equal(said('1 clip deleted'), 1);
  await bStays(b);
});
test('a delete that fails after a new file took the place of the clip says the clip was gone, and leaves the new one', async () => {
  const { b, d, going } = await deleteWhileReplaced('y-fail', a => moments.discard(a));
  d.no(new Error('in use'));
  assert.equal(await going, true);
  assert.equal(said('Not deleted'), 0);
  assert.equal(said('This clip was gone already'), 1);
  await bStays(b);
});
test('a normal delete takes the waiting change, the length and the list entry of the clip with it', async () => {
  const c = await listed(fresh('y-normal'));
  gate();
  const titled = moments.edit(c, { title: 'Old' });
  await tick();
  writes[0].no();
  await titled;
  await moments.details(c.id);
  assert.equal(await moments.discard(c), true);
  assert.equal(said('Clip deleted'), 1);
  assert.ok(!moments.library.clips.some(x => x.id === c.id));
  assert.equal(moments.wanted(c).title, '', 'nothing waits for it');
  const closing = moments.saved();
  await answerAll();
  await closing;
  assert.equal(writes.length, 1, 'nothing more is written');
  mock.invokes.length = 0;
  await moments.details(c.id);
  assert.equal(sent('clip_details'), 1, 'its length is asked for anew');
});
test('a delete from the editor that ends after a new file came does not close the editor of the new one', async () => {
  const first = fresh('y-editor'), other = { ...fresh('y-editor-next'), time: first.time - 1000 };
  mock.clipsHandler = listOf(first, other);
  await moments.load();
  const a = moments.library.clips.find(x => x.id === first.id);
  const d = pending();
  mock.deleteHandler = () => d.p;
  const o = await open(a);
  const going = o.menu('Delete');
  for (let i = 0; i < 20 && !sent('delete_clip'); i++) await tick();
  mock.clipsHandler = listOf(replacement(first), other);
  await moments.load();
  const b = moments.library.clips.find(x => x.id === first.id);
  await editor.play(b);
  d.ok();
  await going;
  await settle();
  assert.equal(document.getElementById('viewer')?.clip, b, 'the editor of the new one stays open');
});
test('a clip chosen before a new file took its place is not chosen any more', async () => {
  const first = fresh('y-pick');
  const a = await listed(first);
  tileOf(a.id).querySelectorAll('button').find(x => x.className === 'tick').onclick();
  assert.ok(tileOf(a.id).classList.contains('picked'));
  await listed(replacement(first));
  assert.ok(!tileOf(first.id).classList.contains('picked'), 'the new one is not chosen');
  assert.equal(bar().hidden, true, 'nothing is chosen, so there is nothing to delete, star or join');
});

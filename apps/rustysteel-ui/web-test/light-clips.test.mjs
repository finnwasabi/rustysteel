import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';

const createdVideos = [];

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
    if (tag === 'video') createdVideos.push(this);
  }
  get firstChild() { return this.children[0]; }
  get lastChild() { return this.children[this.children.length - 1]; }
  append(...all) {
    for (const c of all) {
      if (c instanceof El) { c.remove(); c.parent = this; c.isConnected = this.isConnected; }
      if (c !== undefined && c !== null && c !== false) this.children.push(c);
    }
  }
  prepend(...all) { const rest = this.children; this.children = []; this.append(...all); this.children.push(...rest); }
  appendChild(c) { this.append(c); return c; }
  after(...all) {
    if (!this.parent) return;
    const i = this.parent.children.indexOf(this);
    for (const c of all) if (c instanceof El) { c.remove(); c.parent = this.parent; c.isConnected = this.parent.isConnected; }
    this.parent.children.splice(i + 1, 0, ...all);
  }
  before(...all) {
    if (!this.parent) return;
    const i = this.parent.children.indexOf(this);
    for (const c of all) if (c instanceof El) { c.remove(); c.parent = this.parent; c.isConnected = this.parent.isConnected; }
    this.parent.children.splice(i, 0, ...all);
  }
  remove() {
    if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this);
    this.parent = undefined;
    const detach = n => { n.isConnected = false; for (const c of n.children) if (c instanceof El) detach(c); };
    detach(this);
  }
  replaceChildren(...all) { for (const c of [...this.children]) if (c instanceof El) c.remove(); this.children = []; this.append(...all); }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
  closest(sel) { for (let e = this; e; e = e.parent) if (matchSel(e, sel)) return e; return null; }
  addEventListener(k, f) { if (!this.listeners.has(k)) this.listeners.set(k, new Set()); this.listeners.get(k).add(f); }
  removeEventListener(k, f) { this.listeners.get(k)?.delete(f); }
  dispatchEvent(ev) { for (const f of [...(this.listeners.get(ev.type) || [])]) f(ev); }
  removeAttribute(k) { delete this.attributes[k]; if (k === 'src') this.src = ''; }
  pause() { this.paused = true; this.onpause?.(); this.dispatchEvent(new Event('pause')); }
  play() { this.paused = false; this.onplay?.(); this.dispatchEvent(new Event('play')); return Promise.resolve(); }
  end() { this.paused = true; this.onended?.(); this.dispatchEvent(new Event('ended')); }
  seek(t) { this.currentTime = t; this.onseeked?.(); this.dispatchEvent(new Event('seeked')); }
  load() { this.loaded = (this.loaded || 0) + 1; }
  focus() { document.activeElement = this; }
  matches() { return false; }
  requestVideoFrameCallback() { return 0; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 800, height: 450 }; }
  getContext() { return { clearRect() {}, fillRect() {}, drawImage() {}, measureText: () => ({ width: 40 }), strokeText() {}, fillText() {} }; }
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
const observerStats = { observed: new Set(), disconnects: 0 };
globalThis.IntersectionObserver = class {
  observe(el) { observerStats.observed.add(el); }
  unobserve(el) { observerStats.observed.delete(el); }
  disconnect() { observerStats.disconnects++; observerStats.observed.clear(); }
};
const rafQueue = new Map();
let rafSeq = 0;
globalThis.requestAnimationFrame = fn => { const id = ++rafSeq; rafQueue.set(id, fn); return id; };
globalThis.cancelAnimationFrame = id => { rafQueue.delete(id); };
const stepRaf = () => { const fns = [...rafQueue.values()]; rafQueue.clear(); for (const f of fns) f(); };
globalThis.fetch = async () => ({ ok: false, status: 404 });
globalThis.CustomEvent ??= class extends Event { constructor(n, o = {}) { super(n); this.detail = o.detail; } };

const timers = new Map();
let nextTimer = 0;
globalThis.setTimeout = (f, ms) => { const id = ++nextTimer; timers.set(id, { f, ms }); return id; };
globalThis.clearTimeout = id => { timers.delete(id); };
const flushTimers = () => { const list = [...timers.values()]; timers.clear(); for (const t of list) t.f(); };

globalThis.AudioContext = class {
  constructor() { this.state = 'running'; this.currentTime = 0; this.destination = {}; }
  resume() { return Promise.resolve(); }
  close() { return Promise.resolve(); }
  getOutputTimestamp() { return { contextTime: 0, performanceTime: 0 }; }
};
globalThis.GainNode = class { constructor() { this.gain = { setTargetAtTime() {} }; } connect(n) { return n; } };
globalThis.WaveShaperNode = class { connect(n) { return n; } };

const mock = {
  unseen: false,
  clipsHandler: null,
  toasts: [],
};
globalThis.__LIGHT_MOCK__ = mock;

const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const stubMap = {
  './icons.js': 'export const icon = () => "";',
  './auto.js': 'export const rules = () => {};',
  './capture-controls.js': 'export const captureStatusButton = () => document.createElement("button"), refreshCapturePicker = () => {}, setRecordingEnabled = () => {};',
  './ui.js': `
    const M = globalThis.__LIGHT_MOCK__;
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
    export const choose = (l, o, v) => make('select', { value: v });
    export const segments = () => make('div', { className: 'segments' });
    export const search = () => make('input', { type: 'search' });
    export const toggle = () => make('input', { type: 'checkbox' });
    export const hotkey = () => make('input');
    export const keycaps = () => make('span');
    export const empty = () => make('div');
    export const popover = () => null;
    export const shutPopup = () => {};
    export const menu = () => {};
    export const dialog = () => Promise.resolve();
    export const question = async () => true;
    export const once = f => f;
    export const onRefresh = () => {};
    export const change = async () => true;
    export const ask = async () => ({});
    export const thrift = () => 1;
    export const readable = e => String(e);
    export const unseen = () => M.unseen;
    export const durable = w => w;
    export const state = { config: { capture: { clip_seconds: 60, height: 1080, fps: 60, bitrate_kbps: 20000, codec: 'h264', save_hotkey: '', auto: { enabled: false } } }, status: {} };
    export const toast = (title, detail, bad) => { M.toasts.push({ title, detail, bad: !!bad }); };
    export const fail = what => e => { M.toasts.push({ title: what, detail: String(e), bad: true }); };
    export const invoke = async (cmd, args) => {
      if (cmd === 'clips') return M.clipsHandler ? M.clipsHandler() : { folder: 'C:/clips', clips: [], free: 1e10, total: 1e11, memory: 2e9 };
      if (cmd === 'clip_tracks') return { width: 1920, height: 1080, seconds: 30, sounds: ['Game'] };
      if (cmd === 'clip_details') return { seconds: 30, height: 1080, fps: 60 };
      if (cmd === 'delete_clip') return undefined;
      return {};
    };
  `,
};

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

const tick = () => new Promise(r => setImmediate(r));

beforeEach(() => {
  mock.unseen = false;
  mock.clipsHandler = null;
  mock.toasts.length = 0;
  createdVideos.length = 0;
  rafQueue.clear();
  timers.clear();
  observerStats.observed.clear();
  observerStats.disconnects = 0;
  main.replaceChildren();
});

test('editor stops requestAnimationFrame when paused or hidden and releases the thumbnail video immediately on leave', async () => {
  const c = { id: 'c1', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit: {} };
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const mainVideo = viewer.querySelector('video');
  const thumbVideo = createdVideos.at(-1);
  assert.notEqual(thumbVideo, mainVideo, 'pictures() should have created a second hidden video');

  // While paused, stepping rAF must not keep scheduling frames
  stepRaf();
  assert.equal(rafQueue.size, 0, 'paused editor must not keep scheduling requestAnimationFrame');

  // While playing and visible, rAF runs
  await mainVideo.play();
  assert.equal(rafQueue.size, 1, 'playing editor should schedule requestAnimationFrame');

  // When window becomes unseen (minimised/away), rAF must stop
  mock.unseen = true;
  dispatchEvent(new CustomEvent('away', { detail: true }));
  stepRaf();
  assert.equal(rafQueue.size, 0, 'hidden/away editor must not keep scheduling requestAnimationFrame');

  // Leaving while pictures() is mid-seek must release thumbVideo and clear its 5s timer immediately
  viewer.leave();
  assert.equal(thumbVideo.src, '', 'pictures() hidden video src must be cleared immediately on leave');
  assert.equal([...timers.values()].some(t => t.ms === 5000), false, 'pictures() 5s seek timeout must be cleared immediately on leave');
});

test('a late clip list response never overwrites a newer load, and deleting then restoring a clip still redraws', async () => {
  let resolveFirst;
  let calls = 0;
  const clipA = { id: 'a', name: 'GameA__2026-12-30__10-00-00', time: Date.now(), size: 1000 };
  const clipB = { id: 'b', name: 'GameB__2026-12-30__10-05-00', time: Date.now(), size: 2000 };
  mock.clipsHandler = () => {
    calls++;
    if (calls === 1) return new Promise(r => { resolveFirst = r; });
    return Promise.resolve({ folder: 'C:/clips', clips: [structuredClone(clipB)], free: 1e10, total: 1e11, memory: 2e9 });
  };

  const p1 = moments.load();
  const p2 = moments.load();
  await p2;
  assert.deepEqual(moments.library.clips.map(c => c.id), ['b']);

  // Older load resolves late
  resolveFirst({ folder: 'C:/clips', clips: [structuredClone(clipA)], free: 1e10, total: 1e11, memory: 2e9 });
  await p1;
  assert.deepEqual(moments.library.clips.map(c => c.id), ['b'], 'stale load must not overwrite newer clip list');

  // Delete clipB, then restore it and run a quiet focus refresh
  const grid = document.getElementById('moments').querySelector('.clips');
  await moments.discard(moments.library.clips[0]);
  assert.equal(moments.library.clips.length, 0);
  assert.equal(grid.querySelectorAll('article').length, 0);

  await moments.load(true);
  assert.equal(moments.library.clips.length, 1);
  assert.equal(grid.querySelectorAll('article').length, 1, 'restored clip must be redrawn after quiet refresh');
});

test('refilling disconnects old observer targets, ignores detached thumbnail retries, and keeps 1000 clips DOM intact on selection toggle', async () => {
  const many = Array.from({ length: 1000 }, (_, i) => ({
    id: `clip-${i}`,
    name: `VALORANT__2026-12-30__10-${String(Math.floor(i / 60)).padStart(2, '0')}-${String(i % 60).padStart(2, '0')}`,
    time: Date.now() - i * 1000,
    size: 5e6,
  }));
  mock.clipsHandler = async () => ({ folder: 'C:/clips', clips: many, free: 1e10, total: 1e11, memory: 2e9 });
  await moments.load();

  const grid = document.getElementById('moments').querySelector('.clips');
  const firstImg = grid.children[0].querySelector('img');
  const origSrc = firstImg.src;
  firstImg.onerror(); // schedules 1500ms retry

  // Refill replaces all articles; old observer targets must be disconnected and detached img must not retry
  moments.fill();
  assert.ok(observerStats.disconnects >= 1, 'fill() must disconnect previous IntersectionObserver targets');
  assert.equal(observerStats.observed.size, 1000, 'only current 1000 articles should remain observed');
  flushTimers();
  assert.equal(firstImg.src, origSrc, 'detached thumbnail must not retry after refill');

  // Entering and leaving montage selection mode must NOT rebuild all 1000 clip DOM nodes
  const firstArticle = grid.children[0];
  const libHead = document.getElementById('moments').querySelector('.lib');
  const createMontageBtn = libHead.querySelectorAll('button').find(b => b.children.includes('Create montage'));
  createMontageBtn.onclick();
  assert.equal(grid.children[0], firstArticle, 'entering selection mode must not rebuild 1000 clip cards');

  const choosing = document.getElementById('moments').querySelector('.choosing');
  const stopBtn = choosing.querySelectorAll('button').find(b => b.ariaLabel === 'Stop selecting');
  stopBtn.onclick();
  assert.equal(grid.children[0], firstArticle, 'stopping selection mode must not rebuild 1000 clip cards');
});

test('jumping past trim end while paused allows playing past it, pause clears ran and paints final position', async () => {
  const c = { id: 'c-trim', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit: { from: 0, to: 5 } };
  mock.clipsHandler = async () => ({ folder: 'C:/clips', clips: [c], free: 1e10, total: 1e11, memory: 2e9 });
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer');
  const video = viewer.querySelector('video');
  const head = viewer.querySelector('.head');

  // Play at 3s, then pause at 3.5s -> pause must paint 3.5s and clear ran
  video.currentTime = 3;
  await video.play();
  stepRaf();
  video.currentTime = 3.5;
  video.pause();
  assert.equal(head.style.left, `${(3.5 / 30) * 100}%`, 'pause must paint the final playhead position');

  // Decoder loss while paused must reload with autoplay=false (ran must be false)
  video.error = { code: 3, message: 'decode lost' };
  const errDone = video.onerror();
  await tick();
  await errDone;
  flushTimers();
  assert.equal(video.autoplay, false, 'decoder recovery while paused must not auto-resume playback');
  video.error = null;

  // Paused at 3.5s (< trim end 5s): jump past trim end to 8s via ArrowRight, then press play
  viewer.onkeydown({ key: 'ArrowRight', target: viewer, preventDefault() {} }); // 3.5 + 5 = 8.5s
  assert.ok(video.currentTime > 5);
  await video.play();
  stepRaf();
  assert.equal(video.paused, false, 'playing after jumping past trim end while paused must keep playing');
  assert.ok(video.currentTime > 5, 'must not snap back to trim end 5s');

  // Ending the clip paints the final position
  video.currentTime = 29.5;
  video.end();
  assert.equal(head.style.left, `${(29.5 / 30) * 100}%`, 'ended must paint the final playhead position');

  viewer.leave();
});

test('overtaken load waits for the newest load, and a failed newer load does not throw away an older good answer', async () => {
  const clipA = { id: 'a', name: 'GameA__2026-12-30__10-00-00', time: Date.now(), size: 1000 };
  const clipB = { id: 'b', name: 'GameB__2026-12-30__10-05-00', time: Date.now(), size: 2000 };
  let resolve1, resolve2, reject2;
  let calls = 0;
  mock.clipsHandler = () => {
    calls++;
    if (calls === 1) return new Promise(r => { resolve1 = r; });
    if (calls === 2) return new Promise((r, j) => { resolve2 = r; reject2 = j; });
    return Promise.resolve({ folder: 'C:/clips', clips: [], free: 1e10, total: 1e11, memory: 2e9 });
  };

  // Case 1: load 1 resolves first while load 2 is still in flight -> load 1 must wait for load 2
  const p1 = moments.load();
  const p2 = moments.load(true);
  let p1Settled = false;
  p1.then(() => { p1Settled = true; });
  resolve1({ folder: 'C:/clips', clips: [structuredClone(clipA)], free: 1e10, total: 1e11, memory: 2e9 });
  await tick();
  assert.equal(p1Settled, false, 'overtaken load must wait for the newest load to finish');

  resolve2({ folder: 'C:/clips', clips: [structuredClone(clipB)], free: 1e10, total: 1e11, memory: 2e9 });
  await Promise.all([p1, p2]);
  assert.equal(p1Settled, true);
  assert.deepEqual(moments.library.clips.map(c => c.id), ['b']);

  // Case 2: newer quiet load fails -> older good answer must still be applied
  calls = 0;
  const p3 = moments.load();
  const p4 = moments.load(true);
  resolve1({ folder: 'C:/clips', clips: [structuredClone(clipA)], free: 1e10, total: 1e11, memory: 2e9 });
  await tick();
  reject2(new Error('transient error'));
  await p3;
  await p4.catch(() => {});
  assert.deepEqual(moments.library.clips.map(c => c.id), ['a'], 'failed newer load must not discard older good answer');
});

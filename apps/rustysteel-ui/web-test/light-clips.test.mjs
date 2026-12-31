import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './light-clips-hooks.mjs';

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
    this.ended = false;
    this.seeking = false;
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
  play() { this.paused = false; this.ended = false; this.onplay?.(); this.dispatchEvent(new Event('play')); return Promise.resolve(); }
  end() { this.paused = true; this.ended = true; this.onended?.(); this.dispatchEvent(new Event('ended')); }
  timeupdate(t) { this.currentTime = t; this.ontimeupdate?.(); }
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
  editHandler: null,
  deleteHandler: null,
  detailsHandler: null,
  questionHandler: null,
  toasts: [],
};
globalThis.__LIGHT_MOCK__ = mock;

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./light-clips-hooks.mjs', import.meta.url);

const moments = await import('../web/moments.js');
const editor = await import('../web/editor.js');

const tick = () => new Promise(r => setImmediate(r));

beforeEach(() => {
  mock.unseen = false;
  mock.clipsHandler = null;
  mock.editHandler = mock.deleteHandler = mock.detailsHandler = mock.questionHandler = null;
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

  // Paused at 3.5s (< trim end 5s): jump past trim end to 8.5s via ArrowRight, then press K
  viewer.onkeydown({ key: 'ArrowRight', target: viewer, preventDefault() {} }); // 3.5 + 5 = 8.5s
  assert.ok(video.currentTime > 5);
  viewer.onkeydown({ key: 'k', target: viewer, preventDefault() {} });
  stepRaf();
  assert.equal(video.paused, false, 'K after jumping past trim end while paused must keep playing');
  assert.ok(video.currentTime > 5, 'must not go back to the trim start or snap back to trim end 5s');

  // Ending the clip paints the final position
  video.currentTime = 29.5;
  video.end();
  assert.equal(head.style.left, `${(29.5 / 30) * 100}%`, 'ended must paint the final playhead position');

  viewer.leave();
});

const openClip = async edit => {
  const c = { id: 'c-play', name: 'Game__2026-12-30__10-00-00', path: 'C:/clips/a.mp4', time: Date.now(), size: 1000, date: new Date(), label: 'Game, 10:00', edit };
  mock.clipsHandler = async () => ({ folder: 'C:/clips', clips: [c], free: 1e10, total: 1e11, memory: 2e9 });
  moments.library.clips = [c];
  await editor.play(c);
  const viewer = document.getElementById('viewer'), buttons = viewer.querySelectorAll('button');
  return {
    viewer, video: viewer.querySelector('video'), head: viewer.querySelector('.head'),
    key: k => viewer.onkeydown({ key: k, target: viewer, preventDefault() {} }),
    playButton: buttons.find(b => b.className.includes('play')),
    toEnd: buttons.find(b => b.ariaLabel === 'Go to end'),
  };
};
const near = (a, b) => Math.abs(a - b) < 1e-3;

test('Play, Space and K go on past the trim end, and start the trim again only at its end', async () => {
  const { viewer, video, key, playButton, toEnd } = await openClip({ from: 2, to: 5 });
  const lastFrame = 5 - 0.5 / 60;
  const playsAt = (t, what) => { stepRaf(); assert.ok(!video.paused && near(video.currentTime, t), `${what}: plays at ${video.currentTime}, not ${t}`); };

  // Seek past the end, then play, pause, play
  key('ArrowRight'); // 7 s
  key('k'); playsAt(7, 'K past the trim');
  key(' ');
  assert.ok(video.paused);
  playButton.onclick(); playsAt(7, 'the button past the trim');
  video.pause();

  // One frame after the end, one frame before it, and on its last frame
  toEnd.onclick(); key('.');
  key('k'); playsAt(5 + 0.5 / 60, 'one frame after the end');
  video.pause();
  toEnd.onclick(); key(','); key('.');
  key('k'); playsAt(2, 'on the last frame of the trim');
  video.pause();
  toEnd.onclick(); key(',');
  key(' '); playsAt(5 - 1.5 / 60, 'one frame before the end');

  // Playing reaches the end of the trim
  video.currentTime = 5.01; stepRaf();
  assert.ok(video.paused && near(video.currentTime, lastFrame), 'the end of the trim stops the player');
  key('k'); playsAt(2, 'after the end of the trim stopped it');

  // The same in a hidden window, where only timeupdate comes
  mock.unseen = true;
  dispatchEvent(new Event('away'));
  video.timeupdate(5.2);
  assert.ok(video.paused && near(video.currentTime, lastFrame), 'the end of the trim stops a hidden player');
  mock.unseen = false;
  key('k'); playsAt(2, 'after a hidden stop');
  video.pause();

  // Go to end, where the seek ends a little before the last frame
  toEnd.onclick();
  video.seek(4.98);
  playButton.onclick(); playsAt(2, 'after Go to end');

  // The clip ends by itself
  video.pause(); key('ArrowRight'); key('k');
  video.currentTime = 30; video.end();
  key(' '); playsAt(2, 'after the end of the clip');

  // The trim moves while the player stands behind it
  video.pause(); key('ArrowRight'); key('i'); // the start of the trim goes to 4.9 s, the player stays at 7 s
  key('k'); playsAt(7, 'after the trim moved');
  viewer.leave();
});

test('Play and hiding before the next frame still plays on after a decoder error, while a pause before it stays paused', async () => {
  const { viewer, video, key } = await openClip({});
  const decoderError = async () => {
    video.error = { code: 3, message: 'decode lost' };
    const done = video.onerror();
    await tick();
    await done;
    flushTimers();
    video.error = null;
  };
  video.pause();
  key('k'); // no animation frame comes before the window hides
  mock.unseen = true;
  dispatchEvent(new Event('away'));
  await decoderError();
  assert.equal(video.autoplay, true, 'it was playing, so it plays on');

  video.pause();
  await decoderError();
  assert.equal(video.autoplay, false, 'it was paused, so it stays paused');
  viewer.leave();
});

test('A paused seek draws where it really ended, and a late seeked from an older seek does not move the playhead back', async () => {
  const { viewer, video, key, head } = await openClip({});
  const at = t => `${(t / 30) * 100}%`;
  video.pause();
  key('2'); // 6 s
  assert.equal(head.style.left, at(6));
  video.seek(6.02);
  assert.equal(head.style.left, at(6.02), 'the seek ended at 6.02 s');

  key('3'); // 9 s
  video.seeking = true;
  video.seek(6.02);
  assert.equal(head.style.left, at(9), 'a newer seek is on its way');
  video.seeking = false;
  video.seek(9.03);
  assert.equal(head.style.left, at(9.03));
  viewer.leave();
});

const listOf = disk => ({ folder: 'C:/clips', clips: structuredClone(disk), free: 1e10, total: 1e11, memory: 2e9 });
// The first look is answered from before the change, and waits for the second one, which fails after the change.
const staleLooks = async (now, change) => {
  const stale = listOf(now());
  let answer, refuse, calls = 0;
  mock.clipsHandler = () => {
    calls++;
    if (calls === 1) return new Promise(r => { answer = r; });
    if (calls === 2) return new Promise((r, j) => { refuse = j; });
    return Promise.resolve(listOf(now()));
  };
  const first = moments.load(), second = moments.load(true);
  answer(stale);
  await tick();
  await change();
  refuse(new Error('focus look failed'));
  await first;
  await second.catch(() => {});
};

test('an older look that waited for a failed newer one does not bring back the old name after a rename', async () => {
  const disk = [{ id: 'a', name: 'GameA__2026-12-30__10-00-00', title: 'Old', time: Date.now(), size: 1000 }];
  mock.clipsHandler = async () => listOf(disk);
  mock.editHandler = async ({ id, what }) => { Object.assign(disk.find(x => x.id === id), what); };
  mock.questionHandler = () => 'New';
  await moments.load();
  const clip = moments.library.clips[0];
  await staleLooks(() => disk, () => moments.retitle(clip));
  assert.equal(moments.library.clips[0].title, 'New');
});

test('an older look that waited for a failed newer one does not bring back a clip after a delete', async () => {
  let disk = ['a', 'b', 'c'].map((id, i) => ({ id, name: `Game${id}__2026-12-30__10-0${i}-00`, time: Date.now() - i * 1000, size: 1000 }));
  let asked = 0;
  mock.detailsHandler = () => { asked++; return { seconds: 30, height: 1080, fps: 60 }; };
  mock.deleteHandler = async ({ id }) => {
    if (!disk.some(x => x.id === id)) throw new Error('already gone');
    disk = disk.filter(x => x.id !== id);
  };
  mock.clipsHandler = async () => listOf(disk);
  await moments.load();
  for (const id of ['a', 'b', 'c']) await moments.details(id);

  await staleLooks(() => disk, () => moments.discard(moments.library.clips.find(x => x.id === 'a')));
  assert.deepEqual(moments.library.clips.map(x => x.id), ['b', 'c']);
  await moments.details('a');
  assert.equal(asked, 4, 'the details of a deleted clip are asked anew');
});

test('an older look that waited for a failed newer one does not bring back clips after a bulk delete', async () => {
  let disk = ['x', 'y'].map((id, i) => ({ id, name: `Game${id}__2026-12-30__10-0${i}-00`, time: Date.now() - i * 1000, size: 1000 }));
  let asked = 0;
  mock.detailsHandler = () => { asked++; return { seconds: 30, height: 1080, fps: 60 }; };
  mock.deleteHandler = async ({ id }) => { disk = disk.filter(x => x.id !== id); };
  mock.clipsHandler = async () => listOf(disk);
  await moments.load();
  for (const id of ['x', 'y']) await moments.details(id);

  await staleLooks(() => disk, async () => {
    for (const box of document.getElementById('moments').querySelector('.clips').querySelectorAll('article')) box.querySelector('.tick').onclick();
    await document.getElementById('moments').querySelector('.choosing').querySelectorAll('button').find(b => b.children.includes('Delete')).onclick();
  });
  assert.deepEqual(moments.library.clips.map(x => x.id), []);
  await moments.details('x');
  assert.equal(asked, 3, 'the details of a clip deleted in bulk are asked anew');
});

test('a look answered just before or after a save ends never puts the old name back', async () => {
  for (let wait = -6; wait <= 6; wait++) {
    const disk = [{ id: 'a', name: 'GameA__2026-12-30__10-00-00', title: 'Old', time: Date.now(), size: 1000 }];
    mock.clipsHandler = async () => listOf(disk);
    await moments.load();
    let saved;
    mock.editHandler = ({ what }) => new Promise(r => { saved = () => { Object.assign(disk[0], what); r(); }; });
    mock.questionHandler = () => 'New';
    const renamed = moments.retitle(moments.library.clips[0]);
    await tick();
    let answer, calls = 0;
    mock.clipsHandler = () => ++calls === 1 ? new Promise(r => { answer = r; }) : Promise.resolve(listOf(disk));
    const look = moments.load(true), stale = listOf(disk);
    // Both answers come, in either order and a few steps apart.
    const [one, two] = wait < 0 ? [saved, () => answer(stale)] : [() => answer(stale), saved];
    one();
    for (let i = 0; i < Math.abs(wait); i++) await null;
    two();
    await renamed;
    await look;
    assert.equal(moments.library.clips[0].title, 'New', `${Math.abs(wait)} steps after the ${wait < 0 ? 'save' : 'look'}`);
  }
});

test('a quiet look after a save draws the name that the list has', async () => {
  const disk = [{ id: 'a', name: 'GameA__2026-12-30__10-00-00', title: 'Old', time: Date.now(), size: 1000 }];
  mock.clipsHandler = async () => listOf(disk);
  await moments.load();
  // The save is answered, but the file keeps the old name, as when two saves of it came in the other order.
  mock.questionHandler = () => 'New';
  await moments.retitle(moments.library.clips[0]);
  await moments.load(true);
  const drawn = document.getElementById('moments').querySelector('.clips').querySelector('article').querySelector('strong');
  assert.equal(moments.library.clips[0].title, 'Old');
  assert.equal(drawn.textContent, moments.library.clips[0].label);
});

test('a look that keeps meeting saves asks again only a few times and then keeps the list it has', async () => {
  const clip = { id: 'a', name: 'GameA__2026-12-30__10-00-00', title: 'v0', time: Date.now(), size: 1000 };
  moments.library.clips = [clip];
  let calls = 0;
  mock.clipsHandler = async () => {
    if (++calls > 25) throw new Error('asks for ever');
    await moments.edit(clip, { title: `v${calls}` });
    return { folder: 'C:/clips', clips: [{ ...clip, title: 'stale' }], free: 1e10, total: 1e11, memory: 2e9 };
  };
  await moments.load();
  assert.ok(calls <= 10, `asked ${calls} times`);
  assert.equal(moments.library.clips[0].title, `v${calls}`, 'an answer from before a save is never used');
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

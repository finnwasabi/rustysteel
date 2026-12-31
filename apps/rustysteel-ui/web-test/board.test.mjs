import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import module from 'node:module';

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
  }
  append(...all) {
    for (const c of all) {
      if (c instanceof El) { c.remove(); c.parent = this; }
      if (c !== undefined && c !== null && c !== false) this.children.push(c);
    }
  }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this); this.parent = undefined; }
  replaceChildren(...all) { for (const c of [...this.children]) if (c instanceof El) c.remove(); this.children = []; this.append(...all); }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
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
const lastTimer = () => [...timers].reverse().find(t => t.active);

const mock = {
  config: null,
  status: { sound: true },
  askHandler: null,
  dropped: [],
  toasts: [],
  popovers: [],
  refreshers: [],
};
globalThis.__BOARD_MOCK__ = mock;

const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const stubMap = {
  './icons.js': 'export const icon = () => "";',
  './moments.js': 'export const address = () => "", clock = () => "0:00", details = async () => ({}), edit = async () => true, library = { clips: [] }, megabytes = () => "1 MB", renew = () => {}, show = async () => {};',
  './ui.js': `
    const M = globalThis.__BOARD_MOCK__;
    export const $ = id => document.getElementById(id);
    export const state = { get config() { return M.config; }, get status() { return M.status; } };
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
    export const slider = o => { const s = make('input', { type: 'range', value: o.value, valueAsNumber: o.value }); s.set = v => { s.value = s.valueAsNumber = v; }; s.out = make('output'); return s; };
    export const hotkey = () => make('input');
    export const keycaps = () => make('span');
    export const empty = () => make('div');
    export const choose = () => make('select');
    export const segments = () => make('div');
    export const toggle = () => make('input');
    export const menu = () => {};
    export const dialog = () => Promise.resolve();
    export const once = f => f;
    export const latest = f => f;
    export const unseen = () => false;
    export const readable = e => String(e);
    export const owner = () => undefined;
    export const onRefresh = f => { M.refreshers.push(f); };
    export const toast = (title, detail, bad) => { M.toasts.push({ title, detail, bad: !!bad }); };
    export const fail = what => e => { M.toasts.push({ title: what, detail: String(e), bad: true }); };
    export const popover = (anchor, cls, ...children) => {
      const pop = make('div', { className: cls }, ...children);
      pop.hidePopover = () => {};
      pop.addEventListener = () => {};
      M.popovers.push(pop);
      return pop;
    };
    export const ask = req => M.askHandler ? M.askHandler(req) : Promise.resolve({ playing: [], used: false });
    export const change = async fn => { fn(M.config); for (const f of M.refreshers) f(); return true; };
    export const invoke = async (cmd, data, opts) => {
      if (cmd === 'drop_sound') { M.dropped.push(opts.headers.name); return { sounds: [{ id: 'dropped1', name: 'Boom', seconds: 1.5, volume: 1, key: '' }], failed: [] }; }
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

// Load Vietnamese locale BEFORE importing board.js & share.js so tr("board.files", "Files") returns "Tệp"
const catalog = JSON.parse(await readFile(new URL('../web/locales.json', import.meta.url), 'utf8'));
const { chooseLanguage } = await import('../web/i18n.js');
chooseLanguage(catalog, 'vi');

const board = await import('../web/board.js');
await import('../web/share.js');

const tick = () => new Promise(r => setImmediate(r));

beforeEach(() => {
  mock.config = { board: { mic: 1, own: 1, even: false, overlap: false, stop_key: '', sounds: [{ id: 's1', name: 'Airhorn', seconds: 2, volume: 1, key: '' }] } };
  mock.status = { sound: true };
  mock.askHandler = null;
  mock.dropped.length = 0;
  mock.toasts.length = 0;
  mock.popovers.length = 0;
  timers.length = 0;
  document.getElementById('board').hidden = false;
});

test('dropping sound files works in Vietnamese and non-board pages still block dropped files', async () => {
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

  // On other pages (board hidden), share.js must still block dropped files in Vietnamese
  document.getElementById('board').hidden = true;
  prevented = false;
  dt.dropEffect = '';
  fireWin({ type: 'dragover', dataTransfer: dt, preventDefault() { prevented = true; } });
  assert.equal(prevented, true, 'window drop guard must block Files in Vietnamese');
  assert.equal(dt.dropEffect, 'none');
});

test('a failed board poll clears stale playing state and backs off from 50ms to 500ms', async () => {
  mock.askHandler = async () => ({ playing: [['s1', 0.5]], used: true });
  board.show();
  await tick();

  const page = document.getElementById('board');
  const pad = page.children.find(c => c.tag === 'ul').children[0];
  const halt = page.children[0].querySelectorAll('button').find(b => b.children.length && b.onclick && !b.className.includes('main') && !b.className.includes('square'));
  assert.equal(pad.classList.contains('on'), true);
  assert.equal(halt.disabled, false);
  assert.equal(lastTimer().ms, 50);

  // Backend poll now fails
  mock.askHandler = async () => { throw 'backend stopped'; };
  lastTimer().f();
  await tick();

  assert.equal(pad.classList.contains('on'), false, 'pad must not stay stuck playing after a failed poll');
  assert.equal(halt.disabled, true, 'Stop button must disable after a failed poll');
  assert.equal(lastTimer().ms, 500, 'polling must back off to 500ms after failure');
});

test('removing an already-gone sound does not throw', async () => {
  board.show();
  await tick();
  const page = document.getElementById('board');
  const pad = page.children.find(c => c.tag === 'ul').children[0];
  const moreBtn = pad.children[1];
  moreBtn.onclick();
  const pop = mock.popovers.at(-1);
  const removeBtn = pop.querySelectorAll('button').find(b => b.className.includes('bad'));

  // Sound is removed elsewhere before user clicks Remove in the open popover
  mock.config.board.sounds = [];
  removeBtn.onclick();
  await tick();
});

import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';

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
    this.textContent = '';
  }
  append(...all) {
    for (const c of all) {
      if (c instanceof El) { c.remove(); c.parent = this; }
      if (c !== undefined && c !== null && c !== false) this.children.push(c);
    }
  }
  appendChild(c) { this.append(c); return c; }
  remove() { if (this.parent) this.parent.children = this.parent.children.filter(c => c !== this); this.parent = undefined; }
  replaceChildren(...all) { for (const c of [...this.children]) if (c instanceof El) c.remove(); this.children = []; this.append(...all); }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
  focus() { document.activeElement = this; }
  querySelectorAll(sel) {
    const out = [];
    const walk = n => {
      for (const c of n.children) {
        if (!(c instanceof El)) continue;
        if (sel === 'button' && c.tag === 'button') out.push(c);
        else if (sel === 'h2' && c.tag === 'h2') out.push(c);
        else if (sel === '.games button' && c.tag === 'button' && n.className === 'games') out.push(c);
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
  getElementById(id) {
    if (id === 'viewer') return null;
    if (!ids.has(id)) { const e = new El('div'); e.id = id; ids.set(id, e); }
    return ids.get(id);
  },
  querySelector: sel => sel === 'main' ? main : null,
  querySelectorAll: () => [],
});
for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) globalThis[k] = events[k].bind(events);
globalThis.localStorage = {};
globalThis.CustomEvent ??= class extends Event { constructor(n, o = {}) { super(n); this.detail = o.detail; } };

const intervals = [];
globalThis.setInterval = (f, ms) => { intervals.push({ f, ms }); return intervals.length; };
globalThis.clearInterval = () => {};

let urlSeq = 0;
const revoked = [];
globalThis.URL = {
  createObjectURL: () => `blob:icon-${++urlSeq}`,
  revokeObjectURL: u => { revoked.push(u); },
};

const mock = {
  config: null,
  status: {},
  presetsHandler: null,
  changeResult: true,
  refreshers: [],
  refreshHandler: null,
  toasts: [],
};
globalThis.__HOME_MOCK__ = mock;

const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const stubMap = {
  './icons.js': 'export const icon = () => "";',
  './presets.js': `
    const M = globalThis.__HOME_MOCK__;
    export const presets = n => M.presetsHandler ? M.presetsHandler(n) : Promise.resolve([{ id: 'p1', name: 'Flat' }]);
    export const pick = async () => '';
    export const tile = () => document.createElement('div');
  `,
  './sonar.js': 'export const show = () => {}, listen = () => {};',
  './board.js': 'export const show = () => {};',
  './moments.js': 'export const show = () => {}, saved = async () => {};',
  './settings.js': 'export const show = () => {}, welcome = () => {};',
  './review.js': 'export const review = () => {};',
  './ui.js': `
    const M = globalThis.__HOME_MOCK__;
    export const $ = id => document.getElementById(id);
    export const state = { get config() { return M.config; }, get status() { return M.status; } };
    export const make = (tag, { icon, data, css, ...props } = {}, ...children) => {
      const e = document.createElement(tag);
      Object.assign(e, props);
      Object.assign(e.dataset, data);
      e.append(...children.filter(c => c !== undefined && c !== null && c !== false));
      return e;
    };
    export const text = (cls, ...t) => make('span', { className: cls, textContent: t.filter(x => typeof x === 'string').join('') }, ...t);
    export const square = (name, label, onclick, cls = 'square') => make('button', { ariaLabel: label, title: label, onclick, className: cls });
    export const redraw = (box, ...c) => box.replaceChildren(...c);
    export const toggle = () => make('input', { type: 'checkbox' });
    export const hotkey = () => make('input');
    export const empty = () => make('div');
    export const search = () => make('input');
    export const menu = () => {};
    export const shutPopup = () => {};
    export const dialog = () => Promise.resolve();
    export const question = async () => true;
    export const once = f => f;
    export const unseen = () => false;
    export const settled = async () => {};
    export const ask = async () => ({});
    export const invoke = async cmd => cmd === 'program_icon' ? new Uint8Array([1, 2, 3]) : {};
    export const onRefresh = f => { M.refreshers.push(f); };
    export const refresh = () => M.refreshHandler ? M.refreshHandler() : Promise.resolve();
    export const toast = (t, d, b) => { M.toasts.push({ t, d, b: !!b }); };
    export const fail = what => e => { M.toasts.push({ t: what, d: String(e), b: true }); };
    export const change = async fn => {
      if (!M.changeResult) return false;
      fn(M.config);
      for (const f of M.refreshers) f();
      return true;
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

const home = await import('../web/home.js');
const app = await import('../web/app.js');

const tick = () => new Promise(r => setImmediate(r));

beforeEach(() => {
  mock.config = {
    general: { theme: '', welcomed: true },
    capture: { enabled: false },
    sound: {
      game: { preset: 'p1' },
      voice: { on: false },
      profiles: {
        enabled: true,
        desktop: 'p1',
        desktop_key: '',
        games: [
          { name: 'Game A', exe: 'C:/games/a.exe', preset: 'p1', key: '' },
          { name: 'Game B', exe: 'C:/games/b.exe', preset: 'p1', key: '' },
        ],
      },
    },
  };
  mock.status = { profile: '' };
  mock.presetsHandler = null;
  mock.changeResult = true;
  mock.refreshHandler = null;
  mock.toasts.length = 0;
  revoked.length = 0;
  document.getElementById('home').hidden = false;
  document.getElementById('home').replaceChildren();
});

test('Home recovers on the next refresh after a failed preset list load and reports repeated failures only once', async () => {
  let failuresLeft = 3;
  mock.presetsHandler = async () => {
    if (failuresLeft-- > 0) throw 'backend busy';
    return [{ id: 'p1', name: 'Flat' }];
  };
  home.show();
  await tick();
  assert.equal(document.getElementById('home').children.length, 0, 'failed first load leaves page empty');
  assert.equal(mock.toasts.length, 1, 'first failure reports one error toast');

  // Two more failing refreshes must retry quietly without repeating the toast
  for (const f of mock.refreshers) f();
  await tick();
  for (const f of mock.refreshers) f();
  await tick();
  assert.equal(mock.toasts.length, 1, 'repeated preset failures must not spam toasts');

  // Next refresh succeeds and renders Home
  for (const f of mock.refreshers) f();
  await tick();
  assert.ok(document.getElementById('home').children.length > 0, 'Home must recover on next refresh after failure');
});

test('a late preset response from an earlier profile click or before leaving Home never overwrites the newer view', async () => {
  home.show();
  await tick();

  // Click Game A while its presets() call hangs, then click Game B which resolves immediately
  const gameButtons = document.getElementById('home').querySelectorAll('.games button');
  const btnA = gameButtons[1], btnB = gameButtons[2];
  let resolveA;
  let calls = 0;
  mock.presetsHandler = () => {
    calls++;
    if (calls === 1) return new Promise(r => { resolveA = r; });
    return Promise.resolve([{ id: 'p1', name: 'Flat' }]);
  };

  btnA.onclick();
  btnB.onclick();
  await tick();
  assert.equal(document.getElementById('home').querySelectorAll('h2')[0].textContent, 'Game B');

  // Now Game A's stale presets() resolves late
  resolveA([{ id: 'p1', name: 'Flat' }]);
  await tick();
  assert.equal(document.getElementById('home').querySelectorAll('h2')[0].textContent, 'Game B', 'stale draw must not overwrite Game B');

  // Start another draw and leave Home before presets() resolves
  let resolveHidden;
  mock.presetsHandler = () => new Promise(r => { resolveHidden = r; });
  document.getElementById('home').replaceChildren();
  home.show();
  document.getElementById('home').hidden = true;
  resolveHidden([{ id: 'p1', name: 'Flat' }]);
  await tick();
  assert.equal(document.getElementById('home').children.length, 0, 'hidden Home must not be redrawn by a late response');
});

test('a failed profile removal keeps the game selected, and a successful removal revokes its icon object URL', async () => {
  home.show();
  await tick();

  // Select Game A
  const btnA = document.getElementById('home').querySelectorAll('.games button')[1];
  btnA.onclick();
  await tick();
  assert.equal(document.getElementById('home').querySelectorAll('h2')[0].textContent, 'Game A');

  // Fail the removal
  mock.changeResult = false;
  const removeBtn = document.getElementById('home').querySelectorAll('button').find(b => b.ariaLabel === 'Remove Game A');
  await removeBtn.onclick();
  await tick();
  assert.equal(document.getElementById('home').querySelectorAll('h2')[0].textContent, 'Game A', 'failed remove must keep Game A selected');
  assert.equal(revoked.length, 0);

  // Now succeed the removal
  mock.changeResult = true;
  await removeBtn.onclick();
  await tick();
  assert.equal(document.getElementById('home').querySelectorAll('h2')[0].textContent, 'Desktop');
  assert.equal(revoked.length, 1, 'removed game icon object URL must be revoked');
});

test('app.go falls back to sonar for an unknown page and does not stack overlapping interval refreshes', async () => {
  assert.doesNotThrow(() => app.go('unknown-page'));
  assert.equal(localStorage.page, 'sonar');
  assert.equal(document.getElementById('sonar').hidden, false);

  let resolveRefresh;
  let refreshCount = 0;
  mock.refreshHandler = () => { refreshCount++; return new Promise(r => { resolveRefresh = r; }); };
  const tickInterval = intervals.at(-1).f;
  tickInterval();
  tickInterval();
  assert.equal(refreshCount, 1, 'interval must not start a second refresh while one is in flight');
  resolveRefresh();
  await tick();
  tickInterval();
  assert.equal(refreshCount, 2);
});

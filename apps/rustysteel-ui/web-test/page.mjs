// A small page for the real modules: elements that keep what they are given, and a main process that answers as a test says.
class Element {
  constructor(tag) { Object.assign(this, { tag, children: [], dataset: {}, style: { setProperty() {} }, classList: { toggle() {}, add() {} }, words: '', writes: 0, _detached: false }); }
  get isConnected() { if (this._connected !== undefined) return this._connected; return this.parent ? this.parent.isConnected : !this._detached; }
  set isConnected(v) { this._connected = v; }
  get firstChild() { return this.children[0]; }
  get firstElementChild() { return this.children.find(c => c instanceof Element) ?? null; }
  get valueAsNumber() { return Number(this.value); }
  select() {}
  get textContent() { return this.words + this.children.map(c => c.textContent ?? c).join(''); }
  set textContent(v) { this.children = []; this.words = String(v); this.writes++; }
  setAttribute(k, v) { this[k] = v; }
  addEventListener() {}
  removeEventListener() {}
  get parentElement() { return this.parent ?? null; }
  append(...all) { for (const c of all) { if (c instanceof Element) { c.remove(); c.parent = this; c._detached = false; } this.children.push(c); } }
  prepend(...all) { const rest = this.children; this.children = []; this.append(...all); this.children.push(...rest); }
  appendChild(c) { this.append(c); return c; }
  // As in a browser, what leaves the page loses the focus.
  remove() { if (this.contains(document.activeElement)) document.activeElement = document.body; if (this.parent) { this.parent.children = this.parent.children.filter(c => c !== this); this._detached = true; } this.parent = undefined; }
  replaceChildren(...all) { for (const c of [...this.children]) if (c instanceof Element) c.remove(); this.children = []; this.words = ''; this.append(...all); }
  contains(e) { for (; e; e = e.parent) if (e === this) return true; return false; }
  /// Knows names of tags only
  querySelectorAll(selector) { const tags = selector.split(',').map(s => s.trim()); return this.children.flatMap(c => c instanceof Element ? [...tags.includes(c.tag) ? [c] : [], ...c.querySelectorAll(selector)] : []); }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
  matches() { return false; }
  checkVisibility() { for (let e = this; e; e = e.parent) if (e.hidden) return false; return this.isConnected; }
  focus() { document.activeElement = this; }
  showPopover() {}
}
const body = new Element('body'), main = new Element('main'), ids = new Map(), events = new EventTarget();
globalThis.document = Object.assign(new EventTarget(), {
  body, documentElement: new Element('html'), activeElement: body, hidden: false,
  createElement: tag => new Element(tag),
  createElementNS: (_, tag) => new Element(tag),
  getElementById(id) { if (id === 'viewer') return null; if (!ids.has(id)) ids.set(id, new Element('div')); return ids.get(id); },
  querySelector: selector => selector === 'main' ? main : null,
  querySelectorAll: () => [],
});
for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) globalThis[k] = events[k].bind(events);
globalThis.matchMedia = () => ({ matches: false, addEventListener() {} });
globalThis.localStorage = {};

export const page = { config: {}, status: {}, answers: {}, requests: [] };
globalThis.window = { __TAURI__: { core: { Channel: function () {}, async invoke(command, { request } = {}) {
  if (command !== 'ask') return;
  page.requests.push(request);
  if (page.answers[request.type]) return page.answers[request.type](request);
  return { config: structuredClone(page.config), revision: 1, status: structuredClone(page.status) };
} } } };

// No timer runs by itself, so no test waits for a message to close.
const timers = new Map();
let last = 0;
globalThis.setTimeout = f => { timers.set(++last, f); return last; };
globalThis.clearTimeout = id => { timers.delete(id); };
globalThis.setInterval = () => 0;
globalThis.clearInterval = () => {};
export const runTimers = () => { const due = [...timers.values()]; timers.clear(); for (const f of due) f(); };
/// Ends when everything that waits for nothing else is done
export const tick = () => new Promise(done => setImmediate(done));

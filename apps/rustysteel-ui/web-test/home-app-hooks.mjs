// Stubs the modules beside home.js and app.js for home-app.test.mjs.
const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const STUBS = {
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

export function resolve(specifier, context, nextResolve) {
  if (WEB.test(context.parentURL ?? '') && specifier in STUBS) {
    return { url: `data:text/javascript,${encodeURIComponent(STUBS[specifier])}`, shortCircuit: true };
  }
  return nextResolve(specifier, context);
}
export function load(url, context, nextLoad) {
  return nextLoad(url, WEB.test(url) ? { ...context, format: 'module' } : context);
}

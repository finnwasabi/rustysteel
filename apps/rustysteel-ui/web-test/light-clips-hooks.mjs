// Stubs the modules beside moments.js and editor.js for light-clips.test.mjs.
const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const STUBS = {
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
    export const question = async o => M.questionHandler ? M.questionHandler(o) : true;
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
      if (cmd === 'clip_details') return M.detailsHandler ? M.detailsHandler(args) : { seconds: 30, height: 1080, fps: 60 };
      if (cmd === 'edit_clip') return M.editHandler ? M.editHandler(args) : undefined;
      if (cmd === 'delete_clip') return M.deleteHandler ? M.deleteHandler(args) : undefined;
      return {};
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

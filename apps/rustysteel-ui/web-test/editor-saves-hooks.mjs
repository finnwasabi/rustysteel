// Stubs the modules beside moments.js, editor.js and share.js for editor-saves.test.mjs.
const WEB = /\/web\/[^/]+\.js(\?.*)?$/;
const STUBS = {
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
    export const toggle = (l, on, cb) => { const i = make('input', { type: 'checkbox', checked: !!on, ariaLabel: l }); i.onchange = () => cb?.(i.checked); return i; };
    export const hotkey = () => make('input');
    export const keycaps = () => make('span');
    export const empty = () => make('div');
    export const popover = () => null;
    export const shutPopup = () => {};
    export const menu = (a, items) => { M.menus.push(items); };
    export const dialog = (cls, build) => {
      M.dialogs++;
      // With a handler it stays open, with what it shows, until it is closed.
      if (!M.dialogHandler) return Promise.resolve();
      return new Promise(done => { const box = make('dialog', { className: cls }), close = v => { box.remove(); done(v); }; box.append(...build(close)); M.dialogHandler({ cls, box, close }); });
    };
    export const question = async () => true;
    export const once = f => f;
    export const onRefresh = () => {};
    export const change = async () => true;
    export const ask = async () => ({});
    export const thrift = () => 1;
    export const readable = e => String(e);
    export const unseen = () => false;
    export const durable = w => w;
    export const state = M.state = { config: { capture: { clip_seconds: 60, height: 1080, fps: 60, bitrate_kbps: 20000, codec: 'h264', save_hotkey: '', auto: { enabled: false } } }, status: {} };
    export const toast = (title, detail, bad, action) => { M.toasts.push({ title, detail, bad: !!bad, action }); };
    export const fail = what => e => { M.toasts.push({ title: what, detail: String(e), bad: true }); };
    export const invoke = async (cmd, args, options) => {
      M.invokes.push([cmd, args, options]);
      if (cmd === 'prepared' && M.preparedHandler) return M.preparedHandler(args);
      if (cmd === 'drag_clip' && M.dragHandler) return M.dragHandler(options);
      if (cmd === 'delete_clip' && M.deleteHandler) return M.deleteHandler(args);
      if (cmd === 'edit_clip') return M.editHandler ? M.editHandler(args) : undefined;
      if (cmd === 'clip_tracks') return M.tracksHandler ? M.tracksHandler(args) : { width: 1920, height: 1080, seconds: 30, sounds: ['Game'] };
      if (cmd === 'clip_details') return { seconds: 30, height: 1080, fps: 60 };
      if (cmd === 'export_clip') return M.exportHandler ? M.exportHandler(args) : { id: 'made1', name: 'out.mp4', seconds: 10, bytes: 1000 };
      if (cmd === 'clips') return M.clipsHandler ? M.clipsHandler() : { folder: 'C:/clips', clips: [], free: 1e10, total: 1e11, memory: 2e9 };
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

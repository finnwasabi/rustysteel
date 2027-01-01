// Everything sonar.js imports, without a window: the answers of the main process come when a test says so.

/// An element that takes any property and any call
export function fake() {
  const store = new Map();
  return new Proxy(function () {}, {
    get(_, k) {
      if (store.has(k)) return store.get(k);
      if (k === Symbol.iterator) return function* () {};
      if (k === Symbol.toPrimitive) return () => '';
      if (k === 'then') return undefined;
      if (k === 'hidden' || k === 'isConnected') return false;
      const v = fake();
      store.set(k, v);
      return v;
    },
    set(_, k, v) { store.set(k, v); return true; },
    apply: () => fake(),
  });
}

let events = new EventTarget();
export const T = {};
export function restart() {
  events = new EventTarget();
  Object.assign(T, {
    config: { general: {}, sound: { game: { preset: 'A' }, chat: { preset: 'C' } } },
    lists: { read: 0, 1: [{ id: 'A', name: 'A', favourite: true }, { id: 'B', name: 'B', favourite: true }], 3: [{ id: 'C', name: 'C', favourite: true }] },
    listFails: 0, gets: [], saves: [], toasts: [], sliders: [], buttons: [], refreshers: [], elements: new Map(), onRefreshCall: null, onSave: null, onReset: null, onRename: null, onUse: null, cacheLists: false, knownLists: new Map(), onCopy: null, onRemove: null, onStar: null, onToFile: null, forgets: 0, freshReads: 0,
    requests: [], commands: [], questions: [], confirm: true, requestError: null, missing: {}, faders: new Map(), nodes: [], popovers: [], toggles: [], screens: undefined,
    previewResult: null, folderCheck: null, durables: [], responses: {}, requestErrors: {}, menus: [], choices: [], hotkeys: [], segments: [], editing: false, dialogHandler: null,
  });
  globalThis.localStorage = {};
  document.activeElement = null;
  state.config = T.config;
  state.status = { source: {}, update: {} };
}

globalThis.document = fake();
if (!globalThis.CustomEvent) globalThis.CustomEvent = class extends Event {
  constructor(name, options = {}) { super(name, options); this.detail = options.detail; }
};
globalThis.localStorage = {};
globalThis.window = { __TAURI__: { core: { Channel: function () {} } } };
globalThis.addEventListener = (...a) => events.addEventListener(...a);
globalThis.dispatchEvent = (...a) => events.dispatchEvent(...a);

// ui.js
export const state = {};
export const $ = id => { if (!T.elements.has(id)) T.elements.set(id, fake()); return T.elements.get(id); };
export function ask(request) {
  T.requests.push(request);
  if (request.type in T.requestErrors) return Promise.reject(T.requestErrors[request.type]);
  if (request.type in T.responses) return Promise.resolve(T.responses[request.type]);
  if (['restore_sonar', 'desktop_capture', 'set_recording_enabled'].includes(request.type) && T.requestError) return Promise.reject(T.requestError);
  if (request.type === 'get_config') return Promise.resolve({config:structuredClone(state.config)});
  if (request.type === 'get_preset') return new Promise((resolve, reject) => T.gets.push({ id: request.id, resolve, reject }));
  if (request.type === 'save_preset') {
    T.saves.push({ id: request.id, data: request.data });
    if (T.onSave) return T.onSave(request);
    return Promise.resolve({ curve: [0, 0], changed: true, original: request.data });
  }
  return Promise.resolve({});
}
export const make = (tag, { icon, data, css, ...props } = {}, ...children) => {
  const e = fake();
  Object.assign(e, { tag, children, dataset: data || {}, attributes: {} }, props);
  e.setAttribute = (key, value) => { e.attributes[key] = value; };
  T.nodes.push(e);
  if (tag === 'button') T.buttons.push(e);
  if (tag === 'input' && props.type === 'range') T.faders.set(props.ariaLabel, e);
  return e;
};
export const fail = what => e => { T.toasts.push(`${what}: ${e}`); };
export const onRefresh = f => { T.refreshers.push(f); };
export const refresh = async () => T.onRefreshCall?.();
export const change = async edit => { edit(state.config); for (const f of T.refreshers) f(); return true; };
export const slider = options => { const s = fake(); s.out = fake(); T.sliders.push({ ...options, node: s }); return s; };
export const latest = (send, key) => T.latest ? T.latest(send, key) : Object.assign(value => send(value), { pending: () => null });
export const durable = work => { T.durables.push(work); return work; };
export const follow = control => control;
export const square = (name, label, onclick) => make('button', { ariaLabel: label, onclick });
export const decibels = v => `${v} dB`;
export const readable = e => String(e?.message ?? e);
export const unseen = () => false;
export const question = async options => { T.questions.push(options); return T.confirm; };
export const invoke = async (name, args) => {
  T.commands.push([name, args]);
  if (name === 'check_folder') return T.folderCheck?.(args);
  if (name === 'monitor_previews') return T.previewResult?.(args);
  if (name === 'screens') {
    if (T.screens instanceof Error) throw T.screens;
    return T.screens;
  }
};
export const dialog = (name, build) => T.dialogHandler ? new Promise(resolve => T.dialogHandler(name, build(resolve))) : build(() => {});
export const once = f => f;
export const redraw = (box, ...children) => { box.children = children; };
export const menu = (_, items) => { T.menus.push(items); }, toast = (title, detail) => { T.toasts.push(title + ': ' + detail); };
export const inUse = () => T.editing;
export const thrift = c => c === 'hevc' ? 0.75 : c === 'av1' ? 0.6 : 1;
export const choose = (label, options, value, edit) => { T.choices.push({ label, options, value, edit }); return fake(); };
export const hotkey = (label, get, edit) => { const node = fake(); T.hotkeys.push({ label, get, edit, node }); return node; };
export const segments = (label, options, value, edit) => { T.segments.push({ label, options, value, edit }); return fake(); };
export const popover = (anchor, kind, ...children) => {
  const pop = { anchor, kind, children };
  T.popovers.push(pop);
  const node = fake();
  node.hidePopover = () => { pop.requestsAtClose = [...T.requests]; };
  return node;
};
export const keycaps = keys => make('span', { className: 'keycaps', keys });
export const boost = fake, empty = fake, search = fake, text = fake;
export const toggle = (label, on, edit) => { T.toggles.push({ label, on, edit }); return fake(); };

// presets.js
export const CHANNELS = [[1, 'Game', 'game'], [3, 'Chat', 'chat'], [4, 'Media', 'media'], [5, 'Aux', 'aux'], [2, 'Mic', 'mic']];
export const channel = number => CHANNELS.find(c => c[0] === number);
export async function presets(number, fresh = false) {
  T.lists.read++;
  if (fresh) T.freshReads++;
  if (T.listFails > 0) { T.listFails--; throw 'The list could not be read'; }
  if (T.cacheLists) {
    if (fresh || !T.knownLists.has(number)) T.knownLists.set(number, structuredClone(T.lists[number]));
    return T.knownLists.get(number);
  }
  return T.lists[number];
}
export const forget = () => { T.forgets++; T.knownLists.clear(); }, origin = () => 'My preset', svg = fake, tile = fake;
const immediately = action => action();
export const use = (number, id, when=()=>true) => { const apply=()=>change(c => { if(when(c)) c.sound[channel(number)[2]].preset = id; }); return T.onUse ? T.onUse(number,id,apply) : apply(); }, copy = async (p, order = immediately) => T.confirm && order(() => T.onCopy?.(p)), fromFile = async () => {}, pick = async () => {}, remove = async (p, order = immediately) => order(() => T.onRemove?.(p)), rename = async (p, order = immediately) => order(() => T.onRename?.(p)), reset = async (p, order = immediately) => order(() => T.onReset?.(p)), star = async (p, order = immediately) => order(() => T.onStar?.(p)), toFile = async (p, order = immediately) => order(() => T.onToFile?.(p));

// settings.js, setup.js, fit.js, voice.js, changer.js, meter.js and icons.js
export const devices = async () => [], importSonar = () => {}, ordered = () => [], prefer = () => {}, sound = () => {};
export const missing = () => T.missing, startup = () => {};
export const find = () => {}, HEAD = '';
export const check = fake, voice = () => [];
export const changer = fake, studio = fake, tuningSummary = fake, meter = fake, icon = fake;

export const settled = async () => {};

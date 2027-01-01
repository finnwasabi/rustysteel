import { t as tr } from './i18n.js';
// What every page shares: the link to the main process, the settings, and the controls that open over the page.
import { icon } from './icons.js';

export const $ = id => document.getElementById(id);

/// `icon`, `data` and `css` are special, everything else is a property of the element.
export function make(tag, { icon: name, data, css, ...props } = {}, ...children) {
  const e = document.createElement(tag);
  Object.assign(e, props);
  Object.assign(e.dataset, data);
  for (const k in css) e.style.setProperty(k, css[k]);
  if (name) e.prepend(icon(name));
  e.append(...children.filter(c => c !== undefined && c !== null && c !== false));
  return e;
}
/// Fills a part of the page anew. Whoever uses the keyboard stays on the same control.
export function redraw(box, ...children) {
  const name = e => e.ariaLabel || e.textContent, now = document.activeElement, was = box.contains(now) && name(now);
  box.replaceChildren(...children);
  if (!was) return;
  back = now !== waits;
  [...box.querySelectorAll('button, input, select, [tabindex]')].find(e => name(e) === was)?.focus({ preventScroll: true });
  back = false;
}
/// True while a control gets the focus only because it was there before. A hotkey field does not wait for keys then.
let back = false;
/// Somebody types, drags or presses a new hotkey in `box`, so it must not be drawn anew. Only having the focus is nothing of that.
export function inUse(box) {
  const e = document.activeElement;
  return box.contains(e) && (e === waits || e.matches('select:open, textarea, input:is([type=text], [type=number], [type=search]):not(.keys), input[type=range]:active') || Date.now() - (e.held || 0) < 600);
}
/// Does nothing while it is still at work, so that a double click does not open two dialogs.
export const once = f => {
  let busy = false;
  return async (...all) => {
    if (busy) return;
    busy = true;
    try { return await f(...all); } finally { busy = false; }
  };
};
export const text = (className, ...t) => make('span', { className }, ...t);
/// A button that is only an icon, so it needs a name for people who cannot see it.
export const square = (name, label, onclick, className = 'square plain') => make('button', { icon: name, ariaLabel: label, title: label, onclick, className });

export const invoke = (command, args, options) => window.__TAURI__.core.invoke(command, args, options);
export async function ask(request) {
  const r = await invoke('ask', { request });
  if (r.type === 'error') throw r.message;
  return r;
}

// Settings and status

export const state = { config: undefined, status: undefined };
const listeners = [];
export const onRefresh = f => { listeners.push(f); if (state.config) f(); };
let lost = false;
export async function refresh() {
  const look = async () => {
    const [c, s] = [await ask({ type: 'get_config' }), await ask({ type: 'status' })];
    state.config = c.config;
    state.status = s.status;
  };
  try {
    // A connection that has broken is opened again by the second try.
    await look().catch(look);
  } catch (e) {
    if (!lost) dispatchEvent(new CustomEvent('lost', { detail: true }));
    lost = true;
    return;
  }
  for (const f of listeners) f();
  if (lost) dispatchEvent(new CustomEvent('lost', { detail: false }));
  lost = false;
}

// One change after the other, or two quick ones would overwrite each other. Answers false when it was not saved.
let queue = Promise.resolve();
/// The part of the bitrate of H.264 that a format needs to look the same
export const thrift = codec => codec === 'hevc' ? 0.75 : 1;
export const change = edit => queue = queue.then(async () => {
  let saved = true;
  try {
    // Ask again first, because a key or the tray may have changed the settings since the last look. When that happens in between,
    // the answer is that these are old, and the edit is made once more. So `edit` may run several times.
    for (let tries = 0, done; !done; tries++) {
      const { config, revision } = await ask({ type: 'get_config' });
      edit(config);
      done = (await ask({ type: 'set_config', config, revision })).type !== 'old';
      if (!done && tries > 20) throw tr("ui.something_else_keeps_changing_the_settings", "Something else keeps changing the settings.");
    }
  } catch (e) {
    saved = false;
    toast(tr("ui.setting_not_saved", "Setting not saved"), e, true);
    dispatchEvent(new Event('unsaved'));
  }
  await refresh();
  return saved;
});

/// What is saved in several steps, from its start on, so that closing and reloading wait for all of it. It must not wait for `settled` itself.
const saves = new Set();
export function durable(work) {
  const p = Promise.resolve(work).catch(() => {}).then(() => { saves.delete(p); });
  saves.add(p);
  return work;
}
/// Ends when all settings are saved, also those that were changed while it waited
export const settled = async () => {
  for (let now; now !== queue || saves.size;) {
    now = queue;
    await Promise.allSettled([now, ...saves]);
  }
};

let away = false;
/// Nobody can see the page. A minimised window does not count as hidden for the page, so the window tells.
export const unseen = () => away || document.hidden;
addEventListener('away', e => { away = e.detail; if (!away) refresh(); });

/// Where the page says that nothing works, a message for each thing that does not would only repeat it. The editor and dialogs lie above that.
export const fail = what => e => { if (!lost || document.querySelector('#viewer, dialog[open]')) toast(what, readable(e), true); };
/// What went wrong, without the number that Windows gives it
export const readable = e => String(e?.message ?? e).replace(/\s*\(os error -?\d+\)/g, '');

/// Keep the newest value per target while a send is in flight.
export function latest(send, key) {
  const pending = key && new Map();
  let busy = false, next, active, draining;
  const enqueue = async value => {
    if (pending) pending.set(key(value), value);
    else next = { value };
    if (busy) return;
    busy = true;
    draining = durable((async () => {
      try {
        while (pending ? pending.size : next) {
          let item;
          if (pending) {
            active = pending.keys().next().value;
            item = pending.get(active);
            pending.delete(active);
          } else {
            item = next.value;
            next = undefined;
          }
          try { await send(item); } catch (e) { fail(tr("ui.not_changed", "Not changed"))(e); }
        }
      } finally { busy = false; active = undefined; draining = undefined; }
    })());
    await draining;
  };
  if (pending) enqueue.pending = id => busy && (active === id || pending.has(id)) ? draining : null;
  return enqueue;
}

// Messages

/// `action` is [label, function] for a button below the text.
export function toast(title, detail = '', bad = false, action) {
  const box = $('toasts');
  const t = make('div', { className: `toast${bad ? ' bad' : ''}`, icon: bad ? 'alert' : 'check' },
    make('div', {}, make('h3', { textContent: title }), detail && make('p', { className: 'dim', textContent: detail }), action && make('button', { className: 'act', textContent: action[0], onclick: () => { close(); action[1](); } })),
    square('close', tr("ui.dismiss", "Dismiss"), () => close(), 'plain'));
  const close = () => { t.remove(); if (!box.children.length && box.matches(':popover-open')) box.hidePopover(); };
  while (box.children.length > 3) box.firstChild.remove();
  box.append(t);
  // Shown anew, so that it lies above a dialog that opened after it.
  if (box.matches(':popover-open')) box.hidePopover();
  box.showPopover();
  setTimeout(close, bad || action ? 12000 : 5000);
}

// Names that are cut off can be read in full with the mouse on them.
addEventListener('pointerover', e => {
  const b = e.target.closest?.('button'), name = b?.querySelector('.cut');
  if (name && !b.title) name.title = name.scrollWidth > name.clientWidth ? name.textContent : '';
});

// Popups

let opened;
/// Opens next to `anchor`. A second click on the anchor closes it again.
export function popover(anchor, className, ...children) {
  if (opened?.anchor === anchor && opened.pop.matches(':popover-open')) return opened.pop.hidePopover();
  const pop = make('div', { className: `pop ${className}`, popover: 'auto' }, ...children);
  // Inside a dialog it must be a part of it, or a click on it counts as one beside the dialog and closes that.
  (anchor.closest('dialog') ?? document.body).append(pop);
  anchor.ariaExpanded = 'true';
  // What it shows is not true when a change was not saved. Opened again, it is.
  const shut = () => pop.hidePopover();
  addEventListener('unsaved', shut);
  pop.addEventListener('toggle', e => {
    if (e.newState !== 'closed') return;
    removeEventListener('unsaved', shut);
    if (opened?.anchor !== anchor || opened?.pop === pop) anchor.ariaExpanded = null;
    if (pop.contains(document.activeElement)) anchor.focus();
    setTimeout(() => { pop.remove(); if (opened?.pop === pop) opened = undefined; }, 200);
  });
  // The press that closes it comes before the click on the anchor, which must not open it again.
  pop.showPopover({ source: anchor });
  opened = { anchor, pop };
  return pop;
}

/// For when what the popup belongs to goes away without a click.
export const shutPopup = () => { if (opened?.pop.matches(':popover-open')) opened.pop.hidePopover(); };

/// Items are [label, icon, action, { bad, checked, off }], or nothing for a line between groups.
export function menu(anchor, items, className = '') {
  const pop = popover(anchor, className, ...items.map(item => {
    if (!item) return make('hr');
    const [label, name, action, { bad, checked, off } = {}] = item;
    const b = make('button', { icon: name, className: bad ? 'bad' : '', disabled: !!off, role: checked === undefined ? 'menuitem' : 'menuitemradio' }, text('cut', label));
    if (checked !== undefined) { b.ariaChecked = checked; if (checked) b.append(icon('check')); }
    // A dialog that opens now gives the focus back to what has it, and this menu is gone by then.
    b.onclick = () => { anchor.focus({ preventScroll: true }); pop.hidePopover(); action(); };
    return b;
  }));
  if (!pop) return;
  pop.role = 'menu';
  const all = [...pop.querySelectorAll('button:enabled')];
  pop.onkeydown = e => {
    const at = all.indexOf(document.activeElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: -1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    all.at(to % all.length).focus();
  };
  all[0]?.focus({ focusVisible: false });
}

/// `build(close)` gives the content. The promise ends with what `close` gets, or nothing when it is dismissed.
export function dialog(className, build) {
  return new Promise(done => {
    let answer;
    // The second press of a double click must neither close it nor choose what happens to appear below the mouse.
    const d = make('dialog', { className, closedBy: 'closerequest' }), early = e => { if (e.detail > 1) { e.preventDefault(); e.stopPropagation(); } };
    d.addEventListener('click', early, true);
    setTimeout(() => { d.closedBy = 'any'; d.removeEventListener('click', early, true); }, 500);
    d.append(...build(a => { answer = a; d.close(); }));
    d.onclose = () => { setTimeout(() => d.remove(), 200); done(answer); };
    document.body.append(d);
    d.showModal();
  });
}
/// With `value` it asks for a text, and answers it. Without, it answers true.
export const question = ({ title, detail, action, bad, value }) => dialog('', close => {
  const input = value !== undefined && make('input', { type: 'text', value, ariaLabel: title, maxLength: 80, autofocus: true });
  const send = () => input ? input.value.trim() && close(input.value.trim()) : close(true);
  if (input) {
    // Enter ends a word in some languages first. Without preventDefault it would also press the button that gets the focus back.
    input.onkeydown = e => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); send(); } };
    setTimeout(() => input.select());
  }
  return [make('h2', { textContent: title }), detail && make('p', { textContent: detail }), input,
    make('div', { className: 'buttons' }, make('button', { textContent: tr("ui.cancel", "Cancel"), onclick: () => close() }),
      make('button', { textContent: action, className: bad ? 'danger' : 'main', onclick: send }))].filter(Boolean);
});

/// Controls that belong to a setting follow it when it is changed elsewhere, but not while somebody moves them.
export function follow(control, get) {
  onRefresh(() => {
    const now = get(state.config);
    if (control.type === 'checkbox') { control.checked = now; control.told = (control.told || 0) + 1; }
    else if (Date.now() - (control.held || 0) > 600 && control.matches?.(':active') !== true && (control.typing === true || control.valueAsNumber !== now)) control.set(now);
  });
  if (control.type !== 'checkbox') addEventListener('unsaved', () => {
    control.held = 0;
    if (state.config) control.set(get(state.config));
  });
  return control;
}

// Controls

/// A slider whose colour starts at `zero`. `write` gives the text beside it, and where that is a number it can be typed too.
export function slider({ least, most, step = 1, value, zero = least, label, write, oninput }) {
  const at = v => (v - least) / (most - least); // a zero between the ends is always in the middle
  const input = make('input', { type: 'range', min: least, max: most, step, ariaLabel: label, className: zero > least && zero < most ? 'middle' : '', css: { '--o': zero === least ? '0%' : zero === most ? '100%' : '50%' } });
  const out = write && make('output');
  const low = out && parseFloat(write(least)), high = out && parseFloat(write(most));
  let pending;
  if (high > low) {
    out.title = tr("ui.double_click_to_type_a_number", "Double click to type a number");
    out.ondblclick = () => {
      if (input.disabled || out.firstElementChild) return;
      const initial = String(parseFloat(out.textContent));
      let touched = false;
      const field = make('input', { type: 'text', inputMode: 'decimal', className: 'typed', ariaLabel: label, value: initial });
      field.oninput = () => { touched = true; };
      const done = keep => {
        field.onblur = null;
        input.typing = false;
        const text = String(field.value);
        const changed = touched || text !== initial;
        const m = keep && changed && text.trim().replace(',', '.').match(/^([+-]?(?:\d+\.?\d*|\.\d+))(?:\s*[a-zA-Z%]+)?$/);
        const v = m ? Number(m[1]) : NaN;
        if (!Number.isFinite(v)) return input.set(pending !== undefined ? pending : input.value);
        pending = undefined;
        input.value = least + (v - low) / (high - low) * (most - least);
        input.oninput();
      };
      field.onblur = () => done(true);
      field.onkeydown = e => {
        e.stopPropagation();
        if (e.key !== 'Enter' && e.key !== 'Escape') return;
        e.preventDefault();
        done(e.key === 'Enter');
        input.focus({ focusVisible: false });
      };
      pending = undefined;
      input.typing = true;
      out.replaceChildren(field);
      field.select();
    };
  }
  input.set = v => {
    if (input.typing) { pending = v; return; }
    pending = undefined;
    input.value = v;
    input.style.setProperty('--v', at(input.valueAsNumber));
    if (out) input.ariaValueText = out.textContent = write(input.valueAsNumber);
  };
  input.oninput = () => { input.held = Date.now(); input.set(input.value); oninput(input.valueAsNumber); };
  // A double click brings it back, as on a mixing desk.
  input.ondblclick = () => { if (input.disabled) return; input.held = Date.now(); input.set(zero); oninput(zero); };
  input.set(value ?? zero);
  input.out = out;
  return input;
}
/// The boost of the microphone. It is in two places, and both move together.
const boosts = new Set();
export function boost() {
  const s = slider({ least: 0, most: 30, step: 1, value: state.config?.sound.mic_boost || 0, label: tr("ui.microphone_boost", "Microphone boost"), write: decibels, oninput: v => send(v) });
  boosts.add(s);
  return s;
}
const send = latest(v => change(c => { c.sound.mic_boost = v; }));
onRefresh(() => { for (const s of boosts) if (Date.now() - (s.held || 0) > 600 && s.matches?.(':active') !== true && (s.typing === true || s.valueAsNumber !== state.config.sound.mic_boost)) s.set(state.config.sound.mic_boost); });
addEventListener('unsaved', () => { for (const s of boosts) { s.held = 0; if (state.config) s.set(state.config.sound.mic_boost); } });
export const decibels = v => `${v > 0 ? '+' : ''}${Math.round(v * 10) / 10} dB`;

/// `onchange` may answer a promise. When that ends with false, the control goes back to what it was.
export function toggle(label, on, onchange) {
  const i = make('input', { type: 'checkbox', checked: on, ariaLabel: label });
  // `told` counts what the settings have said meanwhile, and they are right. Of several quick changes only the last one goes back.
  let kept = on, pending = 0, turn = 0;
  i.onchange = async () => {
    const tried = i.checked, mine = ++turn, told = i.told;
    if (!pending++) kept = !tried;
    try {
      if (await onchange(tried) !== false) kept = tried;
      else if (mine === turn && i.told === told && i.checked === tried) i.checked = kept;
    } finally { pending--; }
  };
  return i;
}

/// `options` are [value, label]
export function choose(label, options, value, onchange) {
  const s = make('select', { ariaLabel: label }, ...options.map(([value, textContent]) => make('option', { value, textContent })));
  s.value = value;
  let turn = 0;
  s.onchange = async () => { const v = s.value, mine = ++turn; if (await onchange(v) !== false) value = v; else if (mine === turn) s.value = value; };
  return s;
}
export function segments(label, options, value, onchange) {
  const box = make('div', { className: 'segments', role: 'group', ariaLabel: label });
  box.set = v => { for (const b of box.children) b.ariaPressed = b.dataset.value === String(v); };
  let turn = 0;
  box.append(...options.map(([v, t, name]) => make('button', { data: { value: v }, icon: name, ariaLabel: name ? t : null, title: name ? t : '', onclick: async () => { box.set(v); const mine = ++turn; if (await onchange(v) !== false) value = v; else if (mine === turn) box.set(value); } }, ...name ? [] : [t])));
  box.set(value);
  return box;
}

const NAMED = ['Insert', 'Delete', 'Home', 'End', 'PageUp', 'PageDown', 'Pause', 'PrintScreen', 'ArrowLeft', 'ArrowUp', 'ArrowRight', 'ArrowDown', 'Semicolon', 'Equal', 'Comma', 'Minus', 'Period', 'Slash', 'Backquote', 'BracketLeft', 'Backslash', 'BracketRight', 'Quote'];
const SIGNS = { ArrowLeft: 'Left', ArrowUp: 'Up', ArrowRight: 'Right', ArrowDown: 'Down', Semicolon: ';', Equal: '=', Comma: ',', Minus: '-', Period: '.', Slash: '/', Backquote: '`', BracketLeft: '[', Backslash: '\\', BracketRight: ']', Quote: '\'' };
const signs = keys => keys.split('+').map(k => SIGNS[k] || k);
/// `Ctrl+Alt+S` and `alt + ctrl + s` are one key.
const plain = keys => keys.toLowerCase().split('+').map(k => k.trim()).sort().join('+');
/// Every hotkey in the settings, with what it is for
function hotkeys({ capture: r, sound: s, board: b }) {
  const channels = [['Game', s.game], ['Mic', s.mic], ['Chat', s.chat], ['Media', s.media], ['Aux', s.aux]];
  return [[tr("ui.saving_a_clip", "saving a clip"), r.save_hotkey], [tr("ui.recording_on_or_off", "recording on or off"), r.hotkey], [tr("ui.the_desktop_on_or_off", "the desktop on or off"), r.desktop_hotkey], [tr("ui.the_microphone_in_clips", "the microphone in clips"), r.mic_hotkey],
    [tr("ui.master_volume_up", "Master volume up"), s.master_up], [tr("ui.master_volume_down", "Master volume down"), s.master_down], [tr("ui.master_mute", "Master mute"), s.master_mute], [tr("ui.the_next_output_device", "the next output device"), s.next_output], [tr("ui.the_previous_output_device", "the previous output device"), s.previous_output],
    ...channels.flatMap(([name, c]) => [[tr("ui.value_volume_up", "{channel} volume up", { channel: name }), c.up], [tr("ui.value_volume_down", "{channel} volume down", { channel: name }), c.down], [tr("ui.value_mute", "{channel} mute", { channel: name }), c.mute], [tr("ui.value_next_device", "{channel} next device", { channel: name }), c.next_output], [tr("ui.value_previous_device", "{channel} previous device", { channel: name }), c.previous_output]]),
    [tr("ui.the_voice_changer", "the voice changer"), s.voice.key], [tr("ui.stopping_all_sounds", "stopping all sounds"), b.stop_key], ...b.sounds.map(n => [tr("ui.the_sound_value", "the sound {name}", { name: n.name }), n.key]),
    [tr("ui.the_desktop_preset", "the desktop preset"), s.profiles.desktop_key], ...s.profiles.games.map(g => [tr("ui.the_preset_of_value", "the preset of {name}", { name: g.name }), g.key])];
}
/// What has the key `keys` in these settings
export const owner = (config, keys) => keys && hotkeys(config).find(k => k[1] && plain(k[1]) === plain(keys))?.[0];
/// What has the key `keys` already, when `set` would give it to something else
function taken(keys, set) {
  const next = structuredClone(state.config), same = k => k[1] && plain(k[1]) === plain(keys);
  set(next, keys);
  const before = hotkeys(state.config).filter(same);
  return keys && hotkeys(next).filter(same).length > before.length ? before[0]?.[0] : undefined;
}
/// The field that waits for keys. Those that RustySteel has already would act instead of coming here, so it lets go of them for that time.
let waits, timer, last = Promise.resolve();
function listen(field, on) {
  if (!on && waits !== field) return; // another field waits by now
  waits = on ? field : undefined;
  // One after the other, or an old `false` could come last.
  const tell = () => last = last.then(() => ask({ type: 'free_keys', on: !!waits })).catch(() => {});
  clearInterval(timer);
  if (on) timer = setInterval(() => field.isConnected ? tell() : listen(field, false), 1000);
  tell();
}
/// Shows a hotkey, and takes a new one while it has the focus.
export function hotkey(label, get, set) {
  const i = make('input', { type: 'text', readOnly: true, className: 'keys', ariaLabel: label, title: tr("ui.click_then_press_the_keys_backspace_clears_it", "Click, then press the keys. Backspace clears it.") });
  i.show = () => { if (i !== waits) i.value = signs(get()).join('+') || tr("ui.none", "None"); };
  const wait = () => { i.value = tr("ui.press_the_keys", "Press the keys"); listen(i, true); };
  // The focus stays, or the next Tab would begin at the top of the window.
  const rest = () => { listen(i, false); i.show(); };
  i.onfocus = () => { if (!back) wait(); };
  i.onclick = () => { if (i !== waits) wait(); };
  i.onblur = rest;
  i.onkeydown = e => {
    if (i !== waits) { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); wait(); } return; }
    if (e.key === 'Tab') return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') return rest();
    if (e.repeat) return;
    const key = e.code.replace(/^(Key|Digit)/, '');
    if (e.key !== 'Backspace' && !/^([A-Z0-9]|F\d+)$/.test(key) && !NAMED.includes(key)) return;
    const all = e.key === 'Backspace' ? '' : [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Win', key].filter(Boolean).join('+');
    // Shift alone does not help, it only makes another letter.
    if (all && !(e.ctrlKey || e.altKey || e.metaKey) && (/^[A-Z0-9]$/.test(key) || SIGNS[key]?.length === 1)) return toast(tr("ui.this_key_needs_another_one_with_it", "This key needs another one with it"), tr("ui.no_program_could_type_value_any_more_hold_ctrl_alt_or_win_too", "No program could type {key} any more. Hold Ctrl, Alt or Win too.", { key: signs(key) }), true);
    const owner = taken(all, set);
    if (owner) return toast(tr("ui.value_is_taken", "{key} is taken", { key: signs(all).join('+') }), tr("ui.it_is_the_key_for_value_press_another_one_or_clear_it_there_first", "It is the key for {action}. Press another one, or clear it there first.", { action: owner }), true);
    listen(i, false);
    i.value = signs(all).join('+') || tr("ui.none", "None");
    change(c => set(c, all)).then(i.show);
  };
  i.show();
  return i;
}
export const keycaps = keys => make('span', { className: 'keycaps' }, ...(keys ? signs(keys) : [tr("ui.none", "None")]).map(textContent => make('kbd', { textContent })));

export const search = (label, oninput) => {
  const i = make('input', { type: 'search', placeholder: label, ariaLabel: label });
  i.oninput = () => oninput(i.value.trim().toLowerCase());
  return make('div', { className: 'field', icon: 'search' }, i);
};
export const empty = (name, title, detail, ...actions) => make('div', { className: 'empty', icon: name }, make('h2', { textContent: title }), make('p', { textContent: detail }), ...actions);

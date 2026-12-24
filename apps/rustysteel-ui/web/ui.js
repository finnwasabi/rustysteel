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
  if (was) [...box.querySelectorAll('button, input, select, [tabindex]')].find(e => name(e) === was)?.focus({ preventScroll: true });
}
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
  try {
    const [c, s] = [await ask({ type: 'get_config' }), await ask({ type: 'status' })];
    state.config = c.config;
    state.status = s.status;
    lost = false;
  } catch (e) {
    if (!lost) toast('The background process does not answer', `Start RustySteel GG again. ${e}`, true);
    lost = true;
    return;
  }
  for (const f of listeners) f();
}

// One change after the other, or two quick ones would overwrite each other.
let queue = Promise.resolve();
export const change = edit => queue = queue.then(async () => {
  try {
    // Ask again first: the volume knob may have changed the settings since the last look.
    const next = (await ask({ type: 'get_config' })).config;
    edit(next);
    await ask({ type: 'set_config', config: next });
  } catch (e) { toast('Setting not saved', e, true); }
  await refresh();
});

/// Ends when all settings are saved
export const settled = () => queue;

let away = false;
/// Nobody can see the page. A minimised window does not count as hidden for the page, so the window tells.
export const unseen = () => away || document.hidden;
addEventListener('away', e => { away = e.detail; if (!away) refresh(); });

export const fail = what => e => toast(what, e, true);

/// Sends only the newest value while an older one is on its way.
export function latest(send) {
  let busy = false, next;
  return async value => {
    next = { value };
    if (busy) return;
    busy = true;
    while (next) {
      const { value } = next;
      next = undefined;
      try { await send(value); } catch (e) { fail('Not changed')(e); }
    }
    busy = false;
  };
}

// Messages

/// `action` is [label, function] for a button below the text.
export function toast(title, detail = '', bad = false, action) {
  const box = $('toasts');
  const t = make('div', { className: `toast${bad ? ' bad' : ''}`, icon: bad ? 'alert' : 'check' },
    make('div', {}, make('h3', { textContent: title }), detail && make('p', { className: 'dim', textContent: detail }), action && make('button', { className: 'act', textContent: action[0], onclick: () => { close(); action[1](); } })),
    square('close', 'Dismiss', () => close(), 'plain'));
  const close = () => { t.remove(); if (!box.children.length && box.matches(':popover-open')) box.hidePopover(); };
  while (box.children.length > 3) box.firstChild.remove();
  box.append(t);
  // Shown anew, so that it lies above a dialog that opened after it.
  if (box.matches(':popover-open')) box.hidePopover();
  box.showPopover();
  setTimeout(close, bad ? 12000 : 5000);
}

// Popups

let opened;
/// Opens next to `anchor`. A second click on the anchor closes it again.
export function popover(anchor, className, ...children) {
  if (opened?.anchor === anchor) return opened.pop.hidePopover();
  const pop = make('div', { className: `pop ${className}`, popover: 'auto' }, ...children);
  // Inside a dialog it must be a part of it, or a click on it counts as one beside the dialog and closes that.
  (anchor.closest('dialog') ?? document.body).append(pop);
  anchor.ariaExpanded = 'true';
  pop.addEventListener('toggle', e => {
    if (e.newState !== 'closed') return;
    anchor.ariaExpanded = null;
    if (pop.contains(document.activeElement)) anchor.focus();
    setTimeout(() => { pop.remove(); if (opened?.pop === pop) opened = undefined; }, 200);
  });
  // The press that closes it comes before the click on the anchor, which must not open it again.
  pop.showPopover({ source: anchor });
  opened = { anchor, pop };
  return pop;
}

/// Items are [label, icon, action, { bad, checked, off }], or nothing for a line between groups.
export function menu(anchor, items, className = '') {
  const pop = popover(anchor, className, ...items.map(item => {
    if (!item) return make('hr');
    const [label, name, action, { bad, checked, off } = {}] = item;
    const b = make('button', { icon: name, className: bad ? 'bad' : '', disabled: !!off, role: checked === undefined ? 'menuitem' : 'menuitemradio' }, text('cut', label));
    if (checked !== undefined) { b.ariaChecked = checked; if (checked) b.append(icon('check')); }
    b.onclick = () => { pop.hidePopover(); action(); };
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
    const d = make('dialog', { className, closedBy: 'any' });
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
  if (input) { input.onkeydown = e => e.key === 'Enter' && send(); setTimeout(() => input.select()); }
  return [make('h2', { textContent: title }), detail && make('p', { textContent: detail }), input,
    make('div', { className: 'buttons' }, make('button', { textContent: 'Cancel', onclick: () => close() }),
      make('button', { textContent: action, className: bad ? 'danger' : 'main', onclick: send }))].filter(Boolean);
});

// Controls

/// A slider whose colour starts at `zero`. `write` gives the text beside it, and where that is a number it can be typed too.
export function slider({ least, most, step = 1, value, zero = least, label, write, oninput }) {
  const at = v => (v - least) / (most - least); // a zero between the ends is always in the middle
  const input = make('input', { type: 'range', min: least, max: most, step, ariaLabel: label, className: zero > least && zero < most ? 'middle' : '', css: { '--o': zero === least ? '0%' : zero === most ? '100%' : '50%' } });
  const out = write && make('output');
  const low = out && parseFloat(write(least)), high = out && parseFloat(write(most));
  if (high > low) {
    out.title = 'Double click to type a number';
    out.ondblclick = () => {
      if (input.disabled || out.firstElementChild) return;
      const field = make('input', { type: 'text', inputMode: 'decimal', className: 'typed', ariaLabel: label, value: parseFloat(out.textContent) });
      const done = keep => {
        field.onblur = null;
        const v = keep ? parseFloat(field.value.replace(',', '.')) : NaN;
        if (Number.isNaN(v)) return input.set(input.value);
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
      out.replaceChildren(field);
      field.select();
    };
  }
  input.set = v => {
    input.value = v;
    input.style.setProperty('--v', at(input.valueAsNumber));
    if (out) input.ariaValueText = out.textContent = write(input.valueAsNumber);
  };
  input.oninput = () => { input.set(input.value); oninput(input.valueAsNumber); };
  // A double click brings it back, as on a mixing desk.
  input.ondblclick = () => { input.set(zero); oninput(zero); };
  input.set(value ?? zero);
  input.out = out;
  return input;
}
export const decibels = v => `${v > 0 ? '+' : ''}${Math.round(v * 10) / 10} dB`;

export function toggle(label, on, onchange) {
  const i = make('input', { type: 'checkbox', checked: on, ariaLabel: label });
  i.onchange = () => onchange(i.checked);
  return i;
}

/// `options` are [value, label]
export function choose(label, options, value, onchange) {
  const s = make('select', { ariaLabel: label }, ...options.map(([value, textContent]) => make('option', { value, textContent })));
  s.value = value;
  s.onchange = () => onchange(s.value);
  return s;
}
export function segments(label, options, value, onchange) {
  const box = make('div', { className: 'segments', role: 'group', ariaLabel: label });
  box.set = v => { for (const b of box.children) b.ariaPressed = b.dataset.value === String(v); };
  box.append(...options.map(([v, t, name]) => make('button', { data: { value: v }, icon: name, ariaLabel: name ? t : null, title: name ? t : '', onclick: () => { box.set(v); onchange(v); } }, ...name ? [] : [t])));
  box.set(value);
  return box;
}

const NAMED = ['Insert', 'Delete', 'Home', 'End', 'PageUp', 'PageDown', 'Pause', 'PrintScreen', 'ArrowLeft', 'ArrowUp', 'ArrowRight', 'ArrowDown', 'Semicolon', 'Equal', 'Comma', 'Minus', 'Period', 'Slash', 'Backquote', 'BracketLeft', 'Backslash', 'BracketRight', 'Quote'];
const SIGNS = { ArrowLeft: 'Left', ArrowUp: 'Up', ArrowRight: 'Right', ArrowDown: 'Down', Semicolon: ';', Equal: '=', Comma: ',', Minus: '-', Period: '.', Slash: '/', Backquote: '`', BracketLeft: '[', Backslash: '\\', BracketRight: ']', Quote: '\'' };
const readable = keys => keys.split('+').map(k => SIGNS[k] || k);
/// Shows a hotkey, and takes a new one while it has the focus.
export function hotkey(label, get, set) {
  const i = make('input', { type: 'text', readOnly: true, className: 'keys', ariaLabel: label, title: 'Click, then press the keys. Backspace clears it.' });
  i.show = () => { if (i !== document.activeElement) i.value = readable(get()).join('+') || 'None'; };
  i.onfocus = () => { i.value = 'Press the keys'; };
  i.onblur = i.show;
  i.onkeydown = e => {
    if (e.key === 'Tab') return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') return i.blur();
    const key = e.code.replace(/^(Key|Digit)/, '');
    if (e.key !== 'Backspace' && !/^([A-Z0-9]|F\d+)$/.test(key) && !NAMED.includes(key)) return;
    const all = e.key === 'Backspace' ? '' : [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Win', key].filter(Boolean).join('+');
    i.onblur = null;
    i.blur();
    i.onblur = i.show;
    i.value = readable(all).join('+') || 'None';
    change(c => set(c, all));
  };
  i.show();
  return i;
}
export const keycaps = keys => make('span', { className: 'keycaps' }, ...(keys ? readable(keys) : ['None']).map(textContent => make('kbd', { textContent })));

export const search = (label, oninput) => {
  const i = make('input', { type: 'search', placeholder: label, ariaLabel: label });
  i.oninput = () => oninput(i.value.trim().toLowerCase());
  return make('div', { className: 'field', icon: 'search' }, i);
};
export const empty = (name, title, detail, ...actions) => make('div', { className: 'empty', icon: name }, make('h2', { textContent: title }), make('p', { textContent: detail }), ...actions);

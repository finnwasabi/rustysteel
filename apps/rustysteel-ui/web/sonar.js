import { currentLanguage, t as tr } from './i18n.js';
// Mixer and channel pages. All sound settings live in the main process, this only shows and changes them.
import { $, ask, boost, change, decibels, durable, empty, fail, hotkey, invoke, keycaps, latest, make, menu, onRefresh, question, readable, redraw, refresh, search, segments, slider, square, state, text, toast, toggle, unseen } from './ui.js';
import { icon } from './icons.js';
import { CHANNELS, channel, copy, forget, fromFile, origin, pick, presets, remove, rename, reset, star, svg, tile, toFile, use } from './presets.js';
import { devices, importSonar, ordered, prefer, sound } from './settings.js';
import { missing, startup } from './setup.js';
import { find, HEAD } from './fit.js';
import { check, voice } from './voice.js';
import { changer, studio, tuningSummary } from './changer.js';
import { meter } from './meter.js';

let page = 0; // 0 is the mixer
let selection = 0, selectionWrite = Promise.resolve();
const micActive = () => page === 2 && !$('sonar').hidden;
const key = number => channel(number)[2];
const named = number => number ? channel(number)[1] : 'Master';
const symbol = number => number ? key(number) : 'master';

// Tabs

for (const [n, name] of [[0, tr("sonar.mixer", "Mixer")], ...CHANNELS]) {
  const tab = make('button', { textContent: name, role: 'tab', id: `tab${n}`, tabIndex: n ? -1 : 0, ariaSelected: n === 0, onclick: () => open(n) });
  if (n) tab.dataset.channel = key(n);
  $('tabs').append(tab);
}
$('tabs').onkeydown = e => {
  const all = [...$('tabs').children].filter(t => !t.hidden), step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  if (!step) return;
  const to = all.at((all.indexOf(document.activeElement) + step) % all.length);
  to.focus();
  to.click();
};
export function open(n) {
  if (page !== n) selection++;
  page = n;
  if (n !== held) reload = 0;
  silence();
  for (const t of $('tabs').children) { t.ariaSelected = t.id === `tab${n}`; t.tabIndex = t.id === `tab${n}` ? 0 : -1; }
  $('mixer').hidden = n !== 0;
  $('channel').hidden = n === 0;
  if (n !== 2) own?.resumeTuning?.();
  mic?.sync?.();
  listen();
  $('sonar').scrollTop = 0;
  browsing = false;
  if (n) { $('channel').dataset.channel = key(n); $('channel').setAttribute('aria-labelledby', `tab${n}`); load().catch(fail(tr("sonar.preset_not_loaded", "Preset not loaded"))); }
}
export function show() { forget(); page ? load().catch(fail(tr("sonar.preset_not_loaded", "Preset not loaded"))) : labels().catch(mixerFailed); }

const settings = () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'audio' } }));
$('sonarmenu').onclick = () => menu($('sonarmenu'), [
  ...state.status.source.presets ? [[tr("sonar.import_from_gg", "Import from GG"), 'bring', importSonar]] : [],
  [tr("sonar.sound_settings", "Sound settings"), 'settings', settings],
  null,
  state.config.sound.enabled ? [state.status.source.gg && !state.status.source.own ? tr("sonar.give_the_sound_back_to_sonar", "Give the sound back to Sonar") : tr("sonar.switch_the_channels_off", "Switch the channels off"), 'power', () => sound(false)] : [tr("sonar.switch_to_rustysteel", "Switch to RustySteel"), 'power', () => sound(true)],
]);
$('switch').onclick = () => sound(true);
const help = which => async e => {
  const b = e.currentTarget;
  b.disabled = true;
  await missing()[which]?.();
  b.disabled = false;
};
$('restore').onclick = help('action');
$('instead').onclick = help('instead');
addEventListener('channels', () => { looked = lookup(); });

$('defaults').onclick = async e => {
  const b = e.currentTarget;
  b.disabled = true;
  try { await ask({ type: 'set_defaults' }); await refresh(); } catch (e) { fail(tr("sonar.default_devices_not_changed", "Default devices not changed"))(e); }
  b.disabled = false;
};
$('startup').onclick = startup;
$('twice').append(square('close', tr("sonar.do_not_show_this_again", "Do not show this again"), () => change(c => { c.general.gg_may_start = true; })));
$('astray').prepend(icon('alert'));
$('astray').append(square('close', tr("sonar.do_not_show_this_again", "Do not show this again"), () => change(c => { c.general.own_default = true; })));

/** The channels that the notice names now */
let warned = '';
onRefresh(() => {
  const s = state.config.sound, now = state.status.sound;
  const trouble = now?.problem ? [tr("sonar.sonar_s_own_effect_is_still_on_so_you_may_hear_an_echo", "Sonar's own effect is still on, so you may hear an echo."), now.problem] : s.enabled && !now?.output ? [tr("sonar.there_is_nothing_to_play_on", "There is nothing to play on."), tr("sonar.plug_in_your_headset_or_choose_another_device_on_the_master_strip", "Plug in your headset, or choose another device on the Master strip.")] : s.enabled && state.status.sonar ? [tr("sonar.steelseries_gg_is_running_too_value", "SteelSeries GG is running too, {detail}", { detail: state.status.source.own ? tr("sonar.and_programs_may_end_up_on_its_channels", "and programs may end up on its channels.") : tr("sonar.so_you_may_hear_an_echo", "so you may hear an echo.") }), tr("sonar.use_only_one_of_the_two_right_click_the_icon_of_gg_in_the_tray_and_cho", "Use only one of the two. Right click the icon of GG in the tray and choose Exit.")] : undefined;
  const source = state.status.source;
  if (source.copy || source.gg) localStorage.sonarDriverExpected = '1';
  // Master-only remains usable on a PC with no virtual driver. Offer recovery
  // if a known Sonar installation disappeared, even with a physical output.
  const none = !source.channels && (!now?.output || source.copy || source.gg || source.presets || localStorage.sonarDriverExpected) && missing();
  $('offer').hidden = s.enabled && !trouble && !none;
  const astray = s.enabled && !trouble && !state.config.general.own_default ? now?.astray ?? [] : [];
  $('astray').hidden = !astray.length;
  const said = astray.join();
  if (said !== warned) {
    warned = said;
    const what = new Intl.ListFormat(currentLanguage()).format(astray.map(n => ({ 1: tr("sonar.programs_label", "programs"), 3: tr("sonar.calls_label", "calls"), 2: tr("sonar.the_microphone", "the microphone") })[n]));
    $('astray').querySelector('p').replaceChildren(make('strong', { textContent: tr("sonar.windows_uses_another_device_for_value", "Windows uses another device for {channels}.", { channels: what }) }), tr("sonar.rustysteel_cannot_change_that_sound_the_button_makes_value_the_de", " RustySteel cannot change that sound. The button makes {channels} the default again.", { channels: new Intl.ListFormat(currentLanguage()).format(astray.map(named)) }));
  }
  for (const [n, x] of strips) x.astray.hidden = !astray.includes(n);
  $('twice').hidden = !s.enabled || state.status.sonar || !state.status.source.gg_starts || state.config.general.gg_may_start;
  $('switch').hidden = s.enabled || none;
  $('restore').hidden = !none?.label;
  $('instead').hidden = !none?.other;
  $('instead').textContent = none?.other ?? '';
  if (none?.label) { $('restore').textContent = none.label; $('restore').className = none.main ? 'main' : ''; }
  const [title, detail] = none ? [none.title, none.detail] : trouble || !state.status.sonar && (state.status.source.gg && !state.status.source.own ? [tr("sonar.steelseries_gg_is_closed_so_nobody_plays_the_channels", "SteelSeries GG is closed, so nobody plays the channels."), tr("sonar.switch_to_rustysteel_to_use_them_or_open_gg_again", "Switch to RustySteel to use them, or open GG again.")] : [tr("sonar.the_channels_are_ready", "The channels are ready."), tr("sonar.switch_to_rustysteel_to_use_them", "Switch to RustySteel to use them.")]) || [tr("sonar.steelseries_sonar_handles_your_sound", "SteelSeries Sonar handles your sound."), tr("sonar.you_can_look_around_and_prepare_presets_here_nothing_changes_until_you", "You can look around and prepare presets here. Nothing changes until you switch.")];
  $('offer').querySelector('p').replaceChildren(make('strong', { textContent: title }), ` ${detail}`);
  if (!page) labels().catch(mixerFailed);
  // A game has brought another preset along, and changes must not go to the old one. A preset that could not be loaded is tried a few times.
  else if (!$('sonar').hidden && (coming === undefined ? !trying : coming !== s[key(page)].preset || !trying && failed && failed < TRIES)) {
    const same = s[key(page)].preset === id && held === page;
    load(same && reload === 3, true, same && reload === 1 ? edits : 0).catch(fail(tr("sonar.preset_not_loaded", "Preset not loaded")));
  }
});

// Mixer

const strips = new Map();
let mixerBoost;
/// What records from the microphone, with its boost above that
const louder = apps => { const b = mixerBoost ??= boost(); return make('div', { className: 'apps' }, make('h3', { textContent: tr("sonar.boost", "Boost") }), make('div', { className: 'boost' }, b, b.out), apps); };
// A Master change depends on the preceding channel write. Coalesce drags,
// but keep the order across channels and preserve a visit to zero.
const pendingVolumes = [];
const touchedVolumes = new Set();
const markVolume = strip => { strip.held = Date.now(); touchedVolumes.add(strip); };
let sendingVolume = false;
async function sendVolume(channel, volume, raised) {
  const last = pendingVolumes.at(-1);
  // A quick reversal must still send the peak that raised Master.
  if (last?.channel === channel && (channel || last.volume !== 0) && (!last.raised || volume >= last.volume)) {
    last.volume = volume;
    last.raised ||= raised;
  } else pendingVolumes.push({ channel, volume, raised });
  if (sendingVolume) return;
  sendingVolume = true;
  try {
    while (pendingVolumes.length) {
      const { channel, volume } = pendingVolumes.shift();
      try { await ask({ type: 'set_volume', channel, volume }); }
      catch (e) {
        // Later edits relied on this optimistic Master/channel state.
        // Do not send them against a different backend state.
        pendingVolumes.length = 0;
        for (const strip of touchedVolumes) {
          strip.held = 0;
          if (Number.isFinite(strip.confirmed)) strip.show(strip.confirmed);
        }
        touchedVolumes.clear();
        fail(tr("sonar.not_changed", "Not changed"))(e);
      }
    }
  } finally {
    for (const strip of touchedVolumes) strip.held = Date.now();
    touchedVolumes.clear();
    sendingVolume = false;
  }
}

function strip(number) {
  const name = named(number);
  const s = { held: 0, meter: meter(), value: make('output'), choice: text('cut'), device: text('cut'), apps: make('div', { className: 'apps' }) };
  s.slider = make('input', { type: 'range', min: 0, max: 100, step: 1, ariaLabel: tr("sonar.value_volume", "{channel} volume", { channel: name }) });
  s.show = level => {
    s.level = level;
    const v = Math.round(level);
    if (s.shown === v) return;
    s.shown = v;
    s.slider.value = v;
    s.value.textContent = v;
    s.meter.set(level / 100);
  };
  s.slider.oninput = () => {
    const value = +s.slider.value;
    if (value === s.shown || !Number.isFinite(s.level)) return;
    const previous = s.level;
    const raised = number !== 0 && number !== 2 && value > strips.get(0)?.level;
    markVolume(s);
    s.show(value);
    if (!number) {
      for (const [n, channel] of strips) {
        if (!n || n === 2) continue;
        markVolume(channel);
        // Keep the fraction between input events, even below one display step.
        if (Number.isFinite(channel.level)) channel.show(previous > 0 ? Math.min(100, channel.level * value / previous) : value);
      }
    } else if (raised) {
      const master = strips.get(0);
      markVolume(master);
      master.show(value);
    }
    sendVolume(number, value / 100, raised);
  };
  s.mute = square('sound', tr("sonar.mute_value", "Mute {channel}", { channel: name }), () => ask({ type: 'set_mute', channel: number, muted: s.mute.ariaPressed !== 'true' }).catch(fail(tr("sonar.not_changed", "Not changed"))), 'square');
  s.astray = square('alert', tr("sonar.value_is_not_the_default_device_of_windows_set_as_default", "{device} is not the default device of Windows. Set as default", { device: name }), () => $('defaults').click(), 'square plain astray');
  s.astray.hidden = true;
  const head = (label, onclick, name2) => make('header', {}, make('h2', { icon: symbol(number) }, name), square(name2, label, onclick));
  const front = [head(tr("sonar.value_keys", "{channel} keys", { channel: name }), () => flip(true), 'settings'),
    make('button', { className: 'choice', icon: number ? undefined : 'device', onclick: e => number ? favourites(e.currentTarget, number) : output(e.currentTarget, 0) }, s.choice, icon('down')),
    make('div', { className: 'fader' }, make('div', { className: 'scale' }), make('div', { className: 'slot' }, s.meter), s.slider),
    make('div', { className: 'level' }, s.mute, s.value),
    number && make('button', { className: 'choice', icon: number === 2 ? 'mic' : 'device', onclick: e => number === 2 ? input(e.currentTarget) : output(e.currentTarget, number) }, s.device, icon('down')), number === 2 ? louder(s.apps) : s.apps].filter(Boolean);
  front[0].prepend(s.astray);
  const keys = () => number ? state.config.sound[key(number)] : { up: state.config.sound.master_up, down: state.config.sound.master_down, mute: state.config.sound.master_mute, next_output: state.config.sound.next_output, previous_output: state.config.sound.previous_output };
  const field = (label, which) => make('label', {}, label, hotkey(tr("sonar.value_value", "{channel} {action}", { channel: name, action: label }), () => keys()[which], (c, v) => { number ? c.sound[key(number)][which] = v : c.sound[which.endsWith('output') ? which : `master_${which}`] = v; }));
  const flip = on => {
    s.box.classList.toggle('turned', on);
    s.box.replaceChildren(...on ? [head(tr("sonar.back_to_the_fader", "Back to the fader"), () => flip(false), 'close'), make('div', { className: 'shortcuts' }, field(tr("sonar.volume_up", "Volume up"), 'up'), field(tr("sonar.volume_down", "Volume down"), 'down'), field(tr("sonar.mute", "Mute"), 'mute'), field(tr("sonar.next_device", "Next device"), 'next_output'), field(tr("sonar.previous_device", "Previous device"), 'previous_output'),
      make('p', { className: 'dim', textContent: tr("sonar.works_in_games_too_click_a_field_then_press_the_keys", "Works in games too. Click a field, then press the keys.") }))] : front);
    s.box.querySelector('header button:not(.astray)').focus();
  };
  s.box = make('div', { className: 'strip' }, ...front);
  if (number) s.box.dataset.channel = key(number);
  strips.set(number, s);
  return s;
}

async function favourites(anchor, number) {
  const now = state.config.sound[key(number)].preset, all = await presets(number);
  const short = all.filter(p => p.favourite || p.id === now).slice(0, 10);
  menu(anchor, [...short.map(p => [p.name, 'star', () => use(number, p.id), { checked: p.id === now }]), short.length && null,
    [tr("sonar.all_presets", "All presets"), 'search', async () => { const id = await pick(number, now, tr("sonar.no_preset", "No preset")); if (id !== undefined) use(number, id); }],
    [tr("sonar.edit_this_preset", "Edit this preset"), 'rename', () => open(number), { off: !now }]].filter(i => i !== 0), 'full');
}
async function output(anchor, number) {
  let all;
  try { all = (await devices()).outputs; } catch (e) { return fail(tr("sonar.devices_not_found", "Devices not found"))(e); }
  const s = state.config.sound, own = number && s[key(number)].output, now = number ? own : state.status.sound?.output || s.outputs[0];
  const set = id => number ? change(c => { c.sound[key(number)].output = id; }) : prefer(id);
  menu(anchor, [...number ? [[tr("sonar.same_as_master", "Same as Master"), 'master', () => set(''), { checked: !own }], null] : [],
    ...ordered(all).filter(([id]) => !s.excluded.includes(id) || id === own).map(([id, name]) => [name, 'device', () => set(id), { checked: id === now }]),
    ...own && !all.some(d => d[0] === own) ? [[tr("sonar.device_not_connected", "Device not connected"), 'device', () => {}, { checked: true, off: true }]] : [],
    null, [tr("sonar.device_settings", "Device settings"), 'settings', settings]], number ? 'full' : 'start');
}

async function input(anchor) {
  let all;
  try { all = (await ask({ type: 'inputs' })).inputs; } catch (e) { return fail(tr("sonar.microphones_not_found", "Microphones not found"))(e); }
  const now = state.status.sound?.mic?.input || state.config.sound.inputs[0];
  menu(anchor, [...ordered(all, state.config.sound.inputs).filter(([id]) => !state.config.sound.excluded_inputs.includes(id) || id === now).map(([id, name]) => [name, 'mic', () => change(c => { c.sound.inputs = [id, ...c.sound.inputs.filter(i => i !== id)]; }), { checked: id === now }]),
    null, [tr("sonar.microphone_settings", "Microphone settings"), 'settings', settings]], 'full');
}

let names = [], hidden = [];
const lookup = () => Promise.all([devices(), ask({ type: 'inputs' })]).then(([d, i]) => { names = [...d.outputs, ...i.inputs]; hidden = d.hidden; }).catch(() => {});
let looked = lookup(), when = Date.now(), labelError;
const mixerFailed = e => {
  const detail = readable(e);
  if (detail === labelError) return;
  labelError = detail;
  fail(tr("sonar.mixer_not_loaded", "Mixer not loaded"))(e);
};
addEventListener('lost', () => { labelError = undefined; });
async function labels() {
  if ($('sonar').hidden || !strips.size) return;
  await looked;
  const s = state.config.sound, id = state.status.sound?.output || s.outputs[0];
  // Something was plugged in since the last look.
  if (Date.now() - when > 5000 && [id, state.status.sound?.mic?.input, ...[...strips.keys()].filter(Boolean).map(n => s[key(n)].output)].some(i => i && !names.some(d => d[0] === i))) {
    when = Date.now();
    await (looked = lookup());
  }
  const called = id => names.find(d => d[0] === id)?.[1] || tr("sonar.device_not_connected", "Device not connected");
  strips.get(0).choice.textContent = id ? called(id) : tr("sonar.any_device", "Any device");
  for (const [n, x] of strips) if (n) {
    x.choice.textContent = (await presets(n)).find(p => p.id === s[key(n)].preset)?.name || tr("sonar.no_preset", "No preset");
    const own = n === 2 ? state.status.sound?.mic?.input || s.inputs[0] : s[key(n)].output;
    x.device.textContent = own ? called(own) : n === 2 ? tr("sonar.any_microphone", "Any microphone") : tr("sonar.same_as_master", "Same as Master");
    x.device.parentElement.classList.toggle('same', !own && n !== 2);
  }
  chips((await ask({ type: 'apps' })).apps);
  labelError = undefined;
}

// Programs, as chips that can be dragged to another channel or moved with a menu

let shown, dragging = false;
/** Not a channel: straight to the device of the Game channel, as loud as its slider says */
const DIRECT = 9;
/// The Master strip always explains both shortcut actions, even when neither
/// has been configured. Editing stays in the existing Shortcuts settings.
export function masterVolumeKeys(sound) {
  const row = (label, keys) => make('div', { className: 'master-key-row' },
    make('span', { textContent: label }),
    keys ? keycaps(keys) : make('span', { className: 'dim unset-key', textContent: tr("sonar.key_not_set", "Not set") }));
  const edit = tr("sonar.edit_volume_keys", "Edit volume keys");
  return make('section', { className: 'master-keys' },
    make('div', { className: 'master-keys-head' }, make('h3', { textContent: tr("sonar.volume_keys", "Volume keys") }),
      make('button', { className: 'plain', textContent: tr("sonar.edit_keys", "Edit"), ariaLabel: edit, title: edit,
        onclick: () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'shortcuts' } })) })),
    row(tr("sonar.volume_increase", "Increase"), sound.master_up),
    row(tr("sonar.volume_decrease", "Decrease"), sound.master_down));
}
export function mixerAppSection(number, mine) {
  return [
    ...number || mine.length ? [make('h3', { className: 'apps-heading', textContent: number ? tr("sonar.apps", "Apps") : tr("sonar.not_on_a_channel", "Not on a channel") })] : [],
    mine.length ? make('ul', {}, ...mine.map(a => make('li', {}, number === 2 ? recorder(a) : chip(a)))) :
      number ? make('p', { className: 'apps-empty', textContent: number === 2 ? tr("sonar.nothing_records", "Nothing records") : tr("sonar.nothing_plays_here", "Nothing plays here") }) : ''
  ];
}
function chips(apps) {
  const now = JSON.stringify([apps, state.config.sound.master_up, state.config.sound.master_down, [...strips.keys()]]);
  // The menu of a chip would lose its place.
  if (dragging || document.querySelector('.apps [aria-expanded]') || (now === shown && strips.get(0).apps.childElementCount)) return;
  shown = now;
  const s = state.config.sound, held = document.activeElement?.dataset.exe;
  for (const [n, x] of strips) {
    const mine = apps.filter(a => a.channel === n || n === 1 && a.channel === DIRECT);
    x.apps.replaceChildren(...!n ? [masterVolumeKeys(s)] : [], ...mixerAppSection(n, mine));
  }
  if (held) [...$('mixer').querySelectorAll('.chip')].find(b => b.dataset.exe === held)?.focus({ preventScroll: true });
}
async function route(app, n) {
  if (app.channel === n) return;
  try {
    await ask({ type: 'route_app', exe: app.exe, channel: n });
    if (n === DIRECT) toast(tr("sonar.value_plays_without_delay", "{app} plays without delay", { app: app.name }), tr("sonar.it_goes_straight_to_your_speakers_or_headphones_the_game_slider_still_", "It goes straight to your speakers or headphones. The Game slider still works, but the equaliser and Spatial audio do not."));
    if (app.stubborn && n && n !== DIRECT) toast(tr("sonar.value_may_stay_where_it_is", "{app} may stay where it is", { app: app.name }), tr("sonar.it_can_have_a_device_of_its_own_if_it_does_not_move_set_the_outpu", "It can have a device of its own. If it does not move, set the output device in {app} to its default.", { app: app.name }));
  } catch (e) { fail(tr("sonar.value_not_moved", "{app} not moved", { app: app.name }))(e); }
  await refresh();
}
// Which microphone a program uses is its own setting, so this one stays where it is.
const recorder = app => make('span', { className: `chip${app.active ? ' on' : ''}`, title: `${app.name}, ${app.active ? tr("sonar.recording_now", "recording now") : tr("sonar.quiet_activity", "quiet")}` }, text('cut', app.name));
function chip(app) {
  const b = make('button', { data: { exe: app.exe }, className: `chip${app.active ? ' on' : ''}`, ariaLabel: tr("sonar.value_value_move_to_another_channel", "{app}, {status}, move to another channel", { app: app.name, status: app.active ? tr("sonar.playing_now", "playing now") : tr("sonar.quiet_activity", "quiet") }), title: tr("sonar.valuevalue_drag_it_to_another_channel_or_click", "{app}{detail}. Drag it to another channel, or click.", { app: app.name, detail: app.channel === DIRECT ? tr("sonar.plays_without_delay_past_the_equaliser", " plays without delay, past the equaliser") : '' }), icon: app.channel === DIRECT ? 'fast' : undefined }, text('cut', app.name));
  const under = e => [...strips].find(([n, x]) => { if (n === 2) return false; const r = x.box.getBoundingClientRect(); return e.clientX >= r.left && e.clientX < r.right && e.clientY >= r.top && e.clientY < r.bottom; });
  let from, ghost, moved = false;
  const mark = to => { for (const [, x] of strips) x.box.classList.toggle('target', x === to); };
  const end = () => { ghost?.remove(); ghost = from = undefined; dragging = false; mark(); };
  b.onpointerdown = e => { if (e.button) return; from = e; moved = false; b.setPointerCapture(e.pointerId); };
  b.onpointermove = e => {
    if (!from) return;
    if (!ghost) {
      if (Math.hypot(e.clientX - from.clientX, e.clientY - from.clientY) < 6) return;
      dragging = moved = true;
      ghost = b.cloneNode(true);
      ghost.classList.add('ghost');
      document.body.append(ghost);
    }
    ghost.style.translate = `${e.clientX + 8}px ${e.clientY + 8}px`;
    mark(under(e)?.[1]);
  };
  b.onpointerup = e => { const to = ghost && under(e); end(); if (to) route(app, to[0]); };
  b.onpointercancel = end;
  b.onclick = () => {
    if (moved) { moved = false; return; }
    menu(b, [...[...strips.keys()].filter(n => n && n !== 2).map(n => [tr("sonar.move_to_value", "Move to {channel}", { channel: named(n) }), symbol(n), () => route(app, n), { checked: app.channel === n }]),
      [tr("sonar.game_no_delay", "Game, no delay"), 'fast', () => route(app, DIRECT), { checked: app.channel === DIRECT }],
      null, [tr("sonar.windows_default_device", "Windows default device"), 'device', () => route(app, 0), { checked: !app.channel }]], 'start');
  };
  return b;
}

async function addAux() {
  if (!await question({ title: tr("sonar.add_the_aux_channel", "Add the Aux channel?"), detail: tr("sonar.windows_gets_one_more_output_device_value_aux_put_any_app_on_it_t", "Windows gets one more output device, {driver} - Aux. Put any app on it that needs its own volume and preset.", { driver: state.status.source.own ? 'RustySteel' : 'SteelSeries Sonar' }), action: tr("sonar.add_channel", "Add channel") })) return;
  try { await ask({ type: 'add_channel', channel: 5 }); } catch (e) { fail(tr("sonar.channel_not_added", "Channel not added"))(e); }
  looked = lookup();
  await looked;
}

const chatmix = make('div', { id: 'chatmix' });
const mix = slider({ least: -1, most: 1, step: 0.02, zero: 0, label: tr("sonar.chatmix_from_game_to_chat", "ChatMix, from game to chat"),
  write: v => { const side = Math.abs(v) < 0.01 ? '' : v < 0 ? 'game' : 'chat'; if (side) chatmix.dataset.channel = side; else delete chatmix.dataset.channel; return side ? tr("sonar.value_to_value", "{percent}% to {channel}", { percent: Math.round(Math.abs(v) * 100), channel: named(side === 'game' ? 1 : 3) }) : tr("sonar.even", "Even"); },
  oninput: latest(v => change(c => { c.sound.chat_mix = v; })) });
addEventListener('unsaved', () => { mix.held = 0; if (state.config) mix.set(state.config.sound.chat_mix); });
chatmix.append(make('h3', {}, 'ChatMix', mix.out), icon('game'), mix, icon('chat'));

/// Shows what the window has to tell about the strips.
function mixer(all) {
  const add = hidden.includes(5);
  if (all.length !== strips.size || all.some(a => !strips.has(a.channel)) || add !== !!$('addaux')) {
    strips.clear();
    const boxes = all.map(a => strip(a.channel).box);
    if (add) boxes.push(make('button', { id: 'addaux', icon: 'plus', onclick: addAux }, text('', tr("sonar.add_aux_channel", "Add Aux channel"))));
    boxes.at(-1).classList.add('last');
    $('mixer').style.setProperty('--n', all.length - 1);
    $('mixer').classList.toggle('more', add);
    shown = undefined;
    $('mixer').replaceChildren(...boxes, ...all.length > 2 ? [chatmix] : []);
    for (const [n] of CHANNELS) $(`tab${n}`).hidden = !strips.has(n);
    labels().catch(mixerFailed);
  }
  if (Date.now() - (mix.held || 0) > 600 && mix.matches?.(':active') !== true && (mix.typing === true || mix.valueAsNumber !== state.config.sound.chat_mix)) mix.set(state.config.sound.chat_mix);
  for (const a of all) {
    const s = strips.get(a.channel);
    // Do not move the slider under the hand.
    s.confirmed = a.volume * 100;
    // An IPC request can take longer than the normal 600 ms pointer hold.
    // Preserve the optimistic ratios until the ordered queue has settled.
    if (!(sendingVolume && touchedVolumes.has(s)) && s.slider.matches?.(':active') !== true && Date.now() - s.held > 600) s.show(s.confirmed);
    if (s.mute.ariaPressed !== String(a.muted)) {
      s.mute.ariaPressed = a.muted;
      s.mute.replaceChildren(icon(a.muted ? 'muted' : 'sound'));
      s.box.classList.toggle('muted', a.muted);
      if (a.muted) s.meter.stop();
    }
    if (!a.muted) s.meter.hear(a.sides);
  }
}

let listening = false;
/// The levels come by themselves, but only while the mixer is in sight.
export function listen() {
  if ($('sonar').hidden || unseen()) silence();
  mic?.sync?.();
  const want = !!state.config && !page && !$('sonar').hidden && !unseen();
  if (want === listening) return;
  listening = want;
  if (!want) return invoke('no_levels');
  const to = new window.__TAURI__.core.Channel();
  to.onmessage = all => listening && mixer(all);
  invoke('levels', { to }).catch(fail(tr("sonar.no_levels", "No levels")));
}
onRefresh(listen);
addEventListener('away', listen);
document.addEventListener('visibilitychange', listen);

// Channel page: the presets at the top, then one panel for each part of the sound.

const RANGE = 12; // most dB a band can do
const SCALE = 18; // dB shown up and down
const KINDS = { peakingEQ: tr("sonar.peak", "Peak"), lowShelving: tr("sonar.low_shelf", "Low shelf"), highShelving: tr("sonar.high_shelf", "High shelf"), lowPass: tr("sonar.low_pass", "Low pass"), highPass: tr("sonar.high_pass", "High pass"), notchFilter: tr("sonar.notch", "Notch") };
const REGIONS = [[tr("sonar.sub_bass", "Sub bass"), 20], [tr("sonar.bass", "Bass"), 60], [tr("sonar.low_mids", "Low mids"), 250], [tr("sonar.mid_range", "Mid range"), 500], [tr("sonar.upper_mids", "Upper mids"), 2000], [tr("sonar.highs", "Highs"), 6000], ['', 20000]];
const SPEAKERS = [['center', 'C'], ['frontLeft', 'L'], ['frontRight', 'R'], ['sideLeft', 'SL'], ['sideRight', 'SR'], ['rearLeft', 'RL'], ['rearRight', 'RR']];
let browsing = false, filter = 'all', wanted = '';
let list = [], id, data, curve = [], changed = false, band = 1;
let original; // the settings as they came, while the preset is changed
let resets = []; // the button of each panel that shows only then

addEventListener('presets', () => { if (page) load().catch(fail(tr("sonar.preset_not_loaded", "Preset not loaded"))); else labels().catch(mixerFailed); });

/// `keys` are the settings in the preset that the panel is for.
const panel = (title, on, keys, ...children) => {
  const back = square('reset', tr("sonar.reset_value", "Reset {panel}", { panel: title }), async () => {
    const from = data;
    if (!await question({ title: tr("sonar.reset_value_2", "Reset {panel}?", { panel: title }), detail: tr("sonar.only_this_panel_goes_back_to_how_it_was_when_the_preset_came_here", "Only this panel goes back to how it was when the preset came here."), action: tr("sonar.reset_panel", "Reset panel"), bad: true }) || data !== from || !original) return;
    for (const k of keys) if (k in original) data[k] = structuredClone(original[k]);
    edited();
    draw();
  });
  resets.push(() => { back.hidden = !original || keys.every(k => JSON.stringify(data[k]) === JSON.stringify(original[k])); });
  resets.at(-1)();
  return make('div', { className: 'box panel' }, make('header', {}, make('h2', { textContent: title }), back, on), make('div', { className: 'body' }, ...children));
};

let loads = 0; // counts the loads, so that an older one that answers late changes nothing
const TRIES = 3; // loads of one preset that the refreshes make, before it waits to be chosen again
let coming; // the preset of the newest load
let trying = false; // the newest load is on its way, so a refresh does not start it again
let failed = 0; // how often the load of `coming` has failed in a row
let held; // the page whose settings are in `data`
let edits = 0; // counts edits to the shown preset so an older load cannot overwrite them
let settledEdit = 0; // newest finished edit generation (or edits at last load)
let saving = 0; // save_preset requests currently in flight
let reload = 0; // 0 none, 1 failed save, 2 skipped reload, 3 skipped fresh reload
// A confirmed preset operation must come after the edits it depends on.
// Freeze only the visible preset it touches, not the rest of the app.
const operations = new Map();
let invalidatedShown = false;
const controlsLocked = () => invalidatedShown || operations.has(id);
function presetControls() {
  if (!current) return;
  const locked = controlsLocked();
  for (const control of current.controls || []) {
    control.inert = locked;
    control.ariaBusy = locked ? 'true' : null;
  }
  status();
}
function orderPreset(p, invalidate = false) {
  return action => {
    const target = p.id, previous = operations.get(target);
    if (invalidate) {
      if (target === id) invalidatedShown = true;
      // A read already sent for this preset belongs to the pre-operation
      // state. The action's reload, or a newer selection, will replace it.
      if (trying && coming === target) {
        ++loads;
        trying = false;
      }
    }
    const work = durable((async () => {
      try {
        await previous?.catch(() => {});
        for (let pending; (pending = save.pending(target));) await pending;
        return await action();
      } finally {
        if (operations.get(target) === work) {
          operations.delete(target);
          presetControls();
        }
      }
    })());
    operations.set(target, work);
    presetControls();
    return work;
  };
}
const editing = () => saving > 0 || edits !== settledEdit;
const samePreset = () => held === page && state.config?.sound[key(page)]?.preset === id;
const catchUp = () => {
  if (!reload || editing() || !samePreset() || $('sonar').hidden) return;
  load(reload === 3, false, reload === 1 ? edits : 0).catch(reload === 1 ? () => {} : fail(tr("sonar.preset_not_loaded", "Preset not loaded")));
};
/// `again` is a refresh that tries once more, and only it keeps the count of failures.
/// `recover` is the failed edit generation being reloaded; it is ignored if a newer edit supersedes it.
async function load(fresh = false, again = false, recover = 0) {
  const number = page, mine = ++loads;
  const startEdit = edits, startBusy = !recover && editing();
  const gone = () => page !== number || mine !== loads;
  const staleSame = want => held === number && id === want && (
    recover ? edits !== recover || editing() || reload !== 1
      : startBusy || edits !== startEdit || editing()
  );
  const defer = () => {
    trying = false;
    if (!recover) { reload = Math.max(reload, fresh ? 3 : 2); catchUp(); }
  };
  if (fresh) forget();
  if (!again) failed = 0;
  trying = true;
  let want, all, r;
  try {
    if (!state.config) await refresh();
    if (gone()) return;
    if (!state.config) { trying = false; return; }
    want = state.config.sound[key(number)].preset;
    if (want !== coming) failed = 0;
    coming = want;
    if (want !== id || number !== held) reload = 0;
    // On a quick return, a read must not overtake the last queued edit for this preset.
    // A confirmed operation may also be waiting for those writes. Do not
    // reopen its old data while it is about to be reset or deleted.
    for (let operation; (operation = operations.get(want));) {
      await operation.catch(() => {});
      if (gone()) return;
    }
    const pending = want !== id && save.pending(want);
    if (pending) {
      await pending;
      if (gone()) return;
    }
    if (staleSame(want)) return defer();
    all = await presets(number, fresh);
    if (gone()) return;
    if (staleSame(want)) { list = all; return defer(); }
    // The settings that are shown stay with their preset until the new ones are here, so a change in between still goes to the right one.
    if (all.some(p => p.id === want)) r = await ask({ type: 'get_preset', id: want });
  } catch (e) {
    // The error of an older load is not about what is shown now, and the same error is told once.
    if (gone()) return;
    if (staleSame(want)) return defer();
    trying = false;
    if (!recover && held === number && id === want) reload = Math.max(reload, fresh ? 3 : 2);
    if (!failed++) throw e;
    return;
  }
  if (gone()) return;
  if (staleSame(want)) { list = all; return defer(); }
  trying = false;
  failed = 0;
  reload = 0;
  settledEdit = edits;
  invalidatedShown = false;
  list = all;
  id = want;
  held = number;
  data = undefined;
  if (r) ({ data, curve, changed, original } = r);
  draw();
}
const act = (what, p, invalidate = false) => what(p, orderPreset(p, invalidate)).then(() => {
  if (page) return load(true);
  forget();
  return labels().catch(mixerFailed);
}).catch(fail(tr("sonar.not_changed", "Not changed")));
const selectPreset = (number, preset, when) => selectionWrite = use(number, preset, when);
const choose = async p => {
  selection++;
  const number = page, before = loads;
  if (await selectPreset(number, p.id) === false || page !== number) return;
  if (loads === before) load().catch(fail(tr("sonar.preset_not_loaded", "Preset not loaded")));
};
const create = async p => {
  const number = page, order = orderPreset(p);
  let mine, baseline;
  const made = await copy(p, work => {
    // A canceled name prompt is not a new selection. Read the baseline after
    // older queued selections, not from the possibly stale displayed config.
    if (number === page) {
      mine = ++selection;
      baseline = selectionWrite.then(() => ask({ type: 'get_config' }))
        .then(({ config }) => config.sound[key(number)].preset).catch(() => undefined);
    }
    return order(work);
  });
  if (!made) return;
  // The new preset belongs to the original channel even if the user has
  // left it. Invalidate its cached list before updating any selection.
  forget();
  if (page !== number) return;
  // Even the queued config write must respect later selection or navigation.
  const from = await baseline;
  const current = () => from !== undefined && page === number && selection === mine;
  const eligible = c => current() && c.sound[key(number)].preset === from;
  if (current()) await selectPreset(number, made, eligible);
  if (page === number) {
    if (state.config.sound[key(number)].preset === made) browsing = false;
    load(true);
  }
};
const bringFile = async () => { const made = await fromFile(page); if (!made) return; await use(page, made); browsing = false; load(true); };
const more = (anchor, p) => menu(anchor, [
  [tr("sonar.save_as_a_new_preset", "Save as a new preset"), 'copy', () => create(p)],
  [tr("sonar.save_to_a_file", "Save to a file"), 'folder', () => toFile(p, orderPreset(p))],
  [tr("sonar.rename", "Rename"), 'rename', () => act(rename, p), { off: p.built_in }],
  [tr("sonar.reset_to_original", "Reset to original"), 'reset', () => act(reset, p, true), { off: !(p.id === id ? changed : p.changed) }],
  null,
  [tr("sonar.delete", "Delete"), 'bin', () => act(remove, p, true), { bad: true, off: p.built_in }]]);
const starred = p => { const b = square('star', p.favourite ? tr("sonar.remove_value_from_favourites", "Remove {preset} from favourites", { preset: p.name }) : tr("sonar.add_value_to_favourites", "Add {preset} to favourites", { preset: p.name }), () => act(star, p), 'square plain star'); b.ariaPressed = p.favourite; return b; };

let part = ['studio', 'changer'].includes(localStorage.micPart) ? localStorage.micPart : 'preset';
let mic, gain, fun, own, correction; // the microphone test, its boost, the voice changer and the studio voice, which must survive a new drawing
function stronger() {
  const b = boost();
  return make('div', { className: 'box panel' }, make('header', {}, make('h2', { textContent: tr("sonar.microphone_boost", "Microphone boost") })), make('div', { className: 'body' }, make('p', { className: 'dim', textContent: tr("sonar.makes_your_voice_louder_than_the_slider_allows_whatever_preset_is_on_a", "Makes your voice louder than the slider allows, whatever preset is on. A limiter keeps shouts from distorting. Noise gets louder too, so use AI noise cancelling with a high boost.") }), make('label', { className: 'slide' }, text('', tr("sonar.boost", "Boost")), b, b.out)));
}
let current; // the picture and the small line of the preset in use
function draw() {
  silence();
  resets = [];
  const now = list.find(p => p.id === id), favourites = list.filter(p => p.favourite), at = $('sonar').scrollTop;
  current = { tile: tile(now), note: text('dim') };
  const card = make('div', { className: 'box current' }, current.tile, make('div', { className: 'cut' }, page === 2 && text('dim base-preset-label', tr("sonar.base_preset", "Base preset")), make('strong', { className: 'cut', textContent: now?.name || tr("sonar.no_preset", "No preset"), title: now?.name || '' }), current.note),
    make('div', { className: 'side' }, ...now ? [starred(now), square('more', tr("sonar.more_for_value", "More for {name}", { name: now.name }), e => more(e.currentTarget, now))] : []));
  const browse = make('button', { icon: browsing ? 'close' : 'search', ariaLabel: browsing ? tr("sonar.close_presets", "Close presets") : tr("sonar.browse_presets", "Browse presets"), title: browsing ? tr("sonar.close_presets", "Close presets") : tr("sonar.browse_presets", "Browse presets"), ariaExpanded: browsing, onclick: () => { browsing = !browsing; draw(); } });
  const slots = Array.from({ length: 9 }, (_, i) => favourites[i]);
  const top = make('div', { className: 'presetbar' }, card, browse, make('div', { className: 'box favourites', role: 'group', ariaLabel: tr("sonar.favourites", "Favourites") },
    ...slots.map(p => p ? make('button', { ariaPressed: p.id === id, title: p.name, onclick: () => choose(p) }, tile(p, 100, 50), make('span', { textContent: p.name })) : make('div', { title: tr("sonar.star_a_preset_to_put_it_here", "Star a preset to put it here") }))));
  const rest = browsing ? [sheet()] : !list.length ? [make('div', { className: 'box' }, state.status.source.presets ? empty('bring', tr("sonar.no_presets_yet", "No presets yet"), tr("sonar.bring_yours_over_from_steelseries_sonar_sonar_keeps_its_own_copy", "Bring yours over from SteelSeries Sonar. Sonar keeps its own copy."), make('button', { className: 'main', textContent: tr("sonar.import_from_sonar", "Import from Sonar"), onclick: importSonar })) : empty(symbol(page), tr("sonar.no_presets_yet", "No presets yet"), tr("sonar.import_one_from_a_file_with_the_button_above", "Import one from a file with the button above.")))]
    : !data ? [make('div', { className: 'box' }, empty(symbol(page), tr("sonar.no_preset_on_this_channel", "No preset on this channel"), tr("sonar.the_sound_goes_through_as_it_is_pick_a_preset_to_shape_it", "The sound goes through as it is. Pick a preset to shape it."), make('button', { className: 'main', textContent: tr("sonar.browse_presets", "Browse presets"), onclick: () => { browsing = true; draw(); } })))]
      : editor();
  current.controls = !browsing && data ? rest : [];
  if (page !== 2) { redraw($('channel'), top, ...rest); mic?.sync?.(); own?.resumeTuning?.(); }
  else {
    // Browsing is about presets, so the other parts have to wait.
    const shown = browsing ? 'preset' : part;
    const parts = segments(tr("sonar.part_of_the_microphone_page", "Part of the microphone page"), [['preset', 'Preset'], ['studio', tr("sonar.studio_voice", "Studio voice")], ['changer', tr("sonar.voice_changer", "Voice changer")]], shown, v => { part = localStorage.micPart = v; browsing = false; draw(); });
    parts.classList.add('parts');
    const openStudio = () => { part = localStorage.micPart = 'studio'; browsing = false; draw(); };
    redraw($('channel'), top, mic = mic?.isConnected ? mic : check(micActive), parts,
      ...shown === 'changer' ? [fun ??= changer()] : shown === 'studio' ? [own ??= studio(), gain ??= stronger()] : [correction ??= tuningSummary(openStudio), ...rest]);
    own?.resumeTuning?.();
  }
  presetControls();
  $('sonar').scrollTop = at;
}
function status() {
  const now = list.find(p => p.id === id);
  current.note.textContent = controlsLocked() ? tr("sonar.finishing_preset_changes", "Finishing preset changes…") : !now ? tr("sonar.sound_goes_through_as_it_is", "Sound goes through as it is") : changed ? tr("sonar.changed_by_you", "Changed by you") : origin(now);
}

function sheet() {
  const own = { all: () => true, steelseries: p => p.built_in, favourites: p => p.favourite, mine: p => !p.built_in };
  const cards = make('div', { className: 'cards' });
  const fill = () => {
    const found = list.filter(p => own[filter](p) && p.name.toLowerCase().includes(wanted));
    cards.replaceChildren(...found.length ? found.map(p => {
      const c = make('div', { className: 'card' }, tile(p), make('div', { className: 'cut' }, make('h3', { className: 'cut', textContent: p.name, title: p.name }), text('dim', p.changed ? tr("sonar.changed_by_you", "Changed by you") : origin(p))),
        make('button', { className: 'pick', ariaLabel: tr("sonar.use_value", "Use {name}", { name: p.name }), onclick: () => choose(p) }), make('div', { className: 'side' }, starred(p), square('more', tr("sonar.more_for_value", "More for {name}", { name: p.name }), e => more(e.currentTarget, p))));
      if (p.id === id) c.ariaCurrent = 'true';
      return c;
    }) : [empty('search', tr("sonar.no_preset_fits", "No preset fits"), wanted ? tr("sonar.nothing_here_is_called_value", "Nothing here is called {name}.", { name: wanted }) : filter === 'favourites' ? tr("sonar.star_a_preset_and_it_shows_up_here", "Star a preset and it shows up here.") : tr("sonar.save_a_preset_as_a_new_one_and_it_shows_up_here", "Save a preset as a new one and it shows up here."))]);
    cards.classList.toggle('none', !found.length);
  };
  const field = search(tr("sonar.search_presets", "Search presets"), v => { wanted = v; fill(); });
  field.querySelector('input').value = wanted;
  const tabs = [['all', tr("sonar.all", "All")], ['steelseries', 'SteelSeries'], ['favourites', tr("sonar.favourites", "Favourites")], ['mine', tr("sonar.my_presets", "My presets")]].map(([f, label]) => make('button', { ariaPressed: f === filter, onclick: e => { filter = f; for (const b of tabs) b.ariaPressed = b === e.currentTarget; fill(); } }, label, text('', list.filter(own[f]).length)));
  fill();
  const now = list.find(p => p.id === id);
  return make('div', { className: 'box', id: 'browse' }, make('header', {}, make('h2', { textContent: tr("sonar.value_presets", "{channel} presets", { channel: named(page) }) }), make('div', { className: 'side' }, make('button', { icon: 'bring', textContent: '', onclick: bringFile }, tr("sonar.from_a_file", "From a file")), now && make('button', { icon: 'plus', textContent: '', onclick: () => create(now) }, tr("sonar.new_preset", "New preset")))),
    make('div', { className: 'filters' }, ...tabs, field), cards);
}

// Equaliser

const X = f => Math.log(f / 20) / Math.log(1000);
const Y = g => 0.5 - Math.max(-SCALE, Math.min(SCALE, g)) / SCALE / 2;
const within = (v, least, most) => Math.max(least, Math.min(most, v));
const save = latest(async ([to, value, gen]) => {
  saving++;
  let r;
  try { r = await ask({ type: 'save_preset', id: to, data: value }); }
  catch (e) {
    saving--;
    if (gen === edits) settledEdit = gen;
    fail(tr("sonar.not_changed", "Not changed"))(e);
    if (to === id && held === page && gen === edits) reload = Math.max(reload, 1);
    catchUp();
    return;
  }
  saving--;
  if (gen === edits) settledEdit = gen;
  if (to !== id || held !== page || gen !== edits) { catchUp(); return; }
  if (reload === 1) reload = 0;
  if (coming === id) failed = 0;
  ({ curve, changed, original } = r);
  for (const f of resets) f();
  eq.line?.();
  status();
  const p = list.find(p => p.id === to);
  if (p) {
    p.changed = changed;
    p.curve = Array.from({ length: 40 }, (_, i) => curve[Math.round(i / 39 * (curve.length - 1))]);
    const fresh = tile(p);
    current.tile.replaceWith(fresh);
    current.tile = fresh;
  }
  catchUp();
}, ([to]) => to);
// After a switch of the page, the controls of the channel before can stay for a moment. A change there is not saved.
const edited = () => {
  if (held !== page || controlsLocked()) return false;
  const gen = ++edits;
  if (reload === 1) reload = 0;
  if (coming === id) failed = 0;
  return save([id, structuredClone(data), gen]);
};

let eq = {};
const TONES = [[tr("sonar.bass", "Bass"), 'bassBoostState'], [tr("sonar.voice", "Voice"), 'voiceClarityState'], [tr("sonar.treble", "Treble"), 'trebleBoostState']];
function equaliser() {
  const bandOf = n => data.parametricEQ[`filter${n}`];
  const grid = svg('svg', { viewBox: '0 0 1000 1000', preserveAspectRatio: 'none', 'aria-hidden': 'true' });
  const hz = make('div', { className: 'axis hz' }), db = make('div', { className: 'axis db' });
  for (const f of [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]) {
    if (f > 20 && f < 20000) grid.append(svg('path', { d: `M${X(f) * 1000} 0V1000`, class: 'grid' }));
    hz.append(make('span', { textContent: f < 1000 ? f : `${f / 1000}k`, css: { left: `${X(f) * 100}%` } }));
  }
  for (const g of [12, 6, 0, -6, -12]) {
    grid.append(svg('path', { d: `M0 ${Y(g) * 1000}H1000`, class: g ? 'grid' : 'zero' }));
    db.append(make('span', { textContent: g > 0 ? `+${g}` : g, css: { top: `${Y(g) * 100}%` } }));
  }
  const area = svg('path', { class: 'area' }), path = svg('path', { class: 'curve' });
  grid.append(area, path);
  const graph = make('div', { className: 'graph', role: 'group', ariaLabel: tr("sonar.equaliser_bands", "Equaliser bands") });
  const dots = Array.from({ length: 10 }, (_, i) => {
    const n = i + 1, b = make('button', { textContent: n });
    b.onfocus = () => { band = n; paint(); };
    let from; // where it was taken, and how far from its middle
    b.onpointerdown = e => {
      b.focus();
      b.setPointerCapture(e.pointerId);
      const r = b.getBoundingClientRect();
      from = { x: e.clientX, y: e.clientY, dx: e.clientX - r.left - r.width / 2, dy: e.clientY - r.top - r.height / 2 };
    };
    b.onpointermove = e => {
      if (!b.hasPointerCapture(e.pointerId)) return;
      // A click only chooses the band.
      if (!from.moved && Math.hypot(e.clientX - from.x, e.clientY - from.y) < 4) return;
      from.moved = true;
      const r = graph.getBoundingClientRect(), f = bandOf(n), x = e.clientX - from.dx, y = e.clientY - from.dy;
      f.enabled = true;
      f.frequency = Math.round(20 * 1000 ** within((x - r.left) / r.width, 0, 1));
      f.gain = within(Math.round((0.5 - within((y - r.top) / r.height, 0, 1)) * 2 * SCALE * 10) / 10, -RANGE, RANGE);
      moved();
    };
    b.onkeydown = e => {
      const f = bandOf(n), step = { ArrowUp: [0, 0.5], ArrowDown: [0, -0.5], ArrowRight: [1, 0], ArrowLeft: [-1, 0] }[e.key];
      if (!step) return;
      e.preventDefault();
      f.gain = within(Math.round((f.gain + step[1]) * 10) / 10, -RANGE, RANGE);
      f.frequency = within(Math.round(f.frequency * 1.05946 ** step[0]), 20, 20000);
      moved();
    };
    b.addEventListener('wheel', e => {
      e.preventDefault();
      band = n;
      bandOf(n).qFactor = within(Math.round(bandOf(n).qFactor * (e.deltaY < 0 ? 1.1 : 1 / 1.1) * 1000) / 1000, 0.1, 10);
      moved();
    }, { passive: false });
    b.ondblclick = () => { bandOf(n).enabled = !bandOf(n).enabled; moved(); };
    return b;
  });
  graph.append(grid, ...dots);

  const title = make('h3'), fields = {};
  const set = (k, v) => { if (v !== undefined) bandOf(band)[k] = v; moved(); };
  const shown = k => k === 'type' ? bandOf(band)[k] : Math.round(bandOf(band)[k] * 1000) / 1000;
  const number = (k, label, unit, least, most, step) => {
    const i = fields[k] = make('input', { type: 'number', min: least, max: most, step, ariaLabel: label });
    // The field of whoever types is left alone, so what was made of the number is shown here.
    i.onchange = () => { if (i.value !== '' && Number.isFinite(i.valueAsNumber)) set(k, within(i.valueAsNumber, least, most)); i.value = shown(k); };
    i.onblur = () => { i.value = shown(k); };
    return make('label', {}, label, i, unit);
  };
  fields.type = make('select', { ariaLabel: tr("sonar.shape", "Shape"), onchange: () => set('type', fields.type.value) }, ...Object.entries(KINDS).map(([value, textContent]) => make('option', { value, textContent })));
  fields.enabled = toggle(tr("sonar.band_on", "Band on"), true, v => set('enabled', v));
  const row = make('div', { className: 'bandrow' }, title, make('label', {}, tr("sonar.shape", "Shape"), fields.type), number('frequency', tr("sonar.frequency", "Frequency"), 'Hz', 20, 20000, 1), number('gain', tr("sonar.gain", "Gain"), 'dB', -RANGE, RANGE, 0.1), number('qFactor', tr("sonar.width_q", "Width (Q)"), '', 0.1, 10, 0.1), make('label', {}, tr("sonar.band_on", "Band on"), fields.enabled));

  const line = () => {
    const d = curve.map((g, i) => `${i ? 'L' : 'M'}${(i / (curve.length - 1) * 1000).toFixed(1)} ${(Y(g) * 1000).toFixed(1)}`).join('');
    path.setAttribute('d', d);
    area.setAttribute('d', d && `${d}V500H0z`);
  };
  const paint = () => {
    dots.forEach((b, i) => {
      const f = bandOf(i + 1), flat = ['lowPass', 'highPass', 'notchFilter'].includes(f.type);
      b.style.left = `${X(within(f.frequency, 20, 20000)) * 100}%`;
      b.style.top = `${Y(flat ? 0 : f.gain) * 100}%`;
      b.classList.toggle('off', !f.enabled);
      b.ariaPressed = band === i + 1;
      b.ariaLabel = tr("sonar.band_value_value_hz_valuevalue", "Band {band}, {frequency} Hz, {gain}{state}", { band: i + 1, frequency: Math.round(f.frequency), gain: decibels(f.gain), state: f.enabled ? '' : tr("sonar.off", ", off") });
    });
    const f = bandOf(band);
    title.textContent = tr("sonar.band_value", "Band {band}", { band: band });
    for (const [k, i] of Object.entries(fields)) if (i !== document.activeElement) i.type === 'checkbox' ? i.checked = f[k] : i.value = shown(k);
  };
  const moved = () => { paint(); edited(); };
  eq = { line };
  paint();
  line();
  const p = panel(tr("sonar.equaliser", "Equaliser"), toggle(tr("sonar.equaliser", "Equaliser"), data.parametricEQ.enabled, v => { data.parametricEQ.enabled = v; for (const [, k] of TONES) if (data[k]) data[k].enabled = v; p.classList.toggle('off', !v); edited(); }), ['parametricEQ', ...TONES.map(t => t[1])],
    make('div', { className: 'eq' }, make('div', { className: 'ranges', css: { 'grid-template-columns': REGIONS.slice(0, -1).map(([, f], i) => `${X(REGIONS[i + 1][1]) - X(f)}fr`).join(' ') } }, ...REGIONS.slice(0, -1).map(([n]) => make('span', { textContent: n }))), db, graph, hz),
    row, data.bassBoostState && make('div', { className: 'tone' }, ...TONES.map(([label, k]) =>
      slide(label, data[k].value, v => { data[k] = { ...data[k], enabled: data.parametricEQ.enabled, value: v }; }))));
  p.classList.toggle('off', !data.parametricEQ.enabled);
  return p;
}
function slide(label, value, set, least = -12, most = 12, zero = 0) {
  const s = slider({ least, most, step: 0.1, value, zero, label, write: decibels, oninput: v => { set(v); edited(); } });
  return make('label', { className: 'slide' }, text('', label), s, s.out);
}

// Test sounds: the main process plays them, this only shows which speaker it is.

const STEP = 800; // ms, as in tones.rs
const ROUND = ['frontLeft', 'center', 'frontRight', 'sideRight', 'rearRight', 'rearLeft', 'sideLeft'];
let test;
function silence() {
  if (!test) return;
  clearTimeout(test.timer);
  test.done();
  test = undefined;
  ask({ type: 'test_speakers', channel: null }).catch(() => {});
}

function space() {
  const ring = make('div', { className: 'ring', role: 'group', ariaLabel: tr("sonar.speakers_around_you", "Speakers around you") }), channels = data.virtualSurroundChannels;
  const head = svg('svg', { viewBox: '0 0 64 64', 'aria-hidden': 'true' });
  head.append(svg('path', { d: HEAD }));
  ring.append(head);
  const speakers = {};
  for (const [k, label] of SPEAKERS) {
    const b = make('button', { textContent: label });
    const place = () => {
      const a = channels[k].position * Math.PI / 180;
      b.style.left = `${50 - Math.sin(a) * 42}%`;
      b.style.top = `${50 - Math.cos(a) * 42}%`;
      b.ariaLabel = tr("sonar.value_speaker_value_degrees_value", "{speaker} speaker, {degrees} degrees {direction}", { speaker: k.replace(/[A-Z]/, c => ` ${c.toLowerCase()}`), degrees: Math.abs(channels[k].position), direction: channels[k].position < 0 ? tr("sonar.direction_right", "right") : tr("sonar.direction_left", "left") });
      b.title = `${Math.abs(channels[k].position)}°`;
    };
    const turn = v => { channels[k].position = Math.round(((v + 540) % 360) - 180); place(); edited(); };
    b.onpointerdown = e => { b.setPointerCapture(e.pointerId); };
    b.onpointermove = e => {
      if (!b.hasPointerCapture(e.pointerId) || !e.buttons) return;
      const r = ring.getBoundingClientRect();
      turn(Math.atan2(r.left + r.width / 2 - e.clientX, r.top + r.height / 2 - e.clientY) * 180 / Math.PI);
    };
    b.onkeydown = e => { const step = { ArrowLeft: 5, ArrowRight: -5 }[e.key]; if (step) { e.preventDefault(); turn(channels[k].position + step); } };
    place();
    speakers[k] = b;
    ring.append(b);
  }
  const room = slider({ least: -12, most: 0, step: 0.1, value: data.reverbGainDB, zero: -12, label: tr("sonar.from_performance_to_immersion", "From performance to immersion"), write: v => `${Math.round((v + 12) / 0.12)}%`, oninput: v => { data.reverbGainDB = v; edited(); } });
  // Sonar keeps the distance as one gain for all speakers: 12 dB more is as near as it gets.
  const gains = SPEAKERS.map(([k]) => channels[k].gain);
  const distance = slider({ least: 0, most: 100, value: 100 - gains.reduce((a, b) => a + b, 0) / gains.length / 12 * 100, zero: 100, label: tr("sonar.distance_of_the_speakers", "Distance of the speakers"), write: v => `${Math.round(v)}`,
    oninput: v => { for (const [k] of SPEAKERS) channels[k].gain = Math.round((100 - v) * 1.2) / 10; edited(); } });
  const fit = make('button', { icon: 'sound', textContent: tr("sonar.find_my_fit", "Find my fit"), title: tr("sonar.compare_a_few_measured_ears_and_keep_what_suits_yours", "Compare a few measured ears and keep what suits yours"), onclick: () => { silence(); find(); } });
  const about = make('p'), form = v => { fit.hidden = v === 'speakers'; about.textContent = v === 'speakers' ? tr("sonar.for_two_speakers_in_front_of_you_sounds_from_the_side_and_behind_reach", "For two speakers in front of you. Sounds from the side and behind reach past them. Sit in the middle, as far from each speaker as they are apart.") : tr("sonar.for_headphones_drag_a_speaker_to_move_it_games_have_to_send_7_1_sound_", "For headphones. Drag a speaker to move it. Games have to send 7.1 sound for steps behind you to come from behind you. Leave it off where the game has its own 3D sound, such as HRTF in VALORANT."); };
  form(data.formFactor);
  const play = make('button', { icon: 'play' }, text('', tr("sonar.play_test_sounds", "Play test sounds")));
  play.onclick = async () => {
    if (test) return silence();
    const light = i => { for (const [k, b] of Object.entries(speakers)) b.classList.toggle('heard', k === ROUND[i]); };
    const label = (name, words) => play.replaceChildren(icon(name), text('', words));
    const mine = test = { done: () => { light(-1); label('play', tr("sonar.play_test_sounds", "Play test sounds")); } };
    label('pause', tr("sonar.stop", "Stop"));
    try { await ask({ type: 'test_speakers', channel: page }); } catch (e) { silence(); return fail(tr("sonar.not_played", "Not played"))(e); }
    const next = i => { if (test !== mine) return; if (i === ROUND.length) return silence(); light(i); mine.timer = setTimeout(() => next(i + 1), STEP); };
    next(0);
  };
  const p = panel(tr("sonar.spatial_audio", "Spatial audio"), toggle(tr("sonar.spatial_audio", "Spatial audio"), data.virtualSurroundState, v => { data.virtualSurroundState = v; p.classList.toggle('off', !v); edited(); }), ['virtualSurroundState', 'formFactor', 'reverbGainDB', 'virtualSurroundChannels'],
    make('div', { className: 'space' }, ring, make('div', {},
      make('div', { className: 'spacebar' }, segments(tr("sonar.what_you_listen_with", "What you listen with"), [['headphones', tr("sonar.headphones", "Headphones")], ['speakers', tr("sonar.speakers", "Speakers")]], data.formFactor, v => { data.formFactor = v; form(v); edited(); }), play, fit),
      about,
      make('div', { className: 'ends' }, room, text('', tr("sonar.performance", "Performance")), room.out, text('', tr("sonar.immersion", "Immersion"))),
      make('label', { className: 'slide' }, text('', tr("sonar.distance", "Distance")), distance, distance.out))));
  p.classList.toggle('off', !data.virtualSurroundState);
  return p;
}

function editor() {
  if (!data.bassBoostState) return [equaliser(), ...voice(data, page === 2, panel, edited)];
  const level = slider({ least: 0, most: 1, step: 0.01, value: data.smartVolume.volumeLevel, label: tr("sonar.how_much_smart_volume_does", "How much smart volume does"), write: v => `${Math.round(v * 100)}%`, oninput: v => { data.smartVolume.volumeLevel = v; edited(); } });
  const smart = panel(tr("sonar.smart_volume", "Smart volume"), toggle(tr("sonar.smart_volume", "Smart volume"), data.smartVolume.enabled, v => { data.smartVolume.enabled = v; smart.classList.toggle('off', !v); edited(); }), ['smartVolume'],
    make('p', { className: 'dim', textContent: tr("sonar.brings_quiet_and_loud_sounds_closer_together", "Brings quiet and loud sounds closer together.") }),
    segments(tr("sonar.loudness", "Loudness"), [['quiet', tr("sonar.quiet", "Quiet")], ['balanced', tr("sonar.balanced", "Balanced")], ['loud', tr("sonar.loud", "Loud")]], data.smartVolume.loudness, v => { data.smartVolume.loudness = v; edited(); }), make('label', { className: 'slide' }, text('', tr("sonar.level", "Level")), level, level.out));
  smart.classList.toggle('off', !data.smartVolume.enabled);
  return [equaliser(), space(), make('div', { className: 'pair' },
    panel(tr("sonar.volume_boost", "Volume boost"), undefined, ['generalGain'], make('p', { className: 'dim', textContent: tr("sonar.louder_than_the_slider_allows_a_limiter_keeps_it_from_distorting", "Louder than the slider allows. A limiter keeps it from distorting.") }), slide(tr("sonar.gain", "Gain"), data.generalGain, v => { data.generalGain = v; })), smart)];
}

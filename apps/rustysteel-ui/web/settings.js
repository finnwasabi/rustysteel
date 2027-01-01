import { currentLanguage, languages, saveLanguage, t as tr } from './i18n.js';
import { reloadLanguage } from './language-transition.js';
// Settings that have no better place.
import { masterRecordingEnabled, recordingActive, setRecordingSource } from './recording.js';
import { setRecordingEnabled } from './capture-controls.js';
import { clipMicValue, micOptions, readCaptureScreens, readClipInputs, screenOptions, setCaptureDevice } from './capture-devices.js';
import { $, ask, change, choose, decibels, dialog, durable, empty, fail, hotkey, inUse, invoke, latest, make, menu, once, onRefresh, question, readable, redraw, refresh, segments, settled, slider, square, state, text, thrift, toast, toggle } from './ui.js';
import { forget } from './presets.js';
import { pick as fits } from './fit.js';
import { apps, farewell, missing, own, restoreSonar, unmake, updateButtons, updates, ways, WHY } from './setup.js';

// Settings is its own small navigation, not another main-rail section per topic.
const sections = [
  ['general', tr("settings.general", "General")], ['audio', tr("settings.audio", "Audio")], ['capture', tr("settings.capture", "Capture")],
  ['shortcuts', tr("settings.shortcuts", "Shortcuts")], ['updates', tr("settings.updates_help", "Updates & Help")],
];
const hasSection = id => sections.some(([name]) => name === id);
let selected = hasSection(localStorage.settingsSection) ? localStorage.settingsSection : 'general';
let filled, panel, buttons, lists = {}, revision = 0;
const scroll = new Map(), requests = new Map();

function mount() {
  if (panel) return;
  buttons = new Map(sections.map(([id, label]) => {
    const button = make('button', { type: 'button', textContent: label, onclick: () => show(id) });
    button.setAttribute('aria-controls', 'settings-panel');
    return [id, button];
  }));
  panel = make('div', { id: 'settings-panel', className: 'settings-panel', role: 'region' }, make('p', { className: 'dim', textContent: tr("settings.loading_settings", "Loading settings…") }));
  $('settings').append(make('div', { className: 'settings-header' },
    make('h1', { textContent: tr("settings.settings", "Settings") }),
    make('nav', { className: 'settings-nav', ariaLabel: tr("settings.settings_sections", "Settings sections") }, ...buttons.values())), panel);
}

async function load(key, get) {
  const token = (requests.get(key) || 0) + 1;
  requests.set(key, token);
  lists[key] = { loading: true, value: lists[key]?.value };
  revision++; draw();
  try {
    const value = await get();
    if (requests.get(key) === token) lists[key] = { value };
  } catch (e) {
    if (requests.get(key) === token) lists[key] = { error: readable(e) };
  } finally {
    if (requests.get(key) === token) { revision++; draw(); }
  }
}

const readAudio = () => Promise.all([
  load('outputs', async () => {
    const { heads, outputs } = await ask({ type: 'outputs' });
    if (!Array.isArray(heads) || !Array.isArray(outputs)) throw Error(tr("settings.no_device_list_returned", "No device list returned"));
    return { heads, outputs };
  }),
  load('inputs', async () => {
    const { inputs } = await ask({ type: 'inputs' });
    if (!Array.isArray(inputs)) throw Error(tr("settings.no_microphone_list_returned", "No microphone list returned"));
    return inputs;
  }),
]);
const readScreens = () => load('screens', readCaptureScreens);
const readCaptureMics = () => load('clip_inputs', readClipInputs);
const readCaptureDevices = () => Promise.all([readScreens(), readCaptureMics()]);

export async function show(section) {
  if ($('settings').hidden) return;
  mount();
  if (hasSection(section) && section !== selected) {
    // Navigating away must release a hotkey field or commit text edits.
    if (panel.contains(document.activeElement)) document.activeElement?.blur();
    scroll.set(selected, $('settings').scrollTop);
    selected = localStorage.settingsSection = section;
    filled = undefined;
    draw();
    $('settings').scrollTop = scroll.get(selected) || 0;
  } else {
    filled = undefined;
    draw();
  }
  if (selected === 'audio') await readAudio();
  else if (selected === 'capture') await readCaptureDevices();
}

export const devices = () => ask({ type: 'outputs' });
/// Every device that is there, in the order in which they are used
export const ordered = (all, wanted = state.config.sound.outputs) => {
  const at = d => (wanted.indexOf(d[0]) + 1) || Infinity;
  return all.toSorted((a, b) => at(a) < at(b) ? -1 : at(a) > at(b) ? 1 : 0);
};
/// Puts a device first, or all of them in a new order. Devices that are unplugged keep their place behind.
const put = (key, ids) => change(c => { c.sound[key] = [...ids, ...c.sound[key].filter(o => !ids.includes(o))]; });
export const prefer = (...ids) => put('outputs', ids);
const bringAll = async () => {
  const r = await ask({ type: 'import_sonar' });
  forget();
  dispatchEvent(new Event('presets'));
  return r;
};
export const importSonar = once(async () => {
  try {
    const r = await bringAll();
    toast(tr("settings.new_presets", "{n} new presets", { n: r.presets }), [r.profiles && tr("settings.import_profiles", "{n} game profiles came along.", { n: r.profiles }), r.skipped.length && tr("settings.import_skipped", "{n} presets could not be read.", { n: r.skipped.length }), !r.presets && tr("settings.everything_was_here_already", "Everything was here already.")].filter(Boolean).join(' '));
  } catch (e) { fail(tr("settings.not_imported", "Not imported"))(e); }
});
/// Shown once, on the first start.
export const changeLanguage = id => saveLanguage(id, value => change(c => { c.general.language = value; }), settled,
  async (language, current, view, labels) => {
    const retry = () => toast(tr('language.refresh_failed', 'Language saved, but the window could not refresh. Choose the language again or close and reopen RustySteel.'), undefined, true);
    try {
      const reloaded = await reloadLanguage(language, current, view, labels, settled, retry);
      if (reloaded === false) retry();
      return reloaded;
    } catch { retry(); return false; }
  });

// The language step happens before the first-run guide and its one-time preset import.
export async function welcome() {
  if (!state.config.general.language) {
    let choice = currentLanguage();
    const proceed = await dialog('welcome', close => [
      make('h2', { textContent: tr('language.welcome', 'Welcome to RustySteel') }),
      make('p', { textContent: tr('language.choose', 'Choose your language. You can change it in Settings later.') }),
      row(tr('language.title', 'Language'), '', segments(tr('language.title', 'Language'), languages(), choice, id => { choice = id; })),
      make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: tr('language.continue', 'Continue'), onclick: () => close(true) }))
    ]);
    if (!proceed) return;
    const changed = choice !== currentLanguage();
    if (!await changeLanguage(choice) || changed) return;
  }
  return guide();
}
const guide = () => dialog('welcome', close => {
  const s = state.status.source, lack = !s.channels && !state.status.sonar && missing();
  const help = lack && !lack.open && lack.label && make('button', { className: lack.main ? 'main' : '', textContent: lack.label, onclick: () => { close(); lack.action(); } });
  // Copying changes nothing in GG, so nobody has to be asked.
  const copied = make('p', { textContent: tr("settings.copying_yours_from_steelseries_gg", "Copying yours from SteelSeries GG.") });
  if (s.presets) bringAll().then(r => { copied.textContent = tr("settings.valuevalue_steelseries_gg_keeps_its_own", "{presets}{profiles}. SteelSeries GG keeps its own.", { presets: r.presets ? tr("settings.copied_presets", "{n} presets copied", { n: r.presets }) : tr("settings.all_presets_are_here", "All presets are here"), profiles: r.profiles ? tr("settings.copied_profiles", ", and {n} game profiles", { n: r.profiles }) : '' }); },
    e => { copied.textContent = tr("settings.copy_error", "Not copied: {error}. You can try again in Settings.", { error: readable(e) }); });
  return [make('h2', { textContent: tr("settings.welcome_to_rustysteel", "Welcome to RustySteel") }), make('p', { textContent: tr("settings.a_few_things_to_set_up_you_find_all_of_them_in_settings_later", "A few things to set up. You find all of them in Settings later.") }),
    make('div', { className: 'rows' },
      ...s.presets ? [make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: tr("settings.presets_and_game_profiles", "Presets and game profiles") }), copied))] : [],
      ...!lack ? [] : lack.open ? [make('div', { className: 'row tall' }, make('h3', { textContent: tr("settings.sound_channels", "Sound channels") }), make('p', { textContent: WHY }), ways(close))] : [row(tr("settings.sound_channels", "Sound channels"), lack.detail, help || '')],
      row(tr("settings.theme", "Theme"), '', segments(tr("settings.theme", "Theme"), [['', tr("settings.windows", "Windows")], ['light', tr("settings.light", "Light")], ['dark', tr("settings.dark", "Dark")]], state.config.general.theme, v => change(c => { c.general.theme = v; }))),
      row(tr("settings.start_with_windows", "Start with Windows"), tr("settings.so_the_volume_keys_and_clips_always_work", "So the volume keys and clips always work."), toggle(tr("settings.start_with_windows", "Start with Windows"), state.config.general.start_with_windows, v => change(c => { c.general.start_with_windows = v; })))),
    make('p', { textContent: (state.config.capture.save_hotkey ? tr("settings.welcome_hotkey", "{key} saves the last {seconds} seconds of your game.", { key: state.config.capture.save_hotkey.replaceAll('+', ' + '), seconds: state.config.capture.clip_seconds }) : tr("settings.welcome_no_hotkey", "Choose a key in Settings, and it saves the last {seconds} seconds of your game.", { seconds: state.config.capture.clip_seconds })) + " " + (state.status.sonar ? tr("settings.your_sound_stays_with_steelseries_sonar_until_you_switch_it_over_on_th", "Your sound stays with SteelSeries Sonar until you switch it over on the Audio page. Then quit SteelSeries GG, because only one of the two can handle it.") : lack ? tr("settings.that_works_without_the_channels_too", "That works without the channels, too.") : tr("settings.switch_the_sound_channels_on_when_you_like_on_the_audio_page", "Switch the sound channels on when you like, on the Audio page.")) }),
    make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: tr("settings.get_started", "Get started"), onclick: () => close() }))];
}).then(() => change(c => { c.general.welcomed = true; }));
/// `asked` when the user has just agreed to the switch
export const sound = once(async (on, asked) => {
  // Both at once would be heard as an echo.
  while (on) {
    await refresh();
    const sonar = state.status.sonar;
    if (asked && !sonar) break;
    if (!await question({ title: tr("settings.switch_your_sound_to_rustysteel", "Switch your sound to RustySteel?"), action: sonar ? tr("settings.i_have_quit_it", "I have quit it") : tr("settings.switch", "Switch"),
      detail: sonar ? tr("settings.only_one_of_the_two_can_handle_your_sound_steelseries_gg_is_still_runn", "Only one of the two can handle your sound. SteelSeries GG is still running: right click its icon in the tray and choose Exit, then come back here.")
        : tr("settings.channels_presets_and_volumes_stay_as_they_are_rustysteel_starts_with_w", "Channels, presets and volumes stay as they are. RustySteel starts with Windows from now on, so that they always play. You can switch back here at any time.") })) return;
    if (!sonar) break;
  }
  await change(c => { c.sound.enabled = on; if (on) c.general.start_with_windows = true; });
  if (on) await farewell();
});

export const row = (title, detail, control) => make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: title }), detail && make('p', { textContent: detail })), control);
const group = (title, ...rows) => make('div', { className: 'group' }, make('h2', { textContent: title }), make('div', { className: 'box' }, ...rows));

const file = path => path.split(/[\\/]/).pop();
const same = (a, b) => a.replace(/\s/g, '').toLowerCase() === b.replace(/\s/g, '').toLowerCase();
/// Which programs are recorded. Games are recognised by their folder, so this is only for what differs.
const recorded = () => dialog('picker', close => {
  const list = make('div', { className: 'options' });
  const fill = () => {
    const c = state.config, { extra_games: extra, ignored_games: ignored } = c.capture, all = new Map();
    for (const g of c.sound.profiles.games) all.set(g.exe.toLowerCase(), [g.name, file(g.exe)]);
    for (const exe of [...extra, ...ignored]) if (![...all.values()].some(g => same(g[1], exe))) all.set(exe.toLowerCase(), [exe.replace(/\.exe$/i, ''), exe]);
    const rows = [...all.values()].sort((a, b) => a[0].localeCompare(b[0]));
    list.replaceChildren(...rows.length ? rows.map(([name, exe]) => make('label', { className: 'row' }, make('div', {}, make('h3', { className: 'cut', textContent: name }), make('p', { className: 'cut', textContent: exe })),
      toggle(tr("settings.record_program", "Record {name}", { name }), !ignored.some(i => same(i, exe)), on => change(c => {
        c.capture.ignored_games = c.capture.ignored_games.filter(i => !same(i, exe));
        if (!on) c.capture.ignored_games.push(exe);
      })))) : [empty('game', tr("settings.nothing_here_yet", "Nothing here yet"), tr("settings.games_are_still_recognised_by_themselves", "Games are still recognised by themselves."))]);
  };
  const add = make('button', { icon: 'plus', onclick: async () => {
    let found;
    try { found = (await ask({ type: 'games' })).games; } catch (e) { return fail(tr("settings.programs_not_found", "Programs not found"))(e); }
    menu(add, found.map(g => [g.name, 'game', () => change(c => {
      const exe = file(g.exe);
      c.capture.ignored_games = c.capture.ignored_games.filter(i => !same(i, exe));
      if (!c.capture.extra_games.some(i => same(i, exe))) c.capture.extra_games.push(exe);
    }).then(fill)]), 'long');
  } }, tr("settings.add_a_program", "Add a program"));
  fill();
  return [make('header', {}, make('h2', { textContent: tr("settings.recorded_programs", "Recorded programs") }), square('close', tr("settings.close", "Close"), () => close())), make('p', { textContent: tr("settings.games_from_the_known_stores_are_recorded_by_themselves_switch_off_what", "Games from the known stores are recorded by themselves. Switch off what you never want in a clip, or add a program that is missing.") }), list, make('div', { className: 'buttons' }, add)];
});

function draw() {
  if ($('settings').hidden) return;
  mount();
  for (const [id, button] of buttons) button.ariaCurrent = id === selected ? 'page' : null;
  panel.ariaLabel = tr("settings.section_region", "{section} settings", { section: sections.find(([id]) => id === selected)[1] });
  if (!state.config) return;
  const { general, capture, sound: s } = state.config, { version, capture_pid, capture_restarts, source, manual_desktop_capture: manual } = state.status, [news, label, act] = updates();
  // These are actual routes, not the preferred device. The engine can have several active playback sessions.
  const playback = selected === 'audio' ? [...new Set([state.status.sound?.output, ...(state.status.sound?.outputs || []).map(([, id]) => id)].filter(Boolean))].sort() : [];
  const input = selected === 'audio' && state.status.sound?.mic?.input ? [state.status.sound.mic.input] : [];
  const now = JSON.stringify([selected, revision, general, { ...s, master: 0, profiles: 0 }, capture, manual, capture_pid, capture_restarts, state.status.capture_problem, selected === 'capture' && state.status.clip_mic_available, selected === 'audio' && [playback, input], state.status.sonar, source, news, label]);
  if (now === filled || inUse(panel)) return;
  filled = now;
  const set = (part, key) => v => change(c => { c[part][key] = v; });
  const recordSource = key => v => change(c => setRecordingSource(c.capture, key, v));
  const key = (title, name) => row(title, '', hotkey(title, () => state.config.sound[name], (c, v) => { c.sound[name] = v; }));
  /// `wanted` and `unwanted` are the settings with the order and with the devices that are switched off, `live` is the device in use.
  /// Only what the user has ranked and allows gets a number: without any of those, Windows' earlier choice counts and not the first one here.
  const order = (found, wanted, unwanted, live) => {
    const names = new Map(found);
    const ranks = sound => {
      const every = [...new Set(sound[wanted])], out = id => sound[unwanted].includes(id);
      const ranked = every.filter(id => !out(id));
      // Show the missing preferred device and any missing priorities ahead of a connected or active one.
      const shown = ranked.slice(0, Math.max(1, ranked.findLastIndex(id => names.has(id) || live.includes(id)) + 1));
      return { every, out, ranked, shown };
    };
    const { every, out, ranked, shown } = ranks(s);
    // Capture only the user's device and intent. change() reads the latest config for every queued save and CAS retry.
    const alter = (id, action) => change(c => {
      const { every, out, shown } = ranks(c.sound);
      if (out(id)) return; // an earlier exclusion wins over a stale reorder button
      const next = action(every, shown);
      if (next) c.sound[wanted] = next;
    });
    const first = id => alter(id, every => [id, ...every.filter(o => o !== id)]);
    const swap = (id, by) => alter(id, (every, shown) => {
      const i = shown.indexOf(id), other = i >= 0 && shown[i + by];
      if (other) return every.map(o => o === id ? other : o === other ? id : o);
    });
    const append = id => alter(id, (every, shown) => {
      if (!every.includes(id)) return every.toSpliced(every.indexOf(shown.at(-1)) + 1, 0, id);
    });
    // Not `disabled`, because that would drop the focus of somebody who moves a device to the end with the keyboard.
    const act = (label, name, onclick) => make('button', { type: 'button', textContent: label, ariaLabel: tr("settings.reorder_device", "{label} {name}", { label, name }), ariaDisabled: onclick ? null : 'true', onclick });
    const entry = (id, rank) => {
      const here = names.has(id), used = live.includes(id), off = out(id);
      const name = here ? names.get(id) : used ? tr("settings.device_just_connected", "Device not in list yet") : wanted === 'inputs' ? tr("settings.device_missing_mic", "Unavailable microphone") : tr("settings.device_missing", "Unavailable device");
      const role = off ? tr("settings.device_not_used", "Not used") : rank === 1 ? tr("settings.device_preferred", "Preferred") : rank ? tr("settings.device_backup", "Backup") : here ? tr("settings.device_automatic", "Automatic") : '';
      const lack = here || used ? '' : rank > 1 ? tr("settings.device_not_connected", "Not connected") : s.fallback ? tr("settings.device_missing_next", "Not connected. RustySteel uses the next available device until it returns.") : tr("settings.device_missing_wait", "Not connected. RustySteel waits until it returns.");
      const step = (label, by) => { const other = shown[rank - 1 + by]; return act(label, name, other && (() => swap(id, by))); };
      const moves = off ? [] : rank ? shown.length > 1 ? [step(tr("settings.move_up", "Move up"), -1), step(tr("settings.move_down", "Move down"), 1)] : []
        : [act(tr("settings.device_prefer", "Set as preferred"), name, () => first(id)), ...shown.length ? [act(tr("settings.device_add_backup", "Add as backup"), name, () => append(id))] : []];
      return make('li', { className: [rank && 'ranked', off && 'out', !here && !used && 'gone'].filter(Boolean).join(' '), data: { seat: `${wanted} ${id}` } },
        make('span', { className: 'rank', textContent: rank ? String(rank) : '' }),
        make('div', {}, make('span', { className: 'name', textContent: name }),
          make('p', {}, make('span', { textContent: role }), used && make('span', { className: 'now', textContent: tr("settings.device_in_use", "In use") }), lack && make('span', { textContent: lack }))),
        here && make('div', { className: 'acts' }, ...moves, make('label', {}, make('span', { textContent: tr("settings.device_use", "Allow") }),
          toggle(tr("settings.use_device", "Use {name}", { name }), !off, v => change(c => { c.sound[unwanted] = [...c.sound[unwanted].filter(o => o !== id), ...v ? [] : [id]]; })))));
    };
    const rest = [...new Set([...ordered(found, s[wanted]).map(d => d[0]), ...live])];
    const note = !rest.length ? tr("settings.device_none_found", "No connected device found.")
      : rest.every(out) ? tr("settings.device_all_excluded", "Every connected device is switched off here, so RustySteel uses none of them.")
      : !ranked.length ? tr("settings.device_no_priority", "No priority set. RustySteel picks the device Windows used before, or another available one. Set one as preferred to choose it yourself.") : '';
    const rows = [...shown.map((id, i) => entry(id, i + 1)), ...rest.filter(id => !out(id) && !every.includes(id)).map(id => entry(id, 0)), ...rest.filter(out).map(id => entry(id, 0))];
    return make('div', { className: 'priority' }, note && make('p', { textContent: note }), rows.length > 0 && make('ol', { className: 'order' }, ...rows));
  };
  const gain = () => {
    const v = slider({ least: -12, most: 12, step: 0.5, value: s.extra, zero: 0, label: tr("settings.loudness", "Loudness"), write: decibels, oninput: latest(set('sound', 'extra')) });
    return make('div', { className: 'slide' }, v, v.out);
  };
  // A folder that cannot be used is not kept, or clips would get lost without a word. Ours is made when it is missing.
  const place = (label, key, placeholder, create) => {
    const i = make('input', { type: 'text', value: capture[key], placeholder, ariaLabel: label, spellcheck: false });
    i.onchange = () => durable((async () => {
      const dir = i.value.trim().replace(/^"(.*)"$/, '$1'); // as the Explorer copies it
      try { if (dir) await invoke('check_folder', { folder: dir, create }); } catch (e) { i.value = state.config.capture[key]; return fail(tr("settings.folder_not_changed", "Folder not changed"))(e); }
      i.value = dir;
      await set('capture', key)(dir);
    })());
    return i;
  };
  const chat = () => {
    const input = make('input', { type: 'text', value: capture.chat_apps.join(', '), placeholder: 'Discord.exe', ariaLabel: tr("settings.chat_programs", "Chat programs"), maxLength: 200, spellcheck: false });
    input.onchange = () => set('capture', 'chat_apps')([...new Set(input.value.split(',').map(n => n.trim()).filter(Boolean).map(n => /\.exe$/i.test(n) ? n : `${n}.exe`))]);
    return input;
  };
  const record = (title, name) => row(title, '', hotkey(title, () => state.config.capture[name], (c, v) => { c.capture[name] = v; }));
  const chime = () => {
    const v = slider({ least: 0, most: 1, step: 0.05, value: capture.notify_volume, label: tr("settings.loudness_of_that_sound", "Loudness of that sound"), write: v => `${Math.round(v * 100)}%`, oninput: latest(set('capture', 'notify_volume')) });
    return make('div', { className: 'slide' }, v, v.out);
  };
  const loaded = (name, render, retry) => {
    const info = lists[name];
    if (info?.value !== undefined) return render(info.value);
    if (info?.error) return make('div', { className: 'settings-load', role: 'status' },
      make('p', { textContent: info.error }), make('button', {
        textContent: tr("settings.try_again", "Try again"), ariaLabel: tr("settings.retry_value", "Retry {devices}", { devices: name === 'outputs' ? tr("settings.output_devices", "output devices") : (name === 'inputs' || name === 'clip_inputs') ? tr("settings.microphones_lower", "microphones") : tr("settings.screens_lower", "screens") }), onclick: retry,
      }));
    return make('p', { className: 'dim', role: 'status', textContent: tr("settings.loading", "Loading…") });
  };
  const screenChoose = () => loaded('screens', screens =>
    choose(tr("settings.screen_for_the_desktop", "Screen for the desktop"), screenOptions(screens, capture.screen), capture.screen || '', id => setCaptureDevice('screen', id)), readScreens);
  const micInput = inputs => choose(tr("capture-devices.mic_label", "Microphone input for clips"), micOptions(inputs, capture), clipMicValue(capture), id => setCaptureDevice('mic', id));
  const micChoose = () => {
    const input = lists.clip_inputs?.error
      ? make('div', { className: 'settings-load' }, micInput(undefined), loaded('clip_inputs', micInput, readCaptureMics))
      : loaded('clip_inputs', micInput, readCaptureMics);
    return capture.microphone && state.status.clip_mic_available === false
      ? make('div', { className: 'settings-load' }, input, make('p', { role: 'status', textContent: tr("capture-devices.mic_unavailable", "Microphone unavailable. Its track is silent until the selected input returns.") }))
      : input;
  };

  const languageChoice = () => {
    // If refresh failed, the old language stays actionable for a retry.
    const select = choose(tr('language.title', 'Language'), languages(), currentLanguage(), changeLanguage);
    select.id = 'settings-language';
    return select;
  };
  const pages = {
    general: () => [
      group(tr("settings.startup_and_appearance", "Startup and appearance"),
        row(tr('language.title', 'Language'), tr('language.detail', 'Choose the language of RustySteel. Your recordings and audio settings stay the same.'), languageChoice()),
        row(tr("settings.theme", "Theme"), '', segments(tr("settings.theme", "Theme"), [['', tr("settings.windows", "Windows")], ['light', tr("settings.light", "Light")], ['dark', tr("settings.dark", "Dark")]], ['light', 'dark'].includes(general.theme) ? general.theme : '', set('general', 'theme'))),
        row(tr("settings.start_with_windows", "Start with Windows"), tr("settings.runs_quietly_in_the_tray_so_the_volume_keys_and_clips_always_work", "Runs quietly in the tray, so the volume keys and clips always work."), toggle(tr("settings.start_with_windows", "Start with Windows"), general.start_with_windows, set('general', 'start_with_windows')))),
      group(tr("settings.on_screen_notifications", "On-screen notifications"),
        row(tr("settings.show_the_volume_on_screen", "Show the volume on screen"), tr("settings.a_small_panel_over_your_game_for_a_moment", "A small panel over your game for a moment."), toggle(tr("settings.show_the_volume_on_screen", "Show the volume on screen"), s.overlay, set('sound', 'overlay'))),
        row(tr("settings.place_on_screen", "Place on screen"), tr("settings.for_the_volume_and_for_saved_clips", "For the volume and for saved clips."), choose(tr("settings.place_on_screen", "Place on screen"), [['top-left', tr("settings.top_left", "Top left")], ['top', tr("settings.top", "Top")], ['top-right', tr("settings.top_right", "Top right")], ['bottom-left', tr("settings.bottom_left", "Bottom left")], ['bottom', tr("settings.bottom", "Bottom")], ['bottom-right', tr("settings.bottom_right", "Bottom right")]], general.panel || 'bottom', set('general', 'panel'))))
    ],
    audio: () => [
      group(tr("settings.devices", "Devices"),
        make('div', { className: 'row tall' }, make('div', {}, make('h3', { textContent: tr("settings.output_devices_2", "Output devices") }), make('p', { textContent: tr("settings.output_priority_detail", "Where sound plays, in your order of priority. A channel with a device of its own uses that one first.") })), loaded('outputs', d => order(d.outputs, 'outputs', 'excluded', playback), readAudio)),
        make('div', { className: 'row tall' }, make('div', {}, make('h3', { textContent: tr("settings.microphones", "Microphones") }), make('p', { textContent: tr("settings.mic_priority_detail", "Which microphone is used, in your order of priority. Apps hear it as {device} - Microphone, with the effects of the Mic channel.", { device: source.own ? 'RustySteel' : 'SteelSeries Sonar' }) })), loaded('inputs', d => order(d, 'inputs', 'excluded_inputs', input), readAudio)),
        row(tr("settings.use_the_next_device_when_one_is_unplugged", "Use the next device when one is unplugged"), s.fallback ? tr("settings.fallback_on_detail", "When number 1 is missing, RustySteel tries your backups in order, then any other device you allow.") : tr("settings.fallback_off_detail", "RustySteel waits for number 1 in each list instead of using another device. A list without a priority still picks automatically."), toggle(tr("settings.use_the_next_device_when_one_is_unplugged", "Use the next device when one is unplugged"), s.fallback, set('sound', 'fallback')))),
      group(tr("settings.sound_channels_and_steelseries_gg", "Sound channels and SteelSeries GG"),
        row(tr("settings.sound_through_rustysteel", "Sound through RustySteel"), s.enabled ? tr("settings.on_rustysteel_plays_the_channels", "On. RustySteel plays the channels.") : state.status.sonar ? tr("settings.off_steelseries_sonar_handles_your_sound", "Off. SteelSeries Sonar handles your sound.") : tr("settings.off_nobody_plays_the_channels", "Off. Nobody plays the channels."), toggle(tr("settings.sound_through_rustysteel", "Sound through RustySteel"), s.enabled, v => { sound(v).then(show); })),
        ...source.copy && !source.gg && (source.own || !source.channels) ? [row(tr("settings.sonar_channels", "Sonar channels"), tr("settings.use_the_saved_sonar_driver_without_reinstalling_steelseries_gg", "Use the saved Sonar driver without reinstalling SteelSeries GG."), make('button', { textContent: tr("settings.restore_sonar", "Restore Sonar"), onclick: restoreSonar }))] : [],
        ...source.own ? [row(tr("settings.sound_channels", "Sound channels"), tr("settings.rustysteel_made_them_on_this_pc_without_them_it_cannot_play_your_sound", "RustySteel made them on this PC. Without them it cannot play your sound."), make('button', { textContent: tr("settings.remove", "Remove"), onclick: unmake }))]
        : source.channels && source.steam ? [row(tr("settings.sound_channels", "Sound channels"), tr("settings.they_belong_to_steelseries_gg_rustysteel_can_make_its_own_and_then_gg_", "They belong to SteelSeries GG. RustySteel can make its own, and then GG can go."), make('button', { textContent: tr("settings.make_own_channels", "Make own channels"), onclick: own }))] : [],
        ...source.gg && s.enabled && !source.copy ? [row("SteelSeries GG", tr("settings.keep_gg_installed_while_rustysteel_saves_the_driver_once_the_copy_is_r", "Keep GG installed while RustySteel saves the driver. Once the copy is ready, you can uninstall GG."), make("button", { textContent: tr("settings.not_ready", "Not ready"), disabled: true }))] : [],
        ...source.gg && source.copy && s.enabled ? [row('SteelSeries GG', tr("settings.rustysteel_has_a_copy_of_its_driver_so_you_can_uninstall_it_gg_removes", "RustySteel has a copy of its driver, so you can uninstall it. GG removes its sound channels. After uninstalling, open Audio, click Restore Sonar, and approve the Windows prompt."), make('button', { textContent: tr("settings.open_installed_apps", "Open installed apps"), onclick: apps }))] : [],
        ...source.presets ? [row(tr("settings.presets_and_game_profiles", "Presets and game profiles"), tr("settings.copies_them_from_steelseries_gg_what_is_here_already_is_never_overwrit", "Copies them from SteelSeries GG. What is here already is never overwritten."), make('button', { textContent: tr("settings.import_from_gg", "Import from GG"), icon: 'bring', onclick: importSonar }))] : []),
      group(tr("settings.advanced_audio", "Advanced audio"),
        row(tr("settings.skip_the_microphone_effects_of_windows", "Skip the microphone effects of Windows"), tr("settings.your_voice_arrives_sooner_but_the_noise_that_they_take_out_stays_in_th", "Your voice arrives sooner, but the noise that they take out stays in. The Mic channel has its own noise removal."), toggle(tr("settings.skip_the_microphone_effects_of_windows", "Skip the microphone effects of Windows"), s.mic_raw, set('sound', 'mic_raw'))),
        ...source.own ? [] : [row(tr("settings.microphone_compatibility_mode", "Microphone compatibility mode"), tr("settings.use_the_windows_mixer_if_your_sonar_microphone_crackles_this_can_add_a", "Use the Windows mixer if your Sonar microphone crackles. This can add a little delay."), toggle(tr("settings.microphone_compatibility_mode", "Microphone compatibility mode"), s.mic_compatibility, set('sound', 'mic_compatibility')))],
        row(tr("settings.loudness", "Loudness"), tr("settings.0_db_is_as_loud_as_steelseries_sonar_with_the_same_sliders", "0 dB is as loud as SteelSeries Sonar with the same sliders."), gain()),
        row(tr("settings.surround_fit", "Surround fit"), tr("settings.for_spatial_audio_on_headphones_the_right_fit_lets_you_hear_what_is_be", "For Spatial audio on headphones. The right fit lets you hear what is behind you. Not sure? Standard is fine for most ears."), loaded('outputs', d => fits(d.heads, s.head, show), readAudio)))
    ],
    capture: () => [
      group(tr("settings.recording_sources", "Recording sources"),
        row(tr("settings.enable_recording", "Enable recording"), tr("settings.pauses_both_automatic_sources_and_ends_temporary_desktop_capture_clips", "Pauses both automatic sources and ends temporary Desktop Capture. Clips stay in memory until saved."), toggle(tr("settings.enable_recording", "Enable recording"), masterRecordingEnabled(capture, manual), setRecordingEnabled)),
        row(tr("settings.record_games", "Record games"), tr("settings.capture_recognised_games_with_desktop_recording_on_too_the_selected_sc", "Capture recognised games. With desktop recording on too, the selected screen is recorded continuously, including Alt+Tab."), toggle(tr("settings.record_games", "Record games"), capture.games, recordSource('games'))),
        row(tr("settings.record_the_desktop", "Record the desktop"), tr("settings.with_games_off_capture_the_selected_screen_only_outside_games_with_bot", "With games off, capture the selected screen only outside games. With both on, capture the whole selected screen in one continuous clip. An excluded foreground program resets the buffer."), toggle(tr("settings.record_the_desktop", "Record the desktop"), capture.desktop, recordSource('desktop'))),
        row(tr("settings.recorded_programs", "Recorded programs"), tr("settings.switch_games_off_or_add_programs_that_are_not_recognised", "Switch games off, or add programs that are not recognised."), make('button', { textContent: tr("settings.choose_programs", "Choose programs"), icon: 'game', onclick: recorded })),
        row(tr("settings.screen_for_the_desktop", "Screen for the desktop"), tr("settings.with_both_sources_on_games_and_desktop_must_be_on_this_screen_auto_cli", "With both sources on, games and desktop must be on this screen. Auto-clipping reads VALORANT only when the game fills this screen; game-only mode also supports windowed play."), screenChoose()),
        row(tr("settings.show_the_mouse_pointer", "Show the mouse pointer"), '', toggle(tr("settings.show_the_mouse_pointer", "Show the mouse pointer"), capture.cursor, set('capture', 'cursor')))),
      group(tr("settings.video_quality", "Video quality"),
        row(tr("settings.clip_length_and_quality", "Clip length and quality"), tr("settings.clip_quality_value", "Last {seconds} seconds · {height}p · {fps} fps · {bitrate} Mbit/s. Changes restart the rolling buffer.", { seconds: capture.clip_seconds, height: capture.height, fps: capture.fps, bitrate: capture.bitrate_kbps / 1000 }), make('button', { textContent: tr("settings.edit_in_clips", "Edit in Clips"), onclick: () => dispatchEvent(new CustomEvent('go', { detail: { page: 'moments', section: 'quality' } })) })),
        row(tr("settings.video_format", "Video format"), tr("settings.h_264_plays_everywhere_hevc_looks_the_same_with_a_quarter_less_memory_", "H.264 plays everywhere. HEVC looks the same with a quarter less memory and disk, but not every phone, browser or chat can play it. A change starts the recording anew."), choose(tr("settings.video_format", "Video format"), [['h264', 'H.264'], ['hevc', 'HEVC'], ['av1', 'AV1']], capture.codec, v => change(c => { c.capture.bitrate_kbps = Math.round(c.capture.bitrate_kbps * thrift(v) / thrift(c.capture.codec)); c.capture.codec = v; })))),
      group(tr("settings.audio_tracks", "Audio tracks"),
        row(tr("settings.record_the_microphone", "Record the microphone"), tr("capture-devices.settings_mic_detail", "Choose an input for clips only, independent of the Windows/Sonar microphone. None omits the track; changing the input restarts capture."), micChoose()),
        row(tr("settings.record_the_media_and_aux_channels", "Record the Media and Aux channels"), tr("settings.music_videos_and_whatever_else_you_put_there_each_on_its_own_sound_tra", "Music, videos and whatever else you put there, each on its own sound track. A change starts the recording anew."), toggle(tr("settings.record_the_media_and_aux_channels", "Record the Media and Aux channels"), capture.media, set('capture', 'media'))),
        row(tr("settings.chat_programs", "Chat programs"), tr("settings.file_names_with_commas_between_them_the_first_one_that_runs_gets_a_sou", "File names with commas between them. The first one that runs gets a sound track of its own. A change starts the recording anew."), chat())),
      group(tr("settings.clip_notifications", "Clip notifications"),
        row(tr("settings.tell_me_when_a_clip_is_saved", "Tell me when a clip is saved"), tr("settings.a_sound_and_a_message_also_a_message_when_the_recording_of_a_game_star", "A sound and a message. Also a message when the recording of a game starts."), toggle(tr("settings.tell_me_when_a_clip_is_saved", "Tell me when a clip is saved"), capture.notify, set('capture', 'notify'))),
        row(tr("settings.loudness_of_that_sound", "Loudness of that sound"), '', chime()),
        row(tr("settings.show_new_clips_after_a_game", "Show new clips after a game"), tr("settings.opens_this_window_with_the_clips_of_the_match_to_keep_share_or_delete", "Opens this window with the clips of the match, to keep, share or delete."), toggle(tr("settings.show_new_clips_after_a_game", "Show new clips after a game"), capture.review, set('capture', 'review')))),
      group(tr("settings.storage_and_library", "Storage and library"),
        row(tr("settings.clip_folder", "Clip folder"), '', place(tr("settings.clip_folder", "Clip folder"), 'clip_dir', 'Videos\\RustySteel', true)),
        ...source.gg || source.presets ? [row(tr("settings.show_clips_from_steelseries_moments", "Show clips from SteelSeries Moments"), tr("settings.they_stay_where_they_are", "They stay where they are."), toggle(tr("settings.show_clips_from_steelseries_moments", "Show clips from SteelSeries Moments"), capture.show_gg_clips, set('capture', 'show_gg_clips')))] : [],
        ...(source.gg || source.presets) && capture.show_gg_clips ? [row(tr("settings.folder_of_steelseries_moments", "Folder of SteelSeries Moments"), '', place(tr("settings.folder_of_steelseries_moments", "Folder of SteelSeries Moments"), 'gg_clip_dir', 'Videos\\SteelSeries Moments', false))] : []),
      group(tr("settings.recording_troubleshooting", "Recording troubleshooting"),
        row(tr("settings.recording_process", "Recording process"), capture_pid ? tr("settings.recording_process_id", "Recording process {pid}, {restarts} unexpected restarts", { pid: capture_pid, restarts: capture_restarts }) : state.status.capture_problem || tr("settings.the_recording_process_is_not_running", "The recording process is not running"), make('button', { textContent: tr("settings.restart_recording", "Restart recording"), disabled: !recordingActive(capture, manual), icon: 'reset', onclick: () => ask({ type: 'restart_capture' }).then(() => toast(tr("settings.recording_restart_requested", "Recording restart requested")), fail(tr("settings.not_restarted", "Not restarted"))) })))
    ],
    shortcuts: () => [
      group(tr("settings.volume_and_devices", "Volume and devices"),
        key(tr("settings.master_up", "Master up"), 'master_up'), key(tr("settings.master_down", "Master down"), 'master_down'), key(tr("settings.mute_master", "Mute master"), 'master_mute'),
        key(tr("settings.next_output_device", "Next output device"), 'next_output'), key(tr("settings.previous_output_device", "Previous output device"), 'previous_output')),
      group(tr("settings.recording", "Recording"),
        record(tr("settings.key_that_saves_a_clip", "Key that saves a clip"), 'save_hotkey'), record(tr("settings.key_for_recording_on_or_off", "Key for recording on or off"), 'hotkey'), record(tr("settings.key_for_the_desktop_on_or_off", "Key for automatic desktop capture on or off"), 'desktop_hotkey'), record(tr("settings.key_for_the_microphone_in_clips", "Key to mute/unmute the microphone in clips"), 'mic_hotkey'))
    ],
    updates: () => [
      group(tr("settings.software_updates", "Software updates"),
        row(tr("settings.new_versions", "New versions"), news, updateButtons(label, act)),
        row(tr("settings.look_for_new_versions_by_itself", "Look for new versions by itself"), tr("settings.checks_github_for_release_updates_on_open_and_daily_your_recordings_an", "Checks GitHub for release updates on open and daily. Your recordings and settings stay on this PC."), toggle(tr("settings.look_for_new_versions_by_itself", "Look for new versions by itself"), general.updates, set('general', 'updates')))),
      group(tr("settings.about_and_support", "About and support"),
        row(`RustySteel ${version}`, tr("settings.installed_version", "Installed version"), ''),
        row(tr("settings.developed_by", "Developed by"), tr("settings.author_credit", "Finn (@finnwasabi). Thanks to everyone who contributes."), ''),
        row(tr("settings.diagnostics", "Diagnostics"), tr("settings.view_the_logs_for_recording_sound_and_setup_on_this_pc", "View the logs for recording, sound and setup on this PC."), make('button', { textContent: tr("settings.open_logs", "Open logs"), onclick: () => invoke('open_logs').catch(fail(tr("settings.logs_not_opened", "Logs not opened"))) })),
        row(tr("settings.help_and_source_code", "Help and source code"), tr("settings.rustysteel_is_free_software_under_the_gpl_it_has_nothing_to_do_with_st", "RustySteel is free software under the GPL. It has nothing to do with SteelSeries."), make('div', { className: 'side' }, make('button', { textContent: tr("settings.report_a_problem", "Report a problem"), onclick: () => invoke('open_site', { site: 'issue' }).catch(fail(tr("settings.page_not_opened", "Page not opened"))) }), make('button', { textContent: 'GitHub', onclick: () => invoke('open_site', { site: 'rustysteel' }).catch(fail(tr("settings.page_not_opened", "Page not opened"))) }))))
    ]
  };
  const page = $('settings'), at = page.scrollTop, held = document.activeElement;
  const seat = held?.closest?.('.order li')?.dataset.seat, pressed = held?.ariaLabel;
  const visible = el => {
    const r = el?.getBoundingClientRect?.(), bounds = page.getBoundingClientRect?.(), header = page.querySelector?.('.settings-header')?.getBoundingClientRect?.();
    return r && bounds && r.top >= Math.max(bounds.top, header?.bottom || bounds.top) - 1 && r.bottom <= bounds.bottom + 1;
  };
  const keepVisible = seat && held.matches?.(':focus-visible') && visible(held);
  redraw(panel, ...pages[selected]());
  page.scrollTop = at;
  // Whoever uses the keyboard stays with the same device. If that row moved out of view, bring only that control back.
  const there = seat && [...panel.querySelectorAll('.order li')].find(li => li.dataset.seat === seat);
  if (there) {
    const focus = [...there.querySelectorAll('button, input')].find(e => e.ariaLabel === pressed) ?? there.querySelector('button, input');
    focus?.focus({ preventScroll: true });
    if (focus && keepVisible && !visible(focus)) focus.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }
}
addEventListener('unsaved', () => { filled = undefined; if (document.activeElement?.held) document.activeElement.held = 0; });
onRefresh(draw);

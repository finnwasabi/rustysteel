// Settings that have no better place.
import { masterRecordingEnabled, recordingActive, setRecordingSource } from './recording.js';
import { setRecordingEnabled } from './capture-controls.js';
import { $, ask, change, choose, decibels, dialog, empty, fail, hotkey, inUse, invoke, latest, make, menu, once, onRefresh, question, readable, redraw, refresh, segments, slider, square, state, text, thrift, toast, toggle } from './ui.js';
import { forget } from './presets.js';
import { pick as fits } from './fit.js';
import { apps, farewell, missing, own, restoreSonar, unmake, updates, ways, WHY } from './setup.js';

let heads, outputs, inputs = [], screens = [], filled;
export async function show() {
  try { ({ heads, outputs } = await ask({ type: 'outputs' })); } catch (e) { fail('Devices not found')(e); }
  inputs = await ask({ type: 'inputs' }).then(r => r.inputs).catch(() => []);
  screens = await invoke('screens').catch(() => []);
  filled = undefined;
  draw();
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
    toast(`${r.presets} new presets`, [r.profiles && `${r.profiles} game profiles came along.`, r.skipped.length && `${r.skipped.length} presets could not be read.`, !r.presets && 'Everything was here already.'].filter(Boolean).join(' '));
  } catch (e) { fail('Not imported')(e); }
});
/// Shown once, on the first start.
export const welcome = () => dialog('welcome', close => {
  const s = state.status.source, lack = !s.channels && !state.status.sonar && missing();
  const help = lack && !lack.open && lack.label && make('button', { className: lack.main ? 'main' : '', textContent: lack.label, onclick: () => { close(); lack.action(); } });
  // Copying changes nothing in GG, so nobody has to be asked.
  const copied = make('p', { textContent: 'Copying yours from SteelSeries GG.' });
  if (s.presets) bringAll().then(r => { copied.textContent = `${r.presets ? `${r.presets} presets copied` : 'All presets are here'}${r.profiles ? `, and ${r.profiles} game profiles` : ''}. SteelSeries GG keeps its own.`; },
    e => { copied.textContent = `Not copied: ${readable(e)}. You can try again in Settings.`; });
  return [make('h2', { textContent: 'Welcome to RustySteel' }), make('p', { textContent: 'A few things to set up. You find all of them in Settings later.' }),
    make('div', { className: 'rows' },
      ...s.presets ? [make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: 'Presets and game profiles' }), copied))] : [],
      ...!lack ? [] : lack.open ? [make('div', { className: 'row tall' }, make('h3', { textContent: 'Sound channels' }), make('p', { textContent: WHY }), ways(close))] : [row('Sound channels', lack.detail, help || '')],
      row('Theme', '', segments('Theme', [['', 'Windows'], ['light', 'Light'], ['dark', 'Dark']], state.config.general.theme, v => change(c => { c.general.theme = v; }))),
      row('Start with Windows', 'So the volume keys and clips always work.', toggle('Start with Windows', state.config.general.start_with_windows, v => change(c => { c.general.start_with_windows = v; })))),
    make('p', { textContent: `${state.config.capture.save_hotkey ? `${state.config.capture.save_hotkey.replaceAll('+', ' + ')} saves` : 'Choose a key in Settings, and it saves'} the last ${state.config.capture.clip_seconds} seconds of your game. ${state.status.sonar ? 'Your sound stays with SteelSeries Sonar until you switch it over on the Audio page. Then quit SteelSeries GG, because only one of the two can handle it.' : lack ? 'That works without the channels, too.' : 'Switch the sound channels on when you like, on the Audio page.'}` }),
    make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: 'Get started', onclick: () => close() }))];
}).then(() => change(c => { c.general.welcomed = true; }));
/// `asked` when the user has just agreed to the switch
export const sound = once(async (on, asked) => {
  // Both at once would be heard as an echo.
  while (on) {
    await refresh();
    const sonar = state.status.sonar;
    if (asked && !sonar) break;
    if (!await question({ title: 'Switch your sound to RustySteel?', action: sonar ? 'I have quit it' : 'Switch',
      detail: sonar ? 'Only one of the two can handle your sound. SteelSeries GG is still running: right click its icon in the tray and choose Exit, then come back here.'
        : 'Channels, presets and volumes stay as they are. RustySteel starts with Windows from now on, so that they always play. You can switch back here at any time.' })) return;
    if (!sonar) break;
  }
  await change(c => { c.sound.enabled = on; if (on) c.general.start_with_windows = true; });
  if (on) await farewell();
});

export const row = (title, detail, control) => make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: title }), detail && make('p', { textContent: detail })), control);
export const group = (title, ...rows) => make('div', { className: 'group' }, make('h2', { textContent: title }), make('div', { className: 'box' }, ...rows));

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
      toggle(`Record ${name}`, !ignored.some(i => same(i, exe)), on => change(c => {
        c.capture.ignored_games = c.capture.ignored_games.filter(i => !same(i, exe));
        if (!on) c.capture.ignored_games.push(exe);
      })))) : [empty('game', 'Nothing here yet', 'Games are still recognised by themselves.')]);
  };
  const add = make('button', { icon: 'plus', onclick: async () => {
    let found;
    try { found = (await ask({ type: 'games' })).games; } catch (e) { return fail('Programs not found')(e); }
    menu(add, found.map(g => [g.name, 'game', () => change(c => {
      const exe = file(g.exe);
      c.capture.ignored_games = c.capture.ignored_games.filter(i => !same(i, exe));
      if (!c.capture.extra_games.some(i => same(i, exe))) c.capture.extra_games.push(exe);
    }).then(fill)]), 'long');
  } }, 'Add a program');
  fill();
  return [make('header', {}, make('h2', { textContent: 'Recorded programs' }), square('close', 'Close', () => close())), make('p', { textContent: 'Games from the known stores are recorded by themselves. Switch off what you never want in a clip, or add a program that is missing.' }), list, make('div', { className: 'buttons' }, add)];
});

function draw() {
  if ($('settings').hidden || !state.config || !outputs) return;
  const { general, capture, sound: s } = state.config, { version, capture_pid, capture_restarts, source, manual_desktop_capture: manual } = state.status, [news, label, act] = updates();
  const now = JSON.stringify([general, { ...s, master: 0, profiles: 0 }, capture, manual, capture_pid, state.status.capture_problem, source.gg, source.presets, source.copy, source.own, source.channels, news]);
  if (now === filled || inUse($('settings'))) return;
  filled = now;
  const set = (part, key) => v => change(c => { c[part][key] = v; });
  const recordSource = key => v => change(c => setRecordingSource(c.capture, key, v));
  const key = (title, name) => row(title, '', hotkey(title, () => state.config.sound[name], (c, v) => { c.sound[name] = v; }));
  /// `wanted` and `unwanted` are the settings with the order and with the devices that are switched off.
  const order = (found, wanted, unwanted) => make('ol', { className: 'order' }, ...ordered(found, s[wanted]).map(([id, name], i, all) => {
    const move = (i, step) => { const ids = all.map(d => d[0]); [ids[i], ids[i + step]] = [ids[i + step], ids[i]]; put(wanted, ids); };
    const out = s[unwanted].includes(id), arrow = (icon, label, step) => { const b = square(icon, `${label} ${name}`, () => move(i, step)); b.disabled = !all[i + step]; return b; };
    return make('li', { className: out ? 'out' : '' }, make('span', { className: 'cut', textContent: name, title: name }), arrow('up', 'Move up', -1), arrow('down', 'Move down', 1),
      toggle(`Use ${name}`, !out, v => change(c => { c.sound[unwanted] = [...c.sound[unwanted].filter(o => o !== id), ...v ? [] : [id]]; })));
  }));
  const gain = slider({ least: -12, most: 12, step: 0.5, value: s.extra, zero: 0, label: 'Loudness', write: decibels, oninput: latest(set('sound', 'extra')) });
  // A folder that cannot be used is not kept, or clips would get lost without a word. Ours is made when it is missing.
  const place = (label, key, placeholder, create) => {
    const i = make('input', { type: 'text', value: capture[key], placeholder, ariaLabel: label, spellcheck: false });
    i.onchange = async () => {
      const dir = i.value.trim().replace(/^"(.*)"$/, '$1'); // as the Explorer copies it
      try { if (dir) await invoke('check_folder', { folder: dir, create }); } catch (e) { i.value = state.config.capture[key]; return fail('Folder not changed')(e); }
      i.value = dir;
      set('capture', key)(dir);
    };
    return i;
  };
  const folder = place('Clip folder', 'clip_dir', 'Videos\\RustySteel', true), ggFolder = place('Folder of SteelSeries Moments', 'gg_clip_dir', 'Videos\\SteelSeries Moments', false);

  const chat = make('input', { type: 'text', value: capture.chat_apps.join(', '), placeholder: 'Discord.exe', ariaLabel: 'Chat programs', maxLength: 200, spellcheck: false });
  chat.onchange = () => set('capture', 'chat_apps')([...new Set(chat.value.split(',').map(n => n.trim()).filter(Boolean).map(n => /\.exe$/i.test(n) ? n : `${n}.exe`))]);
  const record = (title, name) => row(title, '', hotkey(title, () => state.config.capture[name], (c, v) => { c.capture[name] = v; }));
  const chime = slider({ least: 0, most: 1, step: 0.05, value: capture.notify_volume, label: 'Loudness of that sound', write: v => `${Math.round(v * 100)}%`, oninput: latest(set('capture', 'notify_volume')) });
  const displays = [['', 'Main screen'], ...screens.filter(s => !s[3]).map(([name, w, h]) => [name, `${name.replace(/^\W+DISPLAY/i, 'Screen ')}, ${w} by ${h}`])];
  if (!displays.some(d => d[0] === capture.screen)) displays.push([capture.screen, 'Chosen screen, not connected']);

  const at = $('settings').scrollTop;
  redraw($('settings'), make('div', {}, make('h1', { textContent: 'Settings' }),
    group('General',
      row('Theme', '', segments('Theme', [['', 'Windows'], ['light', 'Light'], ['dark', 'Dark']], ['light', 'dark'].includes(general.theme) ? general.theme : '', set('general', 'theme'))),
      row('Start with Windows', 'Runs quietly in the tray, so the volume keys and clips always work.', toggle('Start with Windows', general.start_with_windows, set('general', 'start_with_windows')))),
    group('Sound',
      row('Sound through RustySteel', s.enabled ? 'On. RustySteel plays the channels.' : state.status.sonar ? 'Off. SteelSeries Sonar handles your sound.' : 'Off. Nobody plays the channels.', toggle('Sound through RustySteel', s.enabled, v => { sound(v).then(show); })),
      make('div', { className: 'row tall' }, make('div', {}, make('h3', { textContent: 'Output devices' }), make('p', { textContent: 'The first one that is connected plays. Switch off devices that you never want to use.' }), order(outputs, 'outputs', 'excluded'))),
      make('div', { className: 'row tall' }, make('div', {}, make('h3', { textContent: 'Microphones' }), make('p', { textContent: `The first one that is connected is used. Apps hear it as ${source.own ? 'RustySteel' : 'SteelSeries Sonar'} - Microphone, with the effects of the Mic channel.` }), order(inputs, 'inputs', 'excluded_inputs'))),
      row('Skip the microphone effects of Windows', 'Your voice arrives sooner, but the noise that they take out stays in. The Mic channel has its own noise removal.', toggle('Skip the microphone effects of Windows', s.mic_raw, set('sound', 'mic_raw'))),
      ...source.own ? [] : [row('Microphone compatibility mode', 'Use the Windows mixer if your Sonar microphone crackles. This can add a little delay.', toggle('Microphone compatibility mode', s.mic_compatibility, set('sound', 'mic_compatibility')))],
      ...source.copy && !source.gg && (source.own || !source.channels) ? [row('Sonar channels', 'Use the saved Sonar driver without reinstalling SteelSeries GG.', make('button', { textContent: 'Restore Sonar', onclick: restoreSonar }))] : [],
      ...source.own ? [row('Sound channels', 'RustySteel made them on this PC. Without them it cannot play your sound.', make('button', { textContent: 'Remove', onclick: unmake }))]
        : source.channels && source.steam ? [row('Sound channels', 'They belong to SteelSeries GG. RustySteel can make its own, and then GG can go.', make('button', { textContent: 'Make own channels', onclick: own }))] : [],
      ...source.gg && s.enabled && !source.copy ? [row("SteelSeries GG", "Keep GG installed while RustySteel saves the driver. Once the copy is ready, you can uninstall GG.", make("button", { textContent: "Not ready", disabled: true }))] : [],
      ...source.gg && source.copy && s.enabled ? [row('SteelSeries GG', 'RustySteel has a copy of its driver, so you can uninstall it. GG removes its sound channels. After uninstalling, open Audio, click Restore Sonar, and approve the Windows prompt.', make('button', { textContent: 'Open installed apps', onclick: apps }))] : [],
      row('Use the next device when one is unplugged', s.fallback ? 'For the sound and the microphone.' : 'The sound and the microphone wait until the chosen device is back.', toggle('Use the next device when one is unplugged', s.fallback, set('sound', 'fallback'))),
      key('Next output device', 'next_output'), key('Previous output device', 'previous_output'),
      row('Loudness', '0 dB is as loud as SteelSeries Sonar with the same sliders.', make('div', { className: 'slide' }, gain, gain.out)),
      row('Surround fit', 'For Spatial audio on headphones. The right fit lets you hear what is behind you. Not sure? Standard is fine for most ears.', fits(heads, s.head, show)),
      ...source.presets ? [row('Presets and game profiles', 'Copies them from SteelSeries GG. What is here already is never overwritten.', make('button', { textContent: 'Import from GG', icon: 'bring', onclick: importSonar }))] : []),
    group('Volume keys',
      key('Master up', 'master_up'), key('Master down', 'master_down'), key('Mute master', 'master_mute'),
      row('Show the volume on screen', 'A small panel over your game for a moment.', toggle('Show the volume on screen', s.overlay, set('sound', 'overlay'))),
      row('Place on screen', 'For the volume and for saved clips.', choose('Place on screen', [['top-left', 'Top left'], ['top', 'Top'], ['top-right', 'Top right'], ['bottom-left', 'Bottom left'], ['bottom', 'Bottom'], ['bottom-right', 'Bottom right']], general.panel || 'bottom', set('general', 'panel')))),
    group('Clips',
      row('Enable recording', 'Pauses both automatic sources and ends temporary Desktop Capture. Clips stay in memory until saved.', toggle('Enable recording', masterRecordingEnabled(capture, manual), setRecordingEnabled)),
      row('Record games', 'Capture recognised games. With desktop recording on too, the selected screen is recorded continuously, including Alt+Tab.', toggle('Record games', capture.games, recordSource('games'))),
      row('Recorded programs', 'Switch games off, or add programs that are not recognised.', make('button', { textContent: 'Choose programs', icon: 'game', onclick: recorded })),
      row('Record the desktop', 'With games off, capture the selected screen only outside games. With both on, capture the whole selected screen in one continuous clip. An excluded foreground program resets the buffer.', toggle('Record the desktop', capture.desktop, recordSource('desktop'))),
      row('Screen for the desktop', 'With both sources on, games and desktop must be on this screen. Auto-clipping reads VALORANT only when the game fills this screen; game-only mode also supports windowed play.', choose('Screen for the desktop', displays, capture.screen, set('capture', 'screen'))),
      row('Show the mouse pointer', '', toggle('Show the mouse pointer', capture.cursor, set('capture', 'cursor'))),
      row('Video format', 'H.264 plays everywhere. HEVC looks the same with a quarter less memory and disk, but not every phone, browser or chat can play it. A change starts the recording anew.', choose('Video format', [['h264', 'H.264'], ['hevc', 'HEVC'], ['av1', 'AV1']], capture.codec, v => change(c => { c.capture.bitrate_kbps = Math.round(c.capture.bitrate_kbps * thrift(v) / thrift(c.capture.codec)); c.capture.codec = v; }))),
      row('Record the microphone', 'On its own sound track. A change starts the recording anew, so do it before the match.', toggle('Record the microphone', capture.microphone, set('capture', 'microphone'))),
      row('Record the Media and Aux channels', 'Music, videos and whatever else you put there, each on its own sound track. A change starts the recording anew.', toggle('Record the Media and Aux channels', capture.media, set('capture', 'media'))),
      row('Chat programs', 'File names with commas between them. The first one that runs gets a sound track of its own. A change starts the recording anew.', chat),
      row('Tell me when a clip is saved', 'A sound and a message. Also a message when the recording of a game starts.', toggle('Tell me when a clip is saved', capture.notify, set('capture', 'notify'))),
      row('Loudness of that sound', '', make('div', { className: 'slide' }, chime, chime.out)),
      record('Key that saves a clip', 'save_hotkey'), record('Key for recording on or off', 'hotkey'), record('Key for the desktop on or off', 'desktop_hotkey'), record('Key for the microphone in clips', 'mic_hotkey'),
      row('Show new clips after a game', 'Opens this window with the clips of the match, to keep, share or delete.', toggle('Show new clips after a game', capture.review, set('capture', 'review'))),
      ...source.gg || source.presets ? [row('Show clips from SteelSeries Moments', 'They stay where they are.', toggle('Show clips from SteelSeries Moments', capture.show_gg_clips, set('capture', 'show_gg_clips')))] : [],
      ...(source.gg || source.presets) && capture.show_gg_clips ? [row('Folder of SteelSeries Moments', '', ggFolder)] : [],
      row('Clip folder', '', folder)),
    group('Updates',
      row('New versions', news, label ? make('button', { className: state.status.update.ready ? 'main' : '', textContent: label, onclick: act }) : ''),
      row('Look for new versions by itself', 'Asks github.com when the window opens and once a day. Nothing about you is sent.', toggle('Look for new versions by itself', general.updates, set('general', 'updates')))),
    group('About', row(`RustySteel ${version}`, capture_pid ? `Recording process ${capture_pid}, ${capture_restarts} unexpected restarts` : state.status.capture_problem || 'The recording process is not running', make('button', { textContent: 'Restart recording', disabled: !recordingActive(capture, manual), icon: 'reset', onclick: () => ask({ type: 'restart_capture' }).then(() => toast('Recording restart requested'), fail('Not restarted')) })),
      row('Diagnostics', 'View the logs for recording, sound and setup on this PC.', make('button', { textContent: 'Open logs', onclick: () => invoke('open_logs').catch(fail('Logs not opened')) })),
      row('Help and source code', 'RustySteel is free software under the GPL. It has nothing to do with SteelSeries.', make('div', { className: 'side' }, make('button', { textContent: 'Report a problem', onclick: () => invoke('open_site', { site: 'issue' }).catch(fail('Page not opened')) }), make('button', { textContent: 'GitHub', onclick: () => invoke('open_site', { site: 'rustysteel' }).catch(fail('Page not opened')) }))))));
  $('settings').scrollTop = at;
}
addEventListener('unsaved', () => { filled = undefined; });
onRefresh(draw);

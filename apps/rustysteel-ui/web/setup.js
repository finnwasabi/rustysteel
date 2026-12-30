// Where the sound channels come from, for every kind of PC, and new versions of this program.
import { $, ask, change, dialog, fail, invoke, make, onRefresh, once, question, refresh, state, toast } from './ui.js';
import { forget } from './presets.js';
import { sound } from './settings.js';

/// Runs a request that the main process answers at once, and shows what it changed.
const tell = (type, words) => ask({ type }).then(refresh, fail(words));

/// The driver of the channels of SteelSeries GG may not be passed on, so GG is fetched from its maker.
export const getGg = once(async () => {
  localStorage.presetsWanted = 1;
  await tell('get_gg', 'Not downloaded');
});
const stopGg = () => tell('stop_gg', 'Not stopped');
const settings = site => invoke('open_site', { site }).catch(fail('Settings not opened'));
export const startup = () => settings('startup'), apps = () => settings('apps');
const steam = () => invoke('open_site', { site: 'steam' }).catch(fail('Page not opened'));
const ggSite = () => {
  localStorage.presetsWanted = 1;
  return invoke('open_site', { site: 'gg' }).catch(fail('Page not opened'));
};

const swap = async (type, words, fields = {}) => {
  try { await ask({ type, ...fields }); } catch (e) { fail(words)(e); return false; }
  await refresh();
  dispatchEvent(new Event('channels'));
  return true;
};
/// Makes the channels, and takes the sound over when nobody else has it.
const setup = once(async (restore, replace = false) => {
  if (restore && !state.status.source.copy) { toast('Saved driver not found', 'Reinstall SteelSeries GG and wait for RustySteel to copy its driver before uninstalling GG.'); return; }
  if (restore && !await question({ title: replace ? 'Switch to Sonar?' : 'Restore Sonar?', action: 'Restore Sonar',
    detail: (replace ? 'RustySteel checks the Sonar channels before removing its own virtual devices. ' : '') + 'Windows asks for permission, and audio pauses briefly. Your presets and settings stay. In apps with a fixed input, select SteelSeries Sonar - Microphone again.' })) return;
  const changed = restore ? await swap('restore_sonar', 'Sonar not restored', { replace_own: replace }) : await swap('install_channels', 'Channels not set up');
  if (!changed) return;
  if (!state.config.sound.enabled && !state.status.sonar) {
    await change(c => { c.sound.enabled = c.general.start_with_windows = true; });
    toast('Your sound channels are ready', 'RustySteel now starts with Windows, so that they always play. You can change that in Settings.');
  }
});
export const install = () => setup(false);
export const restoreSonar = () => setup(true, state.status.source.own);
/// The two places a driver can come from, side by side
export function ways(done = () => {}) {
  const { steam: here, problem } = state.status.source;
  const way = (name, tag, points, label, action, main) => make('section', {}, make('h3', {}, name, tag && make('span', { textContent: tag })),
    make('ul', {}, ...points.map(textContent => make('li', { textContent }))),
    make('button', { className: main ? 'main' : '', textContent: label, onclick: () => { done(); action(); } }));
  return make('div', { className: 'ways' },
    problem ? way('SteelSeries GG', '', ['The in-app download did not finish.', 'Try again here, or open the GG website from the Audio page.'], 'Retry download', getGg, true)
      : way('SteelSeries GG', 'Recommended', ['Over 400 presets for games, and RustySteel copies them for you.', 'RustySteel downloads the installer from SteelSeries and verifies its signature.', 'You can uninstall it when everything is copied. RustySteel says when.'], 'Download GG', getGg, true),
    way('Steam', here ? 'Quickest' : '', here ? ['Already on this PC, so nothing is downloaded.', 'Windows asks once, and your channels are there.', 'You start with the 10 presets of RustySteel.']
      : ['Free, about 1.9 GB on your disk. You need no account.', 'Install it, wait for its sign-in window, and come back here.', 'You start with the 10 presets of RustySteel.'],
    here ? 'Set up channels' : 'Get Steam', here ? install : steam));
}
export const WHY = 'Windows needs a signed driver for them. SteelSeries GG and Steam both have one, and RustySteel does the same with either. GG brings its presets along, too.';
const choose = () => dialog('choice', close => [make('h2', { textContent: 'Where should the sound channels come from?' }), make('p', { textContent: WHY }), ways(close),
  make('div', { className: 'buttons' }, make('button', { textContent: 'Not now', onclick: () => close() }))]);

/// Our own channels in place of those of SteelSeries GG
export const own = once(async () => {
  if (await question({ title: 'Make own channels?', action: 'Make channels',
    detail: 'RustySteel adds its own sound devices and moves your programs to them. Windows asks for permission, and your sound pauses for a moment. In a program where you chose the microphone of Sonar by hand, choose RustySteel - Microphone instead.' })) await swap('install_channels', 'Channels not made');
});
export const unmake = once(async () => {
  if (await question({ title: 'Remove the channels?', action: 'Remove channels', bad: true,
    detail: 'The sound devices of RustySteel go away, and Windows asks for permission. Your presets and settings stay, and you can make the channels again at any time.' })) await swap('remove_channels', 'Channels not removed');
});

/// After the switch: SteelSeries GG has given all that it has, and would only be in the way.
export async function farewell() {
  const { gg, gg_starts: starts, copy } = state.status.source;
  if (!gg || state.config.general.gg_may_start) return;
  await dialog('choice', close => [make('h2', { textContent: 'Your sound is with RustySteel now' }),
    make('p', { textContent: `Only one program can handle it, so ${copy ? 'choose what happens to SteelSeries GG. RustySteel has a copy of its driver, and does not need GG any more.' : 'SteelSeries GG should stay closed.'}` }),
    make('div', { className: 'ways' },
      make('section', {}, make('h3', { textContent: 'Keep it' }), make('ul', {}, ...['For your SteelSeries mouse, keyboard or lights.', starts ? 'It starts with Windows now. Switch it off in the list that opens, or it takes the sound back after a restart.' : 'It does not start with Windows, so there is nothing to do.'].map(textContent => make('li', { textContent }))),
        make('button', { textContent: starts ? 'Open startup apps' : 'Keep it', onclick: () => { close(); if (starts) startup(); } })),
      make('section', {}, make('h3', { textContent: 'Uninstall it' }), make('ul', {}, ...(copy ? ['When you do not use it for anything else.', 'GG removes its virtual channels when uninstalled. After uninstalling, return to Audio, click Restore Sonar and approve the Windows prompt. Steam is not needed.'] : ['Not yet. Wait for RustySteel to finish saving the driver.']).map(textContent => make('li', { textContent }))),
        make('button', { textContent: 'Open installed apps', disabled: !copy, onclick: () => { close(); apps(); } }))),
    make('div', { className: 'buttons' }, make('button', { textContent: 'Later', onclick: () => close() }))]);
}

const WHAT = 'A volume, a preset and a device for each kind of sound.';
/// How far the channels are when there are none: what to say, and what a button can do about it
export function missing() {
  const s = state.status.source, percent = `${Math.floor((s.fetching ?? 0) * 100)}%`;
  if (s.fetching != null) return { title: `Downloading SteelSeries GG, ${percent}.`, detail: 'Its installer starts by itself when it is here. You can use everything else meanwhile.', label: 'Stop', action: stopGg };
  if (s.installing) return { title: 'Go through the installer.', detail: 'When the installer of SteelSeries GG is done, RustySteel takes the channels and the presets by itself. You need not set up anything in GG. If you have closed the installer, open it again.', label: 'Open installer again', action: getGg, other: 'Stop waiting', instead: stopGg };
  const failed = s.problem && `SteelSeries GG was not installed. ${s.problem}.`;
  // Who has GG, or had it, is not asked to choose.
  const open = !s.gg && !s.copy;
  if (s.copy && !s.gg) return { title: 'Restore your Sonar channels.', detail: 'GG may remove its sound channels when uninstalled. Restore them from the saved driver on this PC (no Steam needed). Your presets and settings stay in place.',
    label: 'Restore Sonar', action: restoreSonar, main: true, other: s.steam ? 'Use Steam' : undefined, instead: install };
  if (failed && open) return { title: failed, detail: 'Download GG in your browser or choose another option.',
    label: 'Open GG website', action: ggSite, main: true, other: 'Choose', instead: choose, open };
  if (open && (s.presets || localStorage.sonarDriverExpected)) return { title: 'The saved Sonar driver is missing.', detail: 'Reinstall SteelSeries GG, enable Sonar and wait for RustySteel to save the driver before uninstalling GG again.', label: 'Download GG', action: getGg, main: true, other: 'Choose', instead: choose, open };
  if (s.gg) return { title: 'SteelSeries GG has no channels yet.', detail: 'Open GG, switch Sonar on there, and come back. The channels then appear here by themselves.',
    label: s.steam ? 'Use Steam' : undefined, action: install };
  return { title: failed || 'The sound channels need a driver.', detail: `${WHAT} Take it from SteelSeries GG or from Steam.`, label: 'Choose', action: choose, main: true, open };
}

/// The presets of a GG that was fetched for RustySteel come along without a question.
let tried = 0;
async function bring() {
  if (!localStorage.presetsWanted || !state.status.source.presets || !(state.status.source.channels || !state.status.source.gg) || Date.now() - tried < 20000) return;
  const first = !tried;
  tried = Date.now();
  if (first) return;
  const { presets } = await ask({ type: 'import_sonar' });
  delete localStorage.presetsWanted;
  forget();
  dispatchEvent(new Event('presets'));
  if (state.config.sound.enabled || !state.status.source.channels) return toast(`${presets} presets copied from SteelSeries GG`, 'Choose one on each strip of the Audio page.');
  if (await question({ title: 'Everything is here', action: 'Switch to RustySteel', detail: `RustySteel has the driver and ${presets ? `${presets} presets` : 'the presets'} of SteelSeries GG. You need not set up anything in GG. Shall RustySteel handle your sound now?` })) sound(true, true);
}
onRefresh(() => bring().catch(() => {}));

// New versions

const news = () => invoke('open_site', { site: 'news' }).catch(fail('Page not opened'));
export const update = once(async () => {
  const { version } = state.status.update, game = state.status.game && state.status.game !== 'Desktop';
  const yes = await dialog('', close => [make('h2', { textContent: `Install RustySteel ${version}?` }),
    make('p', { textContent: `RustySteel closes and starts again, which takes a few seconds. ${game ? 'A game is being recorded, and the moments in memory would be lost.' : 'Your sound pauses for that time.'}` }),
    make('div', { className: 'buttons' }, make('button', { className: 'plain first', textContent: 'What is new', onclick: news }), make('button', { textContent: 'Later', onclick: () => close() }),
      make('button', { className: 'main', textContent: 'Install', autofocus: true, onclick: () => close(true) }))]);
  if (yes) await ask({ type: 'install_update', version }).then(() => toast('Installing the update', 'RustySteel closes in a moment and comes back by itself.'), fail('Not installed'));
});
export const look = once(() => tell('check_update', 'Could not look for updates'));
export function updateButtons(label, act) {
  if (!label) return '';
  const { ready } = state.status.update;
  const button = make('button', { className: ready ? 'main' : '', textContent: label, onclick: act });
  return ready ? make('div', { className: 'side' }, button, make('button', { className: 'square plain', icon: 'reset', title: 'Check for a newer version', ariaLabel: 'Check for a newer version', onclick: look })) : button;
}
/// What Settings say about it
export function updates() {
  const u = state.status.update;
  if (u.looking && u.version && !u.ready) return [`Downloading RustySteel ${u.version}, ${Math.floor(u.done * 100)}%`];
  if (u.looking) return ['Looking for a new version'];
  if (u.ready) return [`RustySteel ${u.version} is ready to install.${u.problem ? ` Could not look for a newer version: ${u.problem}.` : ''}`, 'Install', update];
  return [u.problem ? `Could not look for updates: ${u.problem}.` : u.looked ? 'You have the newest version.' : 'Looks when opened and once a day, and downloads while no game runs. You decide when to install.', 'Check now', look];
}

$('update').onclick = update;
onRefresh(() => {
  const { ready, version, looking } = state.status.update;
  $('update').hidden = !ready || looking;
  $('update').textContent = `Update to ${version}`;
});

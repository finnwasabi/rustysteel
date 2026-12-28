// Where the sound channels come from, for every kind of PC, and new versions of this program.
import { $, ask, change, dialog, fail, invoke, make, onRefresh, once, question, refresh, state, toast } from './ui.js';
import { forget } from './presets.js';

/// Runs a request that the main process answers at once, and shows what it changed.
const tell = (type, words) => ask({ type }).then(refresh, fail(words));

/// The driver of the channels of SteelSeries GG may not be passed on, so GG is fetched from its maker.
export const getGg = once(async () => {
  localStorage.presetsWanted = 1;
  await tell('get_gg', 'Not downloaded');
});
const stopGg = () => tell('stop_gg', 'Not stopped');
export const startup = () => invoke('open_site', { site: 'startup' }).catch(fail('Settings not opened'));
const steam = () => invoke('open_site', { site: 'steam' }).catch(fail('Page not opened'));

const swap = async (type, words) => {
  try { await ask({ type }); } catch (e) { fail(words)(e); return false; }
  await refresh();
  dispatchEvent(new Event('channels'));
  return true;
};
/// Makes the channels, and takes the sound over when nobody else has it.
export const install = once(async () => {
  if (!await swap('install_channels', 'Channels not set up')) return;
  if (!state.config.sound.enabled && !state.status.sonar) {
    await change(c => { c.sound.enabled = c.general.start_with_windows = true; });
    toast('Your sound channels are ready', 'RustySteel now starts with Windows, so that they always play. You can change that in Settings.');
  }
});
/// The two places a driver can come from, side by side
export function ways(done = () => {}) {
  const { steam: here } = state.status.source;
  const way = (name, tag, points, label, action, main) => make('section', {}, make('h3', {}, name, tag && make('span', { textContent: tag })),
    make('ul', {}, ...points.map(textContent => make('li', { textContent }))),
    make('button', { className: main ? 'main' : '', textContent: label, onclick: () => { done(); action(); } }));
  return make('div', { className: 'ways' },
    way('Steam', 'Recommended', here ? ['Already on this PC, so nothing is downloaded.', 'Windows asks once, and your channels are there.', 'You start with the 10 presets of RustySteel.']
      : ['Free, about 1.9 GB on your disk. You need no account.', 'Install it, wait for its sign-in window, and come back here.', 'You start with the 10 presets of RustySteel.'],
    here ? 'Set up channels' : 'Get Steam', here ? install : steam, true),
    way('SteelSeries GG', '', ['Free, about 1.4 GB on your disk.', 'Has over 400 presets for games, and RustySteel copies them.', 'Quit or uninstall it afterwards, so that only one app handles your sound. RustySteel keeps the driver.'], 'Download GG', getGg));
}
export const WHY = 'Windows needs a signed driver for them. Steam and SteelSeries GG both have one, and RustySteel works the same with either.';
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

const WHAT = 'A volume, a preset and a device for each kind of sound.';
/// How far the channels are when there are none: what to say, and what a button can do about it
export function missing() {
  const s = state.status.source, percent = `${Math.floor((s.fetching ?? 0) * 100)}%`;
  if (s.fetching != null) return { title: `Downloading SteelSeries GG, ${percent}.`, detail: 'Its installer starts by itself when it is here. You can use everything else meanwhile.', label: 'Stop', action: stopGg };
  if (s.installing) return { title: 'Go through the installer of SteelSeries GG.', detail: 'When it is done, open GG once and switch Sonar on. The channels then appear here by themselves.', label: 'Stop waiting', action: stopGg };
  const failed = s.problem && `SteelSeries GG was not downloaded: ${s.problem}.`;
  // Who has GG, or had it, is not asked to choose.
  const settled = s.gg || s.copy, open = !settled || !!failed;
  if (s.steam || s.copy) return { title: failed || 'Set up the sound channels.', detail: `${WHAT} ${s.steam ? 'Steam has a driver for them on this PC, so nothing is downloaded.' : 'RustySteel kept a copy of their driver.'} Windows asks for permission.`,
    label: 'Set up channels', action: install, main: true, other: open && 'Other ways', instead: choose, open };
  if (s.gg) return { title: 'SteelSeries GG has no channels yet.', detail: 'Open GG, switch Sonar on there, and come back. The channels then appear here by themselves.' };
  return { title: failed || 'The sound channels need a driver.', detail: `${WHAT} Take the driver from Steam or from SteelSeries GG.`, label: 'Choose', action: choose, main: true, open };
}

/// The presets of a GG that was fetched for RustySteel come along without a question. GG fills its database when it starts for the first time.
let tried = 0;
async function bring() {
  if (!localStorage.presetsWanted || !state.status.source.presets || !state.status.source.channels || Date.now() - tried < 20000) return;
  const first = !tried;
  tried = Date.now();
  if (first) return;
  const { presets } = await ask({ type: 'import_sonar' });
  if (!presets) return;
  delete localStorage.presetsWanted;
  forget();
  dispatchEvent(new Event('presets'));
  toast(`${presets} presets copied from SteelSeries GG`, 'Choose one on each strip of the Audio page.');
}
onRefresh(() => bring().catch(() => {}));

// New versions

const news = () => invoke('open_site', { site: 'news' }).catch(fail('Page not opened'));
export const update = once(async () => {
  const { version } = state.status.update, game = state.status.game && state.status.game !== 'Desktop';
  const yes = await dialog('', close => [make('h2', { textContent: `Install RustySteel ${version}?` }),
    make('p', { textContent: `RustySteel closes and starts again, which takes a few seconds. ${game ? 'A game is being recorded, and the moments in memory would be lost.' : 'Your sound pauses for that time.'}` }),
    make('div', { className: 'buttons' }, make('button', { className: 'plain first', textContent: 'What is new', onclick: news }), make('button', { textContent: 'Later', onclick: () => close() }),
      make('button', { className: 'main', textContent: 'Install', onclick: () => close(true) }))]);
  if (yes) await ask({ type: 'install_update' }).then(() => toast('Installing the update', 'RustySteel closes in a moment and comes back by itself.'), fail('Not installed'));
});
export const look = () => tell('check_update', 'Could not look for updates');
/// What Settings say about it
export function updates() {
  const u = state.status.update;
  if (u.ready) return [`RustySteel ${u.version} is ready to install.`, 'Install', update];
  if (u.version) return [`Downloading RustySteel ${u.version}, ${Math.floor(u.done * 100)}%`];
  if (u.looking) return ['Looking for a new version'];
  return [u.problem ? `Could not look for updates: ${u.problem}.` : u.looked ? 'You have the newest version.' : 'Looks once a day, and downloads while no game runs. You decide when to install.', 'Check now', look];
}

$('update').onclick = update;
onRefresh(() => {
  const { ready, version } = state.status.update;
  $('update').hidden = !ready;
  $('update').textContent = `Update to ${version}`;
});

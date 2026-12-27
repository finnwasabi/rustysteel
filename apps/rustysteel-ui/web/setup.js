// Where the sound channels come from, for every kind of PC, and new versions of this program.
import { $, ask, change, dialog, fail, invoke, make, onRefresh, once, question, refresh, state, toast } from './ui.js';

/// Runs a request that the main process answers at once, and shows what it changed.
const tell = (type, words) => ask({ type }).then(refresh, fail(words));

/// The driver of the channels comes with SteelSeries GG, and may not be passed on. So GG is fetched from its maker.
export const getGg = once(async () => {
  if (await question({ title: 'Get SteelSeries GG?', action: 'Download',
    detail: 'The virtual sound channels come with it. This downloads the official installer from steelseries.com, about 420 MB, and starts it. You go through it yourself, and accept the terms of SteelSeries there. After that RustySteel keeps a copy of the driver, so you can uninstall GG.' })) await tell('get_gg', 'Not downloaded');
});
const stopGg = () => tell('stop_gg', 'Not stopped');

/// Puts the driver from our copy back, and takes the sound over when nobody else has it.
export const install = once(async () => {
  try { await ask({ type: 'install_channels' }); } catch (e) { return fail('Channels not set up')(e); }
  await refresh();
  if (!state.config.sound.enabled && !state.status.sonar) await change(c => { c.sound.enabled = true; });
  dispatchEvent(new Event('channels'));
});

/// How far the channels are when there are none: what to say, and what a button can do about it
export function missing() {
  const s = state.status.source, percent = `${Math.floor((s.fetching ?? 0) * 100)}%`;
  if (s.fetching != null) return { title: `Downloading SteelSeries GG, ${percent}.`, detail: 'Its installer starts by itself when it is here. You can use everything else meanwhile.', label: 'Stop', action: stopGg };
  if (s.copy) return { title: 'The sound channels are missing.', detail: 'RustySteel has a copy of their driver and can put them in place. Windows asks for permission.', label: 'Set up channels', action: install, main: true };
  if (s.installing) return { title: 'Go through the installer of SteelSeries GG.', detail: 'When it is done, the channels appear here by themselves.', label: 'Stop waiting', action: stopGg };
  if (s.gg) return { title: 'SteelSeries GG has no channels yet.', detail: 'Open GG, switch Sonar on there, and come back. The channels then appear here by themselves.' };
  return { title: s.problem ? 'SteelSeries GG was not downloaded.' : 'Sonar needs its sound channels.',
    detail: s.problem ? `${s.problem}. Try it again, or install it yourself from steelseries.com/gg.` : 'A volume, a preset and a device for each kind of sound. Their driver comes with SteelSeries GG, which is free. Moments works without it.',
    label: s.problem ? 'Try again' : 'Get the channels', action: getGg, main: true };
}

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

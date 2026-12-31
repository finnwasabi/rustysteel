import { t as tr } from './i18n.js';
// Where the sound channels come from, for every kind of PC, and new versions of this program.
import { $, ask, change, dialog, fail, invoke, make, onRefresh, once, question, refresh, state, toast } from './ui.js';
import { forget } from './presets.js';
import { sound } from './settings.js';

/// Runs a request that the main process answers at once, and shows what it changed.
const tell = (type, words) => ask({ type }).then(refresh, fail(words));

/// The driver of the channels of SteelSeries GG may not be passed on, so GG is fetched from its maker.
export const getGg = once(async () => {
  localStorage.presetsWanted = 1;
  await tell('get_gg', tr("setup.not_downloaded", "Not downloaded"));
});
const stopGg = () => tell('stop_gg', tr("setup.not_stopped", "Not stopped"));
const settings = site => invoke('open_site', { site }).catch(fail(tr("setup.settings_not_opened", "Settings not opened")));
export const startup = () => settings('startup'), apps = () => settings('apps');
const steam = () => invoke('open_site', { site: 'steam' }).catch(fail(tr("setup.page_not_opened", "Page not opened")));
const ggSite = () => {
  localStorage.presetsWanted = 1;
  return invoke('open_site', { site: 'gg' }).catch(fail(tr("setup.page_not_opened", "Page not opened")));
};

const swap = async (type, words, fields = {}) => {
  try { await ask({ type, ...fields }); } catch (e) { fail(words)(e); return false; }
  await refresh();
  dispatchEvent(new Event('channels'));
  return true;
};
/// Makes the channels, and takes the sound over when nobody else has it.
const setup = once(async (restore, replace = false) => {
  if (restore && !state.status.source.copy) { toast(tr("setup.saved_driver_not_found", "Saved driver not found"), tr("setup.reinstall_steelseries_gg_and_wait_for_rustysteel_to_copy_its_driver_be", "Reinstall SteelSeries GG and wait for RustySteel to copy its driver before uninstalling GG.")); return; }
  if (restore && !await question({ title: replace ? tr("setup.switch_to_sonar", "Switch to Sonar?") : tr("setup.restore_sonar", "Restore Sonar?"), action: tr("setup.restore_sonar_2", "Restore Sonar"),
    detail: (replace ? tr("setup.rustysteel_checks_the_sonar_channels_before_removing_its_own_virtual_d", "RustySteel checks the Sonar channels before removing its own virtual devices. ") : '') + tr("setup.windows_asks_for_permission_and_audio_pauses_briefly_your_presets_and_", "Windows asks for permission, and audio pauses briefly. Your presets and settings stay. In apps with a fixed input, select SteelSeries Sonar - Microphone again.") })) return;
  const changed = restore ? await swap('restore_sonar', tr("setup.sonar_not_restored", "Sonar not restored"), { replace_own: replace }) : await swap('install_channels', tr("setup.channels_not_set_up", "Channels not set up"));
  if (!changed) return;
  if (!state.config.sound.enabled && !state.status.sonar) {
    await change(c => { c.sound.enabled = c.general.start_with_windows = true; });
    toast(tr("setup.your_sound_channels_are_ready", "Your sound channels are ready"), tr("setup.rustysteel_now_starts_with_windows_so_that_they_always_play_you_can_ch", "RustySteel now starts with Windows, so that they always play. You can change that in Settings."));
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
    problem ? way('SteelSeries GG', '', [tr("setup.the_in_app_download_did_not_finish", "The in-app download did not finish."), tr("setup.try_again_here_or_open_the_gg_website_from_the_audio_page", "Try again here, or open the GG website from the Audio page.")], tr("setup.retry_download", "Retry download"), getGg, true)
      : way('SteelSeries GG', tr("setup.recommended", "Recommended"), [tr("setup.over_400_presets_for_games_and_rustysteel_copies_them_for_you", "Over 400 presets for games, and RustySteel copies them for you."), tr("setup.rustysteel_downloads_the_installer_from_steelseries_and_verifies_its_s", "RustySteel downloads the installer from SteelSeries and verifies its signature."), tr("setup.you_can_uninstall_it_when_everything_is_copied_rustysteel_says_when", "You can uninstall it when everything is copied. RustySteel says when.")], tr("setup.download_gg", "Download GG"), getGg, true),
    way('Steam', here ? tr("setup.quickest", "Quickest") : '', here ? [tr("setup.already_on_this_pc_so_nothing_is_downloaded", "Already on this PC, so nothing is downloaded."), tr("setup.windows_asks_once_and_your_channels_are_there", "Windows asks once, and your channels are there."), tr("setup.you_start_with_the_10_presets_of_rustysteel", "You start with the 10 presets of RustySteel.")]
      : [tr("setup.free_about_1_9_gb_on_your_disk_you_need_no_account", "Free, about 1.9 GB on your disk. You need no account."), tr("setup.install_it_wait_for_its_sign_in_window_and_come_back_here", "Install it, wait for its sign-in window, and come back here."), tr("setup.you_start_with_the_10_presets_of_rustysteel", "You start with the 10 presets of RustySteel.")],
    here ? tr("setup.set_up_channels", "Set up channels") : tr("setup.get_steam", "Get Steam"), here ? install : steam));
}
export const WHY = tr("setup.windows_needs_a_signed_driver_for_them_steelseries_gg_and_steam_both_h", "Windows needs a signed driver for them. SteelSeries GG and Steam both have one, and RustySteel does the same with either. GG brings its presets along, too.");
const choose = () => dialog('choice', close => [make('h2', { textContent: tr("setup.where_should_the_sound_channels_come_from", "Where should the sound channels come from?") }), make('p', { textContent: WHY }), ways(close),
  make('div', { className: 'buttons' }, make('button', { textContent: tr("setup.not_now", "Not now"), onclick: () => close() }))]);

/// Our own channels in place of those of SteelSeries GG
export const own = once(async () => {
  if (await question({ title: tr("setup.make_own_channels", "Make own channels?"), action: tr("setup.make_channels", "Make channels"),
    detail: tr("setup.rustysteel_adds_its_own_sound_devices_and_moves_your_programs_to_them_", "RustySteel adds its own sound devices and moves your programs to them. Windows asks for permission, and your sound pauses for a moment. In a program where you chose the microphone of Sonar by hand, choose RustySteel - Microphone instead.") })) await swap('install_channels', tr("setup.channels_not_made", "Channels not made"));
});
export const unmake = once(async () => {
  if (await question({ title: tr("setup.remove_the_channels", "Remove the channels?"), action: tr("setup.remove_channels", "Remove channels"), bad: true,
    detail: tr("setup.the_sound_devices_of_rustysteel_go_away_and_windows_asks_for_permissio", "The sound devices of RustySteel go away, and Windows asks for permission. Your presets and settings stay, and you can make the channels again at any time.") })) await swap('remove_channels', tr("setup.channels_not_removed", "Channels not removed"));
});

/// After the switch: SteelSeries GG has given all that it has, and would only be in the way.
export async function farewell() {
  const { gg, gg_starts: starts, copy } = state.status.source;
  if (!gg || state.config.general.gg_may_start) return;
  await dialog('choice', close => [make('h2', { textContent: tr("setup.your_sound_is_with_rustysteel_now", "Your sound is with RustySteel now") }),
    make('p', { textContent: tr("setup.only_one_program_can_handle_it_so_value", "Only one program can handle it, so {detail}", { detail: copy ? tr("setup.choose_what_happens_to_steelseries_gg_rustysteel_has_a_copy_of_its_dri", "choose what happens to SteelSeries GG. RustySteel has a copy of its driver, and does not need GG any more.") : tr("setup.steelseries_gg_should_stay_closed", "SteelSeries GG should stay closed.") }) }),
    make('div', { className: 'ways' },
      make('section', {}, make('h3', { textContent: tr("setup.keep_it", "Keep it") }), make('ul', {}, ...[tr("setup.for_your_steelseries_mouse_keyboard_or_lights", "For your SteelSeries mouse, keyboard or lights."), starts ? tr("setup.it_starts_with_windows_now_switch_it_off_in_the_list_that_opens_or_it_", "It starts with Windows now. Switch it off in the list that opens, or it takes the sound back after a restart.") : tr("setup.it_does_not_start_with_windows_so_there_is_nothing_to_do", "It does not start with Windows, so there is nothing to do.")].map(textContent => make('li', { textContent }))),
        make('button', { textContent: starts ? tr("setup.open_startup_apps", "Open startup apps") : tr("setup.keep_it", "Keep it"), onclick: () => { close(); if (starts) startup(); } })),
      make('section', {}, make('h3', { textContent: tr("setup.uninstall_it", "Uninstall it") }), make('ul', {}, ...(copy ? [tr("setup.when_you_do_not_use_it_for_anything_else", "When you do not use it for anything else."), tr("setup.gg_removes_its_virtual_channels_when_uninstalled_after_uninstalling_re", "GG removes its virtual channels when uninstalled. After uninstalling, return to Audio, click Restore Sonar and approve the Windows prompt. Steam is not needed.")] : [tr("setup.not_yet_wait_for_rustysteel_to_finish_saving_the_driver", "Not yet. Wait for RustySteel to finish saving the driver.")]).map(textContent => make('li', { textContent }))),
        make('button', { textContent: tr("setup.open_installed_apps", "Open installed apps"), disabled: !copy, onclick: () => { close(); apps(); } }))),
    make('div', { className: 'buttons' }, make('button', { textContent: tr("setup.later", "Later"), onclick: () => close() }))]);
}

const WHAT = tr("setup.a_volume_a_preset_and_a_device_for_each_kind_of_sound", "A volume, a preset and a device for each kind of sound.");
/// How far the channels are when there are none: what to say, and what a button can do about it
export function missing() {
  const s = state.status.source, percent = `${Math.floor((s.fetching ?? 0) * 100)}%`;
  if (s.fetching != null) return { title: tr("setup.downloading_steelseries_gg_value", "Downloading SteelSeries GG, {percent}.", { percent: percent }), detail: tr("setup.its_installer_starts_by_itself_when_it_is_here_you_can_use_everything_", "Its installer starts by itself when it is here. You can use everything else meanwhile."), label: tr("setup.stop", "Stop"), action: stopGg };
  if (s.installing) return { title: tr("setup.go_through_the_installer", "Go through the installer."), detail: tr("setup.when_the_installer_of_steelseries_gg_is_done_rustysteel_takes_the_chan", "When the installer of SteelSeries GG is done, RustySteel takes the channels and the presets by itself. You need not set up anything in GG. If you have closed the installer, open it again."), label: tr("setup.open_installer_again", "Open installer again"), action: getGg, other: tr("setup.stop_waiting", "Stop waiting"), instead: stopGg };
  const failed = s.problem && tr("setup.steelseries_gg_was_not_installed_value", "SteelSeries GG was not installed. {error}.", { error: s.problem });
  // Who has GG, or had it, is not asked to choose.
  const open = !s.gg && !s.copy;
  if (s.copy && !s.gg) return { title: tr("setup.restore_your_sonar_channels", "Restore your Sonar channels."), detail: tr("setup.gg_may_remove_its_sound_channels_when_uninstalled_restore_them_from_th", "GG may remove its sound channels when uninstalled. Restore them from the saved driver on this PC (no Steam needed). Your presets and settings stay in place."),
    label: tr("setup.restore_sonar_2", "Restore Sonar"), action: restoreSonar, main: true, other: s.steam ? tr("setup.use_steam", "Use Steam") : undefined, instead: install };
  if (failed && open) return { title: failed, detail: tr("setup.download_gg_in_your_browser_or_choose_another_option", "Download GG in your browser or choose another option."),
    label: tr("setup.open_gg_website", "Open GG website"), action: ggSite, main: true, other: tr("setup.choose", "Choose"), instead: choose, open };
  if (open && (s.presets || localStorage.sonarDriverExpected)) return { title: tr("setup.the_saved_sonar_driver_is_missing", "The saved Sonar driver is missing."), detail: tr("setup.reinstall_steelseries_gg_enable_sonar_and_wait_for_rustysteel_to_save_", "Reinstall SteelSeries GG, enable Sonar and wait for RustySteel to save the driver before uninstalling GG again."), label: tr("setup.download_gg", "Download GG"), action: getGg, main: true, other: tr("setup.choose", "Choose"), instead: choose, open };
  if (s.gg) return { title: tr("setup.steelseries_gg_has_no_channels_yet", "SteelSeries GG has no channels yet."), detail: tr("setup.open_gg_switch_sonar_on_there_and_come_back_the_channels_then_appear_h", "Open GG, switch Sonar on there, and come back. The channels then appear here by themselves."),
    label: s.steam ? tr("setup.use_steam", "Use Steam") : undefined, action: install };
  return { title: failed || tr("setup.the_sound_channels_need_a_driver", "The sound channels need a driver."), detail: tr("setup.value_take_it_from_steelseries_gg_or_from_steam", "{description} Take it from SteelSeries GG or from Steam.", { description: WHAT }), label: tr("setup.choose", "Choose"), action: choose, main: true, open };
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
  if (state.config.sound.enabled || !state.status.source.channels) return toast(tr("setup.value_presets_copied_from_steelseries_gg", "{presets} presets copied from SteelSeries GG", { presets: presets }), tr("setup.choose_one_on_each_strip_of_the_audio_page", "Choose one on each strip of the Audio page."));
  if (await question({ title: tr("setup.everything_is_here", "Everything is here"), action: tr("setup.switch_to_rustysteel", "Switch to RustySteel"), detail: tr("setup.rustysteel_has_the_driver_and_value_of_steelseries_gg_you_need_no", "RustySteel has the driver and {presets} of SteelSeries GG. You need not set up anything in GG. Shall RustySteel handle your sound now?", { presets: presets ? tr("setup.value_presets", "{n} presets", { n: presets }) : tr("setup.the_presets", "the presets") }) })) sound(true, true);
}
onRefresh(() => bring().catch(() => {}));

// New versions

const news = () => invoke('open_site', { site: 'news' }).catch(fail(tr("setup.page_not_opened", "Page not opened")));
export const update = once(async () => {
  const { version } = state.status.update, game = state.status.game && state.status.game !== 'Desktop';
  const yes = await dialog('', close => [make('h2', { textContent: tr("setup.install_rustysteel_value", "Install RustySteel {version}?", { version: version }) }),
    make('p', { textContent: tr("setup.rustysteel_closes_and_starts_again_which_takes_a_few_seconds_valu", "RustySteel closes and starts again, which takes a few seconds. {detail}", { detail: game ? tr("setup.a_game_is_being_recorded_and_the_moments_in_memory_would_be_lost", "A game is being recorded, and the moments in memory would be lost.") : tr("setup.your_sound_pauses_for_that_time", "Your sound pauses for that time.") }) }),
    make('div', { className: 'buttons' }, make('button', { className: 'plain first', textContent: tr("setup.what_is_new", "What is new"), onclick: news }), make('button', { textContent: tr("setup.later", "Later"), onclick: () => close() }),
      make('button', { className: 'main', textContent: tr("setup.install", "Install"), autofocus: true, onclick: () => close(true) }))]);
  if (yes) await ask({ type: 'install_update', version }).then(() => toast(tr("setup.installing_the_update", "Installing the update"), tr("setup.rustysteel_closes_in_a_moment_and_comes_back_by_itself", "RustySteel closes in a moment and comes back by itself.")), fail(tr("setup.not_installed", "Not installed")));
});
export const look = once(() => tell('check_update', tr("setup.could_not_look_for_updates", "Could not look for updates")));
export function updateButtons(label, act) {
  if (!label) return '';
  const { ready } = state.status.update;
  const button = make('button', { className: ready ? 'main' : '', textContent: label, onclick: act });
  return ready ? make('div', { className: 'side' }, button, make('button', { className: 'square plain', icon: 'reset', title: tr("setup.check_for_a_newer_version", "Check for a newer version"), ariaLabel: tr("setup.check_for_a_newer_version", "Check for a newer version"), onclick: look })) : button;
}
/// What Settings say about it
export function updates() {
  const u = state.status.update;
  if (u.looking && u.version && !u.ready) return [tr("setup.downloading_rustysteel_value_value", "Downloading RustySteel {version}, {percent}%", { version: u.version, percent: Math.floor(u.done * 100) })];
  if (u.looking) return [tr("setup.looking_for_a_new_version", "Looking for a new version")];
  if (u.ready) return [tr("setup.rustysteel_value_is_ready_to_install_value", "RustySteel {version} is ready to install.{problem}", { version: u.version, problem: u.problem ? tr("setup.could_not_look_for_a_newer_version_value", " Could not look for a newer version: {error}.", { error: u.problem }) : '' }), tr("setup.install", "Install"), update];
  return [u.problem ? tr("setup.could_not_look_for_updates_value", "Could not look for updates: {error}.", { error: u.problem }) : u.looked ? tr("setup.you_have_the_newest_version", "You have the newest version.") : tr("setup.looks_when_opened_and_once_a_day_and_downloads_while_no_game_runs_you_", "Looks when opened and once a day, and downloads while no game runs. You decide when to install."), tr("setup.check_now", "Check now"), look];
}

$('update').onclick = update;
onRefresh(() => {
  const { ready, version, looking } = state.status.update;
  $('update').hidden = !ready || looking;
  $('update').textContent = tr("setup.update_to_value", "Update to {version}", { version: version });
});

import { setReloadGuard, t as tr } from './i18n.js';
// The frame: title bar, pages and theme.
import { recordingActive, screenRecordingLabel } from './recording.js';
import { icon } from './icons.js';
import { $, change, empty, invoke, make, menu, onRefresh, redraw, refresh, settled, shutPopup, state, text, toast, unseen } from './ui.js';
import * as home from './home.js';
import * as sonar from './sonar.js';
import * as board from './board.js';
import * as moments from './moments.js';
import * as settings from './settings.js';
import { review } from './review.js';

const pages = { home, sonar, moments, board, settings };

// A language change reloads the WebView only. Wait for edits just as on closing,
// because a queued clip title/trim save may outlive navigation into Settings.
setReloadGuard(async () => {
  const page = localStorage.page, view = {
    page, section: localStorage.settingsSection, scroll: $(page)?.scrollTop || 0,
    focus: document.activeElement?.id === 'settings-language' ? 'settings-language' : '',
  };
  shutPopup();
  document.activeElement?.blur();
  $('viewer')?.leave();
  await Promise.allSettled([moments.saved(), settled()]);
  return view;
});

export function go(name, section) {
  if (!Object.hasOwn(pages, name)) name = 'sonar';
  shutPopup();
  $('viewer')?.close();
  for (const p in pages) $(p).hidden = p !== name;
  for (const b of document.querySelectorAll('#rail [data-page]')) b.ariaCurrent = b.dataset.page === name ? 'page' : null;
  localStorage.page = name;
  sonar.listen();
  pages[name].show?.(section);
}
for (const b of document.querySelectorAll('#rail [data-page]')) b.onclick = () => go(b.dataset.page);
addEventListener('go', e => { go(e.detail.page, e.detail.section); e.detail.then?.(); });

const THEMES = [['', tr("app.follow_windows", "Follow Windows"), 'system'], ['light', tr("app.light", "Light"), 'light'], ['dark', tr("app.dark", "Dark"), 'dark']];
function theme(name) {
  const [value, label, picture] = THEMES.find(t => t[0] === name) || THEMES[0];
  if ($('theme').dataset.now === picture) return;
  document.documentElement.dataset.theme = localStorage.theme = value;
  $('theme').dataset.now = picture;
  $('theme').replaceChildren(icon(picture), tr("app.theme", "Theme"));
  $('theme').ariaLabel = tr("app.theme_label", "Theme: {label}", { label });
}
theme(document.documentElement.dataset.themePreference ?? localStorage.theme ?? '');
delete document.documentElement.dataset.themePreference;
$('theme').onclick = () => menu($('theme'), THEMES.map(([v, label, picture]) => [label, picture, () => { theme(v); change(c => { c.general.theme = v; }); }, { checked: v === document.documentElement.dataset.theme }]), 'right');

for (const b of document.querySelectorAll('[data-window]')) b.onclick = () => invoke('window', { action: b.dataset.window });
$('bar').onmousedown = e => {
  if (e.button || e.target.closest('button')) return;
  invoke('window', { action: e.detail === 2 ? 'maximize' : 'drag' });
};

// These two stay the same elements, so that the focus stays on them while the time goes on.
const filming = make('button', { onclick: () => go('moments') }), unavailable = make('button', { textContent: tr("app.recording_unavailable", "Recording unavailable"), onclick: () => go('moments') });
let live;
onRefresh(() => {
  theme(['light', 'dark'].includes(state.config.general.theme) ? state.config.general.theme : '');
  const screen = state.status.screen_recording, active = recordingActive(state.config.capture, state.status.manual_desktop_capture);
  // One at a time, in the order of `captureLabel`: a screen recording, what keeps the capture from working, the game.
  const blocked = !screen && active && state.status.capture_problem, game = !screen && !blocked && active && state.status.game;
  const voice = state.config.sound.voice.on && state.status.sound;
  if (screen) { const label = screenRecordingLabel(screen); if (filming.textContent !== label) filming.textContent = label; }
  if (blocked && unavailable.title !== blocked) unavailable.title = blocked;
  const now = JSON.stringify([!!screen, !!blocked, game || '', !!voice]);
  if (now === live) return;
  live = now;
  const dot = kind => make('i', { className: `dot ${kind}` });
  redraw($('live'), ...screen ? [dot('recording'), filming] : blocked ? [unavailable] : game ? [dot('on'), text('cut', tr("app.recording_game", "Recording {game}", { game }))] : [],
    ...voice ? [dot('voice'), tr("app.voice_changer_is_on", "Voice changer is on")] : []);
});
let clip, video;
onRefresh(() => {
  const result = state.status.screen_recording_result;
  const videoNow = JSON.stringify(result);
  const justVideo = video !== undefined && videoNow !== video && result;
  if (justVideo) {
    const { Ok: path, Err: e } = result.result;
    if (e) toast(tr("screen-recording.not_saved", "Video not saved"), e, true);
    else if (result.interrupted) toast(tr("screen-recording.partial", "Partial video saved"), result.interrupted, true);
    else toast(tr("screen-recording.saved", "Screen recording saved"), path);
    if (path) moments.show();
  }
  video = videoNow;
  const now = JSON.stringify(state.status.last_clip);
  if (clip !== undefined && now !== clip && state.status.last_clip) {
    const { Ok: path, Err: e } = state.status.last_clip;
    if (!justVideo || path !== result.result.Ok) {
      path ? toast(tr("app.clip_saved", "Clip saved"), path) : toast(tr("app.clip_not_saved", "Clip not saved"), e, true);
      moments.show();
    }
  }
  clip = now;
});
onRefresh(() => { review(); });
// In place of the page, because nothing on it is true or works any more. The editor lies above it and goes on.
const gone = document.querySelector('main').appendChild(empty('alert', tr("app.rustysteel_does_not_answer", "RustySteel does not answer"), tr("app.the_part_that_runs_in_the_background_has_stopped_start_rustysteel_agai", "The part that runs in the background has stopped. Start RustySteel again, and this page comes back by itself.")));
gone.id = 'gone';
gone.role = 'alert';
gone.hidden = true;
addEventListener('lost', ({ detail: lost }) => {
  gone.hidden = !lost;
  for (const p in pages) $(p).inert = lost || p === 'moments' && !!$('viewer');
  if (lost && $('viewer')) toast(tr("app.rustysteel_does_not_answer", "RustySteel does not answer"), tr("app.you_can_go_on_editing_this_clip_start_rustysteel_again_to_share_or_sav", "You can go on editing this clip. Start RustySteel again to share or save it as a new one."), true);
  if (!lost && Object.hasOwn(pages, localStorage.page)) pages[localStorage.page].show?.();
});
// The window waits for this before it goes, but not for long.
addEventListener('closing', async () => {
  document.activeElement?.blur(); // a text is saved when it is left
  $('viewer')?.leave();
  await Promise.allSettled([moments.saved(), settled()]);
  invoke('window', { action: 'gone' });
});
addEventListener('error', e => toast(tr("app.something_went_wrong_in_the_window", "Something went wrong in the window"), e.message, true));
addEventListener('unhandledrejection', e => toast(tr("app.something_went_wrong_in_the_window", "Something went wrong in the window"), String(e.reason), true));

go(Object.hasOwn(pages, localStorage.page) ? localStorage.page : 'sonar');
export const ready = refresh();
// A refresh that catches an IPC outage resolves without config. Never reveal that
// incomplete frame or one whose language changed again while it was loading.
export const languageReady = configured => !!state.config && !!state.status && (state.config.general.language || '') === configured;
export function windowReady() {
  return ready.then(() => state.config && !state.config.general.welcomed && settings.welcome()).then(() => {
    // Once for each broken file, and after the guide, which would lie over it.
    const e = state.status?.problem;
    if (e && localStorage.problem !== e) toast(...(e.includes('All of it is used') ? [tr("app.some_settings_could_not_be_read", "Some settings could not be read"), e] : [tr("app.your_settings_could_not_be_read", "Your settings could not be read"), tr("app.default_settings_error", "RustySteel started with the standard ones. {error}", { error: e })]), true);
    localStorage.problem = e || '';
  });
}
// On a language reload, wait until the translated frame is revealed before opening
// a welcome dialog in the browser's top layer, above the transition veil.
if (!document.documentElement.dataset.languageTransition) windowReady();
let refreshing = false;
setInterval(() => {
  if (unseen() || refreshing) return;
  refreshing = true;
  Promise.resolve(refresh()).finally(() => { refreshing = false; });
}, 2000);

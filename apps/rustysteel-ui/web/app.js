// The frame: title bar, pages and theme.
import { recordingActive } from './recording.js';
import { icon } from './icons.js';
import { $, change, empty, invoke, make, menu, onRefresh, refresh, settled, shutPopup, state, text, toast, unseen } from './ui.js';
import * as home from './home.js';
import * as sonar from './sonar.js';
import * as board from './board.js';
import * as headset from './headset.js';
import * as moments from './moments.js';
import * as settings from './settings.js';
import { review } from './review.js';

const pages = { home, sonar, moments, board, headset, settings };

export function go(name) {
  shutPopup();
  $('viewer')?.close();
  for (const p in pages) $(p).hidden = p !== name;
  for (const b of document.querySelectorAll('#rail [data-page]')) b.ariaCurrent = b.dataset.page === name ? 'page' : null;
  localStorage.page = name;
  sonar.listen();
  pages[name].show?.();
}
for (const b of document.querySelectorAll('#rail [data-page]')) b.onclick = () => go(b.dataset.page);
addEventListener('go', e => { go(e.detail.page); e.detail.then?.(); });

const THEMES = [['', 'Follow Windows', 'system'], ['light', 'Light', 'light'], ['dark', 'Dark', 'dark']];
function theme(name) {
  const [value, label, picture] = THEMES.find(t => t[0] === name) || THEMES[0];
  if ($('theme').dataset.now === picture) return;
  document.documentElement.dataset.theme = localStorage.theme = value;
  $('theme').dataset.now = picture;
  $('theme').replaceChildren(icon(picture), 'Theme');
  $('theme').ariaLabel = `Theme: ${label}`;
}
theme(localStorage.theme || '');
$('theme').onclick = () => menu($('theme'), THEMES.map(([v, label, picture]) => [label, picture, () => { theme(v); change(c => { c.general.theme = v; }); }, { checked: v === document.documentElement.dataset.theme }]), 'right');

for (const b of document.querySelectorAll('[data-window]')) b.onclick = () => invoke('window', { action: b.dataset.window });
$('bar').onmousedown = e => {
  if (e.button || e.target.closest('button')) return;
  invoke('window', { action: e.detail === 2 ? 'maximize' : 'drag' });
};

onRefresh(() => {
  headset.rail(go);
  theme(['light', 'dark'].includes(state.config.general.theme) ? state.config.general.theme : '');
  const game = state.status.game;
  const blocked = recordingActive(state.config.capture, state.status.manual_desktop_capture) && state.status.capture_problem;
  const voice = state.config.sound.voice.on && state.status.sound;
  $('live').replaceChildren(...game ? [Object.assign(document.createElement('i'), { className: 'dot on' }), text('cut', `Recording ${game}`)] : [],
    ...blocked ? [make('button', { textContent: 'Recording unavailable', title: blocked, onclick: () => go('moments') })] : [],
    ...voice ? [Object.assign(document.createElement('i'), { className: 'dot voice' }), 'Voice changer is on'] : []);
});
let clip;
onRefresh(() => {
  const now = JSON.stringify(state.status.last_clip);
  if (clip !== undefined && now !== clip && state.status.last_clip) {
    const { Ok: path, Err: e } = state.status.last_clip;
    path ? toast('Clip saved', path) : toast('Clip not saved', e, true);
    moments.show();
  }
  clip = now;
});
onRefresh(() => { review(); });
// In place of the page, because nothing on it is true or works any more. The editor lies above it and goes on.
const gone = document.querySelector('main').appendChild(empty('alert', 'RustySteel does not answer', 'The part that runs in the background has stopped. Start RustySteel again, and this page comes back by itself.'));
gone.id = 'gone';
gone.role = 'alert';
gone.hidden = true;
addEventListener('lost', ({ detail: lost }) => {
  gone.hidden = !lost;
  for (const p in pages) $(p).inert = lost || p === 'moments' && !!$('viewer');
  if (lost && $('viewer')) toast('RustySteel does not answer', 'You can go on editing this clip. Start RustySteel again to share or save it as a new one.', true);
  if (!lost) pages[localStorage.page].show?.();
});
// The window waits for this before it goes, but not for long.
addEventListener('closing', async () => {
  document.activeElement?.blur(); // a text is saved when it is left
  $('viewer')?.leave();
  await Promise.allSettled([moments.saved(), settled()]);
  invoke('window', { action: 'gone' });
});
addEventListener('error', e => toast('Something went wrong in the window', e.message, true));
addEventListener('unhandledrejection', e => toast('Something went wrong in the window', String(e.reason), true));

go(localStorage.page in pages ? localStorage.page : 'sonar');
refresh().finally(() => invoke('window', { action: 'show' })).then(() => state.config && !state.config.general.welcomed && settings.welcome()).then(() => {
  // Once for each broken file, and after the guide, which would lie over it.
  const e = state.status?.problem;
  if (e && localStorage.problem !== e) toast(...(e.includes('All of it is used') ? ['Some settings could not be read', e] : ['Your settings could not be read', `RustySteel started with the standard ones. ${e}`]), true);
  localStorage.problem = e || '';
});
setInterval(() => unseen() || refresh(), 2000);

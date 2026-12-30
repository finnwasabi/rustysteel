// Clips: what is being recorded, and the library. The editor is in `editor.js`.
import { masterRecordingEnabled, recordingActive } from './recording.js';
import { captureStatusButton, setRecordingEnabled } from './capture-controls.js';
import { icon } from './icons.js';
import { rules } from './auto.js';
import { play } from './editor.js';
import { exportClip, grabClip, isEdited, montage, share, siteName } from './share.js';
import { $, ask, change, choose, empty, fail, hotkey, invoke, keycaps, make, menu, once, onRefresh, popover, question, redraw, search, segments, square, state, text, thrift, toast, toggle } from './ui.js';

export let library = { clips: [], folder: '', free: 0, total: 0, memory: 0 }, loaded = false;
const view = { wanted: '', game: '', starred: false, source: '', tag: '', state: '', sort: 'new', rows: localStorage.rows === '1' };
export const address = (kind, id) => `http://clip.localhost/${kind}/${id}`;

export async function show(section) {
  if ($('moments').hidden) return;
  try {
    await load();
    // Settings links to the existing quality editor; it does not duplicate its memory checks.
    if (section === 'quality' && !$('moments').hidden) top.querySelector('.facts')?.click();
  } catch (e) { fail('Clips not loaded')(e); }
}
let listed; // what the last look has found
/// `quiet` draws nothing anew when nothing has changed.
export async function load(quiet = false) {
  let next, before;
  // A note that was saved meanwhile may be missing in the answer.
  do { before = edits; next = await invoke('clips'); } while (before !== edits);
  const now = JSON.stringify([next.folder, next.clips]), same = now === listed;
  listed = now;
  // The same clip stays the same object, because an open editor or dialog holds on to it.
  const old = new Map(library.clips.map(c => [c.id, c]));
  const time = clipTime();
  next.clips = next.clips.map(n => {
    const c = old.get(n.id);
    if (!c) return Object.assign(n, read(n, time));
    for (const k in c) if (!(k in n)) delete c[k];
    return Object.assign(c, n, read(n, time));
  });
  library = next;
  loaded = true;
  bar();
  if (!quiet || !same) fill();
}
// Clips come and go in the Explorer, too. What is open keeps its place, and the next look comes with the next focus.
addEventListener('focus', () => { if (loaded && !$('moments').hidden && !document.querySelector('.pop:popover-open, dialog[open]')) load(true).catch(() => {}); });

// Pick up the system locale and time zone on each load.
const clipTime = () => new Intl.DateTimeFormat([], { hour: '2-digit', minute: '2-digit' });
/// Game and time from names like `VALORANT__2026-12-18__00-34-54` and `VALORANT 2026-12-18 00-34-54`
function read(c, time = clipTime()) {
  const m = c.name.match(/^(.+?)(?:__| )(\d{4})-(\d\d)-(\d\d)(?:__| )(\d\d)-(\d\d)-(\d\d)/);
  const date = m ? new Date(m[2], m[3] - 1, m[4], m[5], m[6], m[7]) : new Date(c.time);
  const game = !m ? 'Other' : /^desktopcapture$/i.test(m[1]) ? 'Desktop' : m[1].replace(/[-_]+/g, ' ');
  return { date, game, label: c.title || `${game}, ${isNaN(date) ? date.toString() : time.format(date)}${c.trimmed ? ', trimmed' : ''}` };
}
export const megabytes = b => b < 1e6 ? `${Math.max(1, Math.round(b / 1e3))} kB` : b < 1e9 ? `${Math.round(b / 1e6)} MB` : `${(b / 1e9).toFixed(1)} GB`;
/// Lengths are a little short of the full second at times.
export const clock = t => { const s = t + 0.01; return `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`; };
const midnights = d => Math.round((new Date().setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 864e5);
const relative = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
export function ago(date) {
  // From a day on it goes by the calendar, so that it says the same as the heading above the clips.
  const past = (Date.now() - date) / 1000, s = past < 86400 ? past : midnights(date) * 86400;
  for (const [unit, n] of [['year', 31536000], ['month', 2592000], ['week', 604800], ['day', 86400], ['hour', 3600], ['minute', 60]]) if (s >= n) return relative.format(-Math.floor(s / n), unit);
  return 'just now';
}
const day = (d, short, full) => {
  if (isNaN(d)) return d.toString();
  const days = midnights(d);
  return days === 0 ? 'Today' : days === 1 ? 'Yesterday' : (d.getFullYear() === new Date().getFullYear() ? short : full).format(d);
};

$('moments').append(make('div', { className: 'capture' }), make('div', { className: 'lib' }), make('div', { className: 'clips' }));
const [top, head, grid] = $('moments').children;
const captureWarning = make('div', { className: 'notice bad', role: 'alert', hidden: true });
top.after(captureWarning);
const choosing = make('div', { className: 'choosing', hidden: true });
grid.before(choosing);

// What is being recorded

let shown;
function bar() {
  if (!state.config) return;
  const c = state.config.capture, manual = state.status.manual_desktop_capture, active = recordingActive(c, manual);
  const game = active && state.status.game, problem = active && state.status.capture_problem;
  const now = JSON.stringify([c, manual, game, state.status.capture_pid, problem]);
  // A popup beside one of these buttons would lose its place, so that waits until it is closed.
  if (now === shown || top.querySelector('[aria-expanded]')) return;
  shown = now;
  captureWarning.hidden = !problem;
  if (problem) redraw(captureWarning, make('p', { textContent: problem }),
    make('button', { textContent: 'Open logs', onclick: () => invoke('open_logs').catch(fail('Logs not opened')) }));
  const facts = make('button', { className: 'facts', ariaLabel: 'Clip settings', onclick: () => clipSettings(facts) }, ...[clock(c.clip_seconds), `${c.height}p`, `${c.fps} fps`, `${c.bitrate_kbps / 1000} Mbit/s`].map(t => text('', t)));
  const keys = make('button', { icon: 'clip', ariaLabel: `Key that saves a clip: ${c.save_hotkey || 'none'}`, onclick: () => popover(keys, 'wide', make('h2', { textContent: 'Save a clip' }),
    make('label', { className: 'stack' }, text('dim', 'Key'), hotkey('Key that saves a clip', () => state.config.capture.save_hotkey, (c, v) => { c.capture.save_hotkey = v; })), make('p', { className: 'dim', textContent: 'Click the field, then press the keys.' })) }, keycaps(c.save_hotkey));
  const more = square('menu', 'Clips menu', () => menu(more, [
    ['Open the clip folder', 'folder', () => invoke('open_folder', { folder: library.folder }).catch(fail('Folder not opened'))],
    ['Clip settings', 'settings', () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'capture' } }))],
    null,
    [masterRecordingEnabled(c, manual) ? 'Turn off recording' : 'Turn on recording', 'power', () => setRecordingEnabled(!masterRecordingEnabled(c, manual))]]), 'square');
  const auto = make('button', { ariaLabel: 'Auto-clipping rules', onclick: () => rules(auto) }, 'Auto-clipping', icon('down'));
  redraw(top, make('div', { className: 'capture-control' }, captureStatusButton(),
    make('button', { className: game && !problem ? 'main' : '', textContent: 'Save clip', disabled: !game || !!problem, onclick: () => ask({ type: 'save_clip' }).catch(fail('Clip not saved')) })), make('div', { className: 'auto' }, auto, toggle('Auto-clipping', c.auto.enabled, v => change(c => { c.capture.auto.enabled = v; }))), facts, keys, more);
}

function clipSettings(anchor) {
  const c = () => state.config.capture;
  const size = make('b'), room = make('b'), memory = make('b'), disk = make('div', { className: 'disk' });
  const sum = () => {
    // The picture, and three sound tracks of 192 kbit/s
    const one = (c().bitrate_kbps + 576) * c().clip_seconds * 125, mine = library.clips.reduce((n, x) => n + x.size, 0);
    size.textContent = `About ${megabytes(one)}`;
    room.textContent = Math.floor(library.free / one).toLocaleString('en');
    memory.textContent = megabytes(needed({}));
    // What this PC has no memory for cannot be chosen.
    for (const [k, s] of Object.entries(selects)) for (const o of s.options) o.disabled = !!library.memory && !o.selected && needed({ [k]: Number(o.value) }) > library.memory;
    disk.style.setProperty('--mine', `${mine / library.total * 100}%`);
    disk.style.setProperty('--used', `${(1 - library.free / library.total) * 100}%`);
  };
  // The picture, and three sound tracks that are only encoded for a clip
  const needed = next => { const { bitrate_kbps: rate, clip_seconds: long } = { ...c(), ...next }; return (rate + 4608) * long * 125; };
  const selects = {};
  const set = k => v => change(x => { x.capture[k] = Number(v); }).then(sum);
  const row = (label, control) => make('label', { className: 'stack' }, text('dim', label), control);
  // A value from the settings file stays in the list, even when it is not one of ours.
  const options = (all, now) => all.some(o => o[0] === now) ? all : [...all, [now, String(now)]].sort((a, b) => a[0] - b[0]);
  popover(anchor, 'wide', make('h2', { textContent: 'Clip settings' }),
    row('Length', selects.clip_seconds = choose('Length', options([[15, '15 seconds'], [30, '30 seconds'], [45, '45 seconds'], [60, '1 minute'], [120, '2 minutes'], [180, '3 minutes'], [300, '5 minutes'], [600, '10 minutes'], [900, '15 minutes'], [1200, '20 minutes']], c().clip_seconds), c().clip_seconds, set('clip_seconds'))),
    row('Quality', selects.bitrate_kbps = choose('Quality', options([['Low', 8], ['Medium', 12], ['High', 20], ['Very high', 40], ['Best', 80]].map(([name, rate]) => [rate * 1000 * thrift(c().codec), `${name}, ${rate * thrift(c().codec)} Mbit/s`]), c().bitrate_kbps), c().bitrate_kbps, set('bitrate_kbps'))),
    row('Resolution', choose('Resolution', options([[720, '720p'], [1080, '1080p'], [1440, '1440p'], [2160, '2160p']], c().height), c().height, set('height'))),
    row('Frames per second', choose('Frames per second', options([[30, '30'], [60, '60'], [120, '120']], c().fps), c().fps, set('fps'))),
    make('div', { className: 'facts2' }, make('div', { className: 'fact' }, 'One clip', size), make('div', { className: 'fact' }, 'Memory while recording', memory), make('div', { className: 'fact' }, 'Clips that still fit', room), disk, make('div', { className: 'fact' }, text('', `${megabytes(library.free)} free`), text('', `${megabytes(library.total)} disk`))),
    library.total && library.free < 5e9 && make('p', { textContent: 'The disk is nearly full. Below 1 GB no clip is saved.' }),
    make('p', { className: 'dim', textContent: 'A change starts the recording anew, so do it before the match.' }));
  sum();
}

// Library

export function found() {
  const v = view, all = library.clips.filter(c => (!v.game || c.game === v.game) && (!v.starred || c.starred) && (!v.source || (v.source === 'auto' ? c.auto : c.gg === (v.source === 'gg'))) && (!v.tag || c.tags?.includes(v.tag)) && (!v.state || STATES[v.state][1](c)) && `${c.label} ${c.game} ${c.name} ${c.tags?.join(' ') || ''} ${c.description || ''}`.toLowerCase().includes(v.wanted));
  return all.sort({ new: (a, b) => b.date - a.date, old: (a, b) => a.date - b.date, big: (a, b) => b.size - a.size }[v.sort]);
}
const STATES = { trimmed: ['Trimmed', c => c.trimmed || c.edit?.from || c.edit?.to], edited: ['Edited', c => isEdited(c.edit)], plain: ['Not edited', c => !isEdited(c.edit) && !c.trimmed], shared: ['Shared', c => c.shared?.length] };
const count = text('');
const filters = make('button', { icon: 'filter', onclick: () => popover(filters, 'wide', make('h2', { textContent: 'Filter' }),
  make('label', { className: 'stack' }, text('dim', 'Game'), choose('Game', [['', 'All games'], ...[...new Set(library.clips.map(c => c.game))].sort().map(g => [g, g])], view.game, v => { view.game = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', 'Recorded by'), choose('Recorded by', [['', 'Either'], ['own', 'RustySteel'], ['auto', 'Auto-clipping'], ['gg', 'SteelSeries Moments']], view.source, v => { view.source = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', 'Tag'), choose('Tag', [['', 'All tags'], ...[...new Set(library.clips.flatMap(c => c.tags || []))].sort().map(t => [t, t])], view.tag, v => { view.tag = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', 'State'), choose('State', [['', 'All'], ...Object.entries(STATES).map(([k, [n]]) => [k, n])], view.state, v => { view.state = v; fill(); })),
  make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: 'Only with a star' })), toggle('Only with a star', view.starred, v => { view.starred = v; fill(); }))) }, 'Filter');
head.append(make('h2', {}, 'All clips ', count), make('button', { icon: 'media', onclick: () => { picking = true; fill(); } }, 'Create montage'), search('Search clips', v => { view.wanted = v; fill(); }), filters,
  choose('Order', [['new', 'Newest'], ['old', 'Oldest'], ['big', 'Largest']], view.sort, v => { view.sort = v; fill(); }),
  segments('Layout', [['0', 'Grid', 'grid'], ['1', 'List', 'list']], view.rows ? '1' : '0', v => { view.rows = v === '1'; localStorage.rows = v; fill(); }));

const known = new Map();
const lengths = new IntersectionObserver(all => {
  for (const { isIntersecting, target } of all) {
    if (!isIntersecting) continue;
    lengths.unobserve(target);
    details(target.dataset.id).then(d => {
      if (!d.seconds) return;
      target.querySelector('time').textContent = clock(d.seconds);
      const e = library.clips.find(c => c.id === target.dataset.id)?.edit;
      if ((e?.from || e?.to)) target.querySelector('.badge').replaceChildren(icon('cut'), clock((e.to || d.seconds) - (e.from || 0))); });
  }
}, { rootMargin: '300px' });
export function details(id) {
  // Windows needs a moment before it knows a new clip, so nothing is kept of an empty answer.
  if (!known.has(id)) known.set(id, invoke('clip_details', { id }).catch(() => ({})).then(d => { if (!d.seconds) known.delete(id); return d; }));
  return known.get(id);
}
/// The file is a new one, even when it has the name of one that was deleted.
export const renew = id => known.delete(id);

let edits = 0, saving = Promise.resolve();
/// Ends when all notes are saved
export const saved = () => saving;
export const edit = (c, what) => { edits++; return saving = invoke('edit_clip', { id: c.id, what }).then(() => { Object.assign(c, what, what.shared && { shared: [...c.shared || [], { site: what.shared, time: Date.now() }] }); Object.assign(c, read(c)); }).catch(fail('Not saved')).finally(() => { edits++; }); };
/// Whether the file of a clip is gone. Then the list knows it as well.
export async function lost(c) {
  await load(true).catch(() => {});
  return !library.clips.some(x => x.id === c.id);
}
export async function discard(c) {
  if (!await question({ title: `Delete ${c.label}?`, detail: `The clip goes to the recycle bin${c.gg ? ', and SteelSeries Moments loses it too' : ''}.`, action: 'Delete clip', bad: true })) return false;
  try { await invoke('delete_clip', { id: c.id }); } catch (e) {
    if (!await lost(c)) { fail('Not deleted')(e); return false; }
    toast('This clip was gone already', 'Its file was deleted or moved.');
    return true;
  }
  library.clips = library.clips.filter(x => x !== c);
  toast('Clip deleted', 'You can still get it back from the recycle bin.');
  fill();
  return true;
}
export const retitle = async c => { const title = await question({ title: 'Title of the clip', value: c.label, action: 'Save title' }); if (title) { await edit(c, { title }); fill(); } };
export const reveal = c => invoke('reveal_clip', { id: c.id }).catch(fail('Folder not opened'));
export function star(c) {
  const b = square('star', '', async () => { await edit(c, { starred: !c.starred }); paint(); }, 'square plain star');
  const paint = () => { b.ariaPressed = !!c.starred; b.ariaLabel = b.title = c.starred ? 'Remove the star' : 'Give it a star'; };
  paint();
  return b;
}

// Choosing several

let picking = false;
const picked = new Set();
function pick(c, box) {
  picked.has(c.id) ? picked.delete(c.id) : picked.add(c.id);
  box.classList.toggle('picked', picked.has(c.id));
  tools();
}
/// The bar with what can be done with all chosen clips
function tools() {
  for (const id of picked) if (!library.clips.some(c => c.id === id)) picked.delete(id);
  const all = library.clips.filter(c => picked.has(c.id)), n = all.length;
  choosing.hidden = !picking && !n;
  grid.classList.toggle('picking', !choosing.hidden);
  if (choosing.hidden) return;
  const stop = () => { picking = false; picked.clear(); fill(); };
  const join = make('button', { className: 'main', icon: 'media', disabled: n < 2 || n > 50, title: n > 50 ? 'Not more than 50 clips' : '', onclick: async () => { const made = await montage(all); if (made) { stop(); play(made); } } }, 'Create montage');
  choosing.replaceChildren(text('', n ? `${n} ${n === 1 ? 'clip' : 'clips'} selected, ${megabytes(all.reduce((s, c) => s + c.size, 0))}` : 'Select 2 or more clips to create a montage.'),
    make('button', { textContent: 'Select all', onclick: () => { for (const c of found()) picked.add(c.id); fill(); } }),
    make('button', { icon: 'star', disabled: !n, onclick: async () => { const starred = !all.every(c => c.starred); for (const c of all) await edit(c, { starred }); fill(); } }, 'Star'),
    make('button', { icon: 'bin', disabled: !n, onclick: async () => {
      if (!await question({ title: `Delete ${n} ${n === 1 ? 'clip' : 'clips'}?`, detail: `They go to the recycle bin${all.some(c => c.gg) ? ', and SteelSeries Moments loses its own too' : ''}.`, action: 'Delete', bad: true })) return;
      let gone = 0;
      for (const c of all) try { await invoke('delete_clip', { id: c.id }); gone++; library.clips = library.clips.filter(x => x !== c); picked.delete(c.id); } catch (e) { if (await lost(c)) gone++; else fail(`${c.label} not deleted`)(e); }
      if (gone) toast(`${gone} ${gone === 1 ? 'clip' : 'clips'} deleted`, 'You can still get them back from the recycle bin.');
      stop();
    } }, 'Delete'), join, square('close', 'Stop selecting', stop));
}

/// Puts the focus on a button of a clip, as a rule on the one that opens it.
export const reach = (id, n = 0, how) => grid.querySelector(`[data-id="${id}"]`)?.querySelectorAll('button')[n]?.focus(how);

export function fill() {
  // The last clip of a game or with a tag may be gone, and then the filter could not be seen in its list.
  if (loaded && view.game && !library.clips.some(c => c.game === view.game)) view.game = '';
  if (loaded && view.tag && !library.clips.some(c => c.tags?.includes(view.tag))) view.tag = '';
  const now = document.activeElement, was = grid.contains(now) && now.closest('.clip'), at = was && [was.dataset.id, [...was.querySelectorAll('button')].indexOf(now)];
  const all = found();
  count.textContent = all.length;
  filters.ariaPressed = !!(view.game || view.source || view.starred || view.tag || view.state);
  grid.className = `clips${view.rows ? ' rows' : ''}`;
  const short = new Intl.DateTimeFormat('en', { day: 'numeric', month: 'long' });
  const full = new Intl.DateTimeFormat('en', { day: 'numeric', month: 'long', year: 'numeric' });
  let last;
  grid.replaceChildren(...all.map(c => {
    const group = view.sort === 'big' ? '' : `${day(c.date, short, full)}, ${c.game}`, first = group !== last;
    last = group;
    const img = make('img', { crossOrigin: 'anonymous', loading: 'lazy', decoding: 'async', alt: '', src: address('thumb', c.id) });
    // Windows needs a moment before it has a picture of a new clip.
    img.onerror = () => { img.classList.add('none'); if (img.src.endsWith('?')) return invoke('clip_tracks', { id: c.id }).catch(() => img.after(make('span', { className: 'broken', icon: 'alert' }, 'Cannot be read'))); setTimeout(() => { img.src += '?'; }, 1500); };
    img.onload = () => img.classList.remove('none');
    const more = square('more', `More for ${c.label}`, () => menu(more, [['Share to...', 'share', () => details(c.id).then(d => share(c, d.seconds)).then(fill)], ['Export', 'bring', () => details(c.id).then(d => exportClip(c, d.seconds))], ['Open', 'play', () => invoke('open_clip', { id: c.id }).catch(fail('Not opened'))], ['Rename', 'rename', () => retitle(c)], ['Open file location', 'folder', () => reveal(c)], null, ['Delete', 'bin', () => discard(c), { bad: true }]]));
    const box = make('article', { className: 'clip', data: { id: c.id } }, make('div', { className: 'day cut', textContent: first ? group : '' }), make('div', { className: 'shot' }, img, make('span', { className: 'badge' }), make('time')),
      make('button', { className: 'open', ariaLabel: `Open ${c.label}`, draggable: true, onclick: () => picking || picked.size ? pick(c, box) : play(c), ondragstart: grabClip(c) }), make('button', { className: 'tick', icon: 'check', ariaLabel: `Select ${c.label}`, title: 'Select', onclick: () => pick(c, box) }),
      make('div', { className: 'info' }, make('div', {}, make('strong', { className: 'cut', textContent: c.label }), text('dim cut', `${ago(c.date)}, ${megabytes(c.size)}${c.shared?.length ? `, shared on ${siteName(c.shared.at(-1).site)}` : ''}`)), make('div', { className: 'side' }, star(c), square('share', `Share ${c.label}`, () => details(c.id).then(d => share(c, d.seconds)).then(fill)), more)));
    box.classList.toggle('picked', picked.has(c.id));
    lengths.observe(box);
    return box;
  }));
  if (!all.length && loaded) grid.append(library.clips.length ? empty('search', 'No clip fits', 'Change the search or the filter.') : empty('moments', 'No clips yet', `Play a game and press ${state.config?.capture.save_hotkey || 'the save key'}. The last ${state.config?.capture.clip_seconds || 60} seconds are kept.`));
  tools();
  if (at) reach(...at, { preventScroll: true });
}

onRefresh(bar);

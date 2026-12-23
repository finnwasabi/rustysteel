// Clips: what is being recorded, the library, and the player.
import { icon } from './icons.js';
import { rules } from './auto.js';
import { $, ask, change, choose, empty, fail, hotkey, invoke, keycaps, make, menu, onRefresh, popover, question, search, segments, slider, square, state, text, toast, toggle } from './ui.js';

let library = { clips: [], folder: '', free: 0, total: 0 }, loaded = false;
const view = { wanted: '', game: '', starred: false, source: '', sort: 'new', rows: localStorage.rows === '1' };
const address = (kind, id) => `http://clip.localhost/${kind}/${id}`;

export async function show() {
  if ($('moments').hidden) return;
  try { library = await invoke('clips'); } catch (e) { return fail('Clips not loaded')(e); }
  loaded = true;
  for (const c of library.clips) Object.assign(c, read(c));
  bar();
  fill();
}

/// Game and time from names like `VALORANT__2026-12-18__00-34-54` and `VALORANT 2026-12-18 00-34-54`
function read(c) {
  const m = c.name.match(/^(.+?)(?:__| )(\d{4})-(\d\d)-(\d\d)(?:__| )(\d\d)-(\d\d)-(\d\d)/);
  const date = m ? new Date(m[2], m[3] - 1, m[4], m[5], m[6], m[7]) : new Date(c.time);
  const game = !m ? 'Other' : /^desktopcapture$/i.test(m[1]) ? 'Desktop' : m[1].replace(/[-_]+/g, ' ');
  return { date, game, label: c.title || `${game}, ${date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}` };
}
const megabytes = b => b < 1e9 ? `${Math.round(b / 1e6)} MB` : `${(b / 1e9).toFixed(1)} GB`;
const clock = s => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
function ago(date) {
  const s = (Date.now() - date) / 1000, f = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
  for (const [unit, n] of [['year', 31536000], ['month', 2592000], ['week', 604800], ['day', 86400], ['hour', 3600], ['minute', 60]]) if (s >= n) return f.format(-Math.floor(s / n), unit);
  return 'just now';
}
const day = d => {
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 864e5);
  return days === 0 ? 'Today' : days === 1 ? 'Yesterday' : d.toLocaleDateString('en', { day: 'numeric', month: 'long', year: d.getFullYear() === new Date().getFullYear() ? undefined : 'numeric' });
};

$('moments').append(make('div', { className: 'capture' }), make('div', { className: 'lib' }), make('div', { className: 'clips' }));
const [top, head, grid] = $('moments').children;

// What is being recorded

let shown;
function bar() {
  if (!state.config) return;
  const c = state.config.capture, game = state.status.game, now = JSON.stringify([c, game, state.status.capture_pid]);
  if (now === shown) return;
  shown = now;
  const facts = make('button', { className: 'facts', ariaLabel: 'Clip settings', onclick: () => clipSettings(facts) }, ...[clock(c.clip_seconds), `${c.height}p`, `${c.fps} fps`, `${c.bitrate_kbps / 1000} Mbit/s`].map(t => text('', t)));
  const keys = make('button', { icon: 'clip', ariaLabel: `Key that saves a clip: ${c.save_hotkey || 'none'}`, onclick: () => popover(keys, 'wide', make('h2', { textContent: 'Save a clip' }),
    make('label', { className: 'stack' }, text('dim', 'Key'), hotkey('Key that saves a clip', () => state.config.capture.save_hotkey, (c, v) => { c.capture.save_hotkey = v; })), make('p', { className: 'dim', textContent: 'Click the field, then press the keys.' })) }, keycaps(c.save_hotkey));
  const more = square('menu', 'Moments menu', () => menu(more, [
    ['Open the clip folder', 'folder', () => invoke('open_folder', { folder: library.folder }).catch(fail('Folder not opened'))],
    ['Moments settings', 'settings', () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings' } }))],
    null,
    [c.enabled ? 'Turn off recording' : 'Turn on recording', 'power', () => change(c => { c.capture.enabled = !c.capture.enabled; })]]), 'square');
  const auto = make('button', { ariaLabel: 'Auto-clipping rules', onclick: () => rules(auto) }, 'Auto-clipping', icon('down'));
  top.replaceChildren(make('div', {}, make('i', { className: game ? 'dot on' : 'dot' }), text('cut', !c.enabled ? 'Recording is off' : game ? `Recording ${game}` : c.desktop ? 'Starting' : 'Ready, waiting for a game'),
    make('button', { className: game ? 'main' : '', textContent: 'Save clip', disabled: !game, onclick: () => ask({ type: 'save_clip' }).catch(fail('Clip not saved')) })), make('div', { className: 'auto' }, auto, toggle('Auto-clipping', c.auto.enabled, v => change(c => { c.capture.auto.enabled = v; }))), facts, keys, more);
}

function clipSettings(anchor) {
  const c = () => state.config.capture;
  const size = make('b'), room = make('b'), disk = make('div', { className: 'disk' });
  const sum = () => {
    // The picture, and three sound tracks of 192 kbit/s
    const one = (c().bitrate_kbps + 576) * c().clip_seconds * 125, mine = library.clips.reduce((n, x) => n + x.size, 0);
    size.textContent = `About ${megabytes(one)}`;
    room.textContent = Math.floor(library.free / one).toLocaleString('en');
    disk.style.setProperty('--mine', `${mine / library.total * 100}%`);
    disk.style.setProperty('--used', `${(1 - library.free / library.total) * 100}%`);
  };
  const set = k => v => change(x => { x.capture[k] = Number(v); }).then(sum);
  const row = (label, control) => make('label', { className: 'stack' }, text('dim', label), control);
  // A value from the settings file stays in the list, even when it is not one of ours.
  const options = (all, now) => all.some(o => o[0] === now) ? all : [...all, [now, String(now)]].sort((a, b) => a[0] - b[0]);
  popover(anchor, 'wide', make('h2', { textContent: 'Clip settings' }),
    row('Length', choose('Length', options([[15, '15 seconds'], [30, '30 seconds'], [45, '45 seconds'], [60, '1 minute'], [120, '2 minutes'], [180, '3 minutes'], [300, '5 minutes']], c().clip_seconds), c().clip_seconds, set('clip_seconds'))),
    row('Quality', choose('Quality', options([[8000, 'Low, 8 Mbit/s'], [12000, 'Medium, 12 Mbit/s'], [20000, 'High, 20 Mbit/s'], [40000, 'Very high, 40 Mbit/s'], [80000, 'Best, 80 Mbit/s']], c().bitrate_kbps), c().bitrate_kbps, set('bitrate_kbps'))),
    row('Resolution', choose('Resolution', options([[720, '720p'], [1080, '1080p'], [1440, '1440p'], [2160, '2160p']], c().height), c().height, set('height'))),
    row('Frames per second', choose('Frames per second', options([[30, '30'], [60, '60'], [120, '120']], c().fps), c().fps, set('fps'))),
    make('div', { className: 'facts2' }, make('div', { className: 'fact' }, 'One clip', size), make('div', { className: 'fact' }, 'Clips that still fit', room), disk, make('div', { className: 'fact' }, `${megabytes(library.free)} free`, `${megabytes(library.total)} disk`)),
    library.total && library.free < 5e9 && make('p', { textContent: 'The disk is nearly full. Below 1 GB no clip is saved.' }),
    make('p', { className: 'dim', textContent: 'A change starts the recording anew, so do it before the match.' }));
  sum();
}

// Library

function found() {
  const v = view, all = library.clips.filter(c => (!v.game || c.game === v.game) && (!v.starred || c.starred) && (!v.source || (v.source === 'auto' ? c.auto : c.gg === (v.source === 'gg'))) && `${c.label} ${c.game} ${c.name}`.toLowerCase().includes(v.wanted));
  return all.sort({ new: (a, b) => b.date - a.date, old: (a, b) => a.date - b.date, big: (a, b) => b.size - a.size }[v.sort]);
}
const count = text('');
const filters = make('button', { icon: 'filter', onclick: () => popover(filters, 'wide', make('h2', { textContent: 'Filter' }),
  make('label', { className: 'stack' }, text('dim', 'Game'), choose('Game', [['', 'All games'], ...[...new Set(library.clips.map(c => c.game))].sort().map(g => [g, g])], view.game, v => { view.game = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', 'Recorded by'), choose('Recorded by', [['', 'Either'], ['own', 'RustySteel'], ['auto', 'Auto-clipping'], ['gg', 'SteelSeries Moments']], view.source, v => { view.source = v; fill(); })),
  make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: 'Only with a star' })), toggle('Only with a star', view.starred, v => { view.starred = v; fill(); }))) }, 'Filter');
head.append(make('h2', {}, 'All clips ', count), search('Search clips', v => { view.wanted = v; fill(); }), filters,
  choose('Order', [['new', 'Newest'], ['old', 'Oldest'], ['big', 'Largest']], view.sort, v => { view.sort = v; fill(); }),
  segments('Layout', [['0', 'Grid', 'grid'], ['1', 'List', 'list']], view.rows ? '1' : '0', v => { view.rows = v === '1'; localStorage.rows = v; fill(); }));

const known = new Map();
const lengths = new IntersectionObserver(all => {
  for (const { isIntersecting, target } of all) {
    if (!isIntersecting) continue;
    lengths.unobserve(target);
    details(target.dataset.id).then(d => { if (d.seconds) target.querySelector('time').textContent = clock(d.seconds); });
  }
}, { rootMargin: '300px' });
function details(id) {
  if (!known.has(id)) known.set(id, invoke('clip_details', { id }).catch(() => ({})));
  return known.get(id);
}

const edit = (c, what) => invoke('edit_clip', { id: c.id, ...what }).then(() => { Object.assign(c, what); Object.assign(c, read(c)); }).catch(fail('Not saved'));
async function discard(c) {
  if (!await question({ title: `Delete ${c.label}?`, detail: `The clip goes to the recycle bin${c.gg ? ', and SteelSeries Moments loses it too' : ''}.`, action: 'Delete clip', bad: true })) return false;
  try { await invoke('delete_clip', { id: c.id }); } catch (e) { fail('Not deleted')(e); return false; }
  library.clips = library.clips.filter(x => x !== c);
  toast('Clip deleted', 'You can still get it back from the recycle bin.');
  fill();
  return true;
}
const retitle = async c => { const title = await question({ title: 'Title of the clip', value: c.label, action: 'Save title' }); if (title) { await edit(c, { title }); fill(); } };
const reveal = c => invoke('reveal_clip', { id: c.id }).catch(fail('Folder not opened'));
function star(c) {
  const b = square('star', '', async () => { await edit(c, { starred: !c.starred }); paint(); }, 'square plain star');
  const paint = () => { b.ariaPressed = c.starred; b.ariaLabel = b.title = c.starred ? 'Remove the star' : 'Give it a star'; };
  paint();
  return b;
}

function fill() {
  const all = found();
  count.textContent = all.length;
  filters.ariaPressed = !!(view.game || view.source || view.starred);
  grid.className = `clips${view.rows ? ' rows' : ''}`;
  let last;
  grid.replaceChildren(...all.map(c => {
    const group = view.sort === 'big' ? '' : `${day(c.date)}, ${c.game}`, first = group !== last;
    last = group;
    const img = make('img', { loading: 'lazy', decoding: 'async', alt: '', src: address('thumb', c.id) });
    img.onerror = () => img.classList.add('none');
    const more = square('more', `More for ${c.label}`, () => menu(more, [['Rename', 'rename', () => retitle(c)], ['Show in folder', 'folder', () => reveal(c)], null, ['Delete', 'bin', () => discard(c), { bad: true }]]));
    const box = make('article', { className: 'clip', data: { id: c.id } }, make('div', { className: 'day cut', textContent: first ? group : '' }), make('div', { className: 'shot' }, img, make('time')),
      make('button', { className: 'open', ariaLabel: `Play ${c.label}`, onclick: () => play(c) }),
      make('div', { className: 'info' }, make('div', {}, make('strong', { className: 'cut', textContent: c.label }), text('dim', `${ago(c.date)}, ${megabytes(c.size)}`)), make('div', { className: 'side' }, star(c), more)));
    lengths.observe(box);
    return box;
  }));
  if (!all.length && loaded) grid.append(library.clips.length ? empty('search', 'No clip fits', 'Change the search or the filter.') : empty('moments', 'No clips yet', `Play a game and press ${state.config?.capture.save_hotkey || 'the save key'}. The last ${state.config?.capture.clip_seconds || 60} seconds are kept.`));
}

// Player

function play(c) {
  document.getElementById('viewer')?.remove();
  const all = found(), at = all.indexOf(c), step = n => all[at + n] && play(all[at + n]);
  const video = make('video', { src: address('video', c.id), autoplay: true, volume: Number(localStorage.volume ?? 1), muted: localStorage.muted === '1' });
  let fps = 60;
  const close = () => { video.pause(); video.removeAttribute('src'); video.load(); box.remove(); fill(); };
  const seek = make('input', { type: 'range', min: 0, max: 1, step: 0.001, value: 0, ariaLabel: 'Position' });
  const time = make('output'), whole = text('dim');
  const facts = make('dl');
  const jump = s => { video.currentTime = Math.max(0, Math.min(video.duration || 0, s)); };
  const frame = n => { video.pause(); jump(video.currentTime + n / fps); };
  const go = square('pause', 'Pause', () => video.paused ? video.play() : video.pause(), 'play main');
  const mute = square('sound', 'Mute', () => { video.muted = !video.muted; });
  const loud = slider({ least: 0, most: 1, step: 0.02, value: video.volume, label: 'Volume of the player', oninput: v => { video.volume = v; video.muted = false; } });
  const paint = () => {
    const part = video.duration ? video.currentTime / video.duration : 0;
    if (!seek.matches(':active')) seek.value = part;
    seek.style.setProperty('--v', seek.value);
    time.textContent = clock(video.currentTime);
    whole.textContent = ` / ${clock(video.duration || 0)}`;
  };
  seek.oninput = () => { jump(seek.value * video.duration); paint(); };
  video.ontimeupdate = video.onloadedmetadata = paint;
  // The usual event comes four times a second, which looks lame on a short clip.
  const smooth = () => { if (!box.isConnected) return; if (!video.paused) paint(); requestAnimationFrame(smooth); };
  const swap = (b, name, label) => { b.replaceChildren(icon(name)); b.ariaLabel = b.title = label; };
  video.onplay = video.onpause = () => swap(go, video.paused ? 'play' : 'pause', video.paused ? 'Play' : 'Pause');
  video.onvolumechange = () => { swap(mute, video.muted ? 'muted' : 'sound', video.muted ? 'Unmute' : 'Mute'); loud.set(video.muted ? 0 : video.volume); localStorage.volume = video.volume; localStorage.muted = video.muted ? '1' : '0'; };
  video.onclick = () => go.click();
  video.onerror = () => video.src && toast('This clip cannot be played', video.error?.message, true);
  const title = make('input', { type: 'text', value: c.label, ariaLabel: 'Title', maxLength: 80 });
  title.onchange = () => edit(c, { title: title.value.trim() }).then(() => { title.value = c.label; });
  const screen = make('div', { className: 'screen' }, video);
  const nav = (name, label, n) => { const b = square(name, label, () => step(n)); b.disabled = !all[at + n]; return b; };
  const box = make('div', { id: 'viewer', role: 'dialog', ariaLabel: c.label, tabIndex: -1 },
    make('header', {}, nav('previous', 'Previous clip', -1), nav('next', 'Next clip', 1), text('', c.date.toLocaleString('en', { dateStyle: 'medium', timeStyle: 'short' })), text('', megabytes(c.size)), text('path cut dim', c.path), square('close', 'Close', close)),
    screen,
    make('aside', {}, make('label', {}, text('dim', 'Title'), title), facts, make('div', { className: 'keep' }, star(c), text('dim', 'Star the ones worth keeping')),
      make('div', { className: 'buttons' }, make('button', { icon: 'folder', onclick: () => reveal(c) }, 'Show in folder'), make('button', { icon: 'bin', onclick: async () => { if (await discard(c)) { close(); if (all[at + 1]) play(all[at + 1]); } } }, 'Delete clip'))),
    make('div', { className: 'controls' }, seek, make('div', { className: 'number' }, time, whole),
      make('div', {}, square('back', 'To the start', () => jump(0)), square('previous', 'One frame back', () => frame(-1)), go, square('next', 'One frame on', () => frame(1)), square('forward', 'To the end', () => jump(video.duration))),
      make('div', { className: 'right' }, mute, loud, square('full', 'Full screen', () => document.fullscreenElement ? document.exitFullscreen() : screen.requestFullscreen()))));
  box.onkeydown = e => {
    if (e.target.matches('input[type=text]') || (e.key === ' ' && e.target.matches('button'))) return;
    const act = { ' ': () => go.click(), ArrowLeft: () => jump(video.currentTime - 5), ArrowRight: () => jump(video.currentTime + 5), ',': () => frame(-1), '.': () => frame(1), Escape: close, m: () => mute.click(), f: () => screen.requestFullscreen(), PageUp: () => step(-1), PageDown: () => step(1) }[e.key];
    if (act) { e.preventDefault(); act(); }
  };
  document.querySelector('main').append(box);
  smooth();
  box.focus();
  details(c.id).then(d => {
    if (d.fps) fps = d.fps;
    facts.replaceChildren(...[['Game', c.game], ['Length', d.seconds && clock(d.seconds)], ['Picture', d.height && `${d.height}p`], ['Frames', d.fps && `${Math.round(d.fps)} per second`], ['From', c.gg ? 'SteelSeries Moments' : c.auto ? 'Auto-clipping' : 'RustySteel']].filter(f => f[1]).flatMap(([k, v]) => [make('dt', { className: 'dim', textContent: k }), make('dd', { textContent: v })]));
  });
}

onRefresh(bar);

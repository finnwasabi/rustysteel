// The soundboard: a click or a key plays a sound into the microphone and to the user.
import { $, ask, change, dialog, empty, fail, hotkey, invoke, keycaps, latest, make, menu, once, onRefresh, owner, popover, redraw, slider, square, state, text, toast, toggle, unseen } from './ui.js';

const page = $('board'), percent = v => `${Math.round(v * 100)}%`;
const board = () => state.config.board, sound = id => board().sounds.find(n => n.id === id);
const seconds = s => { const r = Math.round(s); return s < 9.95 ? `${s.toFixed(1)} s` : r < 60 ? `${r} s` : `${Math.floor(r / 60)}:${String(r % 60).padStart(2, '0')}`; };
const edit = (id, what) => change(c => { const n = c.board.sounds.find(n => n.id === id); if (n) what(n); });

let filled, pads = new Map(), playing = [], used, pad;

invoke('has_soundpad').then(yes => { pad = yes; filled = undefined; if (state.config && !page.hidden) draw(); }).catch(() => {});

export function show() { filled = undefined; draw(); look(); }
onRefresh(draw);

async function bring(what, words = 'Sounds not added') {
  let r;
  try { r = await what(); } catch (e) { return fail(words)(e); }
  if (!r) return;
  const fresh = [];
  // A key that something else has stays there. The sound is worth more.
  const saved = await change(c => {
    fresh.length = 0;
    for (const n of r.sounds) if (!c.board.sounds.some(o => o.id === n.id)) { c.board.sounds.push({ ...n, key: owner(c, n.key) ? '' : n.key }); fresh.push(n); }
  });
  if (saved === false) return;
  const twice = r.sounds.length - fresh.length;
  if (r.failed.length) toast(`${r.failed.length === 1 ? r.failed[0][0] : `${r.failed.length} files`} not added`, r.failed.length === 1 ? r.failed[0][1] : r.failed.map(f => f[0]).join(', '), true);
  if (fresh.length || twice) toast(fresh.length ? `${fresh.length} ${fresh.length === 1 ? 'sound' : 'sounds'} added` : 'Nothing new', twice ? `${twice} ${twice === 1 ? 'was' : 'were'} here already.` : 'Your files stay where they are. The soundboard has copies.');
}
const pick = once(() => bring(() => invoke('pick_sounds')));
const copy = () => bring(() => invoke('from_soundpad'), 'Soundpad not copied');

async function drop(files) {
  const all = { sounds: [], failed: [] };
  for (const f of files) try {
    if (f.size > 200e6) throw 'It is larger than 200 MB.';
    const r = await invoke('drop_sound', new Uint8Array(await f.arrayBuffer()), { headers: { name: encodeURIComponent(f.name) } });
    all.sounds.push(...r.sounds);
    all.failed.push(...r.failed);
  } catch (e) { all.failed.push([f.name, String(e)]); }
  await bring(() => all);
}
// The rest of the window takes no files, see share.js. This page does, while no dialog lies above it.
const ours = e => !page.hidden && e.dataTransfer.types.includes('Files') && !document.querySelector('dialog[open]');
addEventListener('dragover', e => { if (!ours(e)) return; e.preventDefault(); e.stopImmediatePropagation(); e.dataTransfer.dropEffect = 'copy'; page.classList.add('over'); }, true);
addEventListener('dragleave', e => { if (!e.relatedTarget) page.classList.remove('over'); });
addEventListener('drop', e => { page.classList.remove('over'); if (!ours(e)) return; e.preventDefault(); e.stopImmediatePropagation(); drop([...e.dataTransfer.files]); }, true);

const play = (id, quiet = false) => ask({ type: 'play_sound', id, quiet }).then(look, fail('Sound not played'));

function options(anchor, id) {
  const n = sound(id);
  const name = make('input', { type: 'text', value: n.name, ariaLabel: 'Name', maxLength: 60 });
  name.onchange = () => { const v = name.value.trim(); if (v) edit(id, n => { n.name = v; }); else name.value = sound(id).name; };
  const volume = slider({ least: 0, most: 2, step: 0.01, value: n.volume, zero: 1, label: 'Volume', write: percent, oninput: latest(v => edit(id, n => { n.volume = v; })) });
  const pop = popover(anchor, 'wide noise', make('label', { className: 'stack' }, text('dim', 'Name'), name),
    make('div', { className: 'stack' }, text('dim', 'Volume'), make('label', { className: 'slide' }, volume, volume.out)),
    make('label', { className: 'stack' }, text('dim', 'Key, works in every program'), hotkey('Key', () => sound(id)?.key || '', (c, v) => { const n = c.board.sounds.find(n => n.id === id); if (n) n.key = v; })),
    make('div', { className: 'buttons' }, make('button', { icon: 'sound', title: 'Nobody else hears it', onclick: () => play(id, true) }, 'Only for you'),
      make('button', { icon: 'bin', className: 'bad', onclick: () => { pop.hidePopover(); remove(id); } }, 'Remove')));
  // Nothing was drawn while it was open. It fades out first, and hangs on its button until then.
  pop?.addEventListener('toggle', e => { if (e.newState === 'closed') setTimeout(draw, 200); });
}
async function remove(id) {
  const at = board().sounds.findIndex(n => n.id === id), n = board().sounds[at];
  if (playing.some(p => p[0] === id)) await play(id);
  if (await change(c => { c.board.sounds = c.board.sounds.filter(n => n.id !== id); }) === false) return;
  toast(`${n.name} removed`, '', false, ['Undo', () => change(c => { if (!c.board.sounds.some(o => o.id === id)) c.board.sounds.splice(at, 0, { ...n, key: owner(c, n.key) ? '' : n.key }); })]);
}
const move = (id, to) => change(c => {
  const s = c.board.sounds, from = s.findIndex(n => n.id === id);
  if (from >= 0 && to >= 0 && to < s.length) s.splice(to, 0, ...s.splice(from, 1));
});

let held;
function tile(n, i) {
  const hit = make('button', { className: 'hit', title: `${n.name}\nDrag it to another place. Ctrl and the arrow keys move it too.`, draggable: true, onclick: () => play(n.id) },
    text('name', n.name), make('span', { className: 'foot' }, text('dim number', seconds(n.seconds)), n.key && keycaps(n.key)));
  const more = square('more', `Settings of ${n.name}`, () => options(more, n.id));
  const box = make('li', { className: 'noise' }, hit, more);
  box.oncontextmenu = e => { e.preventDefault(); options(more, n.id); };
  hit.ondragstart = e => { held = n.id; e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', ''); };
  hit.ondragend = () => { held = undefined; };
  box.ondragover = e => { if (held && held !== n.id) { e.preventDefault(); box.classList.add('here'); } };
  box.ondragleave = e => box.contains(e.relatedTarget) || box.classList.remove('here');
  box.ondrop = e => { box.classList.remove('here'); if (!held) return; e.preventDefault(); move(held, i); held = undefined; };
  hit.onkeydown = e => {
    const by = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
    if (!by) return;
    e.preventDefault();
    if (e.ctrlKey) move(n.id, i + by);
    else [...pads.values()][i + by]?.querySelector('.hit').focus();
  };
  return box;
}

let mic, own;
function level(label, detail, name, key) {
  const s = slider({ least: 0, most: 1, step: 0.01, value: board()[key], label, write: percent, oninput: v => send(v) });
  const send = latest(v => change(c => { c.board[key] = v; }));
  return [s, make('label', { className: 'side', data: { channel: name === 'mic' ? 'mic' : 'none' } }, make('span', { icon: name }, make('span', {}, make('strong', { textContent: label }), detail)), make('span', { className: 'slide' }, s, s.out))];
}

function setup() {
  const flip = (label, detail, key) => make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: label }), make('p', { className: 'dim', textContent: detail })), toggle(label, board()[key], v => change(c => { c.board[key] = v; })));
  return dialog('board', close => [make('h2', { textContent: 'Soundboard settings' }), make('div', { className: 'rows' },
    flip('Same loudness', 'Quiet files come up and loud ones go down.', 'even'),
    flip('Play over each other', 'Otherwise a new sound ends the last one.', 'overlap'),
    make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: 'Key that stops all sounds' }), make('p', { className: 'dim', textContent: 'Pressing the key of a sound again stops only that one.' })), hotkey('Key that stops all sounds', () => board().stop_key, (c, v) => { c.board.stop_key = v; }))),
  make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: 'Done', onclick: () => close() }))]);
}

const news = text('news dim'), halt = make('button', { icon: 'stop', onclick: () => ask({ type: 'stop_sounds' }).then(look, fail('Sounds not stopped')) }, 'Stop');
function draw() {
  if (page.hidden || !state.config) return; // comes again with the settings
  const now = JSON.stringify([board().sounds, pad]);
  for (const [s, key] of [[mic, 'mic'], [own, 'own']]) if (s && Date.now() - (s.held || 0) > 600 && s.valueAsNumber !== board()[key]) s.set(board()[key]);
  // A sound that is being dragged, or a popup with its settings, must not lose its place.
  if (now === filled || held || page.querySelector('[aria-expanded=true]') || document.querySelector('.pop.noise')) return;
  filled = now;
  const focus = document.activeElement, was = [...pads].find(p => p[1].contains(focus)), at = was && [...was[1].children].indexOf(focus);
  const all = board().sounds, extra = square('menu', 'Soundboard menu', () => menu(extra, [pad && ['Copy from Soundpad', 'copy', copy], ['Settings', 'settings', setup]].filter(Boolean)));
  const head = make('div', { className: 'head' }, make('h1', { textContent: 'Soundboard' }), news, all.length > 0 && halt, make('button', { icon: 'plus', className: 'main', onclick: pick }, 'Add sounds'), extra);
  if (!all.length) {
    pads.clear();
    return redraw(page, head, empty('board', 'Put your sounds here', 'Drop files on this page, or choose them. A click or a key then plays them into your microphone, and your friends hear them.',
      make('button', { icon: 'folder', className: 'main', onclick: pick }, 'Choose files'), pad && make('button', { icon: 'copy', onclick: copy }, 'Copy from Soundpad')));
  }
  let a, b;
  [mic, a] = level('For others', 'through your microphone', 'mic', 'mic');
  [own, b] = level('For you', 'on your output device', 'sound', 'own');
  pads = new Map(all.map((n, i) => [n.id, tile(n, i)]));
  redraw(page, head, make('div', { className: 'sides' }, a, b), make('ul', { className: 'noises' }, ...pads.values()));
  // By place, because the name may be another one by now
  if (was) pads.get(was[0])?.children[at]?.focus({ preventScroll: true });
  paint();
}

function paint() {
  const now = new Map(playing);
  for (const [id, box] of pads) {
    box.classList.toggle('on', now.has(id));
    box.style.setProperty('--at', now.get(id) ?? 0);
  }
  halt.disabled = !playing.length;
  news.textContent = !state.status?.sound ? 'Switch the sound on in Sonar, so that others hear this' : used ? 'Your microphone is in use, others hear this' : 'No program records your microphone now, so only you hear this';
}
let timer;
/// Follows what plays: often while something does, and now and then for the keys.
async function look() {
  clearTimeout(timer);
  if (page.hidden) return;
  if (!unseen()) try { ({ playing, used } = await ask({ type: 'board' })); paint(); } catch { /* the page says so already */ }
  clearTimeout(timer);
  timer = setTimeout(look, playing.length ? 50 : 500);
}

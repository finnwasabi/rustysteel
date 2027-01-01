import { count as trCount, t as tr } from './i18n.js';
// The soundboard: a click or a key plays a sound into the microphone and to the user.
import { $, ask, change, dialog, empty, fail, hotkey, invoke, keycaps, latest, make, menu, once, onRefresh, owner, popover, redraw, slider, square, state, text, toast, toggle, unseen } from './ui.js';

const page = $('board'), percent = v => `${Math.round(v * 100)}%`;
const board = () => state.config.board, sound = id => board().sounds.find(n => n.id === id);
const seconds = s => { const r = Math.round(s); return s < 9.95 ? `${s.toFixed(1)} s` : r < 60 ? `${r} s` : `${Math.floor(r / 60)}:${String(r % 60).padStart(2, '0')}`; };
const edit = (id, what) => change(c => { const n = c.board.sounds.find(n => n.id === id); if (n) what(n); });

let filled, pads = new Map(), playing = [], used, stoppable = false;

export function show() {
  filled = undefined;
  playing = [];
  used = undefined;
  draw();
  look();
}

async function bring(what) {
  let r;
  try { r = await what(); } catch (e) { return fail(tr("board.sounds_not_added", "Sounds not added"))(e); }
  if (!r) return;
  const fresh = [];
  // A key that something else has stays there. The sound is worth more.
  const saved = await change(c => {
    fresh.length = 0;
    for (const n of r.sounds) if (!c.board.sounds.some(o => o.id === n.id)) { c.board.sounds.push({ ...n, key: owner(c, n.key) ? '' : n.key }); fresh.push(n); }
  });
  if (saved === false) return;
  const twice = r.sounds.length - fresh.length;
  if (r.failed.length) toast(tr("board.value_not_added", "{files} not added", { files: r.failed.length === 1 ? r.failed[0][0] : tr("board.value_files", "{n} files", { n: r.failed.length }) }), r.failed.length === 1 ? r.failed[0][1] : r.failed.map(f => f[0]).join(', '), true);
  if (fresh.length || twice) toast(fresh.length ? trCount("board.value_value_added", fresh.length === 1 ? "{n} sound added" : "{n} sounds added", fresh.length) : tr("board.nothing_new", "Nothing new"), twice ? trCount("board.value_value_here_already", twice === 1 ? "{n} was here already." : "{n} were here already.", twice) : tr("board.your_files_stay_where_they_are_the_soundboard_has_copies", "Your files stay where they are. The soundboard has copies."));
}
const pick = once(() => bring(() => invoke('pick_sounds')));

async function drop(files) {
  const all = { sounds: [], failed: [] };
  for (const f of files) try {
    if (f.size > 200e6) throw tr("board.it_is_larger_than_200_mb", "It is larger than 200 MB.");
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

let sending = [];
const removing = new Set();
const play = (id, quiet = false) => {
  if (removing.has(id)) return;
  const sent = ask({ type: 'play_sound', id, quiet });
  const item = { id };
  item.done = sent.finally(() => { sending = sending.filter(p => p !== item); }).then(() => {}, () => {});
  sending.push(item);
  return sent.then(() => { stoppable = true; if (!page.hidden) paint(); return look(); }, fail(tr("board.sound_not_played", "Sound not played")));
};

function options(anchor, id) {
  const n = sound(id);
  if (!n) return;
  const name = make('input', { type: 'text', value: n.name, ariaLabel: tr("board.name", "Name"), maxLength: 60 });
  name.onchange = () => { const v = name.value.trim(); if (v) edit(id, n => { n.name = v; }); else name.value = sound(id)?.name ?? ''; };
  const volume = slider({ least: 0, most: 2, step: 0.01, value: n.volume, zero: 1, label: tr("board.volume", "Volume"), write: percent, oninput: latest(v => edit(id, n => { n.volume = v; })) });
  const pop = popover(anchor, 'wide noise', make('label', { className: 'stack' }, text('dim', tr("board.name", "Name")), name),
    make('div', { className: 'stack' }, text('dim', tr("board.volume", "Volume")), make('label', { className: 'slide' }, volume, volume.out)),
    make('label', { className: 'stack' }, text('dim', tr("board.key_works_in_every_program", "Key, works in every program")), hotkey(tr("board.key", "Key"), () => sound(id)?.key || '', (c, v) => { const n = c.board.sounds.find(n => n.id === id); if (n) n.key = v; })),
    make('div', { className: 'buttons' }, make('button', { icon: 'sound', title: tr("board.nobody_else_hears_it", "Nobody else hears it"), onclick: () => play(id, true) }, tr("board.only_for_you", "Only for you")),
      make('button', { icon: 'bin', className: 'bad', onclick: () => { pop.hidePopover(); remove(id); } }, tr("board.remove", "Remove"))));
  // Nothing was drawn while it was open. It fades out first, and hangs on its button until then.
  pop?.addEventListener('toggle', e => { if (e.newState === 'closed') setTimeout(draw, 200); });
}
async function remove(id) {
  if (removing.has(id)) return;
  const at = board().sounds.findIndex(n => n.id === id), n = board().sounds[at];
  if (!n) return;
  removing.add(id);
  try {
    let pending;
    while ((pending = sending.filter(p => p.id === id)).length) await Promise.all(pending.map(p => p.done));
    await ask({ type: 'stop_sound', id }).then(look, e => { fail(tr("board.sounds_not_stopped", "Sounds not stopped"))(e); return look(); });
    if (await change(c => { c.board.sounds = c.board.sounds.filter(n => n.id !== id); }) === false) return;
    toast(tr("board.value_removed", "{name} removed", { name: n.name }), '', false, [tr("board.undo", "Undo"), () => change(c => { if (!c.board.sounds.some(o => o.id === id)) c.board.sounds.splice(at, 0, { ...n, key: owner(c, n.key) ? '' : n.key }); })]);
  } finally {
    removing.delete(id);
  }
}
const move = (id, to) => change(c => {
  const s = c.board.sounds, from = s.findIndex(n => n.id === id);
  if (from >= 0 && to >= 0 && to < s.length) s.splice(to, 0, ...s.splice(from, 1));
});

let held;
function tile(n, i) {
  const hit = make('button', { className: 'hit', title: tr("board.value_drag_it_to_another_place_ctrl_and_the_arrow_keys_move_it_to", "{name}\nDrag it to another place. Ctrl and the arrow keys move it too.", { name: n.name }), draggable: true, onclick: () => play(n.id) },
    text('name', n.name), make('span', { className: 'foot' }, text('dim number', seconds(n.seconds)), n.key && keycaps(n.key)));
  const more = square('more', tr("board.settings_of_value", "Settings of {name}", { name: n.name }), () => options(more, n.id));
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
  return dialog('board', close => [make('h2', { textContent: tr("board.soundboard_settings", "Soundboard settings") }), make('div', { className: 'rows' },
    flip(tr("board.same_loudness", "Same loudness"), tr("board.quiet_files_come_up_and_loud_ones_go_down", "Quiet files come up and loud ones go down."), 'even'),
    flip(tr("board.play_over_each_other", "Play over each other"), tr("board.otherwise_a_new_sound_ends_the_last_one", "Otherwise a new sound ends the last one."), 'overlap'),
    make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: tr("board.key_that_stops_all_sounds", "Key that stops all sounds") }), make('p', { className: 'dim', textContent: tr("board.pressing_the_key_of_a_sound_again_stops_only_that_one", "Pressing the key of a sound again stops only that one.") })), hotkey(tr("board.key_that_stops_all_sounds", "Key that stops all sounds"), () => board().stop_key, (c, v) => { c.board.stop_key = v; }))),
  make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: tr("board.done", "Done"), onclick: () => close() }))]);
}

const news = text('news dim'), halt = make('button', { icon: 'stop', onclick: () => ask({ type: 'stop_sounds' }).then(look, fail(tr("board.sounds_not_stopped", "Sounds not stopped"))) }, tr("board.stop", "Stop"));
function draw() {
  if (page.hidden || !state.config) return; // comes again with the settings
  const now = JSON.stringify(board().sounds);
  for (const [s, key] of [[mic, 'mic'], [own, 'own']]) if (s && Date.now() - (s.held || 0) > 600 && s.valueAsNumber !== board()[key]) s.set(board()[key]);
  // A sound that is being dragged, or a popup with its settings, must not lose its place.
  if (now === filled || held || page.querySelector('[aria-expanded=true]') || document.querySelector('.pop.noise')) return paint();
  filled = now;
  const focus = document.activeElement, was = [...pads].find(p => p[1].contains(focus)), at = was && [...was[1].children].indexOf(focus);
  const all = board().sounds, extra = square('menu', tr("board.soundboard_menu", "Soundboard menu"), () => menu(extra, [[tr("board.settings", "Settings"), 'settings', setup]]));
  const head = make('div', { className: 'head' }, make('h1', { textContent: tr("board.soundboard", "Soundboard") }), news, halt, make('button', { icon: 'plus', className: 'main', onclick: pick }, tr("board.add_sounds", "Add sounds")), extra);
  if (!all.length) {
    pads.clear();
    redraw(page, head, empty('board', tr("board.put_your_sounds_here", "Put your sounds here"), tr("board.drop_files_on_this_page_or_choose_them_a_click_or_a_key_then_plays_the", "Drop files on this page, or choose them. A click or a key then plays them into your microphone, and your friends hear them."),
      make('button', { icon: 'folder', className: 'main', onclick: pick }, tr("board.choose_files", "Choose files"))));
    return paint();
  }
  let a, b;
  [mic, a] = level(tr("board.for_others", "For others"), tr("board.through_your_microphone", "through your microphone"), 'mic', 'mic');
  [own, b] = level(tr("board.for_you", "For you"), tr("board.on_your_output_device", "on your output device"), 'sound', 'own');
  pads = new Map(all.map((n, i) => [n.id, tile(n, i)]));
  redraw(page, head, make('div', { className: 'sides' }, a, b), make('ul', { className: 'noises' }, ...pads.values()));
  // By place, because the name may be another one by now
  if (was) pads.get(was[0])?.children[at]?.focus({ preventScroll: true });
  paint();
}
onRefresh(draw);

function paint() {
  if (!state.config) return;
  const now = new Map(playing);
  for (const [id, box] of pads) {
    box.classList.toggle('on', now.has(id));
    box.style.setProperty('--at', now.get(id) ?? 0);
  }
  const canStop = stoppable || used === undefined;
  halt.disabled = !canStop;
  halt.hidden = !board().sounds.length && !stoppable;
  news.textContent = !state.status?.sound ? tr("board.switch_the_channels_on_in_audio_so_that_others_hear_this", "Switch the channels on in Audio, so that others hear this")
    : used === true ? tr("board.your_microphone_is_in_use_others_hear_this", "Your microphone is in use, others hear this")
    : used === false ? tr("board.microphone_was_idle_at_last_check_use_only_for_you_to_play_privately", "Microphone was idle at last check. Use Only for you to play privately")
    : used === null ? tr("board.could_not_check_microphone_status", "Could not check microphone status") : '';
}
let timer, run = 0;
/// Follows what plays: often while something does, and now and then for the keys.
async function look() {
  clearTimeout(timer);
  const mine = ++run;
  if (page.hidden || unseen()) return;
  try {
    const r = await ask({ type: 'board' });
    if (mine !== run || page.hidden || unseen()) return;
    ({ playing } = r);
    used = !!r.used;
    stoppable = playing.length > 0;
    paint();
  } catch {
    if (mine !== run || page.hidden || unseen()) return;
    playing = [];
    used = null;
    stoppable = true;
    paint();
  }
  if (mine !== run || page.hidden || unseen()) return;
  timer = setTimeout(look, playing.length ? 50 : 500);
}
function wake() {
  clearTimeout(timer);
  ++run;
  playing = [];
  used = undefined;
  if (page.hidden || unseen()) return;
  paint();
  look();
}
addEventListener('away', wake);
document.addEventListener('visibilitychange', wake);

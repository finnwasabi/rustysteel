import { count as trCount, currentLanguage, t as tr } from './i18n.js';
// Clips: what is being recorded, and the library. The editor is in `editor.js`.
import { masterRecordingEnabled, recordingActive } from './recording.js';
import { captureStatusButton, refreshCapturePicker, setRecordingEnabled } from './capture-controls.js';
import { icon } from './icons.js';
import { rules } from './auto.js';
import { play } from './editor.js';
import { exportClip, grabClip, isEdited, montage, share, siteName } from './share.js';
import { $, ask, change, choose, durable, empty, fail, hotkey, invoke, keycaps, make, menu, once, onRefresh, popover, question, redraw, search, segments, square, state, text, thrift, toast, toggle } from './ui.js';

export let library = { clips: [], folder: '', free: 0, total: 0, memory: 0 }, loaded = false;
const view = { wanted: '', game: '', starred: false, source: '', tag: '', state: '', sort: 'new', rows: localStorage.rows === '1' };
export const address = (kind, id) => `http://clip.localhost/${kind}/${id}`;

export async function show(section) {
  if ($('moments').hidden) return;
  try {
    await load();
    // Settings links to the existing quality editor; it does not duplicate its memory checks.
    if (section === 'quality' && !$('moments').hidden) top.querySelector('.facts')?.click();
  } catch (e) { fail(tr("moments.clips_not_loaded", "Clips not loaded"))(e); }
}
let listed, loadRun = 0, loadApplied = 0, activeLoad; // what the last look has found
/// `quiet` draws nothing anew when nothing has changed.
export async function load(quiet = false) {
  const mine = ++loadRun;
  const work = (async () => {
    let next, before, tries = 0;
    // A save or delete meanwhile, also while it waits, may be missing in the answer. Then it asks again, but not for ever.
    do {
      before = edits; next = await invoke('clips');
      // An overtaken load waits for the newest one so callers see the fresh list,
      // while a failed newer load does not throw away an older good answer.
      while (activeLoad && activeLoad !== work && loadApplied < mine) {
        const other = activeLoad;
        try { await other; } catch {}
        if (activeLoad === other) break;
      }
      if (loadApplied >= mine) {
        if (!quiet) fill();
        return;
      }
    } while (before !== edits && ++tries < 10);
    if (before !== edits) return;
    loadApplied = mine;
    const now = JSON.stringify([next.folder, next.clips]), same = now === listed;
    listed = now;
    // The same clip stays the same object, because an open editor or dialog holds on to it. Also one that left the list for a while.
    // Another file time is another recording: whoever holds the old object keeps the old recording, and nothing is done with it.
    const old = new Map(library.clips.map(c => [c.id, c]));
    for (const c of [$('viewer')?.clip, ...[...drafts.values()].map(d => d.c)]) if (c && !old.has(c.id)) old.set(c.id, c);
    const keep = new Set(next.clips.map(n => n.id));
    for (const id of known.keys()) if (!keep.has(id)) known.delete(id);
    const time = clipTime();
    next.clips = next.clips.map(n => {
      const c = old.get(n.id);
      if (c && c.time !== undefined && c.time !== n.time) { replaced.add(c); known.delete(n.id); }
      if (!c || replaced.has(c)) return Object.assign(n, read(n, time));
      for (const k in c) if (!(k in n)) delete c[k];
      return Object.assign(c, n, read(n, time));
    });
    look(next.clips);
    library = next;
    loaded = true;
    const v = $('viewer');
    if (v?.clip && refuse(v.clip)) v.close();
    bar();
    if (!quiet || !same) fill();
  })();
  activeLoad = work;
  try { await work; } finally { if (activeLoad === work) activeLoad = undefined; }
}
// Clips come and go in the Explorer, too. What is open keeps its place, and the next look comes with the next focus.
addEventListener('focus', () => { if (loaded && !$('moments').hidden && !document.querySelector('.pop:popover-open, dialog[open]')) load(true).catch(() => {}); });

// Pick up the system locale and time zone on each load.
const clipTime = () => new Intl.DateTimeFormat(currentLanguage(), { hour: '2-digit', minute: '2-digit' });
/// Game and time from names like `VALORANT__2026-12-18__00-34-54` and `VALORANT 2026-12-18 00-34-54`
function read(c, time = clipTime()) {
  const m = c.name.match(/^(.+?)(?:__| )(\d{4})-(\d\d)-(\d\d)(?:__| )(\d\d)-(\d\d)-(\d\d)/);
  const date = m ? new Date(m[2], m[3] - 1, m[4], m[5], m[6], m[7]) : new Date(c.time);
  const game = !m ? 'Other' : /^desktopcapture$/i.test(m[1]) ? 'Desktop' : m[1].replace(/[-_]+/g, ' ');
  return { date, game, label: c.title || `${game}, ${isNaN(date) ? date.toString() : time.format(date)}${c.trimmed ? tr("moments.trimmed", ", trimmed") : ''}` };
}
export const megabytes = b => b < 1e6 ? `${Math.max(1, Math.round(b / 1e3))} kB` : b < 1e9 ? `${Math.round(b / 1e6)} MB` : `${(b / 1e9).toFixed(1)} GB`;
/// Lengths are a little short of the full second at times.
export const clock = t => { const s = t + 0.01; return `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`; };
const midnights = (d, today = new Date().setHours(0, 0, 0, 0)) => Math.round((today - new Date(d).setHours(0, 0, 0, 0)) / 864e5);
const relative = new Intl.RelativeTimeFormat(currentLanguage(), { numeric: 'auto' });
export function ago(date, now = Date.now(), today = new Date().setHours(0, 0, 0, 0)) {
  // From a day on it goes by the calendar, so that it says the same as the heading above the clips.
  const past = (now - date) / 1000, s = past < 86400 ? past : midnights(date, today) * 86400;
  for (const [unit, n] of [['year', 31536000], ['month', 2592000], ['week', 604800], ['day', 86400], ['hour', 3600], ['minute', 60]]) if (s >= n) return relative.format(-Math.floor(s / n), unit);
  return tr("moments.just_now", "just now");
}
const day = (d, short, full, today, year) => {
  if (isNaN(d)) return d.toString();
  const days = midnights(d, today);
  return days === 0 ? tr("moments.today", "Today") : days === 1 ? tr("moments.yesterday", "Yesterday") : (d.getFullYear() === year ? short : full).format(d);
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
  refreshCapturePicker();
  const c = state.config.capture, manual = state.status.manual_desktop_capture || !!state.status.screen_recording, active = recordingActive(c, manual);
  const game = active && state.status.game, problem = active && state.status.capture_problem;
  const now = JSON.stringify([c, manual, game, state.status.capture_pid, problem, state.status.screen_recording]);
  // A popup beside one of these buttons would lose its place, so that waits until it is closed.
  if (now === shown || top.querySelector('[aria-expanded]')) return;
  shown = now;
  captureWarning.hidden = !problem;
  if (problem) redraw(captureWarning, make('p', { textContent: problem }),
    make('button', { textContent: tr("moments.open_logs", "Open logs"), onclick: () => invoke('open_logs').catch(fail(tr("moments.logs_not_opened", "Logs not opened"))) }));
  const facts = make('button', { className: 'facts', ariaLabel: tr("moments.clip_settings", "Clip settings"), onclick: () => clipSettings(facts) }, ...[clock(c.clip_seconds), `${c.height}p`, `${c.fps} fps`, `${c.bitrate_kbps / 1000} Mbit/s`].map(t => text('', t)));
  const keys = make('button', { icon: 'clip', ariaLabel: tr("moments.key_that_saves_a_clip_value", "Key that saves a clip: {key}", { key: c.save_hotkey || tr("moments.no_hotkey", "none") }), onclick: () => popover(keys, 'wide', make('h2', { textContent: tr("moments.save_a_clip", "Save a clip") }),
    make('label', { className: 'stack' }, text('dim', tr("moments.key", "Key")), hotkey(tr("moments.key_that_saves_a_clip", "Key that saves a clip"), () => state.config.capture.save_hotkey, (c, v) => { c.capture.save_hotkey = v; })), make('p', { className: 'dim', textContent: tr("moments.click_the_field_then_press_the_keys", "Click the field, then press the keys.") })) }, keycaps(c.save_hotkey));
  const more = square('menu', tr("moments.clips_menu", "Clips menu"), () => menu(more, [
    [tr("moments.open_the_clip_folder", "Open the clip folder"), 'folder', () => invoke('open_folder', { folder: library.folder }).catch(fail(tr("moments.folder_not_opened", "Folder not opened")))],
    [tr("moments.clip_settings", "Clip settings"), 'settings', () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'capture' } }))],
    null,
    [masterRecordingEnabled(c, manual) ? tr("moments.turn_off_recording", "Turn off recording") : tr("moments.turn_on_recording", "Turn on recording"), 'power', () => setRecordingEnabled(!masterRecordingEnabled(c, manual))]]), 'square');
  const auto = make('button', { ariaLabel: tr("moments.auto_clipping_rules", "Auto-clipping rules"), onclick: () => rules(auto) }, tr("moments.auto_clipping", "Auto-clipping"), icon('down'));
  redraw(top, make('div', { className: 'capture-control' }, captureStatusButton(),
    make('button', { className: game && !problem ? 'main' : '', textContent: tr("moments.save_clip", "Save clip"), disabled: !game || !!problem, onclick: () => ask({ type: 'save_clip' }).catch(fail(tr("moments.clip_not_saved", "Clip not saved"))) })), make('div', { className: 'auto' }, auto, toggle(tr("moments.auto_clipping", "Auto-clipping"), c.auto.enabled, v => change(c => { c.capture.auto.enabled = v; }))), facts, keys, more);
}

function clipSettings(anchor) {
  const c = () => state.config.capture;
  const size = make('b'), room = make('b'), memory = make('b'), disk = make('div', { className: 'disk' });
  const sum = () => {
    // The picture, and three sound tracks of 192 kbit/s
    const one = (c().bitrate_kbps + 576) * c().clip_seconds * 125, mine = library.clips.reduce((n, x) => n + x.size, 0);
    size.textContent = tr("moments.about_value", "About {size}", { size: megabytes(one) });
    room.textContent = Math.floor(library.free / one).toLocaleString(currentLanguage());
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
  popover(anchor, 'wide clip-settings', make('h2', { textContent: tr("moments.clip_settings", "Clip settings") }),
    row(tr("moments.length", "Length"), selects.clip_seconds = choose(tr("moments.length", "Length"), options([[15, tr("moments.15_seconds", "15 seconds")], [30, tr("moments.30_seconds", "30 seconds")], [45, tr("moments.45_seconds", "45 seconds")], [60, tr("moments.1_minute", "1 minute")], [120, tr("moments.2_minutes", "2 minutes")], [180, tr("moments.3_minutes", "3 minutes")], [300, tr("moments.5_minutes", "5 minutes")], [600, tr("moments.10_minutes", "10 minutes")], [900, tr("moments.15_minutes", "15 minutes")], [1200, tr("moments.20_minutes", "20 minutes")]], c().clip_seconds), c().clip_seconds, set('clip_seconds'))),
    row(tr("moments.quality", "Quality"), selects.bitrate_kbps = choose(tr("moments.quality", "Quality"), options([[tr("moments.low", "Low"), 8], [tr("moments.medium", "Medium"), 12], [tr("moments.high", "High"), 20], [tr("moments.very_high", "Very high"), 40], [tr("moments.best", "Best"), 80]].map(([name, rate]) => [rate * 1000 * thrift(c().codec), `${name}, ${rate * thrift(c().codec)} Mbit/s`]), c().bitrate_kbps), c().bitrate_kbps, set('bitrate_kbps'))),
    row(tr("moments.resolution", "Resolution"), choose(tr("moments.resolution", "Resolution"), options([[720, '720p'], [1080, '1080p'], [1440, '1440p'], [2160, '2160p']], c().height), c().height, set('height'))),
    row(tr("moments.frames_per_second", "Frames per second"), choose(tr("moments.frames_per_second", "Frames per second"), options([[30, '30'], [60, '60'], [120, '120']], c().fps), c().fps, set('fps'))),
    make('div', { className: 'facts2' }, make('div', { className: 'fact' }, tr("moments.one_clip", "One clip"), size), make('div', { className: 'fact' }, tr("moments.memory_while_recording", "Memory while recording"), memory), make('div', { className: 'fact' }, tr("moments.clips_that_still_fit", "Clips that still fit"), room), disk, make('div', { className: 'fact' }, text('', tr("moments.value_free", "{size} free", { size: megabytes(library.free) })), text('', tr("moments.value_disk", "{size} disk", { size: megabytes(library.total) })))),
    library.total && library.free < 5e9 && make('p', { textContent: tr("moments.the_disk_is_nearly_full_below_1_gb_no_clip_is_saved", "The disk is nearly full. Below 1 GB no clip is saved.") }),
    make('p', { className: 'dim', textContent: tr("moments.a_change_starts_the_recording_anew_so_do_it_before_the_match", "A change starts the recording anew, so do it before the match.") }));
  sum();
}

// Library

export function found() {
  const v = view, all = library.clips.filter(c => (!v.game || c.game === v.game) && (!v.starred || c.starred) && (!v.source || (v.source === 'auto' ? c.auto : c.gg === (v.source === 'gg'))) && (!v.tag || c.tags?.includes(v.tag)) && (!v.state || STATES[v.state][1](c)) && `${c.label} ${c.game} ${c.name} ${c.tags?.join(' ') || ''} ${c.description || ''}`.toLowerCase().includes(v.wanted));
  return all.sort({ new: (a, b) => b.date - a.date, old: (a, b) => a.date - b.date, big: (a, b) => b.size - a.size }[v.sort]);
}
const STATES = { trimmed: [tr("moments.trimmed_2", "Trimmed"), c => c.trimmed || c.edit?.from || c.edit?.to], edited: [tr("moments.edited", "Edited"), c => isEdited(c.edit)], plain: [tr("moments.not_edited", "Not edited"), c => !isEdited(c.edit) && !c.trimmed], shared: [tr("moments.shared", "Shared"), c => c.shared?.length] };
const count = text('');
const filters = make('button', { icon: 'filter', onclick: () => popover(filters, 'wide', make('h2', { textContent: tr("moments.filter", "Filter") }),
  make('label', { className: 'stack' }, text('dim', tr("moments.game", "Game")), choose(tr("moments.game", "Game"), [['', tr("moments.all_games", "All games")], ...[...new Set(library.clips.map(c => c.game))].sort().map(g => [g, g])], view.game, v => { view.game = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', tr("moments.recorded_by", "Recorded by")), choose(tr("moments.recorded_by", "Recorded by"), [['', tr("moments.either", "Either")], ['own', 'RustySteel'], ['auto', tr("moments.auto_clipping", "Auto-clipping")], ['gg', 'SteelSeries Moments']], view.source, v => { view.source = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', tr("moments.tag", "Tag")), choose(tr("moments.tag", "Tag"), [['', tr("moments.all_tags", "All tags")], ...[...new Set(library.clips.flatMap(c => c.tags || []))].sort().map(t => [t, t])], view.tag, v => { view.tag = v; fill(); })),
  make('label', { className: 'stack' }, text('dim', tr("moments.state", "State")), choose(tr("moments.state", "State"), [['', tr("moments.all", "All")], ...Object.entries(STATES).map(([k, [n]]) => [k, n])], view.state, v => { view.state = v; fill(); })),
  make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: tr("moments.only_with_a_star", "Only with a star") })), toggle(tr("moments.only_with_a_star", "Only with a star"), view.starred, v => { view.starred = v; fill(); }))) }, tr("moments.filter", "Filter"));
head.append(make('h2', {}, tr("moments.all_clips", "All clips "), count), make('button', { icon: 'media', onclick: () => { picking = true; tools(); } }, tr("moments.create_montage", "Create montage")), search(tr("moments.search_clips", "Search clips"), v => { view.wanted = v; fill(); }), filters,
  choose(tr("moments.order", "Order"), [['new', tr("moments.newest", "Newest")], ['old', tr("moments.oldest", "Oldest")], ['big', tr("moments.largest", "Largest")]], view.sort, v => { view.sort = v; fill(); }),
  segments(tr("moments.layout", "Layout"), [['0', tr("moments.grid", "Grid"), 'grid'], ['1', tr("moments.list", "List"), 'list']], view.rows ? '1' : '0', v => { view.rows = v === '1'; localStorage.rows = v; fill(); }));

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

let edits = 0, number = 0, editQueue = Promise.resolve();
const saving = new Set();
// What is wanted for each clip and not saved yet: for each field its value and the number of its change.
// A good answer takes a field out only when no newer change came. A refused one leaves it, to be tried again.
// A share is not a value but one more line in the list of shares, so each one waits in `shares` and is written once, in order.
// A draft is for one recording: an ID with its file time. It goes when it is empty and no save holds it (`busy`).
// One without a time is for a file just made here, which the list may not know yet: it is written all the same, and takes
// the time of the file when a list first has it.
const drafts = new Map();
/// Objects of clips whose file is another recording now, and the numbers of changes that went with a draft of a clip that is gone
const replaced = new WeakSet(), dropped = new Set();
const drop = d => { d.gone = true; drafts.delete(d.c.id); for (const [, [, n]] of d.fields) dropped.add(n); };
/// Whether the file of this clip is another recording now
export const stale = c => replaced.has(c) || c.time !== undefined && library.clips.some(x => x.id === c.id && x.time !== c.time);
/// Says that a clip is gone when it was replaced, or when change `n` went with it. True then.
export const refuse = (c, n) => {
  if (!stale(c) && !dropped.has(n)) return false;
  toast(tr("share.this_clip_is_gone", "This clip is gone"), tr("moments.its_file_was_deleted_or_moved", "Its file was deleted or moved."), true);
  return true;
};
/// A native call for the file of a clip, or of all clips in a list. It is not made when one of them is another recording now,
/// and what comes back then is not used: that is said, and it fails with 'stopped'. Nothing waits between the look and the call.
export const call = async (clips, cmd, args, options) => {
  const gone = () => { const c = [clips].flat().find(stale); return !!c && refuse(c); };
  if (gone()) throw 'stopped';
  let answer;
  try { answer = await invoke(cmd, args, options); } catch (e) { if (gone()) throw 'stopped'; throw e; }
  if (gone()) throw 'stopped';
  return answer;
};
/// Gives a clip and its length to `f`, as Share and Export want them. Not for a clip that is another recording now.
export const withLength = async (c, f) => { if (!refuse(c)) return f(c, (await details(c.id)).seconds); };
/// Says that something did not work, but not for an action that was stopped: that was said already.
export const fails = what => e => { if (e !== 'stopped') fail(what)(e); };
const draft = c => {
  let d = drafts.get(c.id);
  if (!d || d.time !== c.time) { if (d) drop(d); drafts.set(c.id, d = { c, time: c.time, fields: new Map(), shares: [], missed: 0, busy: 0 }); }
  d.c = c;
  return d;
};
const waiting = d => d.fields.size || d.shares.length;
const mine = c => { const d = drafts.get(c.id); return d?.time === c.time ? d : undefined; };
/// A clip that the last list does not have is not written until it is back. Then it waits for the next save, like a refused change.
const held = d => d.time !== undefined && loaded && !library.clips.some(x => x.id === d.c.id);
/// What a new list says about the drafts: a clip that came back with another file time is another recording,
/// so what was wanted for the old one is dropped.
const look = clips => {
  const byId = new Map(clips.map(n => [n.id, n]));
  for (const [id, d] of drafts) {
    const n = byId.get(id);
    if (!n) continue;
    d.time ??= n.time;
    if (n.time !== d.time) drop(d); else d.c = n;
  }
};
/// What a clip is meant to be: as saved, with what is not saved yet over it
export const wanted = c => {
  const w = { ...c }, d = mine(c);
  for (const [k, [v]] of d?.fields || []) w[k] = v;
  if (d?.shares.length) w.shared = [...c.shared || [], ...d.shares];
  return d?.fields.has('title') ? Object.assign(w, read(w)) : w;
};
/// Puts fields into the draft of a clip, to be saved with its next save. Gives the number of this change, or 0 for a replaced clip.
export const want = (c, what) => {
  if (stale(c)) return 0;
  const d = draft(c), n = ++number;
  for (const k in what) if (k === 'shared') d.shares.push({ site: what.shared, time: Date.now() }); else d.fields.set(k, [what[k], n]);
  return n;
};
/// Puts back what change `n` took the place of, in each field where it still waits and no newer change has taken it since. True when it did.
export const restore = (c, n, what) => { const d = mine(c); let did = false; if (d) for (const k in what) if (d.fields.get(k)?.[1] === n) { d.fields.set(k, [what[k], n]); did = true; } return did; };
const tidy = d => { if (!d.busy && !waiting(d) && drafts.get(d.c.id) === d) drafts.delete(d.c.id); };
/// Ends when all notes are saved. What was refused is tried once more.
export const saved = async () => { for (const d of drafts.values()) if (waiting(d) && !held(d)) edit(d.c, {}); while (saving.size) await Promise.allSettled([...saving]); };
/// Saves these fields, with what is still wanted from before, after all saves that came first. True when that went well.
export const edit = (c, what) => {
  if (refuse(c)) return Promise.resolve(false);
  edits++;
  want(c, what);
  const d = draft(c);
  d.busy++;
  // One after the other, so an older save cannot overwrite a newer one on disk or in memory.
  const work = durable(editQueue = editQueue.then(async () => {
    if (d.gone) return false; // deleted or replaced meanwhile
    if (held(d)) return !waiting(d); // written when it is back in the list
    if (!waiting(d)) return true;
    // One write carries one share, so a write is made for each share that waits.
    do {
      const sent = [...d.fields], values = Object.fromEntries(sent.map(([k, [v]]) => [k, v])), share = d.shares[0];
      // The save counts as done before the clip changes, so no older look is put over it.
      try { await invoke('edit_clip', { id: c.id, what: share ? { ...values, shared: share.site } : values }); } catch (e) { d.missed++; fail(tr("moments.not_saved", "Not saved"))(e); return false; } finally { edits++; listed = undefined; }
      for (const [k, [, n]] of sent) if (d.fields.get(k)?.[1] === n) d.fields.delete(k);
      if (share) d.shares.shift();
      Object.assign(d.c, values, share && { shared: [...d.c.shared || [], share] });
      Object.assign(d.c, read(d.c));
    } while (d.shares.length && !d.gone);
    return true;
  }).finally(() => { d.busy--; tidy(d); }));
  saving.add(work);
  const done = () => saving.delete(work);
  work.then(done, done);
  return work;
};
/// Saves what is still wanted for a clip, also what comes while it saves, but not for ever. True when nothing is left of it and nothing was refused meanwhile.
/// With `say`, it says so when the clip is not in the list.
export const settle = async (c, say = false) => {
  if (say ? refuse(c) : stale(c)) return false;
  const d = draft(c), missed = d.missed;
  d.busy++;
  try {
    for (let round = 0; round < 3; round++) {
      await edit(c, {});
      if (d.gone || d.missed !== missed) return false;
      if (!waiting(d)) return true;
      if (held(d)) { if (say) toast(tr("share.this_clip_is_gone", "This clip is gone"), tr("moments.its_file_was_deleted_or_moved", "Its file was deleted or moved."), true); return false; }
    }
    return false;
  } finally { d.busy--; tidy(d); }
};
/// Before a clip is shared or exported from anywhere: what is wanted for it is saved first.
export const saveWaiting = c => !refuse(c) && (mine(c) ? settle(c, true) : true);
/// A deleted clip: no older look brings it back, and what was wanted for it is gone. Only what is of this recording: a delete
/// that ends after another file took its place leaves that one as it is.
export const forget = c => { edits++; if (!stale(c)) known.delete(c.id); const d = mine(c); if (d) drop(d); library.clips = library.clips.filter(x => x !== c); };
/// Whether the file of a clip is gone, also when another one has its place now. Then the list knows it as well.
export async function lost(c) {
  await load(true).catch(() => {});
  return stale(c) || !library.clips.some(x => x.id === c.id);
}
export async function discard(c) {
  if (!await question({ title: tr("moments.delete_value", "Delete {name}?", { name: c.label }), detail: tr("moments.the_clip_goes_to_the_recycle_binvalue", "The clip goes to the recycle bin{detail}.", { detail: c.gg ? tr("moments.and_steelseries_moments_loses_it_too", ", and SteelSeries Moments loses it too") : '' }), action: tr("moments.delete_clip", "Delete clip"), bad: true }) || refuse(c)) return false;
  try { await invoke('delete_clip', { id: c.id }); } catch (e) {
    if (!await lost(c)) { fail(tr("moments.not_deleted", "Not deleted"))(e); return false; }
    forget(c);
    toast(tr("moments.this_clip_was_gone_already", "This clip was gone already"), tr("moments.its_file_was_deleted_or_moved", "Its file was deleted or moved."));
    return true;
  }
  forget(c);
  listed = undefined;
  toast(tr("moments.clip_deleted", "Clip deleted"), tr("moments.you_can_still_get_it_back_from_the_recycle_bin", "You can still get it back from the recycle bin."));
  fill();
  return true;
}
export const retitle = async c => { const title = await question({ title: tr("moments.title_of_the_clip", "Title of the clip"), value: c.label, action: tr("moments.save_title", "Save title") }); if (title) { await edit(c, { title }); fill(); } };
export const reveal = c => call(c, 'reveal_clip', { id: c.id }).catch(fails(tr("moments.folder_not_opened", "Folder not opened")));
export function star(c) {
  const b = square('star', '', async () => { await edit(c, { starred: !c.starred }); paint(); }, 'square plain star');
  const paint = () => { b.ariaPressed = !!c.starred; b.ariaLabel = b.title = c.starred ? tr("moments.remove_the_star", "Remove the star") : tr("moments.give_it_a_star", "Give it a star"); };
  paint();
  return b;
}

// Choosing several

let picking = false;
// The chosen clips by ID. A new file at the same ID is not chosen.
const picked = new Map(), isPicked = c => picked.get(c.id) === c;
function pick(c, box) {
  isPicked(c) ? picked.delete(c.id) : picked.set(c.id, c);
  box.classList.toggle('picked', isPicked(c));
  tools();
}
/// The bar with what can be done with all chosen clips
function tools() {
  for (const [id, c] of picked) if (!library.clips.includes(c)) picked.delete(id);
  const all = library.clips.filter(isPicked), n = all.length;
  choosing.hidden = !picking && !n;
  grid.classList.toggle('picking', !choosing.hidden);
  if (choosing.hidden) return;
  const syncPicked = () => { for (const box of grid.children) if (box.dataset?.id) box.classList.toggle('picked', picked.has(box.dataset.id)); };
  const stop = () => { picking = false; picked.clear(); syncPicked(); tools(); };
  const join = make('button', { className: 'main', icon: 'media', disabled: n < 2 || n > 50, title: n > 50 ? tr("moments.not_more_than_50_clips", "Not more than 50 clips") : '', onclick: async () => { const made = await montage(all); if (made) { stop(); play(made); } } }, tr("moments.create_montage", "Create montage"));
  choosing.replaceChildren(text('', n ? trCount("moments.value_value_selected_value", n === 1 ? "{n} clip selected, {size}" : "{n} clips selected, {size}", n, { size: megabytes(all.reduce((s, c) => s + c.size, 0)) }) : tr("moments.select_2_or_more_clips_to_create_a_montage", "Select 2 or more clips to create a montage.")),
    make('button', { textContent: tr("moments.select_all", "Select all"), onclick: () => { for (const c of found()) picked.set(c.id, c); syncPicked(); tools(); } }),
    make('button', { icon: 'star', disabled: !n, onclick: async () => { const starred = !all.every(c => c.starred); for (const c of all) await edit(c, { starred }); fill(); } }, tr("moments.star", "Star")),
    make('button', { icon: 'bin', disabled: !n, onclick: async () => {
      if (!await question({ title: trCount("moments.delete_value_value", n === 1 ? "Delete {n} clip?" : "Delete {n} clips?", n), detail: tr("moments.they_go_to_the_recycle_binvalue", "They go to the recycle bin{detail}.", { detail: all.some(c => c.gg) ? tr("moments.and_steelseries_moments_loses_its_own_too", ", and SteelSeries Moments loses its own too") : '' }), action: tr("moments.delete", "Delete"), bad: true })) return;
      let gone = 0;
      for (const c of all) if (!refuse(c)) try { await invoke('delete_clip', { id: c.id }); gone++; forget(c); if (isPicked(c)) picked.delete(c.id); } catch (e) { if (await lost(c)) { gone++; forget(c); } else fail(tr("moments.value_not_deleted", "{name} not deleted", { name: c.label }))(e); }
      if (gone) { listed = undefined; toast(trCount("moments.value_value_deleted", gone === 1 ? "{n} clip deleted" : "{n} clips deleted", gone), tr("moments.you_can_still_get_them_back_from_the_recycle_bin", "You can still get them back from the recycle bin.")); }
      picking = false; picked.clear(); fill();
    } }, tr("moments.delete", "Delete")), join, square('close', tr("moments.stop_selecting", "Stop selecting"), stop));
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
  const short = new Intl.DateTimeFormat(currentLanguage(), { day: 'numeric', month: 'long' });
  const full = new Intl.DateTimeFormat(currentLanguage(), { day: 'numeric', month: 'long', year: 'numeric' });
  const nowTime = Date.now(), todayDate = new Date(nowTime), year = todayDate.getFullYear(), today = todayDate.setHours(0, 0, 0, 0);
  lengths.disconnect();
  let last;
  grid.replaceChildren(...all.map(c => {
    const group = view.sort === 'big' ? '' : `${day(c.date, short, full, today, year)}, ${c.game}`, first = group !== last;
    last = group;
    const img = make('img', { crossOrigin: 'anonymous', loading: 'lazy', decoding: 'async', alt: '', src: address('thumb', c.id) });
    // Windows needs a moment before it has a picture of a new clip.
    img.onerror = () => { img.classList.add('none'); if (img.src.endsWith('?')) return !stale(c) && invoke('clip_tracks', { id: c.id }).catch(() => img.isConnected && img.after(make('span', { className: 'broken', icon: 'alert' }, tr("moments.cannot_be_read", "Cannot be read")))); setTimeout(() => { if (img.isConnected) img.src += '?'; }, 1500); };
    img.onload = () => img.classList.remove('none');
    const more = square('more', tr("moments.more_for_value", "More for {name}", { name: c.label }), () => menu(more, [[tr("moments.share_to", "Share to..."), 'share', () => withLength(c, share).then(fill)], [tr("moments.export", "Export"), 'bring', () => withLength(c, exportClip)], [tr("moments.open", "Open"), 'play', () => call(c, 'open_clip', { id: c.id }).catch(fails(tr("moments.not_opened", "Not opened")))], [tr("moments.rename", "Rename"), 'rename', () => retitle(c)], [tr("moments.open_file_location", "Open file location"), 'folder', () => reveal(c)], null, [tr("moments.delete", "Delete"), 'bin', () => discard(c), { bad: true }]]));
    const box = make('article', { className: 'clip', data: { id: c.id } }, make('div', { className: 'day cut', textContent: first ? group : '' }), make('div', { className: 'shot' }, img, make('span', { className: 'badge' }), make('time')),
      make('button', { className: 'open', ariaLabel: tr("moments.open_value", "Open {name}", { name: c.label }), draggable: true, onclick: () => picking || picked.size ? pick(c, box) : play(c), ondragstart: grabClip(c) }), make('button', { className: 'tick', icon: 'check', ariaLabel: tr("moments.select_value", "Select {name}", { name: c.label }), title: tr("moments.select", "Select"), onclick: () => pick(c, box) }),
      make('div', { className: 'info' }, make('div', {}, make('strong', { className: 'cut', textContent: c.label }), text('dim cut', `${ago(c.date, nowTime, today)}, ${megabytes(c.size)}${c.shared?.length ? tr("moments.shared_on_value", ", shared on {site}", { site: siteName(c.shared.at(-1).site) }) : ''}`)), make('div', { className: 'side' }, star(c), square('share', tr("moments.share_value", "Share {name}", { name: c.label }), () => withLength(c, share).then(fill)), more)));
    box.classList.toggle('picked', isPicked(c));
    lengths.observe(box);
    return box;
  }));
  if (!all.length && loaded) grid.append(library.clips.length ? empty('search', tr("moments.no_clip_fits", "No clip fits"), tr("moments.change_the_search_or_the_filter", "Change the search or the filter.")) : empty('moments', tr("moments.no_clips_yet", "No clips yet"), tr("moments.play_a_game_and_press_value_the_last_value_seconds_are_kept", "Play a game and press {key}. The last {seconds} seconds are kept.", { key: state.config?.capture.save_hotkey || tr("moments.the_save_key", "the save key"), seconds: state.config?.capture.clip_seconds || 60 })));
  tools();
  if (at) reach(...at, { preventScroll: true });
}

onRefresh(bar);

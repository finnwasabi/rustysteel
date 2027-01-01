import { t as tr } from './i18n.js';
// New files out of clips: saving, exporting and sharing. The work is done by a process of its own, one job after the other.
import { ask, choose, dialog, fail, invoke, make, menu, once, readable, segments, square, text, toast, toggle } from './ui.js';
import { address, call, clock, details, edit, fails, fill, library, load, lost, megabytes, refuse, renew, saveWaiting, show, stale, want } from './moments.js';

// Texts and pictures on a video

/// The looks of the original: a thin rim, a thick one, a box, and yellow. Sizes are parts of the shorter side of the video.
export const STYLES = {
  plain: { name: tr("share.white_with_a_rim", "White with a rim"), font: '400 {}px Anton, sans-serif', scale: 0.92, fill: '#fff', rim: 0.06, size: 0.093 },
  loud: { name: tr("share.large_with_a_thick_rim", "Large with a thick rim"), font: '400 {}px Anton, sans-serif', scale: 0.92, fill: '#fff', rim: 0.05, size: 0.194 },
  box: { name: tr("share.white_on_black", "White on black"), font: '700 {}px Arial, sans-serif', fill: '#fff', box: '#000', size: 0.056 },
  yellow: { name: tr("share.yellow_with_a_rim", "Yellow with a rim"), font: '400 {}px Anton, sans-serif', scale: 0.92, fill: '#ffc700', rim: 0.06, size: 0.093 },
};
/// A canvas does not wait for a font, so this has to be done before the first text is drawn.
export const lettering = document.fonts.load('400 20px Anton', 'Aāạ');
/// Draws a text at `px` pixels a line. The page and the export use the same picture.
export function drawText(canvas, { text: words, style }, px) {
  const s = STYLES[style] || STYLES.plain, c = canvas.getContext('2d'), lines = (words || ' ').split('\n');
  const rim = (s.rim || 0) * px, edge = Math.ceil(s.box ? px * 0.12 : rim + px * 0.04), font = s.font.replace('{}', px * (s.scale || 1));
  c.font = font;
  canvas.width = Math.max(2, Math.ceil(Math.max(...lines.map(l => c.measureText(l).width)) + edge * 2));
  canvas.height = Math.max(2, Math.ceil(lines.length * px * 1.2 + edge * 2));
  c.font = font;
  c.textAlign = 'center';
  c.textBaseline = 'middle';
  c.lineJoin = 'round';
  if (s.box) { c.fillStyle = s.box; c.fillRect(0, 0, canvas.width, canvas.height); }
  lines.forEach((l, i) => {
    const y = edge + px * 1.2 * (i + 0.5);
    if (rim) { c.strokeStyle = '#000'; c.lineWidth = rim * 2; c.strokeText(l, canvas.width / 2, y); }
    c.fillStyle = s.fill;
    c.fillText(l, canvas.width / 2, y);
  });
  return canvas;
}
/// Picture of the finished video, for sizes of texts
export const canvasSize = (e, { width, height }) => e.tall ? [1080, 1920] : [width, height];

export const addSticker = async (kind, data) => invoke('add_sticker', new Uint8Array(data), { headers: { kind } });

// Jobs

/// Turns a clip with its edits into what the export wants. `clean` leaves out all but the trim, `tall` is the shape of the video.
export async function part(c, e = c.edit || {}, clean = false, tall = e.tall) {
  // The file is read by its ID, so not with the edits of the recording it was before. That was said, and the job stops.
  if (refuse(c)) throw 'stopped';
  const p = { path: c.id, from: e.from || 0, to: e.to || 0 };
  if (clean) return p;
  // A track can be muted without ever having had its volume changed.
  p.gains = Array.from({ length: Math.max(e.gains?.length || 0, e.muted?.length || 0) }, (_, i) => e.muted?.[i] ? 0 : e.gains?.[i] ?? 1);
  if (e.crop !== undefined) p.crop = e.crop;
  p.stickers = [];
  const items = (e.items || []).filter(i => i.sticker || i.text?.trim());
  await lettering;
  const [w, h] = items.length ? canvasSize({ tall }, await call(c, 'clip_tracks', { id: c.id })) : [];
  for (const i of items) {
    let { sticker: path, width } = i;
    if (!path) {
      const canvas = drawText(document.createElement('canvas'), i, Math.round(i.size * Math.min(w, h)));
      width = canvas.width / w;
      path = await addSticker('png', await (await new Promise(done => canvas.toBlob(done))).arrayBuffer());
    }
    p.stickers.push({ path, from: i.from, to: i.to, x: i.x, y: i.y, width });
  }
  return p;
}
export const isEdited = (e = {}) => !!(e.from || e.to || e.tall || e.items?.length || e.gains?.some(g => (g ?? 1) !== 1) || e.muted?.some(Boolean));

let running, over;
/// Ends when no job runs any more.
const idle = async () => { while (running) await over; };
/// Runs the job that `build` gives and shows how far it is. `seen` is told too, by whoever shows it in a place of its own. Answers what was made, or nothing when it was stopped.
/// Nothing is made or given of `clips` once one of them is another recording.
export async function run(label, build, purpose, name, seen, clips = []) {
  if (running) { toast(tr("share.still_busy", "Still busy"), tr("share.value_is_not_done_yet", "{task} is not done yet.", { task: running }), true); return; }
  running = label;
  let end;
  over = new Promise(ok => { end = ok; });
  const bar = make('progress', { max: 1, value: 0, ariaLabel: label }), share = make('output', { textContent: '0%' });
  const box = make('div', { className: 'job', role: 'status' }, make('div', {}, make('h3', { textContent: label }), share), bar, square('close', tr("share.stop", "Stop"), () => invoke('stop_export')));
  // Below a dialog it could not be clicked, so it lives inside of it for as long as that is open.
  const above = seen ? undefined : [...document.querySelectorAll('dialog[open]')].at(-1);
  (above || document.body).append(box);
  above?.addEventListener('close', () => { if (box.isConnected) document.body.append(box); });
  const progress = new window.__TAURI__.core.Channel();
  progress.onmessage = v => { bar.value = v; share.textContent = `${Math.round(v * 100)}%`; seen?.(v); };
  try {
    const job = await build();
    const made = await call(clips, 'export_clip', { job, purpose, name, progress }) || undefined;
    if (made) renew(made.id);
    return made;
  } catch (e) {
    if (e !== 'stopped') fail(tr("share.value_did_not_work", "{task} did not work", { task: label }))(e);
  } finally {
    running = undefined;
    end();
    box.remove();
  }
}
// Whoever closes the window twice is asked once.
addEventListener('leave', once(async () => {
  const yes = await dialog('', close => [make('h2', { textContent: tr("share.close_and_stop_the_export", "Close and stop the export?") }), make('p', { textContent: tr("share.value_is_not_done_yet_nothing_of_it_is_kept_when_you_close_now", "{task} is not done yet. Nothing of it is kept when you close now.", { task: running || tr("share.an_export", "An export") }) }),
    make('div', { className: 'buttons' }, make('button', { textContent: tr("share.keep_going", "Keep going"), onclick: () => close() }), make('button', { textContent: tr("share.close", "Close"), className: 'danger', onclick: () => close(true) }))]);
  if (yes) invoke('window', { action: 'leave' });
  else ask({ type: 'stay' }).catch(() => {}); // or a Quit in the tray would still wait for the window
}));

const wantedName = c => (c.title || c.name).slice(0, 80);
const MB = 1048576, SIZES = [['0', tr("share.original", "Original")], ['10', '10 MB'], ['20', '20 MB'], ['50', '50 MB'], ['100', '100 MB']];
const FORMATS = [['sharper', tr("share.sharper", "Sharper")], ['everywhere', tr("share.plays_everywhere", "Plays everywhere")]];
const formats = JSON.parse(localStorage.formats || '{}');
/// How a clip of a limited size is made for a place. Chosen once, it stays.
const formatFor = place => formats[place] ?? (place === 'discord' ? 'sharper' : 'everywhere');
const formatWords = { sharper: tr("share.a_better_picture_in_the_same_size_older_iphones_and_some_other_chats_c", "A better picture in the same size. Older iPhones and some other chats cannot play it."), everywhere: tr("share.for_older_iphones_and_chats_other_than_discord_the_picture_is_softer", "For older iPhones and chats other than Discord. The picture is softer.") };
const formatChoice = (place, onchange) => segments(tr("share.format", "Format"), FORMATS, formatFor(place), v => { formats[place] = v; localStorage.formats = JSON.stringify(formats); onchange(); });
const isEven = () => localStorage.even !== '0';
const evenChoice = onchange => make('label', { className: 'even', title: tr("share.makes_every_clip_as_loud_as_other_videos_the_original_stays_as_it_is", "Makes every clip as loud as other videos. The original stays as it is.") }, toggle(tr("share.even_loudness", "Even loudness"), isEven(), v => { localStorage.even = v ? '1' : '0'; onchange(); }), tr("share.even_loudness", "Even loudness"));
/// About how large the file gets
const guess = (c, seconds) => { const e = c.edit || {}, long = (e.to || seconds) - (e.from || 0); return seconds ? c.size * long / seconds : c.size; };

/// A new clip with only the trimmed part. The texts and the sound settings move along, so they can still be changed.
/// Gives the new clip, also when only its texts and settings could not be written.
export async function saveTrim(c) {
  const e = structuredClone(c.edit || {});
  const made = await run(tr("share.saving_the_trim", "Saving the trim"), async () => ({ parts: [await part(c, e, true)], separate: true }), 'trim', `${c.name} trim`, undefined, [c]);
  if (!made) return;
  const from = e.from || 0, items = (e.items || []).map(i => ({ ...i, from: Math.max(0, i.from - from), to: Math.min(i.to - from, made.seconds) })).filter(i => i.to > i.from);
  const next = { ...e, items, from: 0, to: 0 };
  const marks = c.marks?.map(m => ({ ...m, time: m.time - from })).filter(m => m.time >= 0 && m.time < made.seconds);
  // The new file is there, and the list knows it. Its texts and settings are wanted like any change, so trying again
  // writes only what no newer change has taken the place of.
  await load(true).catch(() => {});
  const trimmed = library.clips.find(x => x.id === made.id) || { id: made.id, name: made.name };
  const n = want(trimmed, { ...c.title && { title: `${c.title}, trimmed` }, marks, ...isEdited(next) && { edit: next } });
  // A new file in its place, or one deleted, did not get these texts: that is said, and there is nothing to try again.
  const note = async () => {
    if (refuse(trimmed, n)) return;
    if (await edit(trimmed, {})) toast(tr("share.trim_saved", "Trim saved"), tr("share.value_as_a_new_clip_the_original_stays_as_it_is", "{duration} as a new clip. The original stays as it is.", { duration: clock(made.seconds) }));
    else toast(tr("share.the_trim_is_saved_but_not_its_texts_and_settings", "The trim is saved, but not its texts and settings"), '', true, [tr("share.try_again", "Try again"), () => note().then(fill)]);
  };
  await note();
  fill();
  return made;
}

/// Says so when nothing can be made of a clip. Without its details only the `file` itself can be shared, when the player can play it.
async function unusable(c, seconds, file = false) {
  const sounds = await soundsOf(c).catch(e => e);
  if (sounds === 'stopped') return true;
  if (sounds !== undefined) return false;
  if (await lost(c)) toast(tr("share.this_clip_is_gone", "This clip is gone"), tr("share.its_file_was_deleted_or_moved", "Its file was deleted or moved."), true);
  else if (seconds && file) return false;
  else if (seconds) toast(tr("share.this_clip_cannot_be_exported", "This clip cannot be exported"), tr("share.its_details_cannot_be_read_you_can_still_share_the_file_itself", "Its details cannot be read. You can still share the file itself."), true);
  else toast(tr("share.this_clip_cannot_be_read", "This clip cannot be read"), tr("share.the_file_is_broken_or_not_finished", "The file is broken or not finished."), true);
  return true;
}

export const exportClip = once(async (c, seconds) => {
  if (!await saveWaiting(c) || await unusable(c, seconds)) return;
  return dialog('', close => {
    let size = '0';
    const about = make('div', { className: 'dim' }), format = make('div', {}, formatChoice('export', () => paint())), words = text('dim');
    const paint = () => { format.hidden = words.hidden = size === '0'; words.textContent = formatWords[formatFor('export')]; about.textContent = size === '0' ? tr("share.about_value", "About {size}", { size: megabytes(guess(c, seconds)) }) : guess(c, seconds) > size * MB * 9 ? tr("share.long_clips_may_lose_a_lot_of_quality_at_this_size", "Long clips may lose a lot of quality at this size.") : tr("share.not_more_than_value_mb", "Not more than {size} MB", { size: size }); };
    paint();
    return [make('h2', { textContent: tr("share.export", "Export") }), make('p', { textContent: tr("share.saves_the_clip_as_you_see_it_here_where_you_want_it", "Saves the clip as you see it here, where you want it.") }), segments(tr("share.file_size", "File size"), SIZES, size, v => { size = v; paint(); }), about, format, words, evenChoice(() => {}),
      make('div', { className: 'buttons' }, make('button', { textContent: tr("share.cancel", "Cancel"), onclick: () => close() }), make('button', { className: 'main', textContent: tr("share.export", "Export"), onclick: () => close(size) }))];
  }).then(async size => {
    if (size === undefined) return;
    const made = await run(tr("share.exporting", "Exporting"), () => shareJob(c, size, formatFor('export')), 'export', wantedName(c), undefined, [c]);
    if (made) toast(tr("share.clip_exported", "Clip exported"), `${made.name}, ${megabytes(made.bytes)}`, false, [tr("share.show_in_folder", "Show in folder"), () => invoke('reveal_clip', { id: made.id }).catch(fail(tr("share.folder_not_opened", "Folder not opened")))]);
  });
});

// Sharing: the same places as in the original. The file is made here, and the user drops it there.

const SITES = {
  youtube: ['YouTube', tr("share.drag_the_clip_into_the_upload_page", "Drag the clip into the upload page.")],
  discord: ['Discord', tr("share.drag_the_clip_into_any_chat_or_paste_it_with_ctrl_v", "Drag the clip into any chat, or paste it with Ctrl+V."), '20'],
  tiktok: ['TikTok', tr("share.drag_the_clip_into_the_upload_page_of_tiktok_studio", "Drag the clip into the upload page of TikTok Studio.")],
  x: ['X', tr("share.drag_the_clip_into_your_post_or_reply", "Drag the clip into your post or reply.")],
  facebook: ['Facebook', tr("share.drag_the_clip_into_a_new_post_or_a_comment", "Drag the clip into a new post or a comment.")],
  reddit: ['Reddit', tr("share.drag_the_clip_into_the_images_and_video_part_of_your_post", "Drag the clip into the images and video part of your post.")],
};
export const siteName = s => SITES[s]?.[0] || tr("share.another_program", "Another program");

/// An empty place looks better than the sign of the browser for a picture that is not there.
const noPicture = e => e.currentTarget.replaceWith(make('i', { className: 'blank' }));

// The card in the hand

const CARD = { wide: 248, edge: 6, foot: 38, room: 28 };
const shorten = (c, words, most) => { let w = words; while (w && c.measureText(w === words ? w : `${w}...`).width > most) w = w.slice(0, -1); return w === words ? w : `${w.trimEnd()}...`; };
/// The clip as a small card with a shadow, the same as the one in the share dialog. The window lets it hang from the mouse.
function drawCard(img, title, detail) {
  const { wide, edge, foot, room } = CARD, photo = (wide - edge * 2) * 9 / 16, high = edge + photo + foot, zoom = devicePixelRatio;
  const canvas = make('canvas', { width: Math.round((wide + room * 2) * zoom), height: Math.round((high + room * 2) * zoom) }), c = canvas.getContext('2d'), css = getComputedStyle(document.body);
  const probe = make('i', { hidden: true });
  document.body.append(probe);
  const color = name => { probe.style.color = `var(${name})`; return getComputedStyle(probe).color; };
  const box = (x, y, w, h, r) => { c.beginPath(); c.roundRect(x, y, w, h, r); };
  c.scale(zoom, zoom);
  c.translate(room, room);
  c.save();
  Object.assign(c, { shadowColor: '#0009', shadowBlur: 22 * zoom, shadowOffsetY: 10 * zoom, fillStyle: color('--pop') });
  box(0, 0, wide, high, 12);
  c.fill();
  c.restore();
  c.strokeStyle = color('--edge');
  c.lineWidth = 1;
  box(0.5, 0.5, wide - 1, high - 1, 11.5);
  c.stroke();
  c.save();
  box(edge, edge, wide - edge * 2, photo, 7);
  c.clip();
  c.fillStyle = '#000';
  c.fillRect(edge, edge, wide - edge * 2, photo);
  if (img?.complete && img.naturalWidth) {
    const w = wide - edge * 2, k = Math.max(w / img.naturalWidth, photo / img.naturalHeight), iw = img.naturalWidth * k, ih = img.naturalHeight * k;
    c.imageSmoothingQuality = 'high';
    c.drawImage(img, edge + (w - iw) / 2, edge + (photo - ih) / 2, iw, ih);
  }
  c.restore();
  c.textBaseline = 'middle';
  const y = edge + photo + foot / 2 + 1;
  c.font = `500 12px ${css.fontFamily}`;
  c.fillStyle = color('--dim');
  c.textAlign = 'right';
  c.fillText(detail, wide - 14, y);
  const left = c.measureText(detail).width;
  c.font = `600 13px ${css.fontFamily}`;
  c.fillStyle = color('--ink');
  c.textAlign = 'left';
  c.fillText(shorten(c, title, wide - 40 - left), 14, y);
  probe.remove();
  return { canvas, high };
}
/// Lets a clip hang from the mouse until it is dropped. `box` is what it is taken from: it is empty meanwhile, and the card flies back
/// there when nobody takes it. True when somebody did.
async function carry(c, e, box, id, img, title, detail) {
  const { canvas, high } = drawCard(img, title, detail), { wide, room } = CARD, r = box.getBoundingClientRect(), zoom = devicePixelRatio, k = r.width / wide;
  const part = (at, from, long, size) => (room + limit((at - from) / long) * size) / (size + room * 2);
  const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
  const headers = { id, width: canvas.width, height: canvas.height, 'grab-x': part(e.clientX, r.left, r.width, wide), 'grab-y': part(e.clientY, r.top, r.height, high),
    left: (r.left - room * k) * zoom, top: (r.top - room * k) * zoom, wide: (wide + room * 2) * k * zoom, still: matchMedia('(prefers-reduced-motion: reduce)').matches };
  box.classList.add('away');
  try {
    return await call(c, 'drag_clip', new Uint8Array(data.buffer), { headers: Object.fromEntries(Object.entries(headers).map(([n, v]) => [n, String(v)])) });
  } finally { box.classList.remove('away'); }
}
const limit = v => Math.max(0, Math.min(1, v));

/// How many sound tracks a clip has. Other programs and sites play only the first one. Nothing for a file that cannot be exported.
const soundsOf = c => call(c, 'clip_tracks', { id: c.id }).then(t => t.sounds.length, e => { if (e === 'stopped') throw e; });
const shareJob = async (c, size, format) => ({ parts: [await part(c)], tall: !!c.edit?.tall, max_bytes: size * MB, format: size === '0' ? 'everywhere' : format, even: isEven() });
/// Drags a clip out of the library. One with several sound tracks is given as the file that was prepared of it, if there is one.
export const grabClip = c => async e => {
  e.preventDefault();
  const box = e.currentTarget.closest('.clip').querySelector('.shot');
  // Asked for while the card is already in the hand, or it would come late.
  try {
    const apart = await soundsOf(c) > 1, made = apart && await call(c, 'prepared', { job: await shareJob(c, '0') });
    if (await carry(c, e, box, made ? made.id : c.id, box.querySelector('img'), c.label, megabytes(made ? made.bytes : c.size)) && apart && !made) toast(tr("share.the_clip_has_its_sounds_apart", "The clip has its sounds apart"), tr("share.most_programs_play_only_the_first_one_the_game_share_the_clip_to_get_a", "Most programs play only the first one, the game. Share the clip to get a file with all of them."));
  } catch (err) { if (err !== 'stopped') fail(tr("share.the_clip_cannot_be_dragged", "The clip cannot be dragged"))(err); }
};

/// Turns a card a little towards the mouse, as if it lay on a cushion.
function leaning(card) {
  card.onpointermove = e => {
    const r = card.parentElement.getBoundingClientRect(), x = limit((e.clientX - r.left) / r.width) - 0.5, y = limit((e.clientY - r.top) / r.height) - 0.5;
    card.style.setProperty('--x', x.toFixed(3));
    card.style.setProperty('--y', y.toFixed(3));
  };
  card.onpointerleave = () => { card.style.removeProperty('--x'); card.style.removeProperty('--y'); };
}

export const share = once(async (c, seconds) => {
  if (!await saveWaiting(c) || await unusable(c, seconds, true)) return;
  const sounds = await soundsOf(c).catch(e => e), whole = !(sounds > 1);
  if (sounds === 'stopped') return;
  let site = localStorage.site in SITES ? localStorage.site : 'discord';
  const ready = {}, sizes = {}, failed = {};
  let open = true, job; // what is being prepared, and the promise of it
  const answer = dialog('share', close => {
    const list = make('div', { className: 'sites', role: 'group', ariaLabel: tr("share.where_to", "Where to") }, ...Object.entries(SITES).map(([k, [name]]) => make('button', { icon: k, data: { site: k }, onclick: () => { localStorage.site = site = k; paint(); } }, name)));
    const img = make('img', { crossOrigin: 'anonymous', src: address('thumb', c.id), alt: '', draggable: false, onerror: noPicture }), size = text('dim number'), state = make('output'), bar = make('progress', { max: 1, value: 0, ariaLabel: tr("share.preparing_the_clip", "Preparing the clip") });
    const card = make('div', { className: 'print' }, make('div', { className: 'photo' }, img, make('time', { textContent: clock((c.edit?.to || seconds) - (c.edit?.from || 0)) }), make('div', { className: 'wait' }, state, bar)), make('footer', {}, text('cut', c.label), size));
    const slot = make('div', { className: 'place' }, card), how = text('how'), sizing = make('div'), choices = make('div', { className: 'choices' }), buttons = make('div', { className: 'buttons' });
    const now = () => sizes[site] ?? SITES[site][2] ?? '0', key = () => `${now()} ${now() === '0' ? '' : formatFor(site)} ${isEven()}`, file = () => ready[key()] || (now() === '0' && whole && !(sounds && isEven()) && !isEdited(c.edit) ? { id: c.id, bytes: c.size } : undefined);
    leaning(card);
    const given = async () => {
      if (await edit(c, { shared: site })) dispatchEvent(new CustomEvent('shared', { detail: c.id }));
    };
    card.ondragstart = async e => {
      e.preventDefault();
      const f = file();
      if (!f) return;
      card.onpointerleave();
      slot.classList.add('out');
      try {
        if (await carry(c, e, card, f.id, img, c.label, megabytes(f.bytes))) {
          given();
          card.classList.add('landed');
          how.textContent = tr("share.dropped_drag_it_again_for_another_place", "Dropped. Drag it again for another place.");
          setTimeout(() => card.classList.remove('landed'), 700);
        }
      } catch (err) { fails(tr("share.the_clip_cannot_be_dragged", "The clip cannot be dragged"))(err); }
      slot.classList.remove('out');
    };
    /// Makes the file for the chosen place without being asked. That takes a moment at the most in the original size.
    async function prepare() {
      const s = now(), k = key(), format = formatFor(site);
      if (file() || failed[k] || !open) return;
      if (job) {
        if (job.key !== k && !job.stopped) { job.stopped = true; if (job.runs) invoke('stop_export'); }
        return; // and again when that has ended
      }
      const mine = job = { key: k };
      paint();
      try {
        // A clip from before may still be on its way, even this one.
        await idle();
        if (!open) return;
        ready[k] = await call(c, 'prepared', { job: await shareJob(c, s, format) }).catch(e => { if (e === 'stopped') throw e; }) || undefined;
        await idle();
        mine.runs = true;
        progress();
        ready[k] ||= !mine.stopped && open && await run(tr("share.preparing_the_clip", "Preparing the clip"), () => shareJob(c, s, format), 'share', wantedName(c), v => { mine.done = v; progress(); if (mine.stopped) invoke('stop_export'); /* the first one may have come before the work began */ }, [c]);
        if (!ready[k] && !mine.stopped && open) failed[k] = true;
      } catch (e) { failed[k] = e === 'stopped' || readable(e); }
      job = undefined;
      const made = ready[k];
      if (!open) return made && toast(tr("share.clip_ready_to_share", "Clip ready to share"), `${made.name}, ${megabytes(made.bytes)}`, false, [tr("share.show_in_folder", "Show in folder"), () => invoke('reveal_clip', { id: made.id }).catch(fail(tr("share.folder_not_opened", "Folder not opened")))]);
      paint();
    }
    const progress = () => { const v = job?.key === key() ? job.done || 0 : 0; bar.value = v; state.textContent = running && !job?.runs ? tr("share.another_clip_comes_first", "Another clip comes first") : tr("share.preparing_value", "Preparing {percent}%", { percent: Math.round(v * 100) }); };
    let segment, limited;
    const hint = text('dim');
    function paint() {
      const [name, words] = SITES[site], s = now(), k = key(), f = file(), bad = !f && failed[k];
      for (const b of list.children) b.ariaPressed = b.dataset.site === site;
      if (segment !== site) sizing.replaceChildren(segments(tr("share.file_size", "File size"), SIZES, s, v => { sizes[site] = v; paint(); }));
      if (segment !== site || limited !== (s !== '0')) choices.replaceChildren(...s === '0' ? [] : [formatChoice(site, paint)], evenChoice(paint), hint);
      hint.textContent = s === '0' ? '' : formatWords[formatFor(site)];
      limited = s !== '0';
      segment = site;
      card.draggable = !!f;
      card.classList.toggle('waits', !f);
      card.classList.toggle('bad', !!bad);
      size.textContent = f ? megabytes(f.bytes) : s === '0' ? tr("share.original", "Original") : tr("share.up_to_value_mb", "up to {size} MB", { size: s });
      progress();
      if (bad) state.textContent = tr("share.not_ready", "Not ready");
      how.textContent = bad ? (bad === true ? tr("share.the_file_could_not_be_made", "The file could not be made.") : bad) : words;
      buttons.replaceChildren(...bad ? [make('button', { className: 'main', onclick: () => { delete failed[k]; prepare(); } }, tr("share.try_again", "Try again"))] : [
        make('button', { icon: 'folder', disabled: !f, onclick: () => call(c, 'reveal_clip', { id: f.id }).catch(fails(tr("share.folder_not_opened", "Folder not opened"))) }, tr("share.show_in_folder", "Show in folder")),
        make('button', { icon: 'copy', className: site === 'discord' ? 'main' : '', disabled: !f, onclick: () => call(c, 'copy_clip', { id: f.id }).then(() => { toast(tr("share.clip_copied", "Clip copied"), tr("share.paste_it_with_ctrl_v", "Paste it with Ctrl+V.")); given(); }, fails(tr("share.not_copied", "Not copied"))) }, tr("share.copy_file", "Copy file")),
        site !== 'discord' && make('button', { className: 'main', icon: 'leave', disabled: !f, onclick: () => { if (refuse(c)) return; invoke('reveal_clip', { id: f.id }).catch(fail(tr("share.folder_not_opened", "Folder not opened"))); invoke('open_site', { site }).then(given, fail(tr("share.page_not_opened", "Page not opened"))); } }, tr("share.open_value", "Open {site}", { site: name })),
      ].filter(Boolean));
      if (!f && !bad && (!job || job.key !== k)) prepare();
    }
    paint();
    return [make('header', {}, make('h2', { textContent: tr("share.share_your_clip", "Share your clip") }), square('close', tr("share.close", "Close"), () => close())), list, make('div', { className: 'stage' }, slot, how), make('div', { className: 'foot' }, sizing, choices, buttons)];
  });
  answer.then(() => { open = false; });
  return answer;
});

// A file that is dropped on the window would be opened instead of the page.
for (const e of ['dragover', 'drop']) addEventListener(e, ev => { if (ev.dataTransfer.types.includes(tr("share.files", "Files"))) { ev.preventDefault(); ev.dataTransfer.dropEffect = 'none'; } });

// Montage

export function montage(chosen) {
  let list = [...chosen], held;
  const job = { join: 'cut', height: 0, fps: 0, tall: false, music: null, music_gain: 0.5 };
  return dialog('montage', close => {
    const rows = make('ol'), sum = text('dim'), music = text('cut dim', tr("share.none", "None"));
    const move = (from, to) => { if (to < 0 || to >= list.length || to === from) return; list.splice(to, 0, ...list.splice(from, 1)); paint(); rows.children[to].focus(); };
    const paint = () => {
      sum.textContent = tr("share.value_clips_each_one_is_as_you_trimmed_it_in_the_editor", "{n} clips. Each one is as you trimmed it in the editor.", { n: list.length });
      go.disabled = list.length < 2;
      rows.replaceChildren(...list.map((c, i) => {
        const e = c.edit || {}, length = text('number dim', e.to || e.from ? tr("share.trimmed", "Trimmed") : '');
        details(c.id).then(async d => { if (d.seconds) length.textContent = clock((e.to || d.seconds) - (e.from || 0)); else if (!stale(c) && await soundsOf(c).catch(() => 0) === undefined) length.textContent = tr("share.cannot_be_read", "Cannot be read"); });
        const li = make('li', { draggable: true, tabIndex: 0, ariaLabel: tr("share.value_value_of_value_arrow_keys_move_it", "{name}, {current} of {total}. Arrow keys move it.", { name: c.label, current: i + 1, total: list.length }) }, text('number', i + 1), make('img', { src: address('thumb', c.id), alt: '', draggable: false, onerror: noPicture }), text('cut', c.label), length, square('close', tr("share.leave_out_value", "Leave out {name}", { name: c.label }), () => { list = list.filter(x => x !== c); paint(); }));
        li.ondragstart = e => { held = c; e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', ''); };
        li.ondragover = e => { if (!held) return; e.preventDefault(); if (held !== c) { li.classList.add('here'); } };
        li.ondragleave = () => li.classList.remove('here');
        li.ondrop = e => { e.preventDefault(); if (held) move(list.indexOf(held), i); held = undefined; };
        li.ondragend = () => { held = undefined; };
        li.onkeydown = e => { const to = { ArrowUp: i - 1, ArrowDown: i + 1 }[e.key]; if (to !== undefined) { e.preventDefault(); move(i, to); } };
        return li;
      }));
    };
    const go = make('button', { className: 'main', textContent: tr("share.create_montage", "Create montage"), onclick: () => close(true) });
    const pick = make('button', { icon: 'media', onclick: () => job.music ? menu(pick, [[tr("share.choose_another_file", "Choose another file"), 'folder', load], [tr("share.no_music", "No music"), 'close', () => { job.music = null; music.textContent = tr("share.none", "None"); }]]) : load() }, tr("share.music", "Music"));
    const load = () => invoke('pick_music').then(p => { if (p) { job.music = p; music.textContent = p.split('\\').pop(); } }, fail(tr("share.music_not_opened", "Music not opened")));
    const row = (label, control) => make('label', { className: 'stack' }, text('dim', label), control);
    paint();
    return [make('header', {}, make('h2', { textContent: tr("share.create_montage", "Create montage") }), square('close', tr("share.close", "Close"), () => close())), sum, rows,
      make('div', { className: 'options' }, row(tr("share.between_clips", "Between clips"), choose(tr("share.between_clips", "Between clips"), [['cut', tr("share.cut", "Cut")], ['blend', tr("share.blend", "Blend")], ['fade', tr("share.through_black", "Through black")]], 'cut', v => { job.join = v; })),
        row(tr("share.resolution", "Resolution"), choose(tr("share.resolution", "Resolution"), [['0', tr("share.as_the_first_clip", "As the first clip")], ['720', '720p'], ['1080', '1080p'], ['1440', '1440p']], '0', v => { job.height = Number(v); })),
        row(tr("share.frames_per_second", "Frames per second"), choose(tr("share.frames_per_second", "Frames per second"), [['0', tr("share.as_the_first_clip", "As the first clip")], ['30', '30'], ['60', '60']], '0', v => { job.fps = Number(v); })),
        row(tr("share.shape", "Shape"), choose(tr("share.shape", "Shape"), [['', tr("share.original", "Original")], ['1', '9:16']], '', v => { job.tall = !!v; }))),
      make('div', { className: 'music' }, pick, music),
      make('div', { className: 'buttons' }, make('button', { textContent: tr("share.cancel", "Cancel"), onclick: () => close() }), go)];
  }).then(async yes => {
    if (!yes) return;
    for (const c of list) if (!await saveWaiting(c)) return;
    const d = new Date(), two = n => String(n).padStart(2, '0');
    const name = `Montage ${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}-${two(d.getMinutes())}-${two(d.getSeconds())}`;
    // One after the other, so that the first clip found replaced stops it, with one message.
    const made = await run(tr("share.creating_the_montage", "Creating the montage"), async () => {
      const parts = [];
      for (const c of list) {
        if (await soundsOf(c) === undefined) throw tr("share.value_cannot_be_read_leave_it_out_and_try_again", "{name} cannot be read. Leave it out and try again.", { name: c.label });
        parts.push(await part(c, c.edit || {}, false, job.tall));
      }
      return { ...job, parts };
    }, 'montage', name, undefined, list);
    if (!made) return;
    toast(tr("share.montage_created", "Montage created"), `${clock(made.seconds)}, ${megabytes(made.bytes)}`);
    await show();
    return library.clips.find(c => c.id === made.id);
  });
}

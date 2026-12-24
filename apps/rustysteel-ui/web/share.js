// New files out of clips: saving, exporting and sharing. The work is done by a process of its own, one job after the other.
import { ask, choose, dialog, fail, invoke, make, menu, once, readable, segments, square, text, toast, toggle } from './ui.js';
import { pictures } from './subtitles.js';
import { address, clock, details, edit, library, megabytes, renew, show } from './moments.js';

// Texts and pictures on a video

/// The looks of the original: a thin rim, a thick one, a box, and yellow. Sizes are parts of the shorter side of the video.
export const STYLES = {
  plain: { name: 'White with a rim', font: '400 {}px Anton, sans-serif', scale: 0.92, fill: '#fff', rim: 0.06, size: 0.093 },
  loud: { name: 'Large with a thick rim', font: '400 {}px Anton, sans-serif', scale: 0.92, fill: '#fff', rim: 0.05, size: 0.194 },
  box: { name: 'White on black', font: '700 {}px Arial, sans-serif', fill: '#fff', box: '#000', size: 0.056 },
  yellow: { name: 'Yellow with a rim', font: '400 {}px Anton, sans-serif', scale: 0.92, fill: '#ffc700', rim: 0.06, size: 0.093 },
};
/// A canvas does not wait for a font, so this has to be done before the first text is drawn.
export const lettering = document.fonts.load('400 20px Anton', 'Aāạ');
/// Draws a text at `px` pixels a line, in lines of not more than `most` pixels. The page and the export use the same picture.
export function drawText(canvas, { text: words, style, fill }, px, most = Infinity) {
  const s = STYLES[style] || STYLES.plain, c = canvas.getContext('2d');
  const rim = (s.rim || 0) * px, edge = Math.ceil(s.box ? px * 0.12 : rim + px * 0.04), font = s.font.replace('{}', px * (s.scale || 1));
  c.font = font;
  const lines = (words || ' ').split('\n').flatMap(l => wrap(c, l, most - edge * 2));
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
    c.fillStyle = fill || s.fill;
    c.fillText(l, canvas.width / 2, y);
  });
  return canvas;
}
/// Breaks a line that is too long, into lines of about the same length.
function wrap(c, line, most) {
  const all = c.measureText(line).width;
  if (all <= most) return [line];
  const aim = all / Math.ceil(all / most), out = [''];
  for (const word of line.split(' ')) {
    const now = out.at(-1), next = now ? `${now} ${word}` : word, long = c.measureText(next).width;
    if (now && (long > most || long - aim > aim - c.measureText(now).width)) out.push(word); else out[out.length - 1] = next;
  }
  return out;
}
/// Picture of the finished video, for sizes of texts
export const canvasSize = (e, { width, height }) => e.tall ? [1080, 1920] : [width, height];

export const addSticker = async (kind, data) => invoke('add_sticker', new Uint8Array(data), { headers: { kind } });

// Jobs

/// Turns a clip with its edits into what the export wants. `clean` leaves out all but the trim, `tall` is the shape of the video.
export async function part(c, e = c.edit || {}, clean = false, tall = e.tall) {
  const p = { path: c.id, from: e.from || 0, to: e.to || 0 };
  if (clean) return p;
  // A track can be muted without ever having had its volume changed.
  p.gains = Array.from({ length: Math.max(e.gains?.length || 0, e.muted?.length || 0) }, (_, i) => e.muted?.[i] ? 0 : e.gains?.[i] ?? 1);
  if (e.crop !== undefined) p.crop = e.crop;
  p.stickers = [];
  const items = (e.items || []).filter(i => i.sticker || i.text?.trim());
  await lettering;
  const [w, h] = items.length || e.captions?.lines.length ? canvasSize({ tall }, await invoke('clip_tracks', { id: c.id })) : [];
  const store = async canvas => addSticker('png', await (await new Promise(done => canvas.toBlob(done))).arrayBuffer());
  for (const i of items) {
    let { sticker: path, width } = i;
    if (!path) {
      const canvas = drawText(document.createElement('canvas'), i, Math.round(i.size * Math.min(w, h)));
      width = canvas.width / w;
      path = await store(canvas);
    }
    p.stickers.push({ path, from: i.from, to: i.to, x: i.x, y: i.y, width });
  }
  // What is cut away needs no picture.
  for (const { canvas, ...place } of pictures(e.captions, w, h)) if (place.to > p.from && (!p.to || place.from < p.to)) p.stickers.push({ path: await store(canvas), ...place });
  return p;
}
export const isEdited = (e = {}) => !!(e.from || e.to || e.tall || e.items?.length || e.captions?.lines.length || e.gains?.some(g => (g ?? 1) !== 1) || e.muted?.some(Boolean));

let running, over;
/// Ends when no job runs any more.
const idle = async () => { while (running) await over; };
/// Shows how far something is until it has ended, with a button to stop it. Answers what came of it, or nothing when it did not work.
export async function work(label, start, stop) {
  const bar = make('progress', { max: 1, value: 0, ariaLabel: label }), share = make('output', { textContent: '0%' }), progress = new window.__TAURI__.core.Channel();
  const box = make('div', { className: 'job', role: 'status' }, make('div', {}, make('h3', { textContent: label }), share), bar, square('close', 'Stop', stop));
  progress.onmessage = v => { bar.value = v; share.textContent = `${Math.round(v * 100)}%`; };
  document.body.append(box);
  try { return await start(progress); } catch (e) { if (e !== 'stopped') fail(`${label} did not work`)(e); } finally { box.remove(); }
}
/// Runs the job that `build` gives and shows how far it is. `seen` is told too, by whoever shows it in a place of its own. Answers what was made, or nothing when it was stopped.
export async function run(label, build, purpose, name, seen) {
  if (running) { toast('Still busy', `${running} is not done yet.`, true); return; }
  running = label;
  let end;
  over = new Promise(ok => { end = ok; });
  const bar = make('progress', { max: 1, value: 0, ariaLabel: label }), share = make('output', { textContent: '0%' });
  const box = make('div', { className: 'job', role: 'status' }, make('div', {}, make('h3', { textContent: label }), share), bar, square('close', 'Stop', () => invoke('stop_export')));
  // Below a dialog it could not be clicked, so it lives inside of it for as long as that is open.
  const above = seen ? undefined : [...document.querySelectorAll('dialog[open]')].at(-1);
  (above || document.body).append(box);
  above?.addEventListener('close', () => { if (box.isConnected) document.body.append(box); });
  const progress = new window.__TAURI__.core.Channel();
  progress.onmessage = v => { bar.value = v; share.textContent = `${Math.round(v * 100)}%`; seen?.(v); };
  try {
    const made = await invoke('export_clip', { job: await build(), purpose, name, progress }) || undefined;
    if (made) renew(made.id);
    return made;
  } catch (e) {
    if (e !== 'stopped') fail(`${label} did not work`)(e);
  } finally {
    running = undefined;
    end();
    box.remove();
  }
}
// Whoever closes the window twice is asked once.
addEventListener('leave', once(async () => {
  const yes = await dialog('', close => [make('h2', { textContent: 'Close and stop the export?' }), make('p', { textContent: `${running || 'An export'} is not done yet. Nothing of it is kept when you close now.` }),
    make('div', { className: 'buttons' }, make('button', { textContent: 'Keep going', onclick: () => close() }), make('button', { textContent: 'Close', className: 'danger', onclick: () => close(true) }))]);
  if (yes) invoke('window', { action: 'leave' });
  else ask({ type: 'stay' }).catch(() => {}); // or a Quit in the tray would still wait for the window
}));

const wantedName = c => (c.title || c.name).slice(0, 80);
const MB = 1048576, SIZES = [['0', 'Original'], ['10', '10 MB'], ['20', '20 MB'], ['50', '50 MB'], ['100', '100 MB']];
const FORMATS = [['sharper', 'Sharper'], ['everywhere', 'Plays everywhere']];
const formats = JSON.parse(localStorage.formats || '{}');
/// How a clip of a limited size is made for a place. Chosen once, it stays.
const formatFor = place => formats[place] ?? (place === 'discord' ? 'sharper' : 'everywhere');
const formatWords = { sharper: 'A better picture in the same size. Older iPhones and some other chats cannot play it.', everywhere: 'For older iPhones and chats other than Discord. The picture is softer.' };
const formatChoice = (place, onchange) => segments('Format', FORMATS, formatFor(place), v => { formats[place] = v; localStorage.formats = JSON.stringify(formats); onchange(); });
const isEven = () => localStorage.even !== '0';
const evenChoice = onchange => make('label', { className: 'even', title: 'Makes every clip as loud as other videos. The original stays as it is.' }, toggle('Even loudness', isEven(), v => { localStorage.even = v ? '1' : '0'; onchange(); }), 'Even loudness');
/// About how large the file gets
const guess = (c, seconds) => { const e = c.edit || {}, long = (e.to || seconds) - (e.from || 0); return seconds ? c.size * long / seconds : c.size; };

/// A new clip with only the trimmed part. The texts and the sound settings move along, so they can still be changed.
export async function saveTrim(c) {
  const e = c.edit || {};
  const made = await run('Saving the trim', async () => ({ parts: [await part(c, e, true)], separate: true }), 'trim', `${c.name} trim`);
  if (!made) return;
  const from = e.from || 0, shift = all => all.map(i => ({ ...i, from: Math.max(0, i.from - from), to: Math.min(i.to - from, made.seconds) })).filter(i => i.to > i.from), items = shift(e.items || []);
  const captions = e.captions && { ...e.captions, lines: shift(e.captions.lines) };
  const next = { ...e, items, captions, from: 0, to: 0 };
  const marks = c.marks?.map(m => ({ ...m, time: m.time - from })).filter(m => m.time >= 0 && m.time < made.seconds);
  await invoke('edit_clip', { id: made.id, what: { title: c.title ? `${c.title}, trimmed` : undefined, marks, edit: isEdited(next) ? next : undefined } });
  toast('Trim saved', `${clock(made.seconds)} as a new clip. The original stays as it is.`);
  await show();
  return made;
}

/// Says so when nothing can be made of a clip.
async function unusable(c, seconds) {
  if (seconds || await soundsOf(c) !== undefined) return false;
  toast('This clip cannot be read', 'The file is broken or not finished.', true);
  return true;
}

export const exportClip = once(async (c, seconds) => {
  if (await unusable(c, seconds)) return;
  return dialog('', close => {
    let size = '0';
    const about = make('div', { className: 'dim' }), format = make('div', {}, formatChoice('export', () => paint())), words = text('dim');
    const paint = () => { format.hidden = words.hidden = size === '0'; words.textContent = formatWords[formatFor('export')]; about.textContent = size === '0' ? `About ${megabytes(guess(c, seconds))}` : guess(c, seconds) > size * MB * 9 ? 'Long clips may lose a lot of quality at this size.' : `Not more than ${size} MB`; };
    paint();
    return [make('h2', { textContent: 'Export' }), make('p', { textContent: 'Saves the clip as you see it here, where you want it.' }), segments('File size', SIZES, size, v => { size = v; paint(); }), about, format, words, evenChoice(() => {}),
      make('div', { className: 'buttons' }, make('button', { textContent: 'Cancel', onclick: () => close() }), make('button', { className: 'main', textContent: 'Export', onclick: () => close(size) }))];
  }).then(async size => {
    if (size === undefined) return;
    const made = await run('Exporting', () => shareJob(c, size, formatFor('export')), 'export', wantedName(c));
    if (made) toast('Clip exported', `${made.name}, ${megabytes(made.bytes)}`, false, ['Show in folder', () => invoke('reveal_clip', { id: made.id })]);
  });
});

// Sharing: the same places as in the original. The file is made here, and the user drops it there.

const SITES = {
  youtube: ['YouTube', 'Drag the clip into the upload page.'],
  discord: ['Discord', 'Drag the clip into any chat, or paste it with Ctrl+V.', '20'],
  tiktok: ['TikTok', 'Drag the clip into the upload page of TikTok Studio.'],
  x: ['X', 'Drag the clip into your post or reply.'],
  facebook: ['Facebook', 'Drag the clip into a new post or a comment.'],
  reddit: ['Reddit', 'Drag the clip into the images and video part of your post.'],
};
export const siteName = s => SITES[s]?.[0] || 'Another program';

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
async function carry(e, box, id, img, title, detail) {
  const { canvas, high } = drawCard(img, title, detail), { wide, room } = CARD, r = box.getBoundingClientRect(), zoom = devicePixelRatio, k = r.width / wide;
  const part = (at, from, long, size) => (room + limit((at - from) / long) * size) / (size + room * 2);
  const { data } = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
  const headers = { id, width: canvas.width, height: canvas.height, 'grab-x': part(e.clientX, r.left, r.width, wide), 'grab-y': part(e.clientY, r.top, r.height, high),
    left: (r.left - room * k) * zoom, top: (r.top - room * k) * zoom, wide: (wide + room * 2) * k * zoom, still: matchMedia('(prefers-reduced-motion: reduce)').matches };
  box.classList.add('away');
  try {
    return await invoke('drag_clip', new Uint8Array(data.buffer), { headers: Object.fromEntries(Object.entries(headers).map(([n, v]) => [n, String(v)])) });
  } finally { box.classList.remove('away'); }
}
const limit = v => Math.max(0, Math.min(1, v));

/// How many sound tracks a clip has. Other programs and sites play only the first one. Nothing for a file that cannot be exported.
const soundsOf = c => invoke('clip_tracks', { id: c.id }).then(t => t.sounds.length, () => undefined);
const shareJob = async (c, size, format) => ({ parts: [await part(c)], tall: !!c.edit?.tall, max_bytes: size * MB, format: size === '0' ? 'everywhere' : format, even: isEven() });
/// Drags a clip out of the library. One with several sound tracks is given as the file that was prepared of it, if there is one.
export const grabClip = c => async e => {
  e.preventDefault();
  const box = e.currentTarget.closest('.clip').querySelector('.shot');
  // Asked for while the card is already in the hand, or it would come late.
  try {
    const apart = await soundsOf(c) > 1, made = apart && await invoke('prepared', { job: await shareJob(c, '0') });
    if (await carry(e, box, made ? made.id : c.id, box.querySelector('img'), c.label, megabytes(made ? made.bytes : c.size)) && apart && !made) toast('The clip has its sounds apart', 'Most programs play only the first one, the game. Share the clip to get a file with all of them.');
  } catch (err) { fail('The clip cannot be dragged')(err); }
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
  if (await unusable(c, seconds)) return;
  const sounds = await soundsOf(c), whole = !(sounds > 1);
  let site = localStorage.site in SITES ? localStorage.site : 'discord';
  const ready = {}, sizes = {}, failed = {};
  let open = true, job; // what is being prepared, and the promise of it
  const answer = dialog('share', close => {
    const list = make('div', { className: 'sites', role: 'group', ariaLabel: 'Where to' }, ...Object.entries(SITES).map(([k, [name]]) => make('button', { icon: k, data: { site: k }, onclick: () => { localStorage.site = site = k; paint(); } }, name)));
    const img = make('img', { crossOrigin: 'anonymous', src: address('thumb', c.id), alt: '', draggable: false, onerror: noPicture }), size = text('dim number'), state = make('output'), bar = make('progress', { max: 1, value: 0, ariaLabel: 'Preparing the clip' });
    const card = make('div', { className: 'print' }, make('div', { className: 'photo' }, img, make('time', { textContent: clock((c.edit?.to || seconds) - (c.edit?.from || 0)) }), make('div', { className: 'wait' }, state, bar)), make('footer', {}, text('cut', c.label), size));
    const slot = make('div', { className: 'place' }, card), how = text('how'), sizing = make('div'), choices = make('div', { className: 'choices' }), buttons = make('div', { className: 'buttons' });
    const now = () => sizes[site] ?? SITES[site][2] ?? '0', key = () => `${now()} ${now() === '0' ? '' : formatFor(site)} ${isEven()}`, file = () => ready[key()] || (now() === '0' && whole && !(sounds && isEven()) && !isEdited(c.edit) ? { id: c.id, bytes: c.size } : undefined);
    leaning(card);
    const given = async () => {
      await edit(c, { shared: site });
      dispatchEvent(new CustomEvent('shared', { detail: c.id }));
    };
    card.ondragstart = async e => {
      e.preventDefault();
      const f = file();
      if (!f) return;
      card.onpointerleave();
      slot.classList.add('out');
      try {
        if (await carry(e, card, f.id, img, c.label, megabytes(f.bytes))) {
          given();
          card.classList.add('landed');
          how.textContent = 'Dropped. Drag it again for another place.';
          setTimeout(() => card.classList.remove('landed'), 700);
        }
      } catch (err) { fail('The clip cannot be dragged')(err); }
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
        ready[k] = await invoke('prepared', { job: await shareJob(c, s, format) }).catch(() => {}) || undefined;
        await idle();
        mine.runs = true;
        progress();
        ready[k] ||= !mine.stopped && open && await run('Preparing the clip', () => shareJob(c, s, format), 'share', wantedName(c), v => { mine.done = v; progress(); if (mine.stopped) invoke('stop_export'); /* the first one may have come before the work began */ });
        if (!ready[k] && !mine.stopped && open) failed[k] = true;
      } catch (e) { failed[k] = readable(e); }
      job = undefined;
      const made = ready[k];
      if (!open) return made && toast('Clip ready to share', `${made.name}, ${megabytes(made.bytes)}`, false, ['Show in folder', () => invoke('reveal_clip', { id: made.id }).catch(fail('Folder not opened'))]);
      paint();
    }
    const progress = () => { const v = job?.key === key() ? job.done || 0 : 0; bar.value = v; state.textContent = running && !job?.runs ? 'Another clip comes first' : `Preparing ${Math.round(v * 100)}%`; };
    let segment, limited;
    const hint = text('dim');
    function paint() {
      const [name, words] = SITES[site], s = now(), k = key(), f = file(), bad = !f && failed[k];
      for (const b of list.children) b.ariaPressed = b.dataset.site === site;
      if (segment !== site) sizing.replaceChildren(segments('File size', SIZES, s, v => { sizes[site] = v; paint(); }));
      if (segment !== site || limited !== (s !== '0')) choices.replaceChildren(...s === '0' ? [] : [formatChoice(site, paint)], evenChoice(paint), hint);
      hint.textContent = s === '0' ? '' : formatWords[formatFor(site)];
      limited = s !== '0';
      segment = site;
      card.draggable = !!f;
      card.classList.toggle('waits', !f);
      card.classList.toggle('bad', !!bad);
      size.textContent = f ? megabytes(f.bytes) : s === '0' ? 'Original' : `up to ${s} MB`;
      progress();
      if (bad) state.textContent = 'Not ready';
      how.textContent = bad ? (bad === true ? 'The file could not be made.' : bad) : words;
      buttons.replaceChildren(...bad ? [make('button', { className: 'main', onclick: () => { delete failed[k]; prepare(); } }, 'Try again')] : [
        make('button', { icon: 'folder', disabled: !f, onclick: () => invoke('reveal_clip', { id: f.id }).catch(fail('Folder not opened')) }, 'Show in folder'),
        make('button', { icon: 'copy', className: site === 'discord' ? 'main' : '', disabled: !f, onclick: () => invoke('copy_clip', { id: f.id }).then(() => { toast('Clip copied', 'Paste it with Ctrl+V.'); given(); }, fail('Not copied')) }, 'Copy file'),
        site !== 'discord' && make('button', { className: 'main', icon: 'leave', disabled: !f, onclick: () => { invoke('reveal_clip', { id: f.id }); invoke('open_site', { site }).then(given, fail('Page not opened')); } }, `Open ${name}`),
      ].filter(Boolean));
      if (!f && !bad && (!job || job.key !== k)) prepare();
    }
    paint();
    return [make('header', {}, make('h2', { textContent: 'Share your clip' }), square('close', 'Close', () => close())), list, make('div', { className: 'stage' }, slot, how), make('div', { className: 'foot' }, sizing, choices, buttons)];
  });
  answer.then(() => { open = false; });
  return answer;
});

// A file that is dropped on the window would be opened instead of the page.
for (const e of ['dragover', 'drop']) addEventListener(e, ev => { if (ev.dataTransfer.types.includes('Files')) { ev.preventDefault(); ev.dataTransfer.dropEffect = 'none'; } });

// Montage

export function montage(chosen) {
  let list = [...chosen], held;
  const job = { join: 'cut', height: 0, fps: 0, tall: false, music: null, music_gain: 0.5 };
  return dialog('montage', close => {
    const rows = make('ol'), sum = text('dim'), music = text('cut dim', 'None');
    const move = (from, to) => { if (to < 0 || to >= list.length || to === from) return; list.splice(to, 0, ...list.splice(from, 1)); paint(); rows.children[to].focus(); };
    const paint = () => {
      sum.textContent = `${list.length} clips. Each one is as you trimmed it in the editor.`;
      go.disabled = list.length < 2;
      rows.replaceChildren(...list.map((c, i) => {
        const e = c.edit || {}, length = text('number dim', e.to || e.from ? 'Trimmed' : '');
        details(c.id).then(async d => { if (d.seconds) length.textContent = clock((e.to || d.seconds) - (e.from || 0)); else if (await soundsOf(c) === undefined) length.textContent = 'Cannot be read'; });
        const li = make('li', { draggable: true, tabIndex: 0, ariaLabel: `${c.label}, ${i + 1} of ${list.length}. Arrow keys move it.` }, text('number', i + 1), make('img', { src: address('thumb', c.id), alt: '', draggable: false, onerror: noPicture }), text('cut', c.label), length, square('close', `Leave out ${c.label}`, () => { list = list.filter(x => x !== c); paint(); }));
        li.ondragstart = e => { held = c; e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/plain', ''); };
        li.ondragover = e => { if (!held) return; e.preventDefault(); if (held !== c) { li.classList.add('here'); } };
        li.ondragleave = () => li.classList.remove('here');
        li.ondrop = e => { e.preventDefault(); if (held) move(list.indexOf(held), i); held = undefined; };
        li.ondragend = () => { held = undefined; };
        li.onkeydown = e => { const to = { ArrowUp: i - 1, ArrowDown: i + 1 }[e.key]; if (to !== undefined) { e.preventDefault(); move(i, to); } };
        return li;
      }));
    };
    const go = make('button', { className: 'main', textContent: 'Create montage', onclick: () => close(true) });
    const pick = make('button', { icon: 'media', onclick: () => job.music ? menu(pick, [['Choose another file', 'folder', load], ['No music', 'close', () => { job.music = null; music.textContent = 'None'; }]]) : load() }, 'Music');
    const load = () => invoke('pick_music').then(p => { if (p) { job.music = p; music.textContent = p.split('\\').pop(); } }, fail('Music not opened'));
    const row = (label, control) => make('label', { className: 'stack' }, text('dim', label), control);
    paint();
    return [make('header', {}, make('h2', { textContent: 'Create montage' }), square('close', 'Close', () => close())), sum, rows,
      make('div', { className: 'options' }, row('Between clips', choose('Between clips', [['cut', 'Cut'], ['blend', 'Blend'], ['fade', 'Through black']], 'cut', v => { job.join = v; })),
        row('Resolution', choose('Resolution', [['0', 'As the first clip'], ['720', '720p'], ['1080', '1080p'], ['1440', '1440p']], '0', v => { job.height = Number(v); })),
        row('Frames per second', choose('Frames per second', [['0', 'As the first clip'], ['30', '30'], ['60', '60']], '0', v => { job.fps = Number(v); })),
        row('Shape', choose('Shape', [['', 'Original'], ['1', '9:16']], '', v => { job.tall = !!v; }))),
      make('div', { className: 'music' }, pick, music),
      make('div', { className: 'buttons' }, make('button', { textContent: 'Cancel', onclick: () => close() }), go)];
  }).then(async yes => {
    if (!yes) return;
    const d = new Date(), two = n => String(n).padStart(2, '0');
    const name = `Montage ${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())} ${two(d.getHours())}-${two(d.getMinutes())}-${two(d.getSeconds())}`;
    const made = await run('Creating the montage', async () => ({ ...job, parts: await Promise.all(list.map(async c => {
      if (await soundsOf(c) === undefined) throw `${c.label} cannot be read. Leave it out and try again.`;
      return part(c, c.edit || {}, false, job.tall);
    })) }), 'montage', name);
    if (!made) return;
    toast('Montage created', `${clock(made.seconds)}, ${megabytes(made.bytes)}`);
    await show();
    return library.clips.find(c => c.id === made.id);
  });
}

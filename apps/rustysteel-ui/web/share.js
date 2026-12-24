// New files out of clips: saving, exporting and sharing. The work is done by a process of its own, one job after the other.
import { ask, choose, dialog, fail, invoke, make, menu, segments, square, text, toast } from './ui.js';
import { address, clock, edit, library, megabytes, renew, show } from './moments.js';

// Texts and pictures on a video

/// The looks of the original: a thin rim, a thick one, a box, and yellow. Sizes are parts of the shorter side of the video.
export const STYLES = {
  plain: { name: 'White with a rim', font: '400 {}px Impact, sans-serif', fill: '#fff', rim: 0.06, size: 0.093 },
  loud: { name: 'Large with a thick rim', font: '400 {}px Impact, sans-serif', fill: '#fff', rim: 0.05, size: 0.194 },
  box: { name: 'White on black', font: '700 {}px Arial, sans-serif', fill: '#fff', box: '#000', size: 0.056 },
  yellow: { name: 'Yellow with a rim', font: '400 {}px Impact, sans-serif', fill: '#ffc700', rim: 0.06, size: 0.093 },
};
/// Draws a text at `px` pixels a line. The page and the export use the same picture.
export function drawText(canvas, { text: words, style }, px) {
  const s = STYLES[style] || STYLES.plain, c = canvas.getContext('2d'), lines = (words || ' ').split('\n');
  const rim = (s.rim || 0) * px, edge = Math.ceil(s.box ? px * 0.12 : rim + px * 0.04), font = s.font.replace('{}', px);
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
  const p = { path: c.id, from: e.from || 0, to: e.to || 0 };
  if (clean) return p;
  // A track can be muted without ever having had its volume changed.
  p.gains = Array.from({ length: Math.max(e.gains?.length || 0, e.muted?.length || 0) }, (_, i) => e.muted?.[i] ? 0 : e.gains?.[i] ?? 1);
  if (e.crop !== undefined) p.crop = e.crop;
  p.stickers = [];
  const items = (e.items || []).filter(i => i.sticker || i.text?.trim());
  const [w, h] = items.length ? canvasSize({ tall }, await invoke('clip_tracks', { id: c.id })) : [];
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

let running;
/// Runs the job that `build` gives and shows how far it is. Answers what was made, or nothing when it was stopped.
export async function run(label, build, purpose, name) {
  if (running) { toast('Still busy', `${running} is not done yet.`, true); return; }
  running = label;
  const bar = make('progress', { max: 1, value: 0, ariaLabel: label }), share = make('output', { textContent: '0%' });
  const box = make('div', { className: 'job', role: 'status' }, make('div', {}, make('h3', { textContent: label }), share), bar, square('close', 'Stop', () => invoke('stop_export')));
  // Below a dialog it could not be clicked, so it lives inside of it for as long as that is open.
  const over = [...document.querySelectorAll('dialog[open]')].at(-1);
  (over || document.body).append(box);
  over?.addEventListener('close', () => { if (box.isConnected) document.body.append(box); });
  const progress = new window.__TAURI__.core.Channel();
  progress.onmessage = v => { bar.value = v; share.textContent = `${Math.round(v * 100)}%`; };
  try {
    const made = await invoke('export_clip', { job: await build(), purpose, name, progress }) || undefined;
    if (made) renew(made.id);
    return made;
  } catch (e) {
    if (e !== 'stopped') fail(`${label} did not work`)(e);
  } finally {
    running = undefined;
    box.remove();
  }
}
addEventListener('leave', async () => {
  const yes = await dialog('', close => [make('h2', { textContent: 'Close and stop the export?' }), make('p', { textContent: `${running || 'An export'} is not done yet. Nothing of it is kept when you close now.` }),
    make('div', { className: 'buttons' }, make('button', { textContent: 'Keep going', onclick: () => close() }), make('button', { textContent: 'Close', className: 'danger', onclick: () => close(true) }))]);
  if (yes) invoke('window', { action: 'leave' });
  else ask({ type: 'stay' }).catch(() => {}); // or a Quit in the tray would still wait for the window
});

const wantedName = c => (c.title || c.name).slice(0, 80);
const MB = 1048576, SIZES = [['0', 'Original'], ['10', '10 MB'], ['25', '25 MB'], ['50', '50 MB'], ['100', '100 MB']];
/// About how large the file gets
const guess = (c, seconds) => { const e = c.edit || {}, long = (e.to || seconds) - (e.from || 0); return seconds ? c.size * long / seconds : c.size; };

/// A new clip with only the trimmed part. The texts and the sound settings move along, so they can still be changed.
export async function saveTrim(c) {
  const e = c.edit || {};
  const made = await run('Saving the trim', async () => ({ parts: [await part(c, e, true)], separate: true }), 'trim', `${c.name} trim`);
  if (!made) return;
  const from = e.from || 0, items = (e.items || []).map(i => ({ ...i, from: Math.max(0, i.from - from), to: Math.min(i.to - from, made.seconds) })).filter(i => i.to > i.from);
  const next = { ...e, items, from: 0, to: 0 };
  const marks = c.marks?.map(m => ({ ...m, time: m.time - from })).filter(m => m.time >= 0 && m.time < made.seconds);
  await invoke('edit_clip', { id: made.id, what: { title: c.title ? `${c.title}, trimmed` : undefined, marks, edit: isEdited(next) ? next : undefined } });
  toast('Trim saved', `${clock(made.seconds)} as a new clip. The original stays as it is.`);
  await show();
  return made;
}

export function exportClip(c, seconds) {
  return dialog('', close => {
    let size = '0';
    const about = text('dim');
    const paint = () => { about.textContent = size === '0' ? `About ${megabytes(guess(c, seconds))}` : guess(c, seconds) > size * MB * 9 ? 'Long clips may lose a lot of quality at this size.' : `Not more than ${size} MB`; };
    paint();
    return [make('h2', { textContent: 'Export' }), make('p', { textContent: 'Saves the clip as you see it here, where you want it.' }), segments('File size', SIZES, size, v => { size = v; paint(); }), about,
      make('div', { className: 'buttons' }, make('button', { textContent: 'Cancel', onclick: () => close() }), make('button', { className: 'main', textContent: 'Export', onclick: () => close(size) }))];
  }).then(async size => {
    if (size === undefined) return;
    const made = await run('Exporting', async () => ({ parts: [await part(c)], tall: !!c.edit?.tall, max_bytes: size * MB }), 'export', wantedName(c));
    if (made) toast('Clip exported', `${made.name}, ${megabytes(made.bytes)}`, false, ['Show in folder', () => invoke('reveal_clip', { id: made.id })]);
  });
}

// Sharing: the same places as in the original. The file is made here, and the user drops it there.

const SITES = {
  youtube: ['YouTube', 'Drag the clip into the upload page.'],
  discord: ['Discord', 'Drag the clip into any chat, or paste it with Ctrl+V.', '10'],
  tiktok: ['TikTok', 'Drag the clip into the upload page of TikTok Studio.'],
  x: ['X', 'Drag the clip into your post or reply.'],
  facebook: ['Facebook', 'Drag the clip into a new post or a comment.'],
  reddit: ['Reddit', 'Drag the clip into the images and video part of your post.'],
};
export const siteName = s => SITES[s]?.[0] || 'Another program';

/// Takes hold of a clip so that it can be dropped on another program.
export const grab = (id, taken) => e => {
  e.preventDefault();
  invoke('drag_clip', { id }).then(ok => ok && taken?.()).catch(fail('The clip cannot be dragged'));
};
/// How many sound tracks a clip has. Other programs and sites play only the first one. 0 for a file that cannot be exported.
const soundsOf = c => invoke('clip_tracks', { id: c.id }).then(t => t.sounds.length, () => 0);
const shareJob = async (c, size) => ({ parts: [await part(c)], tall: !!c.edit?.tall, max_bytes: size * MB });
/// The same for a clip of the library. One with several sound tracks is given as the file that was prepared of it, if there is one.
export const grabClip = c => async e => {
  e.preventDefault();
  try {
    const apart = await soundsOf(c) > 1, made = apart && await invoke('prepared', { job: await shareJob(c, 0) });
    if (await invoke('drag_clip', { id: made ? made.id : c.id }) && apart && !made) toast('The clip has its sounds apart', 'Most programs play only the first one, the game. Share the clip to get a file with all of them.');
  } catch (err) { fail('The clip cannot be dragged')(err); }
};

export async function share(c, seconds) {
  const whole = await soundsOf(c) < 2;
  let site = localStorage.site in SITES ? localStorage.site : 'discord';
  const ready = {}, looked = {}, sizes = {};
  let busy = false;
  return dialog('share', close => {
    const list = make('div', { className: 'sites', role: 'group', ariaLabel: 'Where to' }), body = make('div', { className: 'body' });
    const given = async () => {
      await edit(c, { shared: site });
      dispatchEvent(new CustomEvent('shared', { detail: c.id }));
    };
    const paint = () => {
      const [name, how, first = '0'] = SITES[site], size = sizes[site] ?? first, file = ready[size] || (size === '0' && whole && !isEdited(c.edit) ? { id: c.id, bytes: c.size } : undefined);
      if (!file && !looked[size]) {
        looked[size] = true;
        shareJob(c, size).then(job => invoke('prepared', { job })).then(made => { if (made) { ready[size] ||= made; paint(); } }).catch(() => {}); // it is made anew then
      }
      for (const b of list.children) b.ariaPressed = b.dataset.site === site;
      const tile = make('div', { className: `tile${file ? '' : ' waits'}`, draggable: !!file }, make('img', { src: address('thumb', c.id), alt: '', draggable: false }), text('', file ? `Drag me, ${megabytes(file.bytes)}` : 'Not ready yet'));
      if (file) tile.ondragstart = grab(file.id, given);
      body.replaceChildren(make('h3', { textContent: `Share on ${name}` }), text('dim', how),
        make('label', { className: 'stack' }, text('dim', 'File size'), segments('File size', SIZES, size, v => { sizes[site] = v; paint(); })), tile,
        make('div', { className: 'buttons' }, ...file ? [
          make('button', { icon: 'copy', onclick: () => invoke('copy_clip', { id: file.id }).then(() => { toast('Clip copied', 'Paste it with Ctrl+V.'); given(); }, fail('Not copied')) }, 'Copy file'),
          make('button', { icon: 'folder', onclick: () => invoke('reveal_clip', { id: file.id }).catch(fail('Folder not opened')) }, 'Show in folder'),
          site !== 'discord' && make('button', { className: 'main', icon: 'leave', onclick: () => { invoke('reveal_clip', { id: file.id }); invoke('open_site', { site }).then(given, fail('Page not opened')); } }, `Open ${name}`),
        ].filter(Boolean) : [make('button', { className: 'main', textContent: 'Prepare file', disabled: busy, onclick: async e => {
          e.target.disabled = busy = true;
          const made = await run('Preparing the clip', () => shareJob(c, size), 'share', wantedName(c));
          busy = false;
          if (made) ready[size] = made;
          if (made && !body.closest('dialog')?.open) toast('Clip ready to share', `${made.name}, ${megabytes(made.bytes)}`, false, ['Show in folder', () => invoke('reveal_clip', { id: made.id }).catch(fail('Folder not opened'))]);
          paint();
        } })]));
    };
    list.append(...Object.entries(SITES).map(([k, [name]]) => make('button', { data: { site: k }, textContent: name, onclick: () => { localStorage.site = site = k; paint(); } })));
    paint();
    return [make('header', {}, make('h2', { textContent: 'Share your clip' }), square('close', 'Close', () => close())), list, body];
  });
}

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
        invoke('clip_details', { id: c.id }).then(d => { if (d.seconds) length.textContent = clock((e.to || d.seconds) - (e.from || 0)); });
        const li = make('li', { draggable: true, tabIndex: 0, ariaLabel: `${c.label}, ${i + 1} of ${list.length}. Arrow keys move it.` }, text('number', i + 1), make('img', { src: address('thumb', c.id), alt: '', draggable: false }), text('cut', c.label), length, square('close', `Leave out ${c.label}`, () => { list = list.filter(x => x !== c); paint(); }));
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
    const made = await run('Creating the montage', async () => ({ ...job, parts: await Promise.all(list.map(c => part(c, c.edit || {}, false, job.tall))) }), 'montage', name);
    if (!made) return;
    toast('Montage created', `${clock(made.seconds)}, ${megabytes(made.bytes)}`);
    await show();
    return library.clips.find(c => c.id === made.id);
  });
}

import { currentLanguage, t as tr } from './i18n.js';
// The player and editor of one clip. Its order is the one of SteelSeries Moments: facts on top, the video, what belongs to the
// clip on the right, the buttons, and below them a track for the picture and one for each sound.
import { icon } from './icons.js';
import { choose, fail, invoke, make, menu, popover, redraw, segments, shutPopup, slider, square, text, toast, unseen } from './ui.js';
import { address, clock, details, discard, edit, fill, found, lost, megabytes, reach, retitle, reveal, saved, star } from './moments.js';
import { playback } from './playback.js';
import { STYLES, addSticker, canvasSize, drawText, exportClip, isEdited, lettering, saveTrim, share, siteName } from './share.js';

// The channels of the mixer, in its order. A clip has a sound track for each, so that every one can be made louder, quieter or silent.
const NAMES = { game: 'Game', chat: 'Chat', media: 'Media', aux: 'Aux', mic: 'Mic', mix: tr("editor.sound", "Sound") }, ORDER = Object.keys(NAMES);
const kind = (name, i) => ({ game: 'game', chat: 'chat', media: 'media', aux: 'aux', mic: 'mic', microphone: 'mic', sound: 'mix' })[name.toLowerCase()] || ['game', 'chat', 'mic', 'media', 'aux'][i];
// What is said should lie this many dB over the game. A voice quieter than FAINT is only the noise of the room.
const VOICES = ['chat', 'mic'], ABOVE = 4, FAINT = -45;
const percent = v => `${Math.round(v * 100)}%`;
const limit = (v, a, b) => Math.max(a, Math.min(b, v));

/// Calls `move` with the way since the press, until the button is up.
function drag(e, move, done) {
  if (e.button) return;
  e.preventDefault();
  e.stopPropagation();
  const { clientX: x, clientY: y, currentTarget: t, pointerId } = e;
  t.setPointerCapture(pointerId);
  t.onpointermove = m => move(m.clientX - x, m.clientY - y, m);
  t.onlostpointercapture = () => { t.onpointermove = t.onlostpointercapture = null; done?.(); };
}

export async function play(c) {
  document.getElementById('viewer')?.leave();
  const all = found(), at = all.indexOf(c), step = n => all[at + n] && play(all[at + n]);
  const e = { from: 0, to: 0, tall: false, crop: 0.5, ...structuredClone(c.edit || {}) };
  e.gains ||= [];
  e.muted ||= [];
  e.items ||= [];
  let fps = 60, seconds = 0, info = { width: 1920, height: 1080, sounds: [] }, chosen, sound, dirty, closed = false, broken = false, retry, abortPictures, last = -1, raf = 0;

  const video = make('video', { crossOrigin: 'anonymous', src: address('video', c.id), autoplay: true, muted: true });
  const player = { volume: Number(localStorage.volume ?? 1), muted: localStorage.muted === '1' };
  const end = () => e.to || seconds;

  // Saved a moment after the last change, and when the clip is left
  let unsaved = false, titleUnsaved = false, aboutUnsaved = false, tagsUnsaved = false, refused = 0;
  const save = () => {
    clearTimeout(dirty);
    dirty = undefined;
    unsaved = false;
    return edit(c, { edit: isEdited(e) ? structuredClone(e) : {} }).then(ok => { if (ok === false) { unsaved = true; refused++; } return ok; });
  };
  const changed = () => { clearTimeout(dirty); unsaved = true; dirty = setTimeout(save, 600); saveButton.disabled = !(e.from || e.to); };
  const flush = async () => {
    for (;;) {
      const before = refused;
      const work = [];
      if (dirty !== undefined || unsaved) work.push(save());
      if (titleUnsaved) work.push(saveTitle());
      if (aboutUnsaved) work.push(saveAbout());
      if (tagsUnsaved) work.push(saveTags());
      const results = await Promise.all(work);
      await saved();
      if (results.includes(false) || refused !== before) return false;
      if (dirty === undefined && !unsaved && !titleUnsaved && !aboutUnsaved && !tagsUnsaved) return true;
      if (closed) return false;
    }
  };

  // Playing

  // Whether the end of the trim stopped the player, or "Go to end" took it there. Each seek ends that.
  let atTrimEnd = false;
  const jump = s => { atTrimEnd = false; video.currentTime = limit(s, 0, Math.max(0, seconds - 0.5 / fps)); last = video.currentTime; paint(); };
  const number = () => Math.floor(video.currentTime * fps + 0.01);
  // The middle of a picture, so that rounding never shows the one beside it
  const frame = n => { video.pause(); jump((number() + n + 0.5) / fps); };
  // Refused when a pause or an error comes first, and `onerror` tells about that.
  const start = () => { video.play().catch(() => {}); };
  const toggle = () => {
    if (video.error) { tries = 0; ran = true; return again(); }
    if (!video.paused) return video.pause();
    // At the end it starts again at the start of the trim. Past the trim it plays on from there.
    const t = video.currentTime, atClipEnd = seconds > 0 && (video.ended || t >= seconds - 1.5 / fps);
    if (atClipEnd || e.to && (atTrimEnd || t >= e.to - 0.5 / fps - 1e-4 && t < e.to)) jump(e.from);
    start();
  };
  const swap = (b, name, label) => { b.replaceChildren(icon(name)); b.ariaLabel = b.title = label; };
  const go = square('pause', tr("editor.pause", "Pause"), toggle, 'play main');
  video.onplay = () => { ran = true; swap(go, 'pause', tr("editor.pause", "Pause")); wake(); };
  video.onpause = () => { swap(go, 'play', tr("editor.play", "Play")); if (!closed) tick(); wake(); };
  video.onended = () => { if (!closed) tick(); wake(); };
  // Draws where the seek really ended, unless a newer one is on its way.
  video.onseeked = () => { if (!closed && !video.seeking) { last = video.currentTime; paint(); } };
  const loud = slider({ least: 0, most: 1, step: 0.02, value: player.volume, label: tr("editor.volume_of_the_player", "Volume of the player"), write: percent, oninput: v => { player.volume = v; player.muted = false; level(); } });
  const mute = square('sound', tr("editor.mute_playback", "Mute playback"), () => { player.muted = !player.muted; level(); });
  const level = () => {
    swap(mute, player.muted ? 'muted' : 'sound', player.muted ? tr("editor.unmute_playback", "Unmute playback") : tr("editor.mute_playback", "Mute playback"));
    loud.set(player.muted ? 0 : player.volume);
    localStorage.volume = player.volume;
    localStorage.muted = player.muted ? '1' : '0';
    sound?.volume(player.muted ? 0 : player.volume);
  };
  const mix = i => sound?.gain(i, e.muted[i] ? 0 : e.gains[i] ?? 1);
  // Windows takes the decoder away when the graphics driver or a screen changes, for example as a game ends. The clip is fine then,
  // and is opened again where it was. `ran` is whether it was playing.
  const DECODE = 3, PAUSES = [0, 500, 2000];
  let tries = 0, failed = 0, ran = true;
  const again = () => {
    const at = video.currentTime;
    video.autoplay = ran;
    video.load();
    video.currentTime = at;
  };
  video.onerror = async () => {
    if (closed) return;
    const { code, message } = video.error, now = performance.now();
    invoke('note', { text: `clip at ${video.currentTime.toFixed(2)} s, error ${code}: ${message}` }).catch(() => {});
    const gone = await lost(c);
    if (closed || !video.error) return;
    if (!gone && code === DECODE) {
      if (now - failed > 10000) tries = 0;
      failed = now;
      if (tries < PAUSES.length) { clearTimeout(retry); retry = setTimeout(() => { if (!closed && video.error) again(); }, PAUSES[tries++]); return; }
      return toast(tr("editor.this_clip_stopped_playing", "This clip stopped playing"), tr("editor.windows_could_not_decode_it_press_play_to_try_again", "Windows could not decode it. Press play to try again."), true);
    }
    if (!gone) return toast(tr("editor.this_clip_cannot_be_played", "This clip cannot be played"), tr("editor.the_file_is_broken_or_windows_cannot_play_its_format", "The file is broken, or Windows cannot play its format."), true);
    toast(tr("editor.this_clip_is_gone", "This clip is gone"), tr("editor.its_file_was_deleted_or_moved", "Its file was deleted or moved."), true);
    close();
  };

  // The video, and what lies on it

  const items = make('div', { className: 'items' });
  const canvas = make('div', { className: 'canvas' }, items), film = make('div', { className: 'film' }, video, canvas), screen = make('div', { className: 'screen' }, film);
  screen.onclick = ev => { if (ev.target === video || ev.target === items) { if (chosen) select(); else toggle(); } };
  const shape = () => {
    const w = screen.clientWidth, h = screen.clientHeight, r = info.width / info.height, wide = Math.min(w, h * r);
    film.style.width = `${wide}px`;
    film.style.height = `${wide / r}px`;
    const part = e.tall ? Math.min(1, 9 / 16 / r) : 1;
    canvas.style.width = `${part * 100}%`;
    canvas.style.left = `${(1 - part) * e.crop * 100}%`;
    canvas.classList.toggle('tall', e.tall);
    canvas.title = e.tall ? tr("editor.drag_to_choose_the_part_that_is_kept", "Drag to choose the part that is kept") : '';
  };
  canvas.onpointerdown = ev => {
    if (!e.tall || ev.target !== items) return;
    const was = e.crop, room = film.clientWidth - canvas.clientWidth;
    drag(ev, dx => { if (room > 0) { e.crop = limit(was + dx / room, 0, 1); shape(); } }, changed);
  };
  const outside = new ResizeObserver(() => { shape(); rule(); mark(); });
  outside.observe(screen);
  // The colours of the sounds depend on the theme.
  const themed = new MutationObserver(() => waves.forEach(w => w.paint?.()));
  themed.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });

  const itemName = i => i.text !== undefined ? i.text.split('\n')[0] || tr("editor.text", "Text") : i.name || tr("editor.picture", "Picture");
  /// Places one text or picture on the video.
  function place(i) {
    const box = items.querySelector(`[data-id="${i.id}"]`), [w, h] = canvasSize(e, info);
    if (!box) return;
    if (i.text !== undefined) i.width = drawText(box.firstChild, i, Math.round(i.size * Math.min(w, h))).width / w;
    box.style.width = `${i.width * 100}%`;
    box.style.left = `${i.x * 100}%`;
    box.style.top = `${i.y * 100}%`;
  }
  function drawItems() {
    items.replaceChildren(...e.items.map(i => {
      const look = i.text !== undefined ? make('canvas') : make('img', { src: address('sticker', i.sticker), alt: '', draggable: false });
      const corner = make('i', { className: 'corner' });
      const box = make('div', { className: 'item', data: { id: i.id }, tabIndex: 0, role: 'group', ariaLabel: tr("editor.value_arrow_keys_move_it_plus_and_minus_change_the_size", "{item}. Arrow keys move it, plus and minus change the size.", { item: itemName(i) }) }, look, corner);
      const scale = by => { if (i.text !== undefined) i.size = limit(i.size * by, 0.02, 1.5); else i.width = limit(i.width * by, 0.02, 2); place(i); };
      box.onpointerdown = ev => {
        select(i);
        const { x, y } = i, size = i.size, width = i.width, r = canvas.getBoundingClientRect(), half = Math.max(8, box.offsetWidth / 2);
        if (ev.target === corner) drag(ev, dx => { const by = Math.max(0.1, 1 + dx / half); i.size = size; i.width = width; scale(by); }, changed);
        else drag(ev, (dx, dy) => { i.x = limit(x + dx / r.width, 0, 1); i.y = limit(y + dy / r.height, 0, 1); place(i); }, changed);
      };
      box.onkeydown = ev => {
        const way = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[ev.key], by = { '+': 1.05, '=': 1.05, '-': 1 / 1.05 }[ev.key];
        if (way) { i.x = limit(i.x + way[0] / 100, 0, 1); i.y = limit(i.y + way[1] / 100, 0, 1); place(i); } else if (by) scale(by); else if (ev.key === 'Delete') return remove(i); else return;
        ev.preventDefault();
        ev.stopPropagation();
        changed();
      };
      box.onfocus = () => chosen === i || select(i);
      return box;
    }));
    e.items.forEach(place);
    select(chosen && e.items.find(i => i.id === chosen.id));
  }
  function select(i) {
    chosen = i;
    for (const b of box.querySelectorAll('[data-id]')) b.classList.toggle('chosen', b.dataset.id === i?.id);
    words.hidden = !i;
    if (!i) return paint();
    const isText = i.text !== undefined, input = isText && make('textarea', { value: i.text, rows: 2, ariaLabel: tr("editor.text", "Text"), maxLength: 200, spellcheck: false });
    if (input) input.oninput = () => { i.text = input.value; place(i); for (const l of timeline.querySelectorAll(`[data-id="${i.id}"] span`)) l.textContent = itemName(i); changed(); };
    words.lastChild.replaceChildren(...[input, isText && choose(tr("editor.style", "Style"), Object.entries(STYLES).map(([k, s]) => [k, s.name]), i.style, v => { i.style = v; place(i); changed(); }),
      make('div', { className: 'buttons' }, make('button', { icon: 'copy', onclick: () => add({ ...i, x: limit(i.x + 0.05, 0, 1), y: limit(i.y + 0.05, 0, 1) }) }, tr("editor.duplicate", "Duplicate")), make('button', { icon: 'bin', onclick: () => remove(i) }, tr("editor.remove", "Remove")))].filter(Boolean));
    paint();
  }
  function add(i) {
    // Near the end it begins earlier, so that there is time to read it.
    const long = i.to ? i.to - i.from : Math.min(4, end() - e.from), from = i.to ? i.from : limit(video.currentTime, e.from, end() - long);
    const item = { x: 0.5, y: 0.5, ...i, id: crypto.randomUUID(), from, to: Math.min(from + long, seconds) };
    e.items.push(item);
    chosen = item;
    rows();
    drawItems();
    changed();
    return item;
  }
  function remove(i) {
    e.items = e.items.filter(x => x !== i);
    chosen = undefined;
    rows();
    drawItems();
    changed();
  }
  const file = make('input', { type: 'file', accept: '.png,.gif,.jpg,.jpeg,.webp,.bmp', hidden: true });
  file.onchange = async () => {
    const f = file.files[0];
    file.value = '';
    if (!f) return;
    try {
      const sticker = await addSticker(f.name.split('.').pop(), await f.arrayBuffer());
      add({ sticker, name: f.name, width: 0.25 });
    } catch (err) { fail(tr("editor.picture_not_added", "Picture not added"))(err); }
  };
  const adding = make('button', { icon: 'plus', onclick: () => popover(adding, 'wide styles', make('h2', { textContent: tr("editor.choose_a_text_style", "Choose a text style") }),
    make('div', { className: 'looks' }, ...Object.entries(STYLES).map(([style, s]) => { const b = make('button', { ariaLabel: s.name, title: s.name }, drawText(make('canvas'), { text: tr("editor.text", "Text"), style }, style === 'loud' ? 64 : style === 'box' ? 34 : 44)); b.onclick = () => { b.closest('.pop').hidePopover(); add({ text: tr("editor.text", "Text"), style, size: s.size }); setTimeout(() => words.querySelector('textarea')?.select(), 50); }; return b; })),
    make('button', { icon: 'picture', onclick: ev => { ev.target.closest('.pop').hidePopover(); file.click(); } }, tr("editor.picture_or_gif_from_a_file", "Picture or GIF from a file"))) }, tr("editor.add_texts", "Add texts"));

  /// Brings the voices to where they are heard well over the game. A volume that the user has chosen stays.
  async function balance() {
    const levels = await invoke('clip_loudness', { id: c.id, from: e.from, to: e.to }), names = info.sounds.map(kind), game = names.indexOf('game');
    if (closed) return;
    const goal = !e.muted[game] && levels[game] !== null && levels[game] + 20 * Math.log10(e.gains[game] ?? 1) + ABOVE, set = {};
    names.forEach((n, i) => {
      if (!VOICES.includes(n) || e.gains[i] != null || e.muted[i] || levels[i] === null || levels[i] < FAINT || !Number.isFinite(goal) || Math.abs(goal - levels[i]) < 1) return;
      set[i] = limit(Math.round(10 ** ((goal - levels[i]) / 20) * 100) / 100, 0.1, 2);
    });
    const done = Object.entries(set);
    if (!done.length) return toast(tr("editor.nothing_to_balance", "Nothing to balance"), tr("editor.the_voices_fit_the_game_or_you_have_set_their_volumes_yourself", "The voices fit the game, or you have set their volumes yourself."));
    const put = f => { done.forEach(f); rows(); changed(); };
    put(([i, v]) => { e.gains[i] = v; });
    toast(tr("editor.voices_balanced", "Voices balanced"), `${done.map(([i, v]) => tr("editor.value_value", "{action} {track}", { action: NAMES[names[i]], track: percent(v) })).join(', ')}.`, false, [tr("editor.undo", "Undo"), () => { if (!closed) put(([i, v]) => { if (e.gains[i] === v) delete e.gains[i]; }); }]);
  }
  const balancing = make('button', { icon: 'mic', title: tr("editor.sets_the_volumes_of_the_voices_to_fit_the_game", "Sets the volumes of the voices to fit the game"), onclick: () => { balancing.disabled = true; balance().catch(fail(tr("editor.not_balanced", "Not balanced"))).finally(() => { balancing.disabled = false; }); } }, tr("editor.balance_voices", "Balance voices"));

  // The timeline

  const time = make('output'), whole = text('dim'), ruler = make('div', { className: 'ruler' }), head = make('i', { className: 'head' }), left = make('div', { className: 'names' }), lanes = make('div', { className: 'lanes' });
  const strip = make('canvas', { className: 'frames' }), marked = !!c.marks?.length;
  const marks = make('div', { className: 'marks', role: 'group', ariaLabel: tr("editor.events", "Events") }), timeline = make('div', { className: `timeline${marked ? ' marked' : ''}` }, left, lanes);
  const share01 = t => seconds ? t / seconds : 0;
  function paint() {
    const t = video.currentTime;
    time.textContent = clock(t);
    whole.textContent = ` / ${clock(seconds)}`;
    head.style.left = `${share01(t) * 100}%`;
    for (const b of items.children) { const i = e.items.find(x => x.id === b.dataset.id); b.hidden = !(i && (i.from <= t && t < i.to || i === chosen && video.paused)); }
  }
  const range = () => {
    lanes.style.setProperty('--a', `${share01(e.from) * 100}%`);
    lanes.style.setProperty('--b', `${(1 - share01(end())) * 100}%`);
    for (const h of lanes.querySelectorAll('.handle')) { const v = h.dataset.side === 'from' ? e.from : end(); h.ariaValueNow = v.toFixed(2); h.ariaValueText = tr("editor.value_seconds", "{seconds} seconds", { seconds: v.toFixed(2) }); }
  };
  /// Cuts lie between pictures, and at least a tenth of a second stays.
  function trim(side, t) {
    t = Math.round(t * fps) / fps;
    if (side === 'from') e.from = limit(t, 0, end() - 0.1); else { t = limit(t, e.from + 0.1, seconds); e.to = t >= seconds - 0.5 / fps ? 0 : t; }
    range();
    changed();
  }
  const timeAt = x => { const r = lanes.getBoundingClientRect(); return limit((x - r.left) / r.width, 0, 1) * seconds; };
  lanes.onpointerdown = ev => {
    const was = !video.paused;
    video.pause();
    jump(timeAt(ev.clientX));
    drag(ev, (dx, dy, m) => jump(timeAt(m.clientX)), () => { if (was) start(); });
  };
  const handle = (side, label) => {
    const h = make('div', { className: 'handle', data: { side }, role: 'slider', tabIndex: 0, ariaLabel: label, ariaValueMin: 0, title: `${label} (${side === 'from' ? 'I' : 'O'})` });
    h.onpointerdown = ev => { video.pause(); drag(ev, (dx, dy, m) => { trim(side, timeAt(m.clientX)); jump(side === 'from' ? e.from + 0.5 / fps : end() - 0.5 / fps); }); };
    h.onkeydown = ev => { const n = { ArrowLeft: -1, ArrowRight: 1 }[ev.key]; if (!n) return; ev.preventDefault(); ev.stopPropagation(); trim(side, (side === 'from' ? e.from : end()) + n * (ev.shiftKey ? 1 : 1 / fps)); jump(side === 'from' ? e.from + 0.5 / fps : end() - 0.5 / fps); };
    return h;
  };
  const waves = [], silent = [];
  const nothing = i => waves[i].after(text('none', tr("editor.nothing_from_value_in_this_clip", "Nothing from {track} in this clip", { track: NAMES[kind(info.sounds[i], i)] || tr("editor.this_track", "this track") })));
  function rows() {
    const names = info.sounds.map((s, i) => ({ channel: kind(s, i), i })).sort((a, b) => ORDER.indexOf(a.channel) - ORDER.indexOf(b.channel));
    left.replaceChildren(...[make('div', { className: 'number' }, time, whole), marked && text('events', tr("editor.events", "Events")), make('div', { className: 'name of-clip' }, tr("editor.clip", "Clip")),
      ...names.map(({ channel, i }) => {
        const loud = slider({ least: 0, most: 2, step: 0.01, zero: 0, value: e.gains[i] ?? 1, label: tr("editor.volume_of_value", "Volume of {track}", { track: NAMES[channel] || tr("editor.the_sound", "the sound") }), write: percent, oninput: v => { e.gains[i] = v; e.muted[i] = false; show(); changed(); } });
        loud.ondblclick = () => { loud.set(1); loud.oninput(); };
        const quiet = square('sound', tr("editor.mute", "Mute"), () => { e.muted[i] = !e.muted[i]; show(); changed(); });
        const show = () => { swap(quiet, e.muted[i] ? 'muted' : 'sound', tr("editor.value_value", "{action} {track}", { action: e.muted[i] ? tr("editor.unmute", "Unmute") : tr("editor.mute", "Mute"), track: NAMES[channel] || tr("editor.the_sound", "the sound") })); quiet.ariaPressed = !!e.muted[i]; mix(i); if (waves[i]) waves[i].style.scale = `1 ${e.muted[i] ? 0 : Math.min(1.5, e.gains[i] ?? 1)}`; quiet.closest('.name')?.classList.toggle('quiet', !!e.muted[i]); };
        waves[i] ||= make('canvas');
        loud.title = tr("editor.double_click_for_100", "Double click for 100%");
        const box = make('div', { className: 'name sound', data: { channel } }, quiet, icon(ORDER.includes(channel) && channel !== 'mix' ? channel : 'sound'), text('cut', NAMES[channel] || tr("editor.sound_value", "Sound {n}", { n: i + 1 })), loud, loud.out);
        show();
        return box;
      }),
      ...e.items.map(i => make('div', { className: 'name', data: { id: i.id } }, make('button', { className: 'plain cut', onclick: () => select(i) }, icon(i.text !== undefined ? 'text' : 'picture'), text('cut', itemName(i))))), make('div', { className: 'adds' }, adding, names.some(n => n.channel === 'game') && names.some(n => VOICES.includes(n.channel)) && balancing), file].filter(Boolean));
    lanes.replaceChildren(ruler, ...marked ? [marks] : [], make('div', { className: 'lane clip-lane' }, strip, handle('from', tr("editor.start_of_the_trim", "Start of the trim")), handle('to', tr("editor.end_of_the_trim", "End of the trim"))),
      ...names.map(({ channel, i }) => make('div', { className: 'lane', data: { channel } }, waves[i])),
      ...e.items.map(i => {
        const bar = make('div', { className: 'bar', data: { id: i.id }, tabIndex: 0, ariaLabel: tr("editor.value_when_it_is_shown_arrow_keys_move_it", "{item}, when it is shown. Arrow keys move it.", { item: itemName(i) }) }, make('b'), text('cut', itemName(i)), make('b'));
        const put = () => { bar.style.left = `${share01(i.from) * 100}%`; bar.style.width = `${share01(i.to - i.from) * 100}%`; paint(); };
        bar.onpointerdown = ev => {
          select(i);
          const { from, to } = i, one = lanes.clientWidth / seconds, edge = [...bar.children].indexOf(ev.target);
          drag(ev, dx => {
            const by = dx / one;
            if (edge === 0) i.from = limit(from + by, 0, to - 0.2); else if (edge === 2) i.to = limit(to + by, from + 0.2, seconds); else { i.from = limit(from + by, 0, seconds - (to - from)); i.to = i.from + to - from; }
            put();
          }, changed);
        };
        bar.onkeydown = ev => { const n = { ArrowLeft: -0.1, ArrowRight: 0.1 }[ev.key]; if (ev.key === 'Delete') { ev.stopPropagation(); return remove(i); } if (!n) return; ev.preventDefault(); ev.stopPropagation(); const long = i.to - i.from; i.from = limit(i.from + n, 0, seconds - long); i.to = i.from + long; put(); changed(); };
        put();
        return make('div', { className: 'lane thin' }, bar);
      }), head);
    range();
    silent.forEach((_, i) => nothing(i));
  }
  /// What happened in the game, in seconds of the whole clip, so that a trim changes nothing. What would cover each other is one sign:
  /// that of the best thing, which the list has last.
  const BEST = ['death', 'round', 'kill', 'headshot', 'low_health', 'victory', 'kills', 'steal', 'clutch', 'ace'], EARLIER = 2;
  function mark() {
    if (!marked || !seconds || !lanes.clientWidth) return;
    const near = 24 / lanes.clientWidth * seconds, groups = [];
    for (const m of c.marks.filter(m => m.time <= seconds)) { const g = groups.at(-1); if (g && m.time - g[0].time < near) g.push(m); else groups.push([m]); }
    redraw(marks, ...groups.map(g => {
      const at = g[0].time, best = g.reduce((a, b) => BEST.indexOf(b.kind) > BEST.indexOf(a.kind) ? b : a), label = g.map(m => tr("editor.value_at_value", "{event} at {time}", { event: m.name, time: clock(m.time) })).join(', ');
      return make('button', { className: 'plain', icon: BEST.includes(best.kind) ? best.kind : 'moments', ariaLabel: label, title: label, css: { left: `${share01(at) * 100}%` },
        onpointerdown: ev => ev.stopPropagation(), onclick: () => jump(Math.max(at < e.from ? 0 : e.from, at - EARLIER)) });
    }));
  }
  function rule() {
    if (!seconds) return;
    // Two times need this much room beside each other. The last one ends where the clip does.
    const room = (clock(seconds).length * 14 + 6) / (lanes.clientWidth || 1000) * seconds;
    const every = [1, 2, 5, 10, 15, 30, 60, 120].find(n => seconds / n <= 8) || 300;
    ruler.replaceChildren(...Array.from({ length: Math.ceil(seconds / every) }, (_, i) => i * every).filter(t => !t || seconds - t > room).map(t => make('span', { textContent: clock(t), css: { left: `${share01(t) * 100}%` } })), make('span', { className: 'last', textContent: clock(seconds) }));
  }
  function wave(canvas, bars) {
    const w = canvas.width = Math.round((lanes.clientWidth || 1000) * devicePixelRatio), h = canvas.height = 96, c = canvas.getContext('2d');
    const all = bars.length, paintIt = () => {
      c.clearRect(0, 0, w, h);
      c.fillStyle = getComputedStyle(canvas).color;
      for (let x = 0; x < w; x++) {
        let top = 0;
        for (let i = Math.floor(x * all / w), z = Math.max(i + 1, Math.floor((x + 1) * all / w)); i < z; i++) top = Math.max(top, bars[i] || 0);
        // Quiet voices would not be seen next to loud shots.
        const high = Math.max(1, Math.sqrt(top / 255) * h * 0.62);
        c.fillRect(x, (h - high) / 2, 1, high);
      }
    };
    paintIt();
    canvas.paint = paintIt;
  }
  /// Small pictures along the clip, taken with a second player that nobody sees.
  async function pictures() {
    const w = lanes.clientWidth, h = 36, one = h * info.width / info.height, n = Math.ceil(w / one), c = strip.getContext('2d');
    if (!w || !Number.isFinite(n) || n <= 0) return;
    strip.width = w;
    strip.height = h;
    const v = make('video', { muted: true, preload: 'auto', src: address('video', c0.id) });
    let seekTimer, cancelSeek;
    const release = () => {
      clearTimeout(seekTimer);
      v.onseeked = v.onerror = null;
      v.removeAttribute('src');
      v.load();
      cancelSeek?.();
      cancelSeek = undefined;
    };
    abortPictures = release;
    try {
      for (let i = 0; i < n && !closed; i++) {
        const done = new Promise((ok, no) => {
          cancelSeek = no;
          v.onseeked = ok;
          v.onerror = no;
          seekTimer = setTimeout(no, 5000);
        });
        v.currentTime = Math.min(seconds - 0.05, (i + 0.5) * one / w * seconds);
        await done;
        clearTimeout(seekTimer);
        if (closed) break;
        c.drawImage(v, i * one, 0, one, h);
      }
    } catch { /* The lane stays empty. */ }
    if (abortPictures === release) abortPictures = undefined;
    release();
  }
  const c0 = c;

  // Everything around

  const snapshot = square('camera', tr("editor.take_a_screenshot", "Take a screenshot"), async () => {
    snapshot.disabled = true;
    try {
      const k = new OffscreenCanvas(video.videoWidth, video.videoHeight), x = k.getContext('2d');
      x.drawImage(video, 0, 0);
      const { data, width, height } = x.getImageData(0, 0, k.width, k.height);
      const id = await invoke('snapshot', new Uint8Array(data.buffer), { headers: { width: String(width), height: String(height), clip: c.id } });
      toast(tr("editor.screenshot_saved_and_copied", "Screenshot saved and copied"), tr("editor.it_is_in_your_pictures_and_on_the_clipboard", "It is in your pictures, and on the clipboard."), false, [tr("editor.open_screenshot", "Open screenshot"), () => invoke('open_clip', { id }).catch(fail(tr("editor.not_opened", "Not opened")))]);
    } catch (err) { fail(tr("editor.no_screenshot", "No screenshot"))(err); }
    snapshot.disabled = false;
  });
  /// Without a question, because it can be taken back for as long as the message is there.
  const wipe = async () => {
    const before = structuredClone(e), hadPending = dirty !== undefined || unsaved;
    clearTimeout(dirty);
    dirty = undefined;
    unsaved = false;
    const ok = await edit(c, { edit: {} });
    if (ok === false || isEdited(c.edit)) {
      if (hadPending) unsaved = true;
      return; // not saved, and that was said
    }
    if (!closed) await play(c);
    else fill();
    toast(tr("editor.edits_undone", "Edits undone"), tr("editor.the_clip_is_as_it_was_recorded", "The clip is as it was recorded."), false, [tr("editor.bring_them_back", "Bring them back"), async () => {
      const viewer = document.getElementById('viewer'), here = viewer?.clip === c;
      // What was changed since then must not be saved after this.
      if (here) { viewer.leave(); await saved(); }
      await edit(c, { edit: before });
      here ? play(c) : fill();
    }]);
  };
  const saveButton = make('button', { icon: 'cut', disabled: !(e.from || e.to), title: tr("editor.trim_the_clip_first", "Trim the clip first"), onclick: async () => { if (await flush()) await saveTrim(c); } }, tr("editor.save_trim", "Save trim"));
  const shareIt = async () => { video.pause(); if (await flush()) await share(c, seconds); };
  const more = square('more', tr("editor.more", "More"), () => menu(more, [[tr("editor.share_to", "Share to..."), 'share', shareIt, { off: broken }], [tr("editor.export", "Export"), 'bring', async () => { if (await flush()) exportClip(c, seconds); }, { off: broken }], [tr("editor.open", "Open"), 'play', () => invoke('open_clip', { id: c.id }).catch(fail(tr("editor.not_opened", "Not opened")))], [tr("editor.rename", "Rename"), 'rename', async () => { await retitle(c); title.value = c.label; }], [tr("editor.open_file_location", "Open file location"), 'folder', () => reveal(c)], null,
    [tr("editor.undo_all_edits", "Undo all edits"), 'reset', wipe, { off: !isEdited(e) }], [tr("editor.delete", "Delete"), 'bin', async () => { if (await discard(c)) { leave(); if (all[at + 1]) play(all[at + 1]); else close(); } }, { bad: true }]]), 'square');
  const title = make('input', { type: 'text', value: c.label, ariaLabel: tr("editor.title", "Title"), maxLength: 80 });
  const saveTitle = () => {
    const sent = title.value;
    titleUnsaved = false;
    return edit(c, { title: sent.trim() }).then(ok => {
      if (ok === false) { titleUnsaved = true; refused++; return false; }
      if (title.value === sent) title.value = c.label;
      return true;
    });
  };
  title.onchange = saveTitle;
  const about = make('textarea', { value: c.description || '', rows: 3, placeholder: tr("editor.type_description_here", "Type description here"), ariaLabel: tr("editor.description", "Description"), maxLength: 2000 });
  const saveAbout = () => {
    const sent = about.value;
    aboutUnsaved = false;
    return edit(c, { description: sent.trim() }).then(ok => {
      if (ok === false) { aboutUnsaved = true; refused++; return false; }
      if (about.value === sent) about.value = c.description || '';
      return true;
    });
  };
  about.onchange = saveAbout;
  const tags = make('input', { type: 'text', value: (c.tags || []).join(', '), placeholder: 'ace, clutch', ariaLabel: tr("editor.tags_with_commas_between_them", "Tags, with commas between them"), maxLength: 200 });
  const saveTags = () => {
    const sent = tags.value;
    tagsUnsaved = false;
    return edit(c, { tags: [...new Set(sent.split(',').map(t => t.trim()).filter(Boolean))] }).then(ok => {
      if (ok === false) { tagsUnsaved = true; refused++; return false; }
      if (tags.value === sent) tags.value = (c.tags || []).join(', ');
      return true;
    });
  };
  tags.onchange = saveTags;
  const section = (name, open, ...body) => make('details', { open }, make('summary', {}, make('h3', { textContent: name }), icon('down')), make('div', {}, ...body));
  const shares = make('div', { className: 'shares' });
  const drawShares = () => shares.replaceChildren(...c.shared?.length ? c.shared.toReversed().slice(0, 20).map(s => make('div', {}, text('', siteName(s.site)), text('dim', new Date(s.time).toLocaleString(currentLanguage(), { dateStyle: 'medium', timeStyle: 'short' })))) : [text('dim', tr("editor.where_you_share_this_clip_is_kept_here", "Where you share this clip is kept here."))]);
  const onShared = ev => { if (ev.detail === c.id) drawShares(); };
  addEventListener('shared', onShared);
  const words = make('div', { className: 'words', hidden: true }, make('h3', { textContent: tr("editor.selected", "Selected") }), make('div', { className: 'stack' }));
  const aside = make('aside', {}, words, section(tr("editor.canvas_size", "Canvas size"), true, segments(tr("editor.canvas_size", "Canvas size"), [['', tr("editor.original", "Original")], ['1', '9:16']], e.tall ? '1' : '', v => { e.tall = !!v; shape(); e.items.forEach(place); changed(); })),
    section(tr("editor.clip_details", "Clip details"), true, make('label', { className: 'stack' }, text('dim', tr("editor.title", "Title")), title), make('label', { className: 'stack' }, text('dim', tr("editor.tags", "Tags")), make('div', { className: 'keep' }, star(c), tags)), make('label', { className: 'stack' }, text('dim', tr("editor.description", "Description")), about)),
    section(tr("editor.share_activity", "Share activity"), !!c.shared?.length, shares));
  drawShares();
  const fold = square('next', tr("editor.hide_the_details", "Hide the details"), () => { box.classList.toggle('folded'); localStorage.folded = box.classList.contains('folded') ? '1' : ''; swap(fold, localStorage.folded ? 'previous' : 'next', localStorage.folded ? tr("editor.show_the_details", "Show the details") : tr("editor.hide_the_details", "Hide the details")); }, 'square fold');
  const nav = (name, label, n) => { const b = square(name, label, () => step(n)); b.disabled = !all[at + n]; return b; };
  const quality = text(''), full = square('full', tr("editor.full_screen_f", "Full screen (F)"), () => document.fullscreenElement ? document.exitFullscreen() : screen.requestFullscreen());

  function leave() {
    if (closed) return;
    shutPopup();
    flush();
    closed = true;
    cancelAnimationFrame(raf);
    raf = 0;
    clearTimeout(retry);
    abortPictures?.();
    video.pause();
    video.removeAttribute('src');
    video.load();
    sound?.close();
    outside.disconnect();
    themed.disconnect();
    removeEventListener('shared', onShared);
    removeEventListener('away', wake);
    document.removeEventListener('visibilitychange', wake);
    box.remove();
    document.getElementById('moments').inert = !document.getElementById('gone')?.hidden;
  }
  const close = () => { leave(); fill(); dispatchEvent(new Event('watched')); };
  /// Back to the clip in the library, for whoever uses the keyboard
  const back = () => { close(); if (!document.querySelector('dialog[open]')) reach(c.id); };
  const box = make('div', { id: 'viewer', role: 'dialog', ariaLabel: c.label, tabIndex: -1, className: localStorage.folded ? 'folded' : '' },
    make('header', {}, nav('previous', tr("editor.previous_clip", "Previous clip"), -1), nav('next', tr("editor.next_clip", "Next clip"), 1), text('', c.date.toLocaleString(currentLanguage(), { dateStyle: 'medium', timeStyle: 'short' })), quality, text('', megabytes(c.size)), make('button', { className: 'plain path', title: tr("editor.open_file_location", "Open file location"), onclick: () => reveal(c) }, text('cut dim', c.path)), square('close', tr("editor.close", "Close"), back)),
    screen, fold, aside,
    make('div', { className: 'controls' }, make('div', { className: 'left' }, loud, loud.out),
      make('div', {}, snapshot, mute, square('back', tr("editor.go_to_start", "Go to start"), () => jump(e.from)), square('stepback', tr("editor.step_back_one_frame", "Step back one frame (,)"), () => frame(-1)), go, square('step', tr("editor.step_forward_one_frame", "Step forward one frame (.)"), () => frame(1)), square('forward', tr("editor.go_to_end", "Go to end"), () => { video.pause(); jump(end() - 0.5 / fps); atTrimEnd = true; }), full),
      make('div', { className: 'right' }, saveButton, make('button', { className: 'main', icon: 'share', onclick: shareIt }, tr("editor.share_clip", "Share clip")), more)),
    timeline);
  box.leave = leave;
  box.close = close;
  box.clip = c;
  const turn = n => { player.volume = limit(Math.round((player.volume + n) * 20) / 20, 0, 1); player.muted = false; level(); };
  box.onkeydown = ev => {
    // Keys belong to the popup, although its button keeps the focus. Escape closes that and not the clip.
    if (document.querySelector('.pop:popover-open') || broken && !['Escape', 'PageUp', 'PageDown'].includes(ev.key)) return;
    if (ev.ctrlKey || ev.altKey || ev.target.matches('input:not([type=range]), textarea, select') || ev.key === ' ' && ev.target.matches('button, summary') || ev.target.matches('input[type=range]') && ev.key.startsWith('Arrow')) return;
    const act = { ' ': toggle, k: toggle, ArrowLeft: () => jump(video.currentTime - 5), ArrowRight: () => jump(video.currentTime + 5), j: () => jump(video.currentTime - 10), l: () => jump(video.currentTime + 10), ',': () => frame(-1), '.': () => frame(1), Home: () => jump(0), End: () => { video.pause(); jump(seconds); },
      ArrowUp: () => turn(0.05), ArrowDown: () => turn(-0.05), m: () => mute.click(), f: () => full.click(), i: () => trim('from', number() / fps), o: () => trim('to', (number() + 1) / fps), Escape: () => chosen ? select() : back(), PageUp: () => step(-1), PageDown: () => step(1) }[ev.key.length === 1 ? ev.key.toLowerCase() : ev.key]
      || (/^\d$/.test(ev.key) && (() => jump(ev.key / 10 * seconds)));
    if (act) { ev.preventDefault(); act(); }
  };
  document.querySelector('main').append(box);
  // The library lies behind it, and Tab must not go there.
  document.getElementById('moments').inert = true;
  level();
  rows();
  shape();
  box.focus();
  // The usual event comes four times a second, which looks lame on a short clip.
  const tick = () => {
    if (!video.error) ran = !video.paused;
    // The end of the trim stops the player, unless the user went past it.
    if (!video.paused && e.to && last < e.to && video.currentTime >= e.to - 0.5 / fps && last >= 0) { video.pause(); jump(e.to - 0.5 / fps); atTrimEnd = true; }
    if (video.currentTime !== last) { last = video.currentTime; paint(); }
  };
  const smooth = () => {
    raf = 0;
    if (closed || video.paused || unseen()) return;
    tick();
    if (!closed && !video.paused && !unseen()) raf = requestAnimationFrame(smooth);
  };
  const wake = () => {
    if (closed || video.paused || unseen()) { cancelAnimationFrame(raf); raf = 0; return; }
    if (!raf) raf = requestAnimationFrame(smooth);
  };
  video.ontimeupdate = () => { if (!closed && unseen()) tick(); };
  addEventListener('away', wake);
  document.addEventListener('visibilitychange', wake);
  tick();
  wake();

  try {
    const [d, t] = await Promise.all([details(c.id), invoke('clip_tracks', { id: c.id }), lettering]);
    if (closed) return;
    if (d.fps) fps = d.fps;
    seconds = t.seconds;
    info = t;
    quality.textContent = `${Math.min(t.width, t.height)}p, ${Math.round(fps)} fps`;
  } catch (err) {
    // Not one of ours, but the browser may still play it.
    if (closed) return;
    video.muted = player.muted;
    video.volume = player.volume;
    if (!video.duration && !video.error) await new Promise(ok => { for (const e of ['loadedmetadata', 'error']) video.addEventListener(e, ok, { once: true }); });
    if (closed) return;
    if (!video.duration) {
      // What is left is to see where it lies, and to delete it.
      broken = true;
      swap(go, 'play', tr("editor.play", "Play"));
      for (const b of box.querySelectorAll('.controls button, .controls input, .names button, .segments button')) b.disabled = b !== more;
      return;
    }
    seconds = video.duration;
  }
  rows();
  rule();
  mark();
  shape();
  drawItems();
  if (e.from && video.currentTime < e.from) jump(e.from);
  if (info.sounds.length) {
    sound = playback(video, address('sound', c.id), info.sounds.length);
    level();
    info.sounds.forEach((_, i) => { mix(i); fetch(address('peaks', `${c.id}/${i}`)).then(r => r.ok ? r.arrayBuffer() : Promise.reject(r.status)).then(b => { if (closed) return; const bars = new Uint8Array(b); wave(waves[i], bars); if (!bars.some(v => v > 1)) { silent[i] = true; nothing(i); } }).catch(() => {}); });
  }
  box.sound = sound;
  pictures();
}

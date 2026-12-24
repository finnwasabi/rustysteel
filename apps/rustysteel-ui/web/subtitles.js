// Subtitles of a clip: what they look like, and how they are made from its voices. The lines lie beside the other edits, as
// `captions` with one text for each, so that they can be corrected at any time.
import { dialog, invoke, make, segments, text } from './ui.js';
import { megabytes } from './moments.js';
import { STYLES, drawText, work } from './share.js';

/// What a new set of subtitles looks like. Sizes are parts of the shorter side of the video, `y` is where the last line ends.
const LOOK = { style: 'plain', size: 0.055, y: 0.94, colors: true };
/// Others are told apart from the user by their color.
const OTHERS = '#9fd0ff';
const LANGUAGES = [['vi', 'Vietnamese'], ['en', 'English']];
const NAMES = { mic: 'You', chat: 'Friends' };
/// A line stays this much longer than its voice, and no line is shorter than the second, both in seconds.
const LINGER = 0.35, LEAST = 1;

/// The line as a picture for a video of `w` times `h`
const draw = (c, line, w, h, canvas = document.createElement('canvas')) =>
  drawText(canvas, { text: line.text.trim(), style: c.style, fill: c.colors && line.who !== 'mic' && c.lines.some(l => l.who === 'mic') ? OTHERS : undefined }, Math.round(c.size * Math.min(w, h)), w * 0.9);
const over = (a, b) => a.from < b.to && b.from < a.to;

/// All lines with their pictures and places, for the export. When two talk at once, the others are above the user.
export function pictures(c, w, h) {
  const drawn = (c?.lines || []).filter(l => l.text.trim()).map(line => ({ line, canvas: draw(c, line, w, h) }));
  return drawn.map(({ line, canvas }) => ({ canvas, from: line.from, to: line.to, x: 0.5, width: canvas.width / w, y: c.y - (lift(line, drawn) + canvas.height / 2) / h }));
}
const order = l => l.who === 'mic' ? 0 : 1;
/// Pixels that a line is moved up by those below it
const lift = (line, drawn) => Math.max(0, ...drawn.filter(o => order(o.line) < order(line) && over(o.line, line)).map(o => o.canvas.height));

/// Shows the lines of this moment on the video. Answers what does so.
export function stage(box, get, size) {
  let shown = '';
  return (t, fresh) => {
    const c = get(), now = (c?.lines || []).filter(l => l.from <= t && t < l.to && l.text.trim()), key = now.map(l => l.id).join();
    if (key === shown && !fresh) return;
    shown = key;
    const [w, h] = size();
    // Those below count although they are not shown yet, so that no line jumps.
    const near = now.length ? c.lines.filter(l => l.text.trim() && now.some(n => n === l || order(l) < order(n) && over(l, n))).map(line => ({ line, canvas: draw(c, line, w, h) })) : [];
    box.replaceChildren(...near.filter(n => now.includes(n.line)).map(({ line, canvas }) => {
      canvas.style.width = `${canvas.width / w * 100}%`;
      canvas.style.bottom = `${(1 - c.y + lift(line, near) / h) * 100}%`;
      return canvas;
    }));
  };
}

/// Asks what to listen to, gets the model when it is missing, and answers the lines. Nothing when the user does not want it.
export async function listen(clip, voices, seconds) {
  // Every language has a model of its own.
  const models = Object.fromEntries(await Promise.all(LANGUAGES.map(async ([l]) => [l, await invoke('speech_ready', { language: l })])));
  let language = localStorage.speech in models ? localStorage.speech : 'vi';
  const wanted = new Set(voices.map(v => v.track));
  const yes = await dialog('', close => {
    const start = make('button', { className: 'main', onclick: () => close(true) });
    const need = make('p', { className: 'dim' });
    const tell = () => {
      const m = models[language];
      start.textContent = m.ready ? 'Make subtitles' : 'Download and make';
      need.hidden = m.ready;
      need.textContent = `Needs a speech model of ${megabytes(m.bytes)} for this language first, only once. It is kept in ${m.folder}.`;
    };
    tell();
    const boxes = voices.length > 1 && make('div', { className: 'whose' }, ...voices.map(v => {
      const tick = make('input', { type: 'checkbox', checked: true, onchange: () => { tick.checked ? wanted.add(v.track) : wanted.delete(v.track); start.disabled = !wanted.size; } });
      return make('label', {}, tick, v.name);
    }));
    return [make('h2', { textContent: 'Subtitles' }), make('p', { textContent: 'Writes down what is said in this clip. It happens on this PC, and nobody else hears it. Check the lines afterwards, because fast or loud voices are often heard wrong.' }),
      make('div', { className: 'stack' }, text('dim', 'Language'), segments('Language', LANGUAGES, language, v => { language = v; tell(); })),
      boxes && make('div', { className: 'stack' }, text('dim', 'Whose voices'), boxes),
      need,
      make('div', { className: 'buttons' }, make('button', { textContent: 'Cancel', onclick: () => close() }), start)].filter(Boolean);
  });
  if (!yes) return;
  localStorage.speech = language;
  const stop = () => invoke('stop_speech');
  if (!models[language].ready && await work('Downloading the speech model', progress => invoke('fetch_speech', { language, progress }).then(() => true), stop) !== true) return;
  const heard = await work('Writing the subtitles', progress => invoke('write_down', { id: clip.id, tracks: [...wanted], language, progress }), stop);
  return heard && settle(heard.map(l => ({ id: crypto.randomUUID(), from: l.from, to: l.to, text: l.text, who: voices.find(v => v.track === l.track)?.who || 'mix' })), seconds);
}
/// Gives everybody time to read, but no line covers the next one of the same voice.
export function settle(lines, seconds) {
  for (const l of lines) {
    const next = lines.find(n => n.who === l.who && n.from > l.from);
    l.to = Math.min(Math.max(l.to + LINGER, l.from + LEAST), next?.from ?? seconds);
  }
  return lines.filter(l => l.to - l.from > 0.1);
}
export const fresh = (lines, old) => ({ ...LOOK, ...old, lines });
export const whose = who => NAMES[who] || 'Voice';
export const styles = () => Object.entries(STYLES).filter(([k]) => k !== 'loud').map(([k, s]) => [k, s.name]);

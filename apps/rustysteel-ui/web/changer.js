// What the microphone page has below the test: another voice for fun, and the own voice at its best.
import { ask, change, decibels, fail, follow, hotkey, latest, make, onRefresh, slider, state, text, toggle } from './ui.js';
import { icon } from './icons.js';

const percent = v => `${Math.round(v * 100)}%`, semitones = v => `${v > 0 ? '+' : ''}${Math.round(v * 10) / 10}`;
const panel = (title, control, ...children) => make('div', { className: 'box panel' }, make('header', {}, make('h2', { textContent: title }), control), make('div', { className: 'body' }, ...children));
const slide = (label, s) => make('label', { className: 'slide' }, text('', label), s, s.out);

/// The voice changer. Made once, it follows the settings by itself.
export function changer() {
  const now = () => state.config.sound.voice, set = what => change(c => { Object.assign(c.sound.voice, what); });
  const on = follow(toggle('Voice changer', now().on, v => set({ on: v })), c => c.sound.voice.on);
  const voices = make('div', { className: 'voices', role: 'group', ariaLabel: 'Voices' });
  // A click on the voice in use brings the own one back.
  const pick = kind => set(now().on && now().kind === kind ? { on: false } : { on: true, kind });
  const one = (key, label, least, most, write) => slide(label, follow(slider({ least, most, step: least < 0 ? 0.5 : 0.01, value: now()[key], zero: least < 0 ? 0 : 1, label, write, oninput: latest(v => set({ [key]: v })) }), c => c.sound.voice[key]));
  const strength = one('strength', 'Strength', 0, 1, percent), pitch = one('pitch', 'Pitch', -12, 12, semitones), size = one('formant', 'Size of the voice', -8, 8, semitones);
  const own = make('div', { className: 'pair' }, pitch, size);
  const box = panel('Voice changer', on,
    make('p', { className: 'dim', textContent: 'Everybody who hears your microphone hears the voice that is lit. Record a test above, or hear yourself, to know how you sound.' }), voices, strength, own,
    make('label', { className: 'also' }, make('div', {}, make('h3', { textContent: 'Key' }), make('p', { className: 'dim', textContent: 'Switches the voice changer on and off, in every program.' })), hotkey('Key of the voice changer', () => now().key, (c, v) => { c.sound.voice.key = v; })));
  const show = () => {
    box.classList.toggle('changed', now().on);
    for (const b of voices.children) b.ariaPressed = now().on && now().kind === b.dataset.kind;
    own.hidden = now().kind !== 'custom';
  };
  ask({ type: 'voices' }).then(r => {
    voices.replaceChildren(...[...r.voices, ['custom', 'Your own mix']].map(([kind, name]) => make('button', { data: { kind }, onclick: () => pick(kind) }, name)));
    show();
  }, fail('Voices not found'));
  onRefresh(show);
  return box;
}

/// The equaliser that was found, drawn from 50 Hz to 16 kHz
function curve({ bands, highpass }) {
  const W = 280, H = 72, most = 8, line = [];
  for (let i = 0; i <= 70; i++) {
    const f = 50 * 320 ** (i / 70);
    // Close enough to the real filters for a small picture
    let db = -10 * Math.log10(1 + (highpass / f) ** 4);
    for (const b of bands) db += b.db / (1 + (b.q * (f / b.hz - b.hz / f)) ** 2);
    line.push(`${i ? 'L' : 'M'}${(i / 70 * W).toFixed(1)} ${(H / 2 - Math.max(-most, Math.min(most, db)) / most * (H / 2 - 3)).toFixed(1)}`);
  }
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.setAttribute('class', 'found');
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = `<path class="zero" d="M0 ${H / 2}H${W}"/><path d="${line.join('')}"/>`;
  return svg;
}

/// Tuning to the voice of the user, and what cleans it up. Made once as well.
export function studio() {
  const now = () => state.config.sound.studio, set = what => change(c => { Object.assign(c.sound.studio, what); });
  const flip = (key, label, detail) => make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: label }), make('p', { className: 'dim', textContent: detail })), follow(toggle(label, now()[key], v => set({ [key]: v })), c => c.sound.studio[key]));
  const use = follow(toggle('Use the tuning', now().on, v => set({ on: v })), c => c.sound.studio.on);
  const act = action => ask({ type: 'mic', action }).then(tell, fail('Voice not tuned'));
  const go = make('button', { className: 'main', onclick: () => act(go.dataset.now === 'stop' ? 'stop' : 'tune') });
  const news = make('p', { className: 'dim' }), picture = make('div', { className: 'picture' }), bar = make('i');
  const box = panel('Studio voice', undefined,
    make('div', { className: 'tune' }, make('div', {}, make('h3', { textContent: 'Tune to my voice' }), news, make('div', { className: 'bar' }, bar)), picture, go),
    make('div', { className: 'rows' },
      make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: 'Use the tuning' }), make('p', { className: 'dim', textContent: 'Switch it off and on while you hear yourself to compare.' })), use),
      flip('level', 'One loudness', 'Follows your voice slowly, so you stay as loud when you lean back.'),
      flip('sharp', 'Soften sharp s sounds', 'Only while they are there. The rest stays as clear as it is.'),
      flip('plosive', 'Tame pops', 'Takes the thump out of p and b close to the microphone.')));
  let timer, tuning = false;
  function tell() {
    clearTimeout(timer);
    if (!box.isConnected && !tuning) return;
    ask({ type: 'status' }).then(({ status }) => {
      const m = status.sound?.mic, found = now().found;
      const done = tuning && !m?.tuning;
      tuning = !!m?.tuning;
      go.disabled = !m || !tuning && (m.recording || m.playing);
      go.dataset.now = tuning ? 'stop' : 'go';
      go.replaceChildren(icon(tuning ? 'stop' : 'mic'), tuning ? 'Done talking' : found ? 'Tune again' : 'Start');
      bar.parentElement.hidden = !tuning;
      bar.style.scale = `${Math.min((m?.recorded || 0) / 10, 1)} 1`;
      news.classList.toggle('bad', !tuning && !!m?.untuned);
      news.textContent = !m ? 'Works when the sound goes through RustySteel.' : tuning ? 'Talk as you do in a game, until the line is full. Read something out if nothing comes to mind.'
        : m.untuned ? m.untuned : found ? `Made for you${found.gain > 0.5 ? `, and ${decibels(found.gain)} louder` : ''}.` : 'Talk for ten seconds. An equaliser is then made for your voice and your microphone.';
      use.disabled = !found;
      if (done) refreshed();
      if (tuning) timer = setTimeout(tell, 120);
    }, () => {});
  }
  const refreshed = () => setTimeout(tell, 400);
  let drawn;
  onRefresh(() => {
    const f = now().found, key = JSON.stringify(f ?? null);
    if (key !== drawn) { drawn = key; picture.replaceChildren(...f ? [curve(f)] : []); }
    if (!tuning) tell();
  });
  setTimeout(tell);
  return box;
}

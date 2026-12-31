import { t as tr } from './i18n.js';
// What the microphone page has below the test: another voice for fun, and the own voice at its best.
import { ask, change, decibels, fail, follow, hotkey, latest, make, onRefresh, slider, state, text, toggle } from './ui.js';
import { icon } from './icons.js';

const percent = v => `${Math.round(v * 100)}%`, semitones = v => `${v > 0 ? '+' : ''}${Math.round(v * 10) / 10}`;
const panel = (title, control, ...children) => make('div', { className: 'box panel' }, make('header', {}, make('h2', { textContent: title }), control), make('div', { className: 'body' }, ...children));
const slide = (label, s) => make('label', { className: 'slide' }, text('', label), s, s.out);

/// The voice changer. Made once, it follows the settings by itself.
export function changer() {
  const now = () => state.config.sound.voice, set = what => change(c => { Object.assign(c.sound.voice, what); });
  const on = follow(toggle(tr("changer.voice_changer", "Voice changer"), now().on, v => set({ on: v })), c => c.sound.voice.on);
  const voices = make('div', { className: 'voices', role: 'group', ariaLabel: tr("changer.voices", "Voices") });
  // A click on the voice in use brings the own one back.
  const pick = kind => set(now().on && now().kind === kind ? { on: false } : { on: true, kind });
  const one = (key, label, least, most, write) => slide(label, follow(slider({ least, most, step: least < 0 ? 0.5 : 0.01, value: now()[key], zero: least < 0 ? 0 : 1, label, write, oninput: latest(v => set({ [key]: v })) }), c => c.sound.voice[key]));
  const strength = one('strength', tr("changer.strength", "Strength"), 0, 1, percent), pitch = one('pitch', tr("changer.pitch", "Pitch"), -12, 12, semitones), size = one('formant', tr("changer.size_of_the_voice", "Size of the voice"), -8, 8, semitones);
  const own = make('div', { className: 'pair' }, pitch, size);
  const box = panel(tr("changer.voice_changer", "Voice changer"), on,
    make('p', { className: 'dim', textContent: tr("changer.everybody_who_hears_your_microphone_hears_the_voice_that_is_lit_record", "Everybody who hears your microphone hears the voice that is lit. Record a test above, or hear yourself, to know how you sound.") }), voices, strength, own,
    make('label', { className: 'also' }, make('div', {}, make('h3', { textContent: tr("changer.key", "Key") }), make('p', { className: 'dim', textContent: tr("changer.switches_the_voice_changer_on_and_off_in_every_program", "Switches the voice changer on and off, in every program.") })), hotkey(tr("changer.key_of_the_voice_changer", "Key of the voice changer"), () => now().key, (c, v) => { c.sound.voice.key = v; })));
  const show = () => {
    box.classList.toggle('changed', now().on);
    for (const b of voices.children) b.ariaPressed = now().on && now().kind === b.dataset.kind;
    own.hidden = now().kind !== 'custom';
  };
  ask({ type: 'voices' }).then(r => {
    voices.replaceChildren(...[...r.voices, ['custom', tr("changer.your_own_mix", "Your own mix")]].map(([kind, name]) => make('button', { data: { kind }, onclick: () => pick(kind) }, name)));
    show();
  }, fail(tr("changer.voices_not_found", "Voices not found")));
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
  const use = follow(toggle(tr("changer.use_the_tuning", "Use the tuning"), now().on, v => set({ on: v })), c => c.sound.studio.on);
  const act = action => ask({ type: 'mic', action }).then(tell, fail(tr("changer.voice_not_tuned", "Voice not tuned")));
  const go = make('button', { className: 'main', onclick: () => act(go.dataset.now === 'stop' ? 'stop' : 'tune') });
  const news = make('p', { className: 'dim' }), picture = make('div', { className: 'picture' }), bar = make('i');
  const box = panel(tr("changer.studio_voice", "Studio voice"), undefined,
    make('div', { className: 'tune' }, make('div', {}, make('h3', { textContent: tr("changer.tune_to_my_voice", "Tune to my voice") }), news, make('div', { className: 'bar' }, bar)), picture, go),
    make('div', { className: 'rows' },
      make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: tr("changer.use_the_tuning", "Use the tuning") }), make('p', { className: 'dim', textContent: tr("changer.switch_it_off_and_on_while_you_hear_yourself_to_compare", "Switch it off and on while you hear yourself to compare.") })), use),
      flip('level', tr("changer.one_loudness", "One loudness"), tr("changer.follows_your_voice_slowly_so_you_stay_as_loud_when_you_lean_back", "Follows your voice slowly, so you stay as loud when you lean back.")),
      flip('sharp', tr("changer.soften_sharp_s_sounds", "Soften sharp s sounds"), tr("changer.only_while_they_are_there_the_rest_stays_as_clear_as_it_is", "Only while they are there. The rest stays as clear as it is.")),
      flip('plosive', tr("changer.tame_pops", "Tame pops"), tr("changer.takes_the_thump_out_of_p_and_b_close_to_the_microphone", "Takes the thump out of p and b close to the microphone."))));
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
      go.replaceChildren(icon(tuning ? 'stop' : 'mic'), tuning ? tr("changer.done_talking", "Done talking") : found ? tr("changer.tune_again", "Tune again") : tr("changer.start", "Start"));
      bar.parentElement.hidden = !tuning;
      bar.style.scale = `${Math.min((m?.recorded || 0) / 10, 1)} 1`;
      news.classList.toggle('bad', !tuning && !!m?.untuned);
      news.textContent = !m ? tr("changer.works_when_the_sound_goes_through_rustysteel", "Works when the sound goes through RustySteel.") : tuning ? tr("changer.talk_as_you_do_in_a_game_until_the_line_is_full_read_something_out_if_", "Talk as you do in a game, until the line is full. Read something out if nothing comes to mind.")
        : m.untuned ? m.untuned : found ? tr("changer.made_for_youvalue", "Made for you{gain}.", { gain: found.gain > 0.5 ? tr("changer.and_value_louder", ", and {gain} louder", { gain: decibels(found.gain) }) : '' }) : tr("changer.talk_for_ten_seconds_an_equaliser_is_then_made_for_your_voice_and_your", "Talk for ten seconds. An equaliser is then made for your voice and your microphone.");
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

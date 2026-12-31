import { t as tr } from './i18n.js';
// What the microphone page has below the test: another voice for fun, and the own voice at its best.
import { ask, change, decibels, fail, follow, hotkey, latest, make, onRefresh, refresh, slider, state, text, toggle, unseen } from './ui.js';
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
  const pick = kind => change(c => { const v = c.sound.voice; Object.assign(v, v.on && v.kind === kind ? { on: false } : { on: true, kind }); });
  const one = (key, label, least, most, write) => slide(label, follow(slider({ least, most, step: least < 0 ? 0.5 : 0.01, value: now()[key], zero: least < 0 ? 0 : 1, label, write, oninput: latest(v => set({ [key]: v })) }), c => c.sound.voice[key]));
  const strength = one('strength', tr("changer.strength", "Strength"), 0, 1, percent), pitch = one('pitch', tr("changer.pitch", "Pitch"), -12, 12, semitones), size = one('formant', tr("changer.size_of_the_voice", "Size of the voice"), -8, 8, semitones);
  const own = make('div', { className: 'pair' }, pitch, size);
  const key = hotkey(tr("changer.key_of_the_voice_changer", "Key of the voice changer"), () => now().key, (c, v) => { c.sound.voice.key = v; });
  const box = panel(tr("changer.voice_changer", "Voice changer"), on,
    make('p', { className: 'dim', textContent: tr("changer.everybody_who_hears_your_microphone_hears_the_voice_that_is_lit_record", "Everybody who hears your microphone hears the voice that is lit. Record a test above, or hear yourself, to know how you sound.") }), voices, strength, own,
    make('label', { className: 'also' }, make('div', {}, make('h3', { textContent: tr("changer.key", "Key") }), make('p', { className: 'dim', textContent: tr("changer.switches_the_voice_changer_on_and_off_in_every_program", "Switches the voice changer on and off, in every program.") })), key));
  const show = () => {
    box.classList.toggle('changed', now().on);
    for (const b of voices.children) if (b.dataset.kind) b.ariaPressed = now().on && now().kind === b.dataset.kind;
    own.hidden = now().kind !== 'custom';
    key.show?.();
  };
  const loadVoices = () => ask({ type: 'voices' }).then(r => {
    voices.replaceChildren(...[...r.voices, ['custom', tr("changer.your_own_mix", "Your own mix")]].map(([kind, name]) => make('button', { data: { kind }, onclick: () => pick(kind) }, name)));
    show();
  }, e => {
    fail(tr("changer.voices_not_found", "Voices not found"))(e);
    voices.replaceChildren(make('button', { textContent: tr("settings.try_again", "Try again"), onclick: loadVoices }));
  });
  loadVoices();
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


/// Saved settings are JSON; accept the same finite range as the native voice plan.
export function validCorrection(f) {
  const between = (n, low, high) => Number.isFinite(n) && n >= low && n <= high;
  return !!f && between(f.highpass, 20, 300) && between(f.gain, 0, 30) && Array.isArray(f.bands) && f.bands.length === 5 &&
    f.bands.every(b => b && between(b.hz, 20, 20000) && between(b.db, -20, 20) && between(b.q, .1, 20));
}

/// The saved Studio correction is deliberately not the preset's graph.
export function tuningStatus(saved, mic) {
  const found = saved?.found;
  if (!found) return { kind: 'none', label: tr("changer.tuning_not_set", "Not tuned") };
  if (!validCorrection(found)) return { kind: 'off', label: tr("changer.tuning_invalid", "Invalid tuning · tune again") };
  if (!saved.on) return { kind: 'off', label: tr("changer.tuning_off", "Off · {gain} saved", { gain: decibels(found.gain) }) };
  if (!mic?.studio_active) return { kind: 'off', label: tr("changer.tuning_bypassed", "Enabled · not currently applied") };
  return { kind: 'active', label: tr("changer.tuning_active_gain", "Active · {gain}", { gain: decibels(found.gain) }) };
}

/// The same switch and correction summary appear alongside the base preset and in Studio voice.
export function tuningSummary(openStudio) {
  const title = text('tuning-title', tr("changer.voice_tuning", "Voice tuning"));
  const label = text('tuning-state');
  const graph = make('div', { className: 'tuning-graph' });
  const note = make('p', { className: 'dim', textContent: tr("changer.tuning_additive", "Personalized EQ and gain, in addition to the base preset.") });
  const use = toggle(tr("changer.use_saved_tuning", "Use saved tuning"), !!state.config.sound.studio?.on,
    v => change(c => { c.sound.studio.on = v; }));
  const go = openStudio && make('button', { textContent: tr("changer.open_studio_voice", "Studio voice"), onclick: openStudio });
  const row = make('div', { className: 'tuning-summary' + (openStudio ? ' box' : '') },
    make('div', { className: 'tuning-copy' }, make('div', { className: 'tuning-heading' }, title, label), note),
    graph, make('label', { className: 'tuning-switch' }, use, text('', tr("changer.use_saved_tuning", "Use saved tuning"))), go);
  let drawn;
  const render = mic => {
    const saved = state.config?.sound?.studio || {}, status = tuningStatus(saved, mic);
    label.textContent = status.label;
    label.dataset.kind = status.kind;
    const found = validCorrection(saved.found) ? saved.found : null;
    const key = JSON.stringify(found);
    if (key !== drawn) {
      drawn = key;
      graph.replaceChildren(...found ? [curve(found)] : []);
    }
    graph.hidden = !found;
    graph.classList.toggle('off', status.kind !== 'active');
    use.checked = !!saved.on && !!found;
    use.told = (use.told || 0) + 1;
    use.disabled = !found || !!mic?.tuning || !!mic?.analysing;
    note.textContent = mic?.candidate
      ? tr("changer.tuning_review_waiting", "A new correction is waiting for your review. Your saved tuning is unchanged.")
      : tr("changer.tuning_additive", "Personalized EQ and gain, in addition to the base preset.");
  };
  row.renderTuning = render;
  onRefresh(() => render(state.status?.sound?.mic));
  return row;
}

/// Tuning makes a local 10-second sample; a new correction is not saved until Apply.
export function studio() {
  const now = () => state.config.sound.studio, set = what => change(c => { Object.assign(c.sound.studio, what); });
  const flip = (key, label, detail) => make('label', { className: 'row' }, make('div', {}, make('h3', { textContent: label }), make('p', { className: 'dim', textContent: detail })), follow(toggle(label, now()[key], v => set({ [key]: v })), c => c.sound.studio[key]));
  const active = tuningSummary();
  let mic, busy = false, sequence = 0, timer, previewing = false, leaving = false;
  const visible = () => box.isConnected && box.checkVisibility() && !unseen();
  const act = async request => {
    if (busy) return;
    busy = true;
    paint();
    try {
      await ask(request);
      // Refresh after an apply; the other panel must reflect the committed correction.
      if (request.type === 'tune_review' && ['apply', 'discard'].includes(request.action)) await refresh();
    } catch (e) { fail(tr("changer.voice_not_tuned", "Voice not tuned"))(e); }
    finally {
      busy = false;
      paint();
      await tell(true);
    }
  };
  const sessionAction = action => Number.isSafeInteger(mic?.tune_generation) && act({ type: 'tune_review', generation: mic.tune_generation, action });
  const go = make('button', { className: 'main', onclick: () => mic?.tuning ? sessionAction('finish') : act({ type: 'mic', action: 'tune' }) });
  const cancel = make('button', { textContent: tr("changer.cancel_tuning", "Cancel tuning"), onclick: () => sessionAction('cancel') });
  const news = make('p', { className: 'dim', role: 'status' }), bar = make('i');
  const preview = make('div', { className: 'tuning-review', hidden: true });
  const candidateGraph = make('div', { className: 'tuning-graph' });
  const candidateGain = text('tuning-candidate-gain');
  const candidateAction = action => {
    if (mic?.candidate) {
      previewing = ['before', 'after'].includes(action);
      return act({ type: 'tune_review', generation: mic.candidate.generation, action });
    }
  };
  const before = make('button', { icon: 'play', textContent: tr("changer.preview_without_tuning", "Without tuning"), onclick: () => candidateAction('before') });
  const after = make('button', { icon: 'play', textContent: tr("changer.preview_new_tuning", "With new tuning"), onclick: () => candidateAction('after') });
  const stop = make('button', { icon: 'stop', textContent: tr("changer.stop_preview", "Stop preview"), onclick: () => sessionAction('stop_preview') });
  const apply = make('button', { className: 'main', textContent: tr("changer.apply_tuning", "Apply new tuning"), onclick: () => candidateAction('apply') });
  const discard = make('button', { textContent: tr("changer.discard_tuning", "Discard"), onclick: () => candidateAction('discard') });
  const listenWarning = make('p', { className: 'dim', textContent: tr("changer.preview_turn_off_monitor", "Turn off Hear yourself above to compare the sample."), hidden: true });
  preview.append(make('div', { className: 'tuning-review-top' }, make('div', {}, make('h3', { textContent: tr("changer.new_tuning_not_applied", "New tuning · not applied") }), candidateGain), candidateGraph),
    make('p', { className: 'dim', textContent: tr("changer.tuning_preview_explain", "Compare an approximation of the new correction using the same local sample. Use headphones. Your microphone settings stay unchanged.") }),
    listenWarning, make('div', { className: 'tuning-preview-actions' }, before, after, stop),
    make('div', { className: 'tuning-review-actions' }, discard, apply));
  const sampling = make('div', { className: 'tune' }, make('div', {}, make('h3', { textContent: tr("changer.tune_to_my_voice", "Tune to my voice") }), news, make('p', { className: 'dim tuning-warning', textContent: tr("changer.tuning_live_warning", "While sampling your voice, the active EQ is temporarily bypassed. Tune outside of calls.") }), make('div', { className: 'bar' }, bar)), make('div', { className: 'tuning-preview-actions' }, cancel, go));
  const box = panel(tr("changer.studio_voice", "Studio voice"), undefined,
    active, sampling, preview,
    make('div', { className: 'rows' },
      flip('level', tr("changer.one_loudness", "One loudness"), tr("changer.follows_your_voice_slowly_so_you_stay_as_loud_when_you_lean_back", "Follows your voice slowly, so you stay as loud when you lean back.")),
      flip('sharp', tr("changer.soften_sharp_s_sounds", "Soften sharp s sounds"), tr("changer.only_while_they_are_there_the_rest_stays_as_clear_as_it_is", "Only while they are there. The rest stays as clear as it is.")),
      flip('plosive', tr("changer.tame_pops", "Tame pops"), tr("changer.takes_the_thump_out_of_p_and_b_close_to_the_microphone", "Takes the thump out of p and b close to the microphone."))));
  let drawn;
  function paint() {
    const tuning = !!mic?.tuning, analysing = !!mic?.analysing, candidate = mic?.candidate, playing = !!mic?.playing;
    active.renderTuning(mic);
    go.disabled = busy || !mic || analysing || !!candidate || !tuning && (mic.recording || playing);
    cancel.hidden = !(tuning || analysing);
    cancel.disabled = busy;
    go.replaceChildren(icon(tuning ? 'stop' : 'mic'), tuning ? tr("changer.done_talking", "Done talking") : now().found ? tr("changer.tune_again", "Tune again") : tr("changer.start", "Start"));
    bar.parentElement.hidden = !tuning;
    bar.style.scale = `${Math.min((mic?.recorded || 0) / 10, 1)} 1`;
    news.classList.toggle('bad', !tuning && !analysing && !!mic?.untuned);
    news.textContent = !mic ? tr("changer.works_when_the_sound_goes_through_rustysteel", "Works when the sound goes through RustySteel.")
      : tuning ? tr("changer.talk_as_you_do_in_a_game_until_the_line_is_full_read_something_out_if_", "Talk as you do in a game, until the line is full. Read something out if nothing comes to mind.")
      : analysing ? tr("changer.analysing_tuning", "Analyzing your voice. Your saved tuning is restored.")
      : candidate ? tr("changer.tuning_ready", "Your new correction is ready. Listen and choose whether to apply it.")
      : mic.untuned || tr("changer.talk_for_ten_seconds_an_equaliser_is_then_made_for_your_voice_and_your", "Talk for ten seconds. An equaliser is then made for your voice and your microphone.");
    sampling.hidden = !!candidate;
    preview.hidden = !candidate;
    const current = now().on && validCorrection(now().found);
    before.replaceChildren(icon('play'), current ? tr("changer.preview_current_tuning", "Current tuning") : tr("changer.preview_without_tuning", "Without tuning"));
    listenWarning.hidden = !mic?.listening;
    before.disabled = after.disabled = busy || playing || !!mic?.listening;
    stop.hidden = !playing || !candidate;
    stop.disabled = busy;
    apply.disabled = discard.disabled = busy;
    const key = JSON.stringify(candidate ?? null);
    if (key !== drawn) {
      drawn = key;
      candidateGain.textContent = candidate ? decibels(candidate.found.gain) : '';
      candidateGraph.replaceChildren(...candidate ? [curve(candidate.found)] : []);
    }
  }
  async function tell(force = false) {
    clearTimeout(timer);
    const mine = ++sequence;
    try {
      if (!visible() && !force && !busy && !(mic?.tuning || mic?.analysing || mic?.playing && mic?.candidate || previewing)) return;
      const { status } = await ask({ type: 'status' });
      if (mine !== sequence) return;
      mic = status.sound?.mic;
      if (!visible()) {
        // Do not leave an unfinished microphone test or a local preview running after leaving.
        // An already completed candidate can be revisited, but never changes the live settings.
        if (!busy && !leaving && (mic?.tuning || mic?.analysing || mic?.playing && mic?.candidate)) {
          leaving = true;
          try { await ask({ type: 'tune_review', generation: mic.tune_generation, action: 'leave' }); }
          catch { /* a closed connection cancels its tuning in the main process */ }
          finally { leaving = false; }
        }
        previewing = false;
        return;
      }
      previewing = !!(mic?.playing && mic?.candidate);
      paint();
      if (mic?.tuning || mic?.analysing || previewing || busy) timer = setTimeout(tell, 120);
    } catch {
      if (visible() && (mic?.tuning || mic?.analysing || previewing || busy)) timer = setTimeout(tell, 400);
    }
  }
  onRefresh(() => { if (!busy) tell(); });
  addEventListener('away', () => tell());
  document.addEventListener('visibilitychange', () => tell());
  // The caller reuses this panel across tab changes.
  box.resumeTuning = tell;
  setTimeout(tell);
  return box;
}

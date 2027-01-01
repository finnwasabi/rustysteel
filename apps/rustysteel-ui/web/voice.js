import { t as tr } from './i18n.js';
// What Sonar calls ClearCast and its neighbours, for Mic and Chat, and the microphone test.
import { ask, change, choose, decibels, fail, make, redraw, slider, state, text, toggle, unseen } from './ui.js';
import { icon } from './icons.js';

const percent = v => `${Math.round(v * 100)}%`;

/// Panels for a voice preset. `panel` makes one, `edited` saves `data`.
export function voice(data, mic, panel, edited) {
  const flip = (label, key, then = () => {}) => toggle(label, data[key].enabled, v => { data[key].enabled = v; then(); edited(); });
  const slide = (label, key, { least = 0, most = 1, step = 0.01, write = percent, from = v => v, to = v => v } = {}) => {
    const s = slider({ least, most, step, value: from(data[key].value), label, write, oninput: v => { data[key].value = to(v); edited(); } });
    return make('label', { className: 'slide' }, text('', label), s, s.out);
  };
  const box = (title, key, also, ...children) => {
    const p = panel(title, flip(title, key, () => show()), [key, ...also], ...children);
    return [p, () => p.classList.toggle('off', !data[key].enabled)];
  };

  // The number in the preset is a share of 60 dB. Sonar's slider runs along the gain, so most of it is the strong end.
  const [ai, aiShow] = box(tr("voice.ai_noise_cancelling", "AI noise cancelling"), 'noiseCancelingState', mic ? ['acousticEchoCancelingState'] : [],
    make('p', { className: 'dim', textContent: mic ? tr("voice.lets_only_your_voice_through_adds_about_10_ms_of_delay", "Lets only your voice through. Adds about 10 ms of delay.") : tr("voice.lets_only_the_voices_of_the_others_through", "Lets only the voices of the others through.") }),
    slide(tr("voice.effect", "Effect"), 'noiseCancelingState', { most: 100, step: 1, write: v => `${v}%`, from: v => 100 * 10 ** (3 * v - 3), to: v => v ? Math.max(0, (60 + 20 * Math.log10(v / 100)) / 60) : 0 }),
    mic && make('div', { className: 'also' }, make('div', {}, make('h3', { textContent: tr("voice.echo_cancelling", "Echo cancelling") }), make('p', { className: 'dim', textContent: tr("voice.for_when_you_use_speakers_windows_does_this_and_takes_some_noise_out_t", "For when you use speakers. Windows does this and takes some noise out too. Leave it off with a headset.") })),
      toggle(tr("voice.echo_cancelling", "Echo cancelling"), data.acousticEchoCancelingState, v => { data.acousticEchoCancelingState = v; edited(); })));

  const one = (label, key) => {
    const line = make('div', { className: 'amount' }, flip(label, key, () => show()), slide(label, key));
    return [line, () => line.classList.toggle('off', !data[key].enabled)];
  };
  const [steady, steadyShow] = one(tr("voice.background_noise", "Background noise"), 'noiseReductionState'), [knock, knockShow] = one(tr("voice.key_presses_and_knocks", "Key presses and knocks"), 'impactNoiseReductionState');
  const why = make('p', { className: 'dim why' });
  const reduction = panel(tr("voice.noise_reduction", "Noise reduction"), undefined, ['noiseReductionState', 'impactNoiseReductionState'], why, steady, knock);

  const threshold = slide(tr("voice.threshold", "Threshold"), 'noiseGateState', { least: -60, most: -10, step: 0.1, write: decibels });
  const [gate, gateShow] = box(tr("voice.noise_gate", "Noise gate"), 'noiseGateState', ['automaticNoiseGateState'],
    make('p', { className: 'dim', textContent: mic ? tr("voice.silent_until_you_talk", "Silent until you talk.") : tr("voice.silent_until_somebody_talks", "Silent until somebody talks.") }),
    make('label', { className: 'amount' }, flip(tr("voice.automatic", "Automatic"), 'automaticNoiseGateState', () => show()), text('', tr("voice.automatic_follows_the_noise_in_the_room", "Automatic, follows the noise in the room"))), threshold);

  const [stabiliser, stabiliserShow] = box(tr("voice.volume_stabiliser", "Volume stabiliser"), 'volumeStabilizerState', [],
    make('p', { className: 'dim', textContent: tr("voice.brings_whispers_and_shouts_closer_to_one_level", "Brings whispers and shouts closer to one level.") }), slide(tr("voice.level", "Level"), 'volumeStabilizerState'));

  const show = () => {
    for (const f of [aiShow, steadyShow, knockShow, gateShow, stabiliserShow]) f();
    const busy = data.noiseCancelingState.enabled;
    why.textContent = busy ? tr("voice.waits_while_ai_noise_cancelling_is_on_because_that_does_both_better", "Waits while AI noise cancelling is on, because that does both better.") : tr("voice.without_ai_less_delay_and_less_is_taken_out", "Without AI: less delay, and less is taken out.");
    reduction.classList.toggle('off', busy);
    for (const i of reduction.querySelectorAll('input')) i.disabled = busy;
    threshold.classList.toggle('off', data.automaticNoiseGateState.enabled);
    threshold.querySelector('input').disabled = data.automaticNoiseGateState.enabled;
  };
  show();
  return [ai, make('div', { className: 'pair' }, reduction, gate), stabiliser];
}

const act = action => ask({ type: 'mic', action }).then(() => true, e => { fail(tr("voice.microphone_test", "Microphone test"))(e); return false; });

/// Which microphone, and how it sounds. Asks for news as long as it is on the page.
export function check(active = () => true) {
  const device = make('div', { className: 'cut' });
  let listed, request = 0;
  // The microphone can be chosen in the mixer, in the settings and with a key as well.
  const list = () => {
    const s = state.config.sound, seen = JSON.stringify([s.inputs, s.excluded_inputs]);
    if (seen === listed || device.querySelector('select:open')) return;
    listed = seen;
    const mine = ++request;
    ask({ type: 'inputs' }).then(({ inputs }) => {
      if (mine !== request || seen !== listed) return;
      const now = state.config.sound.inputs[0] || '', all = [['', tr("voice.any_microphone", "Any microphone")], ...inputs.filter(([id]) => !state.config.sound.excluded_inputs.includes(id) || id === now)];
      if (!all.some(d => d[0] === now)) all.push([now, tr("voice.chosen_microphone_not_connected", "Chosen microphone, not connected")]);
      redraw(device, choose(tr("voice.microphone", "Microphone"), all, now, v => change(c => { c.sound.inputs = [v, ...c.sound.inputs.filter(i => i !== v)].filter(Boolean); })));
    }).catch(e => {
      if (mine !== request || seen !== listed) return;
      fail(tr("voice.microphones_not_found", "Microphones not found"))(e);
      redraw(device, make('button', { textContent: tr("settings.try_again", "Try again"), onclick: () => { listed = undefined; list(); } }));
    });
  };
  list();

  // One after the other, or a late `listen` could win over the `deafen` for somebody who has left.
  let turn = Promise.resolve(), steps = 0, busy = 0, hearing = false, epoch = 0;
  const shown = () => active() && box.isConnected && box.checkVisibility();
  const visible = () => shown() && !unseen();
  const monitor = on => {
    hearing = on;
    const mine = ++epoch;
    steps++;
    busy++;
    return turn = turn.then(() => on && (!visible() || mine !== epoch || !hearing) ? false : act(on ? 'listen' : 'deafen')).then(ok => {
      steps++;
      busy--;
      if (!ok && on && mine === epoch) hearing = false;
      return ok;
    });
  };
  // Nobody should hear themselves without seeing why.
  const hush = () => { if (hearing) { listen.checked = false; monitor(false); } };
  const refreshStatus = () => tell().catch(() => {});
  const news = text('dim'), listen = toggle(tr("voice.hear_yourself", "Hear yourself"), false, async v => { const ok = await monitor(v); await refreshStatus(); return ok; });
  const record = make('button', { icon: 'clip', onclick: () => act(record.ariaPressed === 'true' ? 'stop' : 'record').then(refreshStatus) });
  const play = make('button', { icon: 'play', onclick: () => act(play.ariaPressed === 'true' ? 'stop' : 'play').then(refreshStatus) });
  const problemText = make('p', { role: 'alert' });
  const problemSettings = make('button', { textContent: tr("voice.open_audio_settings", "Audio settings"), onclick: () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'audio' } })) });
  const problemRow = make('div', { className: 'check-problem', hidden: true }, icon('alert'), problemText, problemSettings);
  const box = make('div', { className: 'box check' }, icon('mic'), device, record, play, news, make('label', { title: tr("voice.use_headphones_or_it_will_howl", "Use headphones, or it will howl") }, tr("voice.hear_yourself", "Hear yourself"), listen), problemRow);

  const label = (b, on, name, words) => { b.ariaPressed = on; b.replaceChildren(icon(on ? 'stop' : name), words); };
  async function tell() {
    const before = steps;
    const { status } = await ask({ type: 'status' });
    const m = status.sound?.mic, off = !m;
    for (const c of [record, play, listen]) c.disabled = off;
    label(record, !!m?.recording, 'clip', m?.recording ? tr("voice.stop", "Stop") : tr("voice.record", "Record"));
    label(play, !!m?.playing, 'play', m?.playing ? tr("voice.stop", "Stop") : tr("voice.play", "Play"));
    const tuning = !!(m?.tuning || m?.analysing || m?.candidate);
    play.disabled ||= tuning || m.recording || !m.recorded;
    record.disabled ||= tuning || m.playing;
    listen.disabled ||= !!(m?.candidate && m?.playing);
    // An answer from before or during a change knows nothing of it.
    if (before === steps && !busy) {
      listen.checked = hearing = !!m?.listening;
      if (!visible()) hush();
    }
    const hasProblem = !off && !!m.problem;
    const echoWarning = !!m?.echo_reference_failed;
    problemRow.hidden = !hasProblem && !echoWarning;
    problemSettings.hidden = !hasProblem;
    const nextProblem = hasProblem ? tr("voice.not_working_value", "Not working: {error}", { error: m.problem })
      : echoWarning ? tr("voice.echo_reference_failed", "Windows could not select this output for echo cancellation. Echo cancellation may still be active.") : '';
    if (problemText.textContent !== nextProblem) problemText.textContent = nextProblem;
    news.hidden = hasProblem;
    const nextNews = off ? tr("voice.works_when_the_sound_goes_through_rustysteel", "Works when the sound goes through RustySteel") : hasProblem ? '' : m.recording ? tr("voice.value_of_10_s", "{seconds} of 10 s", { seconds: m.recorded.toFixed(1) }) : tuning ? tr("voice.finish_tuning_first", "Finish voice tuning to record another test.") : m.recorded ? tr("voice.value_s_kept_only_until_the_next_one", "{seconds} s, kept only until the next one", { seconds: m.recorded.toFixed(1) }) : tr("voice.say_something_and_hear_how_others_hear_you", "Say something and hear how others hear you");
    if (news.textContent !== nextNews) news.textContent = news.title = nextNews;
  }
  let timer, run = 0, wasVisible = true, listeningEvents = false;
  async function loop() {
    clearTimeout(timer);
    const mine = ++run, showing = visible();
    if (!box.isConnected) {
      hush();
      if (listeningEvents) {
        listeningEvents = false;
        removeEventListener('away', loop);
        document.removeEventListener('visibilitychange', loop);
      }
      return;
    }
    if (!listeningEvents) {
      listeningEvents = true;
      addEventListener('away', loop);
      document.addEventListener('visibilitychange', loop);
    }
    if (!showing) hush();
    if (showing && !wasVisible) listed = undefined;
    wasVisible = showing;
    if (showing) {
      list();
      try { await tell(); } catch { /* the settings poll tells of a lost connection */ }
    }
    if (mine !== run) return;
    if (!visible()) hush();
    if (!box.isConnected) {
      listeningEvents = false;
      removeEventListener('away', loop);
      document.removeEventListener('visibilitychange', loop);
      return;
    }
    if (visible()) timer = setTimeout(loop, 250);
  }
  box.sync = loop;
  // After the caller has put it on the page
  timer = setTimeout(loop);
  return box;
}

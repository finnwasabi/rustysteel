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
  const [ai, aiShow] = box('AI noise cancelling', 'noiseCancelingState', mic ? ['acousticEchoCancelingState'] : [],
    make('p', { className: 'dim', textContent: mic ? 'Lets only your voice through. Adds about 10 ms of delay.' : 'Lets only the voices of the others through.' }),
    slide('Effect', 'noiseCancelingState', { most: 100, step: 1, write: v => `${v}%`, from: v => 100 * 10 ** (3 * v - 3), to: v => v ? Math.max(0, (60 + 20 * Math.log10(v / 100)) / 60) : 0 }),
    mic && make('div', { className: 'also' }, make('div', {}, make('h3', { textContent: 'Echo cancelling' }), make('p', { className: 'dim', textContent: 'For when you use speakers. Windows does this and takes some noise out too. Leave it off with a headset.' })),
      toggle('Echo cancelling', data.acousticEchoCancelingState, v => { data.acousticEchoCancelingState = v; edited(); })));

  const one = (label, key) => {
    const line = make('div', { className: 'amount' }, flip(label, key, () => show()), slide(label, key));
    return [line, () => line.classList.toggle('off', !data[key].enabled)];
  };
  const [steady, steadyShow] = one('Background noise', 'noiseReductionState'), [knock, knockShow] = one('Key presses and knocks', 'impactNoiseReductionState');
  const why = make('p', { className: 'dim why' });
  const reduction = panel('Noise reduction', undefined, ['noiseReductionState', 'impactNoiseReductionState'], why, steady, knock);

  const threshold = slide('Threshold', 'noiseGateState', { least: -60, most: -10, step: 0.1, write: decibels });
  const [gate, gateShow] = box('Noise gate', 'noiseGateState', ['automaticNoiseGateState'],
    make('p', { className: 'dim', textContent: mic ? 'Silent until you talk.' : 'Silent until somebody talks.' }),
    make('label', { className: 'amount' }, flip('Automatic', 'automaticNoiseGateState', () => show()), text('', 'Automatic, follows the noise in the room')), threshold);

  const [stabiliser, stabiliserShow] = box('Volume stabiliser', 'volumeStabilizerState', [],
    make('p', { className: 'dim', textContent: 'Brings whispers and shouts closer to one level.' }), slide('Level', 'volumeStabilizerState'));

  const show = () => {
    for (const f of [aiShow, steadyShow, knockShow, gateShow, stabiliserShow]) f();
    const busy = data.noiseCancelingState.enabled;
    why.textContent = busy ? 'Waits while AI noise cancelling is on, because that does both better.' : 'Without AI: less delay, and less is taken out.';
    reduction.classList.toggle('off', busy);
    for (const i of reduction.querySelectorAll('input')) i.disabled = busy;
    threshold.classList.toggle('off', data.automaticNoiseGateState.enabled);
    threshold.querySelector('input').disabled = data.automaticNoiseGateState.enabled;
  };
  show();
  return [ai, make('div', { className: 'pair' }, reduction, gate), stabiliser];
}

const act = action => ask({ type: 'mic', action }).catch(fail('Microphone test'));

/// Which microphone, and how it sounds. Asks for news as long as it is on the page.
export function check() {
  const device = make('div', { className: 'cut' });
  let listed;
  // The microphone can be chosen in the mixer, in the settings and with a key as well.
  const list = () => {
    const s = state.config.sound, seen = JSON.stringify([s.inputs, s.excluded_inputs]);
    if (seen === listed || device.querySelector('select:open')) return;
    listed = seen;
    ask({ type: 'inputs' }).then(({ inputs }) => {
      const now = state.config.sound.inputs[0] || '', all = [['', 'Any microphone'], ...inputs.filter(([id]) => !state.config.sound.excluded_inputs.includes(id) || id === now)];
      if (!all.some(d => d[0] === now)) all.push([now, 'Chosen microphone, not connected']);
      redraw(device, choose('Microphone', all, now, v => change(c => { c.sound.inputs = [v, ...c.sound.inputs.filter(i => i !== v)].filter(Boolean); })));
    }).catch(fail('Microphones not found'));
  };
  list();

  const news = text('dim'), listen = toggle('Hear yourself', false, v => act(v ? 'listen' : 'deafen').then(tell));
  const record = make('button', { icon: 'clip', onclick: () => act(record.ariaPressed === 'true' ? 'stop' : 'record').then(tell) });
  const play = make('button', { icon: 'play', onclick: () => act(play.ariaPressed === 'true' ? 'stop' : 'play').then(tell) });
  const box = make('div', { className: 'box check' }, icon('mic'), device, record, play, news, make('label', { title: 'Use headphones, or it will howl' }, 'Hear yourself', listen));

  const label = (b, on, name, words) => { b.ariaPressed = on; b.replaceChildren(icon(on ? 'stop' : name), words); };
  async function tell() {
    const { status } = await ask({ type: 'status' });
    const m = status.sound?.mic, off = !m;
    for (const c of [record, play, listen]) c.disabled = off;
    label(record, !!m?.recording, 'clip', m?.recording ? 'Stop' : 'Record');
    label(play, !!m?.playing, 'play', m?.playing ? 'Stop' : 'Play');
    play.disabled ||= m.recording || !m.recorded;
    record.disabled ||= m.playing;
    listen.checked = !!m?.listening;
    news.textContent = off ? 'Works when the sound goes through RustySteel' : m.problem ? `Not working: ${m.problem}` : m.recording ? `${m.recorded.toFixed(1)} of 10 s` : m.recorded ? `${m.recorded.toFixed(1)} s, kept only until the next one` : 'Say something and hear how others hear you';
    news.title = news.textContent;
  }
  let timer, run = 0;
  async function loop() {
    clearTimeout(timer);
    const mine = ++run, shown = box.checkVisibility();
    if (shown && !unseen()) {
      list();
      try { await tell(); } catch { /* the settings poll tells of a lost connection */ }
    }
    if (mine !== run) return;
    // Nobody should hear themselves without seeing why.
    if (!shown && listen.checked) { listen.checked = false; act('deafen'); }
    if (!box.isConnected) { removeEventListener('away', loop); document.removeEventListener('visibilitychange', loop); return; }
    if (!unseen()) timer = setTimeout(loop, shown ? 250 : 1000);
  }
  // After the caller has put it on the page
  timer = setTimeout(() => {
    if (!box.isConnected) return;
    addEventListener('away', loop);
    document.addEventListener('visibilitychange', loop);
    loop();
  });
  return box;
}

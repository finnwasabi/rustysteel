// Mixer and channel pages. All sound settings live in the main process, this only shows and changes them.
const CHANNELS = [[1, 'Game', 'game'], [3, 'Chat', 'chat'], [4, 'Media', 'media'], [5, 'Aux', 'aux']];
const KINDS = { peakingEQ: 'Peak', lowShelving: 'Low shelf', highShelving: 'High shelf', lowPass: 'Low pass', highPass: 'High pass', notchFilter: 'Notch' };
const RANGE = 12; // most dB a band can do
const SCALE = 18; // dB shown up and down
let page = 0; // 0 is the mixer
let id, data, curve = [], band = 1;

const make = (tag, props = {}, ...children) => {
  const e = document.createElement(tag);
  Object.assign(e, props);
  e.append(...children);
  return e;
};
const fail = what => e => problem(`${what}: ${e}`);

/// Sends only the newest value while an older one is on its way.
function latest(send) {
  let busy = false, next;
  return async value => {
    next = { value };
    if (busy) return;
    busy = true;
    while (next) {
      const { value } = next;
      next = undefined;
      try { await send(value); } catch (e) { fail('Not changed')(e); }
    }
    busy = false;
  };
}

// Tabs
for (const [n, name] of [[0, 'Mixer'], ...CHANNELS]) {
  $('tabs').append(make('button', { textContent: name, role: 'tab', ariaSelected: n === 0, onclick: () => show(n) }));
}
function show(n) {
  page = n;
  [...$('tabs').children].forEach((b, i) => { b.ariaSelected = i === (n ? CHANNELS.findIndex(c => c[0] === n) + 1 : 0); });
  $('mixer').hidden = n !== 0;
  $('channel').hidden = n === 0;
  if (n) loadChannel().catch(fail('Preset not loaded'));
}

// Mixer
const strips = new Map();
function strip(channel) {
  const name = channel ? CHANNELS.find(c => c[0] === channel)[1] : 'Master';
  const send = latest(volume => ask({ type: 'set_volume', channel, volume }));
  const s = {
    value: make('output'),
    meter: make('i'),
    slider: make('input', { type: 'range', min: 0, max: 100, step: 1, ariaLabel: `${name} volume` }),
    mute: make('button', { textContent: 'Mute' }),
    held: 0,
  };
  s.slider.oninput = () => { s.held = Date.now(); s.value.textContent = s.slider.value; send(s.slider.value / 100); };
  s.mute.onclick = () => ask({ type: 'set_mute', channel, muted: s.mute.ariaPressed !== 'true' }).then(meters).catch(fail('Not changed'));
  $('mixer').append(make('div', { className: 'strip' }, make('h2', { textContent: name }), s.value,
    make('div', { className: 'fader' }, s.slider, make('div', { className: 'meter' }, s.meter)), s.mute));
  strips.set(channel, s);
  return s;
}
async function meters() {
  if (page || $('sonar').hidden || document.hidden) return;
  const { strips: all } = await ask({ type: 'mixer' });
  for (const s of strips.keys()) if (!all.some(a => a.channel === s)) { strips.get(s).slider.closest('.strip').remove(); strips.delete(s); }
  for (const a of all) {
    const s = strips.get(a.channel) || strip(a.channel);
    // Do not move the slider under the hand.
    if (Date.now() - s.held > 600) { s.slider.value = Math.round(a.volume * 100); s.value.textContent = s.slider.value; }
    s.mute.ariaPressed = a.muted;
    const db = a.peak > 0 ? 20 * Math.log10(a.peak) : -60;
    s.meter.style.height = `${Math.max(0, Math.min(100, (db + 60) / 0.6))}%`;
  }
}
(async function loop() {
  try { await meters(); } catch { /* the settings poll shows a lost connection */ }
  setTimeout(loop, 80);
})();

// Presets
async function loadChannel() {
  const key = CHANNELS.find(c => c[0] === page)[2], channel = page;
  const list = (await ask({ type: 'presets', channel })).presets;
  config = (await ask({ type: 'get_config' })).config;
  if (page !== channel) return;
  id = config.sound[key].preset;
  $('preset').replaceChildren(make('option', { value: '', textContent: list.length ? 'None' : 'No presets yet, import them in Settings' }),
    ...list.map(p => make('option', { value: p.id, textContent: (p.favourite ? '★ ' : '') + p.name })));
  $('preset').value = id;
  await loadPreset();
}
$('preset').onchange = async e => {
  const key = CHANNELS.find(c => c[0] === page)[2];
  id = e.target.value;
  await change(c => { c.sound[key].preset = id; });
  await loadPreset().catch(fail('Preset not loaded'));
};
async function loadPreset() {
  $('eq').hidden = $('extras').hidden = !id;
  $('reset').disabled = true;
  if (!id) return;
  const wanted = id, r = await ask({ type: 'get_preset', id });
  if (wanted !== id) return;
  take(r);
  data = r.data;
  extras();
  draw();
}
function take(r) {
  curve = r.curve;
  $('reset').disabled = !r.changed;
}
$('reset').onclick = () => ask({ type: 'reset_preset', id }).then(loadPreset).catch(fail('Not reset'));
const save = latest(async ([to, value]) => {
  const r = await ask({ type: 'save_preset', id: to, data: value });
  if (to === id) { take(r); line(); }
});
function edited() {
  save([id, structuredClone(data)]);
  draw();
}

// Equaliser
const X = f => Math.log(f / 20) / Math.log(1000);
const Y = g => 0.5 - Math.max(-SCALE, Math.min(SCALE, g)) / SCALE / 2;
const filter = n => data.parametricEQ[`filter${n}`];
const dots = Array.from({ length: 10 }, (_, i) => {
  const n = i + 1, b = make('button', { textContent: n, ariaLabel: `Band ${n}` });
  b.onfocus = () => { band = n; draw(); };
  b.onpointerdown = e => { b.focus(); b.setPointerCapture(e.pointerId); };
  b.onpointermove = e => {
    if (!b.hasPointerCapture(e.pointerId)) return;
    const r = $('points').getBoundingClientRect();
    const x = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width)), y = Math.max(0, Math.min(1, (e.clientY - r.top) / r.height));
    const f = filter(n);
    f.enabled = true;
    f.frequency = Math.round(20 * 1000 ** x);
    f.gain = Math.max(-RANGE, Math.min(RANGE, Math.round((0.5 - y) * 2 * SCALE * 10) / 10));
    edited();
  };
  b.onkeydown = e => {
    const f = filter(n), step = { ArrowUp: [0, 0.5], ArrowDown: [0, -0.5], ArrowRight: [1, 0], ArrowLeft: [-1, 0] }[e.key];
    if (!step) return;
    e.preventDefault();
    f.gain = Math.max(-RANGE, Math.min(RANGE, Math.round((f.gain + step[1]) * 10) / 10));
    f.frequency = Math.max(20, Math.min(20000, Math.round(f.frequency * 1.05946 ** step[0])));
    edited();
  };
  b.addEventListener('wheel', e => {
    e.preventDefault();
    const f = filter(n);
    band = n;
    f.qFactor = Math.max(0.1, Math.min(10, Math.round(f.qFactor * (e.deltaY < 0 ? 1.1 : 1 / 1.1) * 1000) / 1000));
    edited();
  }, { passive: false });
  b.ondblclick = () => { filter(n).enabled = !filter(n).enabled; edited(); };
  $('points').append(b);
  return b;
});

const svg = (tag, attributes, text) => {
  const e = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [k, v] of Object.entries(attributes)) e.setAttribute(k, v);
  if (text) e.textContent = text;
  return e;
};
for (const f of [50, 100, 200, 500, 1000, 2000, 5000, 10000]) {
  $('graph').append(svg('path', { d: `M${X(f) * 1000} 0V320`, class: 'grid' }));
  const l = make('span', { textContent: f < 1000 ? f : `${f / 1000}k`, className: 'tick' });
  l.style.left = `${X(f) * 100}%`;
  $('points').append(l);
}
for (const g of [-12, -6, 0, 6, 12]) {
  $('graph').append(svg('path', { d: `M0 ${Y(g) * 320}H1000`, class: g ? 'grid' : 'zero' }));
  const l = make('span', { textContent: `${g} dB`, className: 'level' });
  l.style.top = `${Y(g) * 100}%`;
  $('points').append(l);
}
$('graph').append(svg('path', { id: 'curve' }));
function line() {
  document.getElementById('curve').setAttribute('d', curve.map((g, i) => `${i ? 'L' : 'M'}${(i / (curve.length - 1) * 1000).toFixed(1)} ${(Y(g) * 320).toFixed(1)}`).join(''));
}

const fields = {};
const field = (label, key, props, read) => {
  const input = make(props.tag || 'input', props.tag ? {} : { type: 'number', ...props });
  input.onchange = () => { const v = read(input); if (v !== undefined) { filter(band)[key] = v; edited(); } else draw(); };
  fields[key] = input;
  $('band').append(make('label', {}, make('span', { textContent: label }), input));
};
const number = (least, most) => i => i.value === '' ? undefined : Math.max(least, Math.min(most, Number(i.value)));
const title = make('strong');
$('band').append(title);
field('Shape', 'type', { tag: 'select' }, i => i.value);
fields.type.append(...Object.entries(KINDS).map(([value, textContent]) => make('option', { value, textContent })));
field('Frequency, Hz', 'frequency', { min: 20, max: 20000, step: 1 }, number(20, 20000));
field('Gain, dB', 'gain', { min: -RANGE, max: RANGE, step: 0.1 }, number(-RANGE, RANGE));
field('Q', 'qFactor', { min: 0.1, max: 10, step: 0.1 }, number(0.1, 10));
field('On', 'enabled', { type: 'checkbox' }, i => i.checked);
$('eqon').onchange = e => { data.parametricEQ.enabled = e.target.checked; edited(); };

function draw() {
  if (!data) return;
  $('eqon').checked = data.parametricEQ.enabled;
  $('eq').classList.toggle('off', !data.parametricEQ.enabled);
  dots.forEach((b, i) => {
    const f = filter(i + 1), flat = ['lowPass', 'highPass', 'notchFilter'].includes(f.type);
    b.style.left = `${X(Math.max(20, Math.min(20000, f.frequency))) * 100}%`;
    b.style.top = `${Y(flat ? 0 : f.gain) * 100}%`;
    b.classList.toggle('off', !f.enabled);
    b.ariaPressed = band === i + 1;
  });
  const f = filter(band);
  title.textContent = `Band ${band}`;
  for (const [k, i] of Object.entries(fields)) if (i !== document.activeElement) i.type === 'checkbox' ? i.checked = f[k] : i.value = k === 'type' ? f[k] : Math.round(f[k] * 1000) / 1000;
  line();
}

// Everything besides the equaliser. Chat presets have none of it.
function extras() {
  const box = $('extras');
  box.replaceChildren();
  if (!data.bassBoostState) {
    box.append(make('p', { className: 'note', textContent: 'Noise reduction for Chat is not built yet. Only the equaliser of this preset is used.' }));
    return;
  }
  const toggle = (label, get, set) => {
    const i = make('input', { type: 'checkbox', checked: get() });
    i.onchange = () => { set(i.checked); edited(); };
    return make('label', { className: 'row' }, make('span', { textContent: label }), i);
  };
  const slide = (label, least, most, get, set) => {
    const out = make('output'), i = make('input', { type: 'range', min: least, max: most, step: 0.1, value: get(), ariaLabel: label });
    const text = () => { out.textContent = `${Number(i.value)} dB`; };
    i.oninput = () => { set(Number(i.value)); text(); edited(); };
    text();
    return make('label', { className: 'row' }, make('span', { textContent: label }), i, out);
  };
  const amount = (label, key) => slide(label, -12, 12, () => data[key].value, v => { data[key].value = v; data[key].enabled = true; });
  const loud = make('select', { ariaLabel: 'Loudness' }, ...['quiet', 'balanced', 'loud'].map(v => make('option', { value: v, textContent: v[0].toUpperCase() + v.slice(1) })));
  loud.value = data.smartVolume.loudness;
  loud.onchange = () => { data.smartVolume.loudness = loud.value; edited(); };
  box.append(
    make('div', {}, make('h2', { textContent: 'Tone' }), amount('Bass', 'bassBoostState'), amount('Voice', 'voiceClarityState'), amount('Treble', 'trebleBoostState'),
      slide('Gain', -12, 12, () => data.generalGain, v => { data.generalGain = v; })),
    make('div', {}, make('h2', { textContent: 'Virtual surround' }),
      toggle('On, for headphones', () => data.virtualSurroundState, v => { data.virtualSurroundState = v; }),
      slide('Room', -12, 6, () => data.reverbGainDB, v => { data.reverbGainDB = v; }),
      make('h2', { textContent: 'Smart volume' }),
      toggle('Even out loud and quiet sound', () => data.smartVolume.enabled, v => { data.smartVolume.enabled = v; }),
      make('label', { className: 'row' }, make('span', { textContent: 'Loudness' }), loud)));
}

// Sound path and settings
let devices;
window.sonarStatus = async sound => {
  $('sound').checked = config.sound.enabled;
  $('soundnote').textContent = !config.sound.enabled ? 'Off: SteelSeries Sonar handles your sound. Close SteelSeries GG before you turn this on.'
    : sound?.output ? `Playing. Dropouts so far: ${sound.underruns}.` : 'On, but there is no device to play on or no virtual channel.';
  if ($('settings').hidden && devices) return;
  devices = await ask({ type: 'outputs' });
  if (document.activeElement !== $('output')) {
    const wanted = config.sound.outputs[0] || '';
    const all = [['', 'Any device'], ...devices.outputs];
    if (!all.some(d => d[0] === wanted)) all.push([wanted, 'Chosen device, not connected']);
    $('output').replaceChildren(...all.map(([value, textContent]) => make('option', { value, textContent })));
    $('output').value = wanted;
  }
  if (document.activeElement !== $('head')) {
    $('head').replaceChildren(...devices.heads.map(value => make('option', { value, textContent: value })));
    $('head').value = config.sound.head;
  }
};
$('sound').onchange = e => change(c => { c.sound.enabled = e.target.checked; });
$('output').onchange = e => change(c => { c.sound.outputs = [e.target.value, ...c.sound.outputs.slice(1)].filter((v, i, a) => v && a.indexOf(v) === i); });
$('head').onchange = e => change(c => { c.sound.head = e.target.value; });
$('import').onclick = async () => {
  try {
    const r = await ask({ type: 'import_sonar' });
    $('imported').textContent = `${r.presets} new presets${r.skipped.length ? `, ${r.skipped.length} could not be read` : ''}.`;
    await refresh();
  } catch (e) { fail('Not imported')(e); }
};

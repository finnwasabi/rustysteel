// Mixer and channel pages. All sound settings live in the main process, this only shows and changes them.
import { $, ask, change, decibels, empty, fail, hotkey, keycaps, latest, make, menu, onRefresh, popover, refresh, search, segments, slider, square, state, text, toggle } from './ui.js';
import { icon } from './icons.js';
import { CHANNELS, channel, copy, forget, origin, pick, presets, remove, rename, reset, star, svg, tile, use, fromFile, toFile } from './presets.js';
import { devices, importSonar, sound } from './settings.js';

let page = 0; // 0 is the mixer
const key = number => channel(number)[2];
const named = number => number ? channel(number)[1] : 'Master';
const symbol = number => number ? key(number) : 'master';

// Tabs

for (const [n, name] of [[0, 'Mixer'], ...CHANNELS]) {
  const tab = make('button', { textContent: name, role: 'tab', id: `tab${n}`, tabIndex: n ? -1 : 0, ariaSelected: n === 0, onclick: () => open(n) });
  if (n) tab.dataset.channel = key(n);
  $('tabs').append(tab);
}
$('tabs').onkeydown = e => {
  const all = [...$('tabs').children].filter(t => !t.hidden), step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  if (!step) return;
  const to = all.at((all.indexOf(document.activeElement) + step) % all.length);
  to.focus();
  to.click();
};
export function open(n) {
  page = n;
  for (const t of $('tabs').children) { t.ariaSelected = t.id === `tab${n}`; t.tabIndex = t.id === `tab${n}` ? 0 : -1; }
  $('mixer').hidden = n !== 0;
  $('channel').hidden = n === 0;
  $('sonar').scrollTop = 0;
  browsing = false;
  if (n) { $('channel').dataset.channel = key(n); $('channel').setAttribute('aria-labelledby', `tab${n}`); load().catch(fail('Preset not loaded')); }
}
export function show() { forget(); page ? load().catch(fail('Preset not loaded')) : labels(); }

$('sonarmenu').onclick = () => menu($('sonarmenu'), [
  ['Import from Sonar', 'bring', importSonar],
  ['Sound settings', 'settings', () => dispatchEvent(new CustomEvent('go', { detail: { page: 'settings' } }))],
  null,
  state.config.sound.enabled ? ['Give the sound back to Sonar', 'power', () => sound(false)] : ['Switch to RustySteel', 'power', () => sound(true)],
]);
$('switch').onclick = () => sound(true);

onRefresh(() => {
  const s = state.config.sound, now = state.status.sound;
  const trouble = now?.problem ? ['Sonar\'s own effect is still on, so you may hear an echo.', now.problem] : s.enabled && !now?.output ? ['There is nothing to play on.', 'Plug in your headset, or choose another device on the Master strip.'] : s.enabled && state.status.sonar ? ['SteelSeries GG is running too, so you may hear an echo.', 'Right click its icon in the tray and choose Exit. Turn off its start with Windows as well.'] : undefined;
  $('offer').hidden = s.enabled && !trouble;
  $('switch').hidden = s.enabled;
  const [title, detail] = trouble || ['SteelSeries Sonar handles your sound.', 'You can look around and prepare presets here. Nothing changes until you switch.'];
  $('offer').querySelector('p').replaceChildren(make('strong', { textContent: title }), ` ${detail}`);
  if (!page) labels();
});

// Mixer

const strips = new Map();
function strip(number) {
  const name = named(number), send = latest(volume => ask({ type: 'set_volume', channel: number, volume }));
  const s = { held: 0, meter: make('i'), value: make('output'), choice: text('cut'), apps: make('div', { className: 'apps' }) };
  s.slider = make('input', { type: 'range', min: 0, max: 100, step: 1, ariaLabel: `${name} volume` });
  s.slider.oninput = () => { s.held = Date.now(); s.value.textContent = s.slider.value; send(s.slider.value / 100); };
  s.mute = square('sound', `Mute ${name}`, () => ask({ type: 'set_mute', channel: number, muted: s.mute.ariaPressed !== 'true' }).then(meters).catch(fail('Not changed')), 'square');
  const head = (label, onclick, name2) => make('header', {}, make('h2', { icon: symbol(number) }, name), square(name2, label, onclick));
  const front = [head(`${name} keys`, () => flip(true), 'settings'),
    make('button', { className: 'choice', icon: number ? undefined : 'device', onclick: e => number ? favourites(e.currentTarget, number) : output(e.currentTarget) }, s.choice, icon('down')),
    make('div', { className: 'fader' }, make('div', { className: 'scale' }), make('div', { className: 'slot' }, s.meter), s.slider),
    make('div', { className: 'level' }, s.mute, s.value), s.apps];
  const keys = () => number ? state.config.sound[key(number)] : { up: state.config.sound.master_up, down: state.config.sound.master_down, mute: state.config.sound.master_mute };
  const field = (label, which) => make('label', {}, label, hotkey(`${name} ${label}`, () => keys()[which], (c, v) => { number ? c.sound[key(number)][which] = v : c.sound[`master_${which}`] = v; }));
  const flip = on => {
    s.box.classList.toggle('turned', on);
    s.box.replaceChildren(...on ? [head('Back to the fader', () => flip(false), 'close'), make('div', { className: 'shortcuts' }, field('Volume up', 'up'), field('Volume down', 'down'), field('Mute', 'mute'),
      make('p', { className: 'dim', textContent: 'Works in games too. Click a field, then press the keys.' }))] : front);
    s.box.querySelector('header button').focus();
  };
  s.box = make('div', { className: 'strip' }, ...front);
  if (number) s.box.dataset.channel = key(number);
  strips.set(number, s);
  return s;
}

async function favourites(anchor, number) {
  const now = state.config.sound[key(number)].preset, all = await presets(number);
  const short = all.filter(p => p.favourite || p.id === now).slice(0, 10);
  menu(anchor, [...short.map(p => [p.name, 'star', () => use(number, p.id), { checked: p.id === now }]), short.length && null,
    ['All presets', 'search', async () => { const id = await pick(number, now, 'No preset'); if (id !== undefined) use(number, id); }],
    ['Edit this preset', 'rename', () => open(number), { off: !now }]].filter(i => i !== 0), 'full');
}
async function output(anchor) {
  let all;
  try { all = await devices(); } catch (e) { return fail('Devices not found')(e); }
  const now = state.status.sound?.output || state.config.sound.outputs[0];
  menu(anchor, all.map(([id, name]) => [name, 'device', () => change(c => { c.sound.outputs = [id, ...c.sound.outputs.filter(o => o !== id)]; }), { checked: id === now }]), 'start');
}

let names = [];
devices().then(d => { names = d; }).catch(() => {});
async function labels() {
  if ($('sonar').hidden || !strips.size) return;
  const s = state.config.sound, id = state.status.sound?.output || s.outputs[0];
  strips.get(0).choice.textContent = names.find(d => d[0] === id)?.[1] || (id ? 'Device not connected' : 'Any device');
  strips.get(0).apps.replaceChildren(make('h3', { textContent: 'Volume knob' }), make('div', { className: 'knob' }, keycaps(s.master_up), keycaps(s.master_down)));
  for (const [n, x] of strips) if (n) x.choice.textContent = (await presets(n)).find(p => p.id === s[key(n)].preset)?.name || 'No preset';
  const { apps } = await ask({ type: 'apps' });
  for (const [n, x] of strips) {
    if (!n) continue;
    const mine = apps.filter(a => a.channel === n);
    x.apps.replaceChildren(make('h3', { textContent: 'Apps' }), mine.length ? make('ul', {}, ...mine.map(a => make('li', { className: a.active ? 'on' : '', title: a.active ? 'Playing now' : 'Quiet' }, text('cut', a.name)))) : make('p', { className: 'dim', textContent: 'Nothing plays here' }));
  }
}

const mix = slider({ least: -1, most: 1, step: 0.02, zero: 0, label: 'ChatMix, from game to chat', oninput: latest(v => change(c => { c.sound.chat_mix = v; })) });
const chatmix = make('div', { id: 'chatmix' }, make('h3', { textContent: 'ChatMix' }), icon('game'), mix, icon('chat'));

async function meters() {
  if (page || $('sonar').hidden || document.hidden || !state.config) return;
  const { strips: all } = await ask({ type: 'mixer' });
  if (all.length !== strips.size || all.some(a => !strips.has(a.channel))) {
    strips.clear();
    const boxes = all.map(a => strip(a.channel).box);
    boxes.at(-1).classList.add('last');
    $('mixer').style.setProperty('--n', all.length - 1);
    $('mixer').replaceChildren(...boxes, ...all.length > 2 ? [chatmix] : []);
    for (const [n] of CHANNELS) $(`tab${n}`).hidden = !strips.has(n);
    labels().catch(fail('Mixer not loaded'));
  }
  if (document.activeElement !== mix) mix.set(state.config.sound.chat_mix);
  for (const a of all) {
    const s = strips.get(a.channel);
    // Do not move the slider under the hand.
    if (Date.now() - s.held > 600) { s.slider.value = Math.round(a.volume * 100); s.value.textContent = s.slider.value; }
    if (s.mute.ariaPressed !== String(a.muted)) {
      s.mute.ariaPressed = a.muted;
      s.mute.replaceChildren(icon(a.muted ? 'muted' : 'sound'));
      s.box.classList.toggle('muted', a.muted);
    }
    const level = a.peak > 0 ? Math.max(0, Math.min(1, (20 * Math.log10(a.peak) + 60) / 60)) : 0;
    s.meter.style.scale = `1 ${level * s.slider.value / 100}`;
  }
}
(async function loop() {
  try { await meters(); } catch { /* the settings poll tells of a lost connection */ }
  setTimeout(loop, 60);
})();

// Channel page: the presets at the top, then one panel for each part of the sound.

const RANGE = 12; // most dB a band can do
const SCALE = 18; // dB shown up and down
const KINDS = { peakingEQ: 'Peak', lowShelving: 'Low shelf', highShelving: 'High shelf', lowPass: 'Low pass', highPass: 'High pass', notchFilter: 'Notch' };
const REGIONS = [['Sub bass', 20], ['Bass', 60], ['Low mids', 250], ['Mid range', 500], ['Upper mids', 2000], ['Highs', 6000], ['', 20000]];
const SPEAKERS = [['center', 'C'], ['frontLeft', 'L'], ['frontRight', 'R'], ['sideLeft', 'SL'], ['sideRight', 'SR'], ['rearLeft', 'RL'], ['rearRight', 'RR']];
let browsing = false, filter = 'all', wanted = '';
let list = [], id, data, curve = [], changed = false, band = 1;

addEventListener('presets', () => { if (page) load().catch(fail('Preset not loaded')); else labels(); });

const panel = (title, on, ...children) => make('div', { className: 'box panel' }, make('header', {}, make('h2', { textContent: title }), on), make('div', { className: 'body' }, ...children));

async function load(fresh = false) {
  const number = page;
  if (fresh) forget();
  if (!state.config) await refresh();
  const all = await presets(number, fresh);
  if (page !== number) return;
  list = all;
  id = state.config.sound[key(number)].preset;
  data = undefined;
  if (list.some(p => p.id === id)) {
    const r = await ask({ type: 'get_preset', id });
    if (page !== number) return;
    ({ data, curve, changed } = r);
  }
  draw();
}
const act = (what, ...rest) => what(...rest).then(() => load(true)).catch(fail('Not changed'));
const choose = p => use(page, p.id).then(() => load());
const create = async p => { const made = await copy(p); if (!made) return; await use(page, made); browsing = false; load(true); };
const bringFile = async () => { const made = await fromFile(page); if (!made) return; await use(page, made); browsing = false; load(true); };
const more = (anchor, p) => menu(anchor, [
  ['Save as a new preset', 'copy', () => create(p)],
  ['Save to a file', 'folder', () => toFile(p)],
  ['Rename', 'rename', () => act(rename, p), { off: p.built_in }],
  ['Reset to original', 'reset', () => act(reset, p), { off: !(p.id === id ? changed : p.changed) }],
  null,
  ['Delete', 'bin', () => act(remove, p), { bad: true, off: p.built_in }]]);
const starred = p => { const b = square('star', p.favourite ? `Remove ${p.name} from favourites` : `Add ${p.name} to favourites`, () => act(star, p), 'square plain star'); b.ariaPressed = p.favourite; return b; };

let current; // the picture and the small line of the preset in use
function draw() {
  const now = list.find(p => p.id === id), favourites = list.filter(p => p.favourite), at = $('sonar').scrollTop;
  current = { tile: tile(now), note: text('dim') };
  const card = make('div', { className: 'box current' }, current.tile, make('div', { className: 'cut' }, make('strong', { className: 'cut', textContent: now?.name || 'No preset', title: now?.name || '' }), current.note),
    make('div', { className: 'side' }, ...now ? [starred(now), square('more', `More for ${now.name}`, e => more(e.currentTarget, now))] : []));
  const browse = make('button', { icon: browsing ? 'close' : 'search', ariaLabel: browsing ? 'Close presets' : 'Browse presets', title: browsing ? 'Close presets' : 'Browse presets', ariaExpanded: browsing, onclick: () => { browsing = !browsing; draw(); } });
  const slots = Array.from({ length: 9 }, (_, i) => favourites[i]);
  const top = make('div', { className: 'presetbar' }, card, browse, make('div', { className: 'box favourites', role: 'group', ariaLabel: 'Favourites' },
    ...slots.map(p => p ? make('button', { ariaPressed: p.id === id, title: p.name, onclick: () => choose(p) }, tile(p, 100, 50), make('span', { textContent: p.name })) : make('div', { title: 'Star a preset to put it here' }))));
  $('channel').replaceChildren(top, ...browsing ? [sheet()] : !list.length ? [make('div', { className: 'box' }, empty('bring', 'No presets yet', 'Bring yours over from SteelSeries Sonar. Sonar keeps its own copy.', make('button', { className: 'main', textContent: 'Import from Sonar', onclick: importSonar })))]
    : !data ? [make('div', { className: 'box' }, empty(symbol(page), 'No preset on this channel', 'The sound goes through as it is. Pick a preset to shape it.', make('button', { className: 'main', textContent: 'Browse presets', onclick: () => { browsing = true; draw(); } })))]
      : editor());
  status();
  $('sonar').scrollTop = at;
}
function status() {
  const now = list.find(p => p.id === id);
  current.note.textContent = !now ? 'Sound goes through as it is' : changed ? 'Changed by you' : origin(now);
}

function sheet() {
  const own = { all: () => true, steelseries: p => p.built_in, favourites: p => p.favourite, mine: p => !p.built_in };
  const cards = make('div', { className: 'cards' });
  const fill = () => {
    const found = list.filter(p => own[filter](p) && p.name.toLowerCase().includes(wanted));
    cards.replaceChildren(...found.length ? found.map(p => {
      const c = make('div', { className: 'card' }, tile(p), make('div', { className: 'cut' }, make('h3', { className: 'cut', textContent: p.name, title: p.name }), text('dim', p.changed ? 'Changed by you' : origin(p))),
        make('button', { className: 'pick', ariaLabel: `Use ${p.name}`, onclick: () => choose(p) }), make('div', { className: 'side' }, starred(p), square('more', `More for ${p.name}`, e => more(e.currentTarget, p))));
      if (p.id === id) c.ariaCurrent = 'true';
      return c;
    }) : [empty('search', 'No preset fits', wanted ? `Nothing here is called ${wanted}.` : filter === 'favourites' ? 'Star a preset and it shows up here.' : 'Save a preset as a new one and it shows up here.')]);
    cards.classList.toggle('none', !found.length);
  };
  const field = search('Search presets', v => { wanted = v; fill(); });
  field.querySelector('input').value = wanted;
  const tabs = [['all', 'All'], ['steelseries', 'SteelSeries'], ['favourites', 'Favourites'], ['mine', 'My presets']].map(([f, label]) => make('button', { ariaPressed: f === filter, onclick: e => { filter = f; for (const b of tabs) b.ariaPressed = b === e.currentTarget; fill(); } }, label, text('', list.filter(own[f]).length)));
  fill();
  const now = list.find(p => p.id === id);
  return make('div', { className: 'box', id: 'browse' }, make('header', {}, make('h2', { textContent: `${named(page)} presets` }), make('div', { className: 'side' }, make('button', { icon: 'bring', textContent: '', onclick: bringFile }, 'From a file'), now && make('button', { icon: 'plus', textContent: '', onclick: () => create(now) }, 'New preset'))),
    make('div', { className: 'filters' }, ...tabs, field), cards);
}

// Equaliser

const X = f => Math.log(f / 20) / Math.log(1000);
const Y = g => 0.5 - Math.max(-SCALE, Math.min(SCALE, g)) / SCALE / 2;
const within = (v, least, most) => Math.max(least, Math.min(most, v));
const save = latest(async ([to, value]) => {
  const r = await ask({ type: 'save_preset', id: to, data: value });
  if (to !== id) return;
  ({ curve, changed } = r);
  eq.line?.();
  status();
  const p = list.find(p => p.id === to);
  if (!p) return;
  p.changed = changed;
  p.curve = Array.from({ length: 40 }, (_, i) => curve[Math.round(i / 39 * (curve.length - 1))]);
  const fresh = tile(p);
  current.tile.replaceWith(fresh);
  current.tile = fresh;
});
const edited = () => save([id, structuredClone(data)]);

let eq = {};
function equaliser() {
  const bandOf = n => data.parametricEQ[`filter${n}`];
  const grid = svg('svg', { viewBox: '0 0 1000 1000', preserveAspectRatio: 'none', 'aria-hidden': 'true' });
  const hz = make('div', { className: 'axis hz' }), db = make('div', { className: 'axis db' });
  for (const f of [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000]) {
    if (f > 20 && f < 20000) grid.append(svg('path', { d: `M${X(f) * 1000} 0V1000`, class: 'grid' }));
    hz.append(make('span', { textContent: f < 1000 ? f : `${f / 1000}k`, css: { left: `${X(f) * 100}%` } }));
  }
  for (const g of [12, 6, 0, -6, -12]) {
    grid.append(svg('path', { d: `M0 ${Y(g) * 1000}H1000`, class: g ? 'grid' : 'zero' }));
    db.append(make('span', { textContent: g > 0 ? `+${g}` : g, css: { top: `${Y(g) * 100}%` } }));
  }
  const area = svg('path', { class: 'area' }), path = svg('path', { class: 'curve' });
  grid.append(area, path);
  const graph = make('div', { className: 'graph', role: 'group', ariaLabel: 'Equaliser bands' });
  const dots = Array.from({ length: 10 }, (_, i) => {
    const n = i + 1, b = make('button', { textContent: n });
    b.onfocus = () => { band = n; paint(); };
    b.onpointerdown = e => { b.focus(); b.setPointerCapture(e.pointerId); };
    b.onpointermove = e => {
      if (!b.hasPointerCapture(e.pointerId)) return;
      const r = graph.getBoundingClientRect(), f = bandOf(n);
      f.enabled = true;
      f.frequency = Math.round(20 * 1000 ** within((e.clientX - r.left) / r.width, 0, 1));
      f.gain = within(Math.round((0.5 - within((e.clientY - r.top) / r.height, 0, 1)) * 2 * SCALE * 10) / 10, -RANGE, RANGE);
      moved();
    };
    b.onkeydown = e => {
      const f = bandOf(n), step = { ArrowUp: [0, 0.5], ArrowDown: [0, -0.5], ArrowRight: [1, 0], ArrowLeft: [-1, 0] }[e.key];
      if (!step) return;
      e.preventDefault();
      f.gain = within(Math.round((f.gain + step[1]) * 10) / 10, -RANGE, RANGE);
      f.frequency = within(Math.round(f.frequency * 1.05946 ** step[0]), 20, 20000);
      moved();
    };
    b.addEventListener('wheel', e => {
      e.preventDefault();
      band = n;
      bandOf(n).qFactor = within(Math.round(bandOf(n).qFactor * (e.deltaY < 0 ? 1.1 : 1 / 1.1) * 1000) / 1000, 0.1, 10);
      moved();
    }, { passive: false });
    b.ondblclick = () => { bandOf(n).enabled = !bandOf(n).enabled; moved(); };
    return b;
  });
  graph.append(grid, ...dots);

  const title = make('h3'), fields = {};
  const set = (k, v) => { if (v !== undefined) bandOf(band)[k] = v; moved(); };
  const number = (k, label, unit, least, most, step) => {
    const i = fields[k] = make('input', { type: 'number', min: least, max: most, step, ariaLabel: label });
    i.onchange = () => set(k, i.value === '' ? undefined : within(i.valueAsNumber, least, most));
    return make('label', {}, label, i, unit);
  };
  fields.type = make('select', { ariaLabel: 'Shape', onchange: () => set('type', fields.type.value) }, ...Object.entries(KINDS).map(([value, textContent]) => make('option', { value, textContent })));
  fields.enabled = toggle('Band on', true, v => set('enabled', v));
  const row = make('div', { className: 'bandrow' }, title, make('label', {}, 'Shape', fields.type), number('frequency', 'Frequency', 'Hz', 20, 20000, 1), number('gain', 'Gain', 'dB', -RANGE, RANGE, 0.1), number('qFactor', 'Width (Q)', '', 0.1, 10, 0.1), make('label', {}, 'Band on', fields.enabled));

  const line = () => {
    const d = curve.map((g, i) => `${i ? 'L' : 'M'}${(i / (curve.length - 1) * 1000).toFixed(1)} ${(Y(g) * 1000).toFixed(1)}`).join('');
    path.setAttribute('d', d);
    area.setAttribute('d', d && `${d}V500H0z`);
  };
  const paint = () => {
    dots.forEach((b, i) => {
      const f = bandOf(i + 1), flat = ['lowPass', 'highPass', 'notchFilter'].includes(f.type);
      b.style.left = `${X(within(f.frequency, 20, 20000)) * 100}%`;
      b.style.top = `${Y(flat ? 0 : f.gain) * 100}%`;
      b.classList.toggle('off', !f.enabled);
      b.ariaPressed = band === i + 1;
      b.ariaLabel = `Band ${i + 1}, ${Math.round(f.frequency)} Hz, ${decibels(f.gain)}${f.enabled ? '' : ', off'}`;
    });
    const f = bandOf(band);
    title.textContent = `Band ${band}`;
    for (const [k, i] of Object.entries(fields)) if (i !== document.activeElement) i.type === 'checkbox' ? i.checked = f[k] : i.value = k === 'type' ? f[k] : Math.round(f[k] * 1000) / 1000;
  };
  const moved = () => { paint(); edited(); };
  eq = { line };
  paint();
  line();
  const p = panel('Equaliser', toggle('Equaliser', data.parametricEQ.enabled, v => { data.parametricEQ.enabled = v; p.classList.toggle('off', !v); edited(); }),
    make('div', { className: 'eq' }, make('div', { className: 'ranges', css: { 'grid-template-columns': REGIONS.slice(0, -1).map(([, f], i) => `${X(REGIONS[i + 1][1]) - X(f)}fr`).join(' ') } }, ...REGIONS.slice(0, -1).map(([n]) => make('span', { textContent: n }))), db, graph, hz),
    row, data.bassBoostState && make('div', { className: 'tone' }, ...[['Bass', 'bassBoostState'], ['Voice', 'voiceClarityState'], ['Treble', 'trebleBoostState']].map(([label, k]) =>
      slide(label, data[k].value, v => { data[k] = { ...data[k], enabled: true, value: v }; }))));
  p.classList.toggle('off', !data.parametricEQ.enabled);
  return p;
}
function slide(label, value, set, least = -12, most = 12, zero = 0) {
  const s = slider({ least, most, step: 0.5, value, zero, label, write: decibels, oninput: v => { set(v); edited(); } });
  return make('label', { className: 'slide' }, text('', label), s, s.out);
}

function space() {
  const ring = make('div', { className: 'ring', role: 'group', ariaLabel: 'Speakers around you' }), channels = data.virtualSurroundChannels;
  const head = svg('svg', { viewBox: '0 0 64 64', 'aria-hidden': 'true' });
  head.append(svg('path', { d: 'M32 6l5 9a18 18 0 0 1 12.5 14h2.5a3 3 0 0 1 3 3v6a3 3 0 0 1-3 3h-2.5a18 18 0 0 1-35 0H12a3 3 0 0 1-3-3v-6a3 3 0 0 1 3-3h2.5A18 18 0 0 1 27 15z' }));
  ring.append(head);
  for (const [k, label] of SPEAKERS) {
    const b = make('button', { textContent: label });
    const place = () => {
      const a = channels[k].position * Math.PI / 180;
      b.style.left = `${50 - Math.sin(a) * 42}%`;
      b.style.top = `${50 - Math.cos(a) * 42}%`;
      b.ariaLabel = `${k.replace(/[A-Z]/, c => ` ${c.toLowerCase()}`)} speaker, ${Math.abs(channels[k].position)} degrees ${channels[k].position < 0 ? 'right' : 'left'}`;
      b.title = `${Math.abs(channels[k].position)}°`;
    };
    const turn = v => { channels[k].position = Math.round(((v + 540) % 360) - 180); place(); edited(); };
    b.onpointerdown = e => { b.setPointerCapture(e.pointerId); };
    b.onpointermove = e => {
      if (!b.hasPointerCapture(e.pointerId) || !e.buttons) return;
      const r = ring.getBoundingClientRect();
      turn(Math.atan2(r.left + r.width / 2 - e.clientX, r.top + r.height / 2 - e.clientY) * 180 / Math.PI);
    };
    b.onkeydown = e => { const step = { ArrowLeft: 5, ArrowRight: -5 }[e.key]; if (step) { e.preventDefault(); turn(channels[k].position + step); } };
    place();
    ring.append(b);
  }
  const room = slider({ least: -12, most: 6, step: 0.5, value: data.reverbGainDB, zero: -12, label: 'From performance to immersion', oninput: v => { data.reverbGainDB = v; edited(); } });
  const p = panel('Spatial audio', toggle('Spatial audio', data.virtualSurroundState, v => { data.virtualSurroundState = v; p.classList.toggle('off', !v); edited(); }),
    make('div', { className: 'space' }, ring, make('div', {}, make('h3', { textContent: 'Seven speakers around your head' }),
      make('p', { textContent: 'For headphones. Drag a speaker to move it. Games have to send 7.1 sound for steps behind you to come from behind you.' }),
      make('div', { className: 'ends' }, room, text('', 'Performance'), text('', 'Immersion')))));
  p.classList.toggle('off', !data.virtualSurroundState);
  return p;
}

function editor() {
  if (!data.bassBoostState) return [equaliser(), make('p', { className: 'dim', textContent: 'Noise reduction for Chat is not built yet. Of this preset, only the equaliser is heard.' })];
  const smart = panel('Smart volume', toggle('Smart volume', data.smartVolume.enabled, v => { data.smartVolume.enabled = v; smart.classList.toggle('off', !v); edited(); }),
    make('p', { className: 'dim', textContent: 'Brings quiet and loud sounds closer together.' }),
    segments('Loudness', [['quiet', 'Quiet'], ['balanced', 'Balanced'], ['loud', 'Loud']], data.smartVolume.loudness, v => { data.smartVolume.loudness = v; edited(); }));
  smart.classList.toggle('off', !data.smartVolume.enabled);
  return [equaliser(), space(), make('div', { className: 'pair' },
    panel('Volume boost', undefined, make('p', { className: 'dim', textContent: 'Louder than the slider allows. A limiter keeps it from distorting.' }), slide('Gain', data.generalGain, v => { data.generalGain = v; })), smart)];
}

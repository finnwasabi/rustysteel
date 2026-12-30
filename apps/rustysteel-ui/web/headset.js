// The base station stays connected even when the headset is off.
import { $, ask, choose, empty, fail, inUse, latest, make, onRefresh, redraw, refresh, segments, slider, state, text, toggle } from './ui.js';
import { group, row } from './settings.js';

export function rail(go) {
  const button = document.querySelector('#rail [data-page=headset]');
  button.hidden = !state.status.headset;
  if (button.hidden && !$('headset').hidden) go('sonar');
}

const times = ['Never', '1 minute', '5 minutes', '10 minutes', '15 minutes', '30 minutes', '60 minutes'].map((t, i) => [i, t]);
const screen = ['screen_brightness', 'screen_dim', 'home_screen'];
const writable = (h, key) => h && !h.locked && (screen.includes(key) || (h.link !== 'offline' && h.values.auto_off != null)) && h.values[key] != null;

// Keep one queue per setting across redraws. A poll during a write still has the old value.
const pending = new Map(), writers = new Map();
function set(key, value) {
  if (!writers.has(key)) writers.set(key, latest(async edit => {
    try {
      if (writable(state.status.headset, key)) await ask({ type: 'set_headset', setting: key, value: edit.value });
    } catch (e) {
      fail('Not changed')(e);
    } finally {
      if (pending.get(key) === edit) {
        pending.delete(key);
        drawn = undefined; // A refused edit needs a redraw even if the device reports the same value.
      }
      await refresh();
    }
  }));
  const edit = { value: Number(value) };
  pending.set(key, edit);
  return writers.get(key)(edit);
}

function battery(label, level, missing = 'Unknown') {
  const steps = level == null ? null : Math.round(level / 12.5);
  const low = level != null && level <= 25;
  const gauge = make('span', { className: 'cells', ariaHidden: 'true' },
    ...Array.from({ length: 8 }, (_, i) => make('i', { className: i < steps ? 'full' : '' })));
  return make('div', { className: 'battery' }, text('dim', label),
    text(low ? 'number low' : 'number', gauge, level == null ? missing : `${low ? 'Low · ' : ''}${Math.round(level)}%`));
}

function header(h) {
  const name = make('h1', { textContent: h.name });
  if (h.locked === 'gg') return make('div', { className: 'head' }, name);
  const offline = h.locked === 'unfamiliar' && h.battery == null ? 'Connection unknown' : 'Off';
  const link = { online: 'Connected', charging: 'Charging', offline }[h.link];
  return make('div', { className: 'head' },
    make('div', {}, name,
      text('connection dim', make('i', { className: h.link === 'offline' ? 'dot' : 'dot on' }), link, h.firmware && ` · Firmware ${h.firmware.split(' · ')[0]}`)),
    battery('Headset battery', h.battery), battery('Spare in base station', h.spare, h.spare_known || h.battery != null ? 'No battery' : 'Unknown'));
}

let drawn;
export function show() {
  const page = $('headset'), h = state.status?.headset;
  if (page.hidden || !h) return;
  const now = JSON.stringify(h);
  if (now === drawn || pending.size || inUse(page)) return;
  drawn = now;
  if (h.locked === 'gg') return redraw(page, header(h),
    empty('headset', 'SteelSeries GG is running', 'Quit SteelSeries GG to use this page. Right-click its tray icon and choose Exit.'));

  const setting = (key, title, detail, options) => {
    const value = h.values[key], send = v => set(key, v);
    if (value == null) return row(title, detail, text('dim', 'Unknown'));
    let control;
    if (options === times) control = choose(title, times, value, send);
    else if (options) control = segments(title, options, value, send);
    else if (key === 'bluetooth_at_start') control = toggle(title, !!value, send);
    else {
      const s = slider({ least: 1, most: 10, value, label: title, write: String, oninput: send });
      control = make('div', { className: 'slide' }, s, s.out);
    }
    const line = row(title, detail, control);
    if (!writable(h, key)) for (const e of line.querySelectorAll('input, select, button')) e.disabled = true;
    return line;
  };
  const notice = h.locked === 'unfamiliar' ? 'RustySteel does not recognise this firmware. You can read the settings but cannot change them.'
    : h.link === 'charging' && h.values.auto_off == null ? 'Only the base station screen can be changed until the headset connects by radio.'
    : h.link === 'offline' ? 'Only the base station screen can be changed while the headset is off. Turn it on to change the other settings.' : '';
  redraw(page, header(h), notice && make('div', { className: 'notice', role: 'status' }, make('p', { textContent: notice })),
    group('Headset',
      setting('auto_off', 'Switch off after', 'How long the headset stays on when there is no sound.', times),
      setting('wireless_mode', '2.4 GHz mode', 'Choose speed for less delay or range to sit farther away.', [[0, 'Speed'], [1, 'Range']]),
      setting('mic_light', 'Microphone light', 'How bright the light is when the microphone is muted.')),
    group('Bluetooth',
      setting('bluetooth_at_start', 'Bluetooth at startup', 'Turn on Bluetooth when you switch on the headset.'),
      setting('call_sound', 'Game sound during calls', 'What you hear from the game while on a Bluetooth call.', [[0, 'No change'], [1, 'Lower by 12 dB'], [2, 'Mute']])),
    group('Base station screen',
      setting('screen_brightness', 'Screen brightness', 'How bright the screen is before it dims.'),
      setting('screen_dim', 'Dim after', 'How long the screen stays bright when left alone.', times),
      setting('home_screen', 'Home screen', 'How much information the base station shows.', [[0, 'Detailed'], [1, 'Simple']])));
}
onRefresh(show);

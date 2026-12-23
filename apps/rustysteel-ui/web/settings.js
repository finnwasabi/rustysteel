// Settings that have no better place.
import { $, ask, change, choose, decibels, fail, hotkey, invoke, make, onRefresh, question, segments, slider, state, toast, toggle } from './ui.js';
import { forget } from './presets.js';

let heads, outputs, inputs, filled;
export async function show() {
  try { ({ heads, outputs } = await ask({ type: 'outputs' })); } catch (e) { fail('Devices not found')(e); }
  try { ({ inputs } = await ask({ type: 'inputs' })); } catch { inputs = []; }
  filled = undefined;
  draw();
}

export const devices = async () => (await ask({ type: 'outputs' })).outputs;
export async function importSonar() {
  try {
    const r = await ask({ type: 'import_sonar' });
    forget();
    toast(`${r.presets} new presets`, [r.profiles && `${r.profiles} game profiles came along.`, r.skipped.length && `${r.skipped.length} presets could not be read.`, !r.presets && 'Everything was here already.'].filter(Boolean).join(' '));
    dispatchEvent(new Event('presets'));
  } catch (e) { fail('Not imported')(e); }
}
export async function sound(on) {
  if (on && !await question({ title: 'Switch your sound to RustySteel?', detail: 'Quit SteelSeries GG first: right click its icon in the tray, then Exit. Your headset, channels and presets stay as they are, and you can switch back here at any time.', action: 'Switch' })) return;
  await change(c => { c.sound.enabled = on; });
}

const row = (title, detail, control) => make('div', { className: 'row' }, make('div', {}, make('h3', { textContent: title }), detail && make('p', { textContent: detail })), control);
const group = (title, ...rows) => make('div', { className: 'group' }, make('h2', { textContent: title }), make('div', { className: 'box' }, ...rows));

function draw() {
  if ($('settings').hidden || !state.config || !outputs) return;
  const { general, capture, sound: s } = state.config, { version, capture_pid, capture_restarts } = state.status;
  const now = JSON.stringify([general, { ...s, master: 0, profiles: 0 }, capture, capture_pid]);
  // Never under the hand of someone who is typing or dragging
  if (now === filled || ($('settings').contains(document.activeElement) && document.activeElement.matches('input:not([type=checkbox]), select:open'))) return;
  filled = now;
  const set = (part, key) => v => change(c => { c[part][key] = v; });
  const key = (title, name) => row(title, '', hotkey(title, () => state.config.sound[name], (c, v) => { c.sound[name] = v; }));
  const device = s.outputs[0] || '', all = [['', 'Any device'], ...outputs];
  if (!all.some(d => d[0] === device)) all.push([device, 'Chosen device, not connected']);
  const mic = s.inputs[0] || '', mics = [['', 'Any microphone'], ...inputs || []];
  if (!mics.some(d => d[0] === mic)) mics.push([mic, 'Chosen microphone, not connected']);
  const gain = slider({ least: -12, most: 12, step: 0.5, value: s.boost, zero: 0, label: 'Loudness', write: decibels, oninput: set('sound', 'boost') });
  const folder = make('input', { type: 'text', value: capture.clip_dir, placeholder: 'Videos\\RustySteelGG', ariaLabel: 'Clip folder' });
  folder.onchange = () => set('capture', 'clip_dir')(folder.value.trim());

  const at = $('settings').scrollTop;
  $('settings').replaceChildren(make('div', {}, make('h1', { textContent: 'Settings' }),
    group('General',
      row('Theme', '', segments('Theme', [['', 'Windows'], ['light', 'Light'], ['dark', 'Dark']], ['light', 'dark'].includes(general.theme) ? general.theme : '', set('general', 'theme'))),
      row('Start with Windows', 'Runs quietly in the tray, so the volume knob and clips always work.', toggle('Start with Windows', general.start_with_windows, set('general', 'start_with_windows')))),
    group('Sound',
      row('Sound through RustySteel', s.enabled ? 'On. SteelSeries Sonar\'s own effect is off while this runs.' : 'Off. SteelSeries Sonar handles your sound.', toggle('Sound through RustySteel', s.enabled, v => { sound(v).then(show); })),
      row('Play on', 'When it is unplugged, the next device takes over.', choose('Play on', all, device, v => change(c => { c.sound.outputs = [v, ...c.sound.outputs.filter(o => o !== v)].filter(Boolean); }))),
      row('Microphone', 'Apps hear it as SteelSeries Sonar - Microphone, with the effects of the Mic channel.', choose('Microphone', mics, mic, v => change(c => { c.sound.inputs = [v, ...c.sound.inputs.filter(i => i !== v)].filter(Boolean); }))),
      row('Loudness', '+4.5 dB is as loud as Sonar with the same sliders.', make('div', { className: 'slide' }, gain, gain.out)),
      row('Head for spatial audio', 'Ears differ. Pick the one where sounds seem to come from outside your head.', choose('Head for spatial audio', heads.map(h => [h, h]), s.head, set('sound', 'head'))),
      row('Presets and game profiles', 'Copies them from SteelSeries GG. What is here already is never overwritten.', make('button', { textContent: 'Import from Sonar', icon: 'bring', onclick: importSonar }))),
    group('Volume knob',
      key('Master up', 'master_up'), key('Master down', 'master_down'), key('Mute master', 'master_mute'),
      row('Show the volume on screen', 'A small panel over your game for a moment.', toggle('Show the volume on screen', s.overlay, set('sound', 'overlay')))),
    group('Moments',
      row('Record games', 'Keeps the last moments in memory. Nothing is written until you save a clip.', toggle('Record games', capture.enabled, set('capture', 'enabled'))),
      row('Record the microphone', 'On its own sound track.', toggle('Record the microphone', capture.microphone, set('capture', 'microphone'))),
      row('Tell me when a clip is saved', 'A sound and a message.', toggle('Tell me when a clip is saved', capture.notify, set('capture', 'notify'))),
      row('Show clips from SteelSeries Moments', 'They stay where they are.', toggle('Show clips from SteelSeries Moments', capture.show_gg_clips, set('capture', 'show_gg_clips'))),
      row('Clip folder', '', folder)),
    group('About', row(`RustySteel GG ${version}`, capture_pid ? `Recording process ${capture_pid}, ${capture_restarts} unexpected restarts` : 'The recording process is not running', make('button', { textContent: 'Restart recording', icon: 'reset', onclick: () => ask({ type: 'restart_capture' }).then(() => toast('Recording starts again'), fail('Not restarted')) })))));
  $('settings').scrollTop = at;
}
onRefresh(draw);

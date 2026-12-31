import { t as tr } from './i18n.js';
import { ask, change, invoke, question, state } from './ui.js';

// None omits the track; an empty endpoint ID follows Windows' default input.
// Prefixing device IDs keeps them distinct from these two UI choices.
export const NO_MIC = 'none';
const deviceValue = id => 'device:' + id;
export const clipMicValue = c => c.microphone ? c.microphone_device ? deviceValue(c.microphone_device) : '' : NO_MIC;
export const screenName = id => id.replace(/^\W*DISPLAY/i, tr("capture-devices.screen_prefix", "Screen "));

export async function readClipInputs() {
  const { inputs } = await ask({ type: 'clip_inputs' });
  if (!Array.isArray(inputs)) throw Error(tr("capture-devices.inputs_failed", "Microphone inputs could not be loaded."));
  return inputs;
}

export async function readCaptureScreens() {
  const screens = await invoke('screens');
  if (!Array.isArray(screens)) throw Error(tr("capture-devices.screens_failed", "Screens could not be loaded."));
  return screens;
}

// Undefined means enumeration failed/not completed, not that a device is unplugged.
export function screenOptions(screens, selected) {
  const resolution = (name, w, h) => tr("capture-devices.screen_resolution", "{screen} · {width} × {height}", { screen: name, width: w, height: h });
  const main = screens?.find(s => s[3]);
  const primary = tr("capture-devices.windows_main_screen", "Windows main screen");
  const options = [['', main ? resolution(primary, main[1], main[2]) : primary]];
  for (const [id, w, h, isPrimary] of screens ?? []) {
    if (!id || options.some(([value]) => value === id)) continue;
    const name = screenName(id) + (isPrimary ? tr("capture-devices.main_indicator", " (main)") : '');
    options.push([id, resolution(name, w, h)]);
  }
  if (selected && !options.some(([id]) => id === selected)) {
    options.push([selected, screens ? tr("capture-devices.screen_disconnected", "{screen} (not connected)", { screen: screenName(selected) }) : screenName(selected)]);
  }
  return options;
}

export function micOptions(inputs, capture) {
  const options = [[NO_MIC, tr("capture-devices.no_mic", "None — no microphone track")], ['', tr("capture-devices.windows_default_mic", "Windows default microphone")]];
  for (const [id, name] of inputs ?? []) {
    if (id && !options.some(([value]) => value === deviceValue(id))) options.push([deviceValue(id), name]);
  }
  const selected = clipMicValue(capture);
  if (selected && selected !== NO_MIC && !options.some(([value]) => value === selected)) {
    options.push([selected, inputs ? tr("capture-devices.mic_disconnected", "Selected microphone (not connected)") : tr("capture-devices.selected_mic", "Selected microphone")]);
  }
  return options;
}

// One saved config edit, never turn a track on with the default input between
// selecting an explicit device and applying its ID. Preserve mute and all audio
// routing/Windows choices. The backend owns the source-restart semantics.
export async function setCaptureDevice(kind, value, close = () => {}) {
  const current = state.config.capture;
  const existing = kind === 'screen' ? current.screen : clipMicValue(current);
  if (existing === value) return true;
  if (kind !== 'screen' && value !== NO_MIC && value !== '' && (!value.startsWith('device:') || value === 'device:')) return false;
  close();
  // A temporary session can start without changing config revision, so even
  // an apparently idle recorder may have gained a buffer before this edit
  // commits. Confirm all actual source changes, never an unchanged choice.
  const detail = kind === 'screen'
    ? tr("capture-devices.screen_change_temporary", "If capture is active, changing the screen discards any unsaved buffer and ends temporary desktop capture. Saved clips are kept.")
    : tr("capture-devices.change_buffer", "If capture is active, changing the microphone restarts it and discards any unsaved buffer. Saved clips are kept.");
  const warning = state.status.screen_recording ? detail + ' ' + tr("screen-recording.source_change", "The current screen video will stop and save the recorded portion.") : detail;
  if (!await question({ title: tr("capture-devices.change_source_title", "Change capture source?"), detail: warning, action: tr("capture-devices.change_source_action", "Change source") })) return false;
  return change(config => {
    const c = config.capture;
    if (kind === 'screen') c.screen = value;
    else if (value === NO_MIC) c.microphone = false;
    else {
      c.microphone_device = value === '' ? '' : value.slice('device:'.length);
      c.microphone = true;
    }
  });
}

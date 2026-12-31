import { t as tr } from './i18n.js';
// Capture sources, a selected-screen preview and one manual video action.
import { icon } from './icons.js';
import { ask, change, choose, fail, make, once, popover, question, redraw, refresh, state, text, toast, toggle, unseen } from './ui.js';
import { captureLabel, masterRecordingEnabled, recordingActive, setRecordingSource } from './recording.js';
import { clipMicValue, micOptions, readCaptureScreens, readClipInputs, screenOptions, setCaptureDevice } from './capture-devices.js';

import { monitorPreview } from './monitor-previews.js';

export async function setRecordingEnabled(enabled) {
  try {
    await ask({ type: 'set_recording_enabled', enabled });
    await refresh();
    return true;
  } catch (e) {
    fail(tr("capture-controls.recording_not_changed", "Recording not changed"))(e);
    return false;
  }
}

// Reuse the application's existing status refresh while the picker is open.
let updatePicker;
export const refreshCapturePicker = () => updatePicker?.();
const bufferActive = (c, s) => recordingActive(c, s.manual_desktop_capture || !!s.screen_recording) && !!s.game && !s.capture_problem;

export function captureStatusButton() {
  const c = state.config.capture, s = state.status, label = captureLabel(c, s);
  const active = bufferActive(c, s);
  const b = make('button', { className: 'capture-status', title: label, ariaLabel: tr("capture-controls.capture_status", "Capture status: ") + label, onclick: () => capturePicker(b) },
    make('i', { className: s.screen_recording ? 'dot recording' : active ? 'dot on' : 'dot' }), text('cut', s.screen_recording ? tr('capture-controls.capture', 'Capture') : label), icon('down'));
  return b;
}

function capturePicker(anchor) {
  const c = state.config.capture, s = state.status, manual = !!s.manual_desktop_capture;
  const full = s.screen_recording, fullPhase = full?.phase;
  let pop, clearPreview;
  const statusDot = make('i', { className: full ? 'dot recording' : bufferActive(c, s) ? 'dot on' : 'dot' });
  const statusText = make('span', { textContent: captureLabel(c, s) });
  const close = () => { clearPreview?.(); pop?.hidePopover(); };
  // Source changes retain the existing confirmation. Once it has closed, show
  // the picker for the authoritative saved selection, not an optimistic one.
  const selectSource = async (kind, next) => {
    const current = kind === 'screen' ? state.config.capture.screen || '' : clipMicValue(state.config.capture);
    if (next === current) return true;
    const saved = await setCaptureDevice(kind, next, close);
    if (saved) setTimeout(() => {
      if (unseen() || document.querySelector('dialog[open], [popover]:popover-open')) return;
      const currentAnchor = document.querySelector('#moments:not([hidden]) .capture-status');
      if (currentAnchor?.checkVisibility()) capturePicker(currentAnchor);
    }, 0);
    return saved;
  };
  const screenLabel = tr("capture-controls.screen", "Screen");
  const micLabel = tr("capture-controls.microphone", "Microphone");
  // Snapshot only on opening the picker. Enumeration failure is not a
  // disconnection and does not imply permission to select another device.
  const sourcePicker = (kind, label, get, options, value, iconName) => {
    const slot = make('div', { className: 'capture-device-options' }, make('p', { role: 'status', textContent: tr("capture-devices.loading", "Loading devices…") }));
    const render = (list, error) => {
      if (!pop?.matches(':popover-open')) return;
      const choices = options(list);
      const name = choices.find(([id]) => id === value)?.[1] || label;
      const select = full ? make('div', { className: 'capture-device-value cut', textContent: name, title: name }) : choose(label, choices, value, next => selectSource(kind, next));
      select.title = name;
      redraw(slot, select, ...kind === 'screen' && !full && list?.length ? [monitorPreview(list, value, pop, dispose => { clearPreview = dispose; })] : [], ...error ? [make('p', { role: 'status', className: 'dim', textContent: kind === 'screen' ? tr("capture-devices.screens_failed", "Screens could not be loaded.") : tr("capture-devices.inputs_failed", "Microphone inputs could not be loaded.") })] : []);
    };
    get().then(list => render(list, false), () => render(undefined, true));
    return make('div', { className: 'capture-device' }, make('div', { className: 'capture-device-body' }, make('div', { className: 'capture-device-label' }, icon(iconName), make('span', { textContent: label })), slot));
  };
  const screenPicker = sourcePicker('screen', screenLabel, readCaptureScreens, list => screenOptions(list, c.screen), c.screen || '', 'screen');
  const micPicker = sourcePicker('mic', micLabel, readClipInputs, list => micOptions(list, c), clipMicValue(c), 'mic');
  const micProblem = make('p', { role: 'status', className: 'dim', hidden: !c.microphone || s.clip_mic_available !== false,
    textContent: tr("capture-devices.mic_unavailable", "Microphone unavailable. Its track is silent until the selected input returns.") });
  const fullAction = make('button', {
    className: full && fullPhase !== 'saving' ? 'capture-video-action stop-video' : 'capture-video-action main',
    icon: full ? 'stop' : 'screen',
    disabled: fullPhase === 'saving',
    textContent: fullPhase === 'saving' ? tr("screen-recording.saving", "Saving screen recording")
      : full ? tr("screen-recording.stop_save", "Stop & Save") : tr("screen-recording.record_screen", "Record Screen"),
    onclick: once(async () => {
      if (fullPhase === 'saving') return;
      if (!full) {
        close();
        const accepted = await question({
          title: tr("screen-recording.confirm_title", "Record the selected screen?"),
          detail: tr("screen-recording.confirm_detail", "All visible windows on this screen and the selected audio will be recorded continuously to disk. Switching to this source can discard the unsaved replay buffer. Recording stops after 60 minutes or when disk space is low."),
          action: tr("screen-recording.record_screen", "Record Screen")
        });
        if (!accepted || state.status.screen_recording || state.config.capture.screen !== c.screen || clipMicValue(state.config.capture) !== clipMicValue(c)) return;
      }
      if (full && (!state.status.screen_recording || state.status.screen_recording.generation !== full.generation || state.status.screen_recording.phase === 'saving')) return;
      fullAction.disabled = true;
      // Close immediately: transient previews must not remain visible or
      // pending during the Start/Stop IPC round trip.
      close();
      try {
        await ask({ type: 'screen_recording', active: !full });
        await refresh();
        toast(full ? tr("screen-recording.saving", "Saving screen recording") : tr("screen-recording.starting", "Starting screen recording"),
          full ? tr("screen-recording.wait_save", "Wait for the final video to be saved.") : tr("screen-recording.record_detail", "Record continuously until Stop & Save. The save-clip shortcut still saves recent moments."));
      } catch (e) {
        fullAction.disabled = false;
        fail(tr("screen-recording.not_changed", "Screen recording not changed"))(e);
      }
    })
  });
  const previous = !full && s.screen_recording_result;
  const lastVideo = previous && make('p', { role: 'status', className: previous.result.Err || previous.interrupted ? 'dim bad' : 'dim',
    textContent: previous.result.Err ? tr("screen-recording.not_saved", "Video not saved") + ': ' + previous.result.Err
      : previous.interrupted ? tr("screen-recording.partial", "Partial video saved") + ': ' + previous.interrupted
      : tr("screen-recording.saved", "Screen recording saved") });
  const row = (label, on, edit) => make('label', { className: 'row' }, make('div', {}, text('', label)), toggle(label, on, edit));
  const muteLabel = tr("capture-controls.clip_mic_mute", "Mute microphone in clips");
  const mute = !full && c.microphone && toggle(muteLabel, !!s.clip_mic_muted, async off => {
    try {
      await ask({ type: 'microphone', off });
      close();
      await refresh();
      return true;
    } catch (e) {
      fail(tr("capture-controls.mic_mute_not_changed", "Clip microphone not changed"))(e);
      return false;
    }
  });
  const source = key => v => { close(); return change(x => setRecordingSource(x.capture, key, v)); };
  pop = popover(anchor, 'wide capture-picker',
    make('div', { className: 'capture-heading' }, make('h2', { textContent: tr("capture-controls.capture", "Capture") }), make('p', { className: 'capture-current', hidden: !full }, statusDot, statusText)),
    fullAction,
    !full && make('p', { className: 'capture-hint dim', textContent: tr("capture-controls.video_hint", "Saves a video when you stop.") }),
    !full && lastVideo && (previous.result.Err || previous.interrupted ? lastVideo : null),
    screenPicker,
    micPicker,
    micProblem,
    !full && make('div', { className: 'capture-replay' },
      make('div', { className: 'capture-replay-heading' }, make('b', { textContent: tr("capture-controls.automatic_clips", "Automatic clips") }), make('span', { className: 'dim', textContent: tr("capture-controls.replay_hint", "{seconds}s replay · {key}", { seconds: c.clip_seconds, key: c.save_hotkey || tr("capture-controls.save_clip", "Save clip") }) })),
      row(tr("capture-controls.enable_recording", "Enable recording"), masterRecordingEnabled(c, manual || !!full), v => { close(); return setRecordingEnabled(v); }),
      row(tr("capture-controls.automatic_game_capture", "Automatic game capture"), c.games, source('games')),
      row(tr("capture-controls.automatic_desktop_capture", "Automatic desktop capture"), c.desktop, source('desktop')),
      mute && make('label', { className: 'row', title: tr("capture-controls.mic_mute_detail", "Mute takes effect on the next capture update; previous buffered audio is kept.") }, make('div', {}, text('', muteLabel)), mute)),
    make('button', { className: 'capture-settings-link', icon: 'settings', textContent: tr("capture-controls.capture_settings", "Capture settings"), onclick: () => { close(); dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'capture' } })); } }));
  if (!pop) return;
  pop.addEventListener('beforetoggle', e => { if (e.newState === 'closed') clearPreview?.(); });
  const snapshot = JSON.stringify(c);
  updatePicker = () => {
    if (!pop?.matches(':popover-open')) { clearPreview?.(); updatePicker = undefined; return; }
    const config = state.config.capture, status = state.status;
    // A hotkey or another settings page may change the operation while this menu is open.
    if (manual !== !!status.manual_desktop_capture || full?.generation !== status.screen_recording?.generation || fullPhase !== status.screen_recording?.phase || snapshot !== JSON.stringify(config)) { close(); return; }
    const dot = status.screen_recording ? 'dot recording' : bufferActive(config, status) ? 'dot on' : 'dot';
    const label = captureLabel(config, status);
    if (statusDot.className !== dot) statusDot.className = dot;
    if (statusText.textContent !== label) statusText.textContent = label;
    if (mute && mute.checked !== !!status.clip_mic_muted) mute.checked = !!status.clip_mic_muted;
    const micHidden = !config.microphone || status.clip_mic_available !== false;
    if (micProblem.hidden !== micHidden) micProblem.hidden = micHidden;
  };

}

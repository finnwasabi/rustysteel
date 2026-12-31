import { t as tr } from './i18n.js';
// The Moments capture status expands to the temporary desktop controls.
import { icon } from './icons.js';
import { ask, change, choose, fail, make, once, popover, question, redraw, refresh, state, text, toast, toggle } from './ui.js';
import { automaticCaptureAfterStop, captureLabel, masterRecordingEnabled, recordingActive, setRecordingSource } from './recording.js';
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
    make('i', { className: s.screen_recording ? 'dot recording' : active ? 'dot on' : 'dot' }), text('cut', label), icon('down'));
  return b;
}

function capturePicker(anchor) {
  const c = state.config.capture, s = state.status, manual = !!s.manual_desktop_capture;
  const full = s.screen_recording, fullPhase = full?.phase;
  let pop, clearPreview;
  const statusDot = make('i', { className: full ? 'dot recording' : bufferActive(c, s) ? 'dot on' : 'dot' });
  const statusText = make('span', { textContent: captureLabel(c, s) });
  const close = () => { clearPreview?.(); pop?.hidePopover(); };
  const screenLabel = tr("capture-devices.screen_label", "Screen for desktop");
  const micLabel = tr("capture-devices.mic_label", "Microphone input for clips");
  // Snapshot only on opening the picker. Enumeration failure is not a
  // disconnection and does not imply permission to select another device.
  const sourcePicker = (kind, label, get, options, value, iconName) => {
    const slot = make('div', { className: 'capture-device-options' }, make('p', { role: 'status', textContent: tr("capture-devices.loading", "Loading devices…") }));
    const render = (list, error) => {
      const choices = options(list);
      const select = choose(label, choices, value, next => setCaptureDevice(kind, next, close));
      select.title = choices.find(([id]) => id === value)?.[1] || label;
      redraw(slot, select, ...kind === 'screen' && list?.length ? [monitorPreview(list, value, close, dispose => { clearPreview = dispose; })] : [], ...error ? [make('p', { role: 'status', className: 'dim', textContent: kind === 'screen' ? tr("capture-devices.screens_failed", "Screens could not be loaded.") : tr("capture-devices.inputs_failed", "Microphone inputs could not be loaded.") })] : []);
    };
    get().then(list => render(list, false), () => render(undefined, true));
    return make('div', { className: 'capture-screen capture-device' }, icon(iconName),
      make('div', { className: 'capture-device-body' }, make('b', { textContent: label }), slot));
  };
  const screenPicker = sourcePicker('screen', screenLabel, readCaptureScreens, list => screenOptions(list, c.screen), c.screen || '', 'screen');
  const micPicker = sourcePicker('mic', micLabel, readClipInputs, list => micOptions(list, c), clipMicValue(c), 'mic');
  const micProblem = make('p', { role: 'status', className: 'dim', hidden: !c.microphone || s.clip_mic_available !== false,
    textContent: tr("capture-devices.mic_unavailable", "Microphone unavailable. Its track is silent until the selected input returns.") });
  const action = make('button', {
    className: 'main capture-action', disabled: !!full, icon: manual ? 'stop' : 'screen',
    textContent: manual ? tr("capture-controls.stop_desktop_capture", "Stop Desktop Capture") : tr("capture-controls.start_desktop_capture", "Start Desktop Capture"),
    onclick: once(async () => {
      action.disabled = true;
      close();
      try {
        await ask({ type: 'desktop_capture', active: !manual });
        await refresh();
        toast(manual ? tr("capture-controls.temporary_capture_ended", "Temporary capture ended") : tr("capture-controls.temporary_capture_enabled", "Temporary capture enabled"),
          manual ? automaticCaptureAfterStop(state.config.capture) : captureLabel(state.config.capture, state.status));
      } catch (e) {
        action.disabled = false;
        fail(tr("capture-controls.desktop_capture_not_changed", "Desktop capture not changed"))(e);
      }
    })
  });
  const fullAction = make('button', {
    className: full && fullPhase !== 'saving' ? 'danger capture-video-action' : 'capture-video-action',
    icon: full ? 'stop' : 'screen',
    disabled: fullPhase === 'saving',
    textContent: fullPhase === 'saving' ? tr("screen-recording.saving", "Saving screen recording")
      : full ? tr("screen-recording.stop_save", "Stop & Save") : tr("screen-recording.record_screen", "Record Screen"),
    onclick: once(async () => {
      if (fullPhase === 'saving') return;
      if (!full) {
        const accepted = await question({
          title: tr("screen-recording.confirm_title", "Record the selected screen?"),
          detail: tr("screen-recording.confirm_detail", "All visible windows on this screen and the selected audio will be recorded continuously to disk. Switching to this source can discard the unsaved replay buffer. Recording stops after 60 minutes or when disk space is low."),
          action: tr("screen-recording.record_screen", "Record Screen")
        });
        if (!accepted) return;
      }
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
  const mute = c.microphone && toggle(muteLabel, !!s.clip_mic_muted, async off => {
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
    make('div', { className: 'capture-heading' }, make('h2', { textContent: manual ? tr("capture-controls.desktop_capture", "Desktop Capture") : tr("capture-controls.capture", "Capture") }), make('p', { className: 'capture-current', role: 'status' }, statusDot, statusText)),
    make('div', { className: full ? 'capture-video-section recording-controls' : 'capture-video-section' },
      make('b', { textContent: tr("screen-recording.title", "Full screen recording") }),
      fullAction,
      make('p', { className: 'dim', textContent: tr("screen-recording.record_detail", "Record continuously until Stop & Save. The save-clip shortcut still saves recent moments.") }),
      ...(lastVideo ? [lastVideo] : [])),
    make('hr'),
    screenPicker,
    micPicker,
    micProblem,
    action,
    make('p', { textContent: tr("capture-controls.keep_the_selected_screen_in_a_rolling_buffer_until_stop_starting_or_st", "Captures visible windows on this screen. Start/Stop does not save a clip.") }),
    make('p', { className: 'dim', textContent: tr("capture-controls.save_the_last_value_seconds_with_value_value", "Save the last {seconds} seconds with {key}. {detail}", { seconds: c.clip_seconds, key: c.save_hotkey || tr("capture-controls.save_clip", "Save clip"), detail: automaticCaptureAfterStop(c) }) }),
    make('hr'),
    row(tr("capture-controls.enable_recording", "Enable recording"), masterRecordingEnabled(c, manual || !!full), v => { close(); return setRecordingEnabled(v); }),
    row(tr("capture-controls.automatic_game_capture", "Automatic game capture"), c.games, source('games')),
    row(tr("capture-controls.automatic_desktop_capture", "Automatic desktop capture"), c.desktop, source('desktop')),
    mute && make('label', { className: 'row' }, make('div', {}, text('', muteLabel)), mute),
    c.microphone && make('p', { className: 'dim', textContent: tr("capture-controls.mic_mute_detail", "Mute takes effect on the next capture update; previous buffered audio is kept.") }),
    make('button', { className: 'capture-settings-link', icon: 'settings', textContent: tr("capture-controls.capture_settings", "Capture settings"), onclick: () => { close(); dispatchEvent(new CustomEvent('go', { detail: { page: 'settings', section: 'capture' } })); } }),
    make('p', { className: 'dim', textContent: tr("capture-controls.temporary_screen_capture_is_on_excluded_foreground_programs_and_discon", "Excluded foreground programs or a disconnected screen pause capture.") }),
    make('p', { className: 'dim', textContent: tr("capture-controls.changing_automatic_sources_the_selected_screen_or_master_pause_ends_te", "Changing sources, screen or master pause ends temporary capture. No extra auto-saves are enabled.") }));
  const snapshot = JSON.stringify(c);
  updatePicker = () => {
    if (!pop?.matches(':popover-open')) { updatePicker = undefined; return; }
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

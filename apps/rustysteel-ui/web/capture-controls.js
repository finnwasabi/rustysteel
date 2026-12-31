import { t as tr } from './i18n.js';
// The Moments capture status expands to the temporary desktop controls.
import { icon } from './icons.js';
import { ask, change, fail, invoke, make, once, popover, refresh, state, text, toast, toggle } from './ui.js';
import { automaticCaptureAfterStop, captureLabel, masterRecordingEnabled, recordingActive, setRecordingSource } from './recording.js';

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

export function captureStatusButton() {
  const c = state.config.capture, s = state.status, label = captureLabel(c, s);
  const active = recordingActive(c, s.manual_desktop_capture) && !!s.game && !s.capture_problem;
  const b = make('button', { className: 'capture-status', title: label, ariaLabel: tr("capture-controls.capture_status", "Capture status: ") + label, onclick: () => capturePicker(b) },
    make('i', { className: active ? 'dot on' : 'dot' }), text('cut', label), icon('down'));
  return b;
}

function capturePicker(anchor) {
  const c = state.config.capture, s = state.status, manual = !!s.manual_desktop_capture;
  let pop;
  const close = () => pop?.hidePopover();
  const screenName = c.screen ? c.screen.replace(/^\W+DISPLAY/i, tr("capture-controls.screen", "Screen ")) : tr("capture-controls.main_screen", "Main screen");
  const screen = make('b', { textContent: screenName });
  const display = make('p', { textContent: tr("capture-controls.selected_screen", "Selected screen") });
  // This is a static indicator, not another capture or a preview encoder.
  invoke('screens').then(screens => {
    if (!Array.isArray(screens)) return;
    const found = screens.find(([name, , , primary]) => c.screen ? name === c.screen : primary);
    if (found) display.textContent = tr("capture-controls.selected_screen_value_value", "Selected screen · {width} × {height}", { width: found[1], height: found[2] });
    else display.textContent = tr("capture-controls.selected_screen_not_connected_waiting_no_fallback", "Selected screen not connected · waiting, no fallback");
  }).catch(() => {});
  const action = make('button', {
    className: 'main', icon: manual ? 'stop' : 'screen',
    textContent: manual ? tr("capture-controls.stop_desktop_capture", "Stop Desktop Capture") : tr("capture-controls.start_desktop_capture", "Start Desktop Capture"),
    onclick: once(async () => {
      action.disabled = true;
      try {
        await ask({ type: 'desktop_capture', active: !manual });
        close();
        await refresh();
        toast(manual ? tr("capture-controls.desktop_capture_stopped", "Desktop capture stopped") : tr("capture-controls.desktop_capture_started", "Desktop capture started"),
          manual ? automaticCaptureAfterStop(state.config.capture) : tr("capture-controls.save_a_clip_when_ready_only_the_rolling_buffer_is_kept", "Save a clip when ready; only the rolling buffer is kept."));
      } catch (e) {
        action.disabled = false;
        fail(tr("capture-controls.desktop_capture_not_changed", "Desktop capture not changed"))(e);
      }
    })
  });
  const row = (label, on, edit) => make('label', { className: 'row' }, make('div', {}, text('', label)), toggle(label, on, edit));
  const source = key => v => { close(); return change(x => setRecordingSource(x.capture, key, v)); };
  pop = popover(anchor, 'wide capture-picker',
    make('h2', { textContent: manual ? tr("capture-controls.desktop_capture", "Desktop Capture") : tr("capture-controls.capture", "Capture") }),
    make('div', { className: 'capture-screen' }, icon('screen'), make('div', {}, screen, display)),
    make('p', { textContent: manual
      ? tr("capture-controls.temporary_screen_capture_is_on_excluded_foreground_programs_and_discon", "Temporary screen capture is on. Excluded foreground programs and disconnected screens pause capture.")
      : tr("capture-controls.keep_the_selected_screen_in_a_rolling_buffer_until_stop_starting_or_st", "Keep the selected screen in a rolling buffer until Stop. Starting or stopping does not save a video.") }),
    make('p', { className: 'dim', textContent: tr("capture-controls.save_the_last_value_seconds_with_value_value", "Save the last {seconds} seconds with {key}. {detail}", { seconds: c.clip_seconds, key: c.save_hotkey || tr("capture-controls.save_clip", "Save clip"), detail: automaticCaptureAfterStop(c) }) }),
    action,
    make('hr'),
    row(tr("capture-controls.enable_recording", "Enable recording"), masterRecordingEnabled(c, manual), v => { close(); return setRecordingEnabled(v); }),
    row(tr("capture-controls.automatic_game_capture", "Automatic game capture"), c.games, source('games')),
    row(tr("capture-controls.automatic_desktop_capture", "Automatic desktop capture"), c.desktop, source('desktop')),
    row(tr("capture-controls.capture_microphone", "Capture microphone"), c.microphone, v => change(x => { x.capture.microphone = v; })),
    make('p', { className: 'dim', textContent: tr("capture-controls.changing_automatic_sources_the_selected_screen_or_master_pause_ends_te", "Changing automatic sources, the selected screen or master pause ends temporary capture. Temporary capture does not enable extra automatic game saves.") }));
}

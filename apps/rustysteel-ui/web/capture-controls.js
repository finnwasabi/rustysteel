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

// Reuse the application's existing status refresh while the picker is open.
let updatePicker;
export const refreshCapturePicker = () => updatePicker?.();
const bufferActive = (c, s) => recordingActive(c, s.manual_desktop_capture) && !!s.game && !s.capture_problem;

export function captureStatusButton() {
  const c = state.config.capture, s = state.status, label = captureLabel(c, s);
  const active = bufferActive(c, s);
  const b = make('button', { className: 'capture-status', title: label, ariaLabel: tr("capture-controls.capture_status", "Capture status: ") + label, onclick: () => capturePicker(b) },
    make('i', { className: active ? 'dot on' : 'dot' }), text('cut', label), icon('down'));
  return b;
}

function capturePicker(anchor) {
  const c = state.config.capture, s = state.status, manual = !!s.manual_desktop_capture;
  let pop;
  const statusDot = make('i', { className: bufferActive(c, s) ? 'dot on' : 'dot' });
  const statusText = make('span', { textContent: captureLabel(c, s) });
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
    className: 'main capture-action', icon: manual ? 'stop' : 'screen',
    textContent: manual ? tr("capture-controls.stop_desktop_capture", "Stop Desktop Capture") : tr("capture-controls.start_desktop_capture", "Start Desktop Capture"),
    onclick: once(async () => {
      action.disabled = true;
      try {
        await ask({ type: 'desktop_capture', active: !manual });
        close();
        await refresh();
        toast(manual ? tr("capture-controls.temporary_capture_ended", "Temporary capture ended") : tr("capture-controls.temporary_capture_enabled", "Temporary capture enabled"),
          manual ? automaticCaptureAfterStop(state.config.capture) : captureLabel(state.config.capture, state.status));
      } catch (e) {
        action.disabled = false;
        fail(tr("capture-controls.desktop_capture_not_changed", "Desktop capture not changed"))(e);
      }
    })
  });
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
    make('div', { className: 'capture-screen' }, icon('screen'), make('div', {}, screen, display)),
    action,
    make('p', { textContent: tr("capture-controls.keep_the_selected_screen_in_a_rolling_buffer_until_stop_starting_or_st", "Captures visible windows on this screen. Start/Stop does not save a clip.") }),
    make('p', { className: 'dim', textContent: tr("capture-controls.save_the_last_value_seconds_with_value_value", "Save the last {seconds} seconds with {key}. {detail}", { seconds: c.clip_seconds, key: c.save_hotkey || tr("capture-controls.save_clip", "Save clip"), detail: automaticCaptureAfterStop(c) }) }),
    make('hr'),
    row(tr("capture-controls.enable_recording", "Enable recording"), masterRecordingEnabled(c, manual), v => { close(); return setRecordingEnabled(v); }),
    row(tr("capture-controls.automatic_game_capture", "Automatic game capture"), c.games, source('games')),
    row(tr("capture-controls.automatic_desktop_capture", "Automatic desktop capture"), c.desktop, source('desktop')),
    row(tr("capture-controls.clip_mic_track", "Include microphone track"), c.microphone, v => { close(); return change(x => { x.capture.microphone = v; }); }),
    make('p', { className: 'dim', textContent: tr("capture-controls.mic_track_restart", "Changing the microphone track restarts the buffer.") }),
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
    if (manual !== !!status.manual_desktop_capture || snapshot !== JSON.stringify(config)) { close(); return; }
    const dot = bufferActive(config, status) ? 'dot on' : 'dot';
    const label = captureLabel(config, status);
    if (statusDot.className !== dot) statusDot.className = dot;
    if (statusText.textContent !== label) statusText.textContent = label;
    if (mute && mute.checked !== !!status.clip_mic_muted) mute.checked = !!status.clip_mic_muted;
  };

}

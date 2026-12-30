import { t as tr } from './i18n.js';
// Master pause is independent of the selected capture sources.
export const recordingActive = (c, manual = false) => !!manual || c.enabled && (c.games || c.desktop);
export const masterRecordingEnabled = (c, manual = false) => c.enabled || !!manual;

export function captureLabel(c, status) {
  const manual = status.manual_desktop_capture;
  if (recordingActive(c, manual) && status.capture_problem) return tr("recording.recording_unavailable", "Recording unavailable");
  if (recordingActive(c, manual) && status.game) return tr("recording.capturing", "Capturing {source}", { source: status.game === 'Screen' ? tr('recording.desktop','Desktop') : status.game });
  return masterRecordingEnabled(c, manual) ? tr("recording.ready_to_capture", "Ready to Capture") : tr("recording.recording_paused", "Recording paused");
}

/// The automatic sources are saved separately from the temporary permission.
export function automaticCaptureAfterStop(c) {
  if (!recordingActive(c)) return tr("recording.after_stop_automatic_recording_remains_off", "After Stop, automatic recording remains off.");
  if (c.games && c.desktop) return tr("recording.after_stop_automatic_games_and_desktop_recording_continues", "After Stop, automatic games and desktop recording continues.");
  return tr("recording.automatic_after_stop", "After Stop, automatic {source} recording continues.", { source: c.games ? tr('recording.game_source','game') : tr('recording.desktop_source','desktop') });
}


// An explicit choice to enable a source also resumes recording. Turning
// a source off leaves the other one and the master pause alone.
export function setRecordingSource(c, key, on) {
  c[key] = on;
  if (on) c.enabled = true;
}

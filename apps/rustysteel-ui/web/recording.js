import { t as tr } from './i18n.js';
// Master pause is independent of the selected capture sources.
export const recordingActive = (c, manual = false) => !!manual || c.enabled && (c.games || c.desktop);
export const masterRecordingEnabled = (c, manual = false) => c.enabled || !!manual;

export const screenRecordingTime = seconds => {
  const s = Math.max(0, Number(seconds) || 0);
  return [Math.floor(s / 60), Math.floor(s % 60)].map(v => String(v).padStart(2, '0')).join(':');
};

export function screenRecordingLabel(session) {
  if (session.phase === 'starting') return tr("screen-recording.starting", "Starting screen recording");
  if (session.phase === 'saving') return tr("screen-recording.saving", "Saving screen recording");
  return tr("screen-recording.active", "Recording screen · {time}", { time: screenRecordingTime(session.elapsed_seconds) });
}

export function captureLabel(c, status) {
  if (status.screen_recording) return screenRecordingLabel(status.screen_recording);
  const manual = status.manual_desktop_capture;
  if (recordingActive(c, manual) && status.capture_problem) return tr("recording.recording_unavailable", "Recording unavailable");
  if (recordingActive(c, manual) && status.game) return tr("recording.capturing", "Capturing {source}", { source: captureSourceLabel(status.game) });
  if (manual || c.enabled && c.desktop) return tr("recording.waiting_for_screen", "Waiting for desktop capture");
  if (c.enabled && !recordingActive(c)) return tr("recording.no_automatic_source", "No automatic capture source");
  return masterRecordingEnabled(c, manual) ? tr("recording.ready_to_capture", "Ready to Capture") : tr("recording.recording_paused", "Recording paused");
}

function captureSourceLabel(source) {
  if (source === 'Screen' || source === 'Desktop') return tr('recording.desktop','Desktop');
  if (source.startsWith('Screen (') && source.endsWith(')')) return tr("recording.screen_with_game", "Desktop ({game})", { game: source.slice(8, -1) });
  return source;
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

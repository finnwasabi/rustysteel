// Master pause is independent of the selected capture sources.
export const recordingActive = (c, manual = false) => !!manual || c.enabled && (c.games || c.desktop);
export const masterRecordingEnabled = (c, manual = false) => c.enabled || !!manual;

export function captureLabel(c, status) {
  const manual = status.manual_desktop_capture;
  if (recordingActive(c, manual) && status.capture_problem) return 'Recording unavailable';
  if (recordingActive(c, manual) && status.game) return `Capturing ${status.game === 'Screen' ? 'Desktop' : status.game}`;
  return masterRecordingEnabled(c, manual) ? 'Ready to Capture' : 'Recording paused';
}

/// The automatic sources are saved separately from the temporary permission.
export function automaticCaptureAfterStop(c) {
  if (!recordingActive(c)) return 'After Stop, automatic recording remains off.';
  if (c.games && c.desktop) return 'After Stop, automatic games and desktop recording continues.';
  return `After Stop, automatic ${c.games ? 'game' : 'desktop'} recording continues.`;
}


// An explicit choice to enable a source also resumes recording. Turning
// a source off leaves the other one and the master pause alone.
export function setRecordingSource(c, key, on) {
  c[key] = on;
  if (on) c.enabled = true;
}

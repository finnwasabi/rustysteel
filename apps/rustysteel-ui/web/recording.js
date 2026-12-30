// Master pause is independent of the selected capture sources.
export const recordingActive = c => c.enabled && (c.games || c.desktop);

// An explicit choice to enable a source also resumes recording. Turning
// a source off leaves the other one and the master pause alone.
export function setRecordingSource(c, key, on) {
  c[key] = on;
  if (on) c.enabled = true;
}

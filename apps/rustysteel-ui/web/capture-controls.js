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
    fail('Recording not changed')(e);
    return false;
  }
}

export function captureStatusButton() {
  const c = state.config.capture, s = state.status, label = captureLabel(c, s);
  const active = recordingActive(c, s.manual_desktop_capture) && !!s.game && !s.capture_problem;
  const b = make('button', { className: 'capture-status', title: label, ariaLabel: 'Capture status: ' + label, onclick: () => capturePicker(b) },
    make('i', { className: active ? 'dot on' : 'dot' }), text('cut', label), icon('down'));
  return b;
}

function capturePicker(anchor) {
  const c = state.config.capture, s = state.status, manual = !!s.manual_desktop_capture;
  let pop;
  const close = () => pop?.hidePopover();
  const screenName = c.screen ? c.screen.replace(/^\W+DISPLAY/i, 'Screen ') : 'Main screen';
  const screen = make('b', { textContent: screenName });
  const display = make('p', { textContent: 'Selected screen' });
  // This is a static indicator, not another capture or a preview encoder.
  invoke('screens').then(screens => {
    if (!Array.isArray(screens)) return;
    const found = screens.find(([name, , , primary]) => c.screen ? name === c.screen : primary);
    if (found) display.textContent = `Selected screen · ${found[1]} × ${found[2]}`;
    else display.textContent = 'Selected screen not connected · waiting, no fallback';
  }).catch(() => {});
  const action = make('button', {
    className: 'main', icon: manual ? 'stop' : 'screen',
    textContent: manual ? 'Stop Desktop Capture' : 'Start Desktop Capture',
    onclick: once(async () => {
      action.disabled = true;
      try {
        await ask({ type: 'desktop_capture', active: !manual });
        close();
        await refresh();
        toast(manual ? 'Desktop capture stopped' : 'Desktop capture started',
          manual ? automaticCaptureAfterStop(state.config.capture) : 'Save a clip when ready; only the rolling buffer is kept.');
      } catch (e) {
        action.disabled = false;
        fail('Desktop capture not changed')(e);
      }
    })
  });
  const row = (label, on, edit) => make('label', { className: 'row' }, make('div', {}, text('', label)), toggle(label, on, edit));
  const source = key => v => { close(); return change(x => setRecordingSource(x.capture, key, v)); };
  pop = popover(anchor, 'wide capture-picker',
    make('h2', { textContent: manual ? 'Desktop Capture' : 'Capture' }),
    make('div', { className: 'capture-screen' }, icon('screen'), make('div', {}, screen, display)),
    make('p', { textContent: manual
      ? 'Temporary screen capture is on. Excluded foreground programs and disconnected screens pause capture.'
      : 'Keep the selected screen in a rolling buffer until Stop. Starting or stopping does not save a video.' }),
    make('p', { className: 'dim', textContent: `Save the last ${c.clip_seconds} seconds with ${c.save_hotkey || 'Save clip'}. ${automaticCaptureAfterStop(c)}` }),
    action,
    make('hr'),
    row('Enable recording', masterRecordingEnabled(c, manual), v => { close(); return setRecordingEnabled(v); }),
    row('Automatic game capture', c.games, source('games')),
    row('Automatic desktop capture', c.desktop, source('desktop')),
    row('Capture microphone', c.microphone, v => change(x => { x.capture.microphone = v; })),
    make('p', { className: 'dim', textContent: 'Changing automatic sources, the selected screen or master pause ends temporary capture. Temporary capture does not enable extra automatic game saves.' }));
}

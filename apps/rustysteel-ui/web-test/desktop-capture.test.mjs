// The actual Moments status button, popover and controls with the stubbed host.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { T, restart, state } = await import('./host.mjs');
const { captureStatusButton, refreshCapturePicker } = await import('../web/capture-controls.js');
const { recordingActive, masterRecordingEnabled, automaticCaptureAfterStop } = await import('../web/recording.js');

const paused = { enabled: false, games: false, desktop: false, microphone: false, screen: 'Screen 2', clip_seconds: 60, save_hotkey: 'Alt+S' };
const configured = (capture = paused, status = {}) => {
  restart();
  state.config.capture = structuredClone(capture);
  T.responses.clip_inputs = { inputs: [['physical-mic', 'USB mic'], ['virtual-mic', 'Sonar Microphone']] };
  T.screens = [['Screen 1', 1920, 1080, true], ['Screen 2', 2560, 1440, false]];
  Object.assign(state.status, status);
};
const open = () => {
  const status = captureStatusButton();
  status.onclick();
  assert.equal(T.popovers.at(-1).kind, 'wide capture-picker');
  return status;
};
const button = label => T.buttons.findLast(b => b.textContent === label);
const toggleByName = label => T.toggles.findLast(t => t.label === label);
const choiceByName = label => T.choices.findLast(t => t.label === label);
const actions = () => T.requests.filter(r => r.type !== 'clip_inputs');
const waitPickers = () => new Promise(resolve => setImmediate(resolve));

test('Ready to Capture expands without starting capture, Start and Stop are separate ephemeral IPC', async () => {
  configured({ ...paused, enabled: true });
  const before = structuredClone(state.config.capture);
  const ready = open();
  assert.match(ready.ariaLabel, /No automatic capture source/);
  assert.deepEqual(actions(), []);
  await waitPickers();
  assert.equal(choiceByName('Screen for desktop').value, 'Screen 2');
  assert.ok(T.nodes.some(n => String(n.textContent).includes('Save the last 60 seconds with Alt+S')));
  await button('Start Desktop Capture').onclick();
  assert.deepEqual(actions(), [{ type: 'desktop_capture', active: true }]);
  assert.deepEqual(state.config.capture, before);

  state.status.manual_desktop_capture = true;
  state.status.game = 'Screen';
  assert.match(open().ariaLabel, /Capturing Desktop/);
  await button('Stop Desktop Capture').onclick();
  assert.deepEqual(actions(), [{ type: 'desktop_capture', active: true }, { type: 'desktop_capture', active: false }]);
  assert.deepEqual(state.config.capture, before);
});

test('the master switch reflects a temporary capture over a paused configuration without rewriting it', async () => {
  configured(paused, { manual_desktop_capture: true, game: 'Screen' });
  open();
  assert.equal(recordingActive(state.config.capture, true), true);
  assert.equal(masterRecordingEnabled(state.config.capture, true), true);
  assert.equal(toggleByName('Enable recording').on, true);
  await waitPickers();
  assert.equal(choiceByName('Microphone input for clips').value, 'none');
  await toggleByName('Enable recording').edit(false);
  assert.deepEqual(actions(), [{ type: 'set_recording_enabled', enabled: false }]);
  assert.deepEqual(state.config.capture, paused);

  await choiceByName('Microphone input for clips').edit('');
  assert.equal(state.config.capture.microphone, true);
  assert.equal(state.config.capture.enabled, false);
  assert.equal(state.config.capture.games, false);
  assert.equal(state.config.capture.desktop, false);
});

test('automatic recording continues only according to the saved choices after Stop', () => {
  for (const [games, desktop, expected] of [
    [false, false, /remains off/],
    [true, false, /automatic game recording continues/],
    [false, true, /automatic desktop recording continues/],
    [true, true, /automatic games and desktop recording continues/],
  ]) {
    configured({ ...paused, enabled: true, games, desktop }, { manual_desktop_capture: true });
    open();
    assert.match(automaticCaptureAfterStop(state.config.capture), expected);
    assert.ok(T.nodes.some(n => expected.test(String(n.textContent))));
    assert.equal(toggleByName('Automatic game capture').on, games);
    assert.equal(toggleByName('Automatic desktop capture').on, desktop);
  }
});

test('disconnected selected screen is labelled as waiting rather than previewing another screen', async () => {
  configured(paused);
  T.screens = [['Screen 1', 1920, 1080, true]];
  open();
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(choiceByName('Screen for desktop').options.some(([id,label]) => id === 'Screen 2' && label.includes('not connected')));
  assert.deepEqual(actions(), []);
});

test('Start failure leaves the control enabled and does not pretend to record', async () => {
  configured(paused);
  T.requestError = 'RustySteel is closing';
  open();
  const start = button('Start Desktop Capture');
  await start.onclick();
  assert.equal(start.disabled, false);
  assert.ok(T.toasts.some(t => t.includes('RustySteel is closing')));
  assert.equal(state.status.manual_desktop_capture, undefined);
  assert.deepEqual(state.config.capture, paused);
});

test('temporary permission waits for an actual buffer, then reflects desktop, loss and no automatic source', async () => {
  configured({...paused, enabled: true}, { manual_desktop_capture: true });
  assert.match(open().ariaLabel, /Waiting for desktop capture/);
  state.status.game = 'Screen (Valorant)';
  assert.match(open().ariaLabel, /Capturing Desktop \(Valorant\)/);
  state.status.capture_problem = 'encoder failed';
  assert.match(open().ariaLabel, /Recording unavailable/);
  state.status.capture_problem = null;
  state.status.manual_desktop_capture = false;
  assert.match(open().ariaLabel, /No automatic capture source/);
});

test('mic track and mute are separate; mute preserves config/rolling buffer', async () => {
  configured({...paused, microphone: true}, { clip_mic_muted: true, manual_desktop_capture: true, game: 'Screen' });
  const before = structuredClone(state.config.capture);
  open();
  await waitPickers();
  assert.equal(choiceByName('Microphone input for clips').value, '');
  assert.equal(toggleByName('Mute microphone in clips').on, true);
  await toggleByName('Mute microphone in clips').edit(false);
  assert.deepEqual(actions(), [{ type: 'microphone', off: false }]);
  assert.deepEqual(state.config.capture, before);
  assert.ok(T.nodes.some(n => String(n.textContent).includes('previous buffered audio is kept')));
  configured(paused, { clip_mic_muted: true });
  open();
  assert.equal(toggleByName('Mute microphone in clips'), undefined);
});

test('the open picker updates the readiness label from existing status refresh', () => {
  configured({...paused, microphone: true}, { manual_desktop_capture: true });
  open();
  const label = T.nodes.find(n => n.textContent === 'Waiting for desktop capture');
  assert.ok(label);
  state.status.game = 'Screen';
  refreshCapturePicker();
  assert.equal(label.textContent, 'Capturing Desktop');
  state.status.capture_problem = 'encoder failed';
  refreshCapturePicker();
  assert.equal(label.textContent, 'Recording unavailable');
});

test('Start and Stop notifications acknowledge permission, not unverified video frames', async () => {
  configured({...paused, enabled: true, desktop: true});
  open();
  T.onRefreshCall = () => { state.status.manual_desktop_capture = true; state.status.capture_problem = 'encoder failed'; };
  await button('Start Desktop Capture').onclick();
  assert.ok(T.toasts.some(t => t.includes('Temporary capture enabled: Recording unavailable')));
  open();
  T.onRefreshCall = () => { state.status.manual_desktop_capture = false; state.status.game = 'Screen'; state.status.capture_problem = null; };
  await button('Stop Desktop Capture').onclick();
  assert.ok(T.toasts.some(t => t.includes('Temporary capture ended: After Stop, automatic desktop recording continues')));
});

test('automatic desktop or both modes wait for real frames, and the legacy desktop label is recognized', () => {
  for (const games of [false, true]) {
    configured({...paused, enabled: true, games, desktop: true});
    assert.match(open().ariaLabel, /Waiting for desktop capture/);
    state.status.game = 'Desktop';
    assert.match(open().ariaLabel, /Capturing Desktop/);
    state.status.game = null;
    assert.match(open().ariaLabel, /Waiting for desktop capture/);
  }
  configured({...paused, enabled: true, games: true});
  assert.match(open().ariaLabel, /Ready to Capture/);
});

test('screen and clip microphone pickers enumerate once and show device IDs, default and no track', async () => {
  configured({...paused, microphone: true, microphone_device: 'virtual-mic'});
  open();
  await waitPickers();
  const display = choiceByName('Screen for desktop');
  const mic = choiceByName('Microphone input for clips');
  const slots = T.nodes.filter(n => n.className === 'capture-device-options');
  assert.equal(slots.length, 2);
  // Successful snapshots have a select, plus the explicit screen preview control only.
  assert.deepEqual(slots.map(slot => slot.children.length), [2, 1]);
  assert.equal(button('Preview screens').disabled, true);
  assert.equal(T.commands.filter(([cmd]) => cmd === 'monitor_previews').length, 0);
  assert.equal(display.value, 'Screen 2');
  assert.ok(display.options.some(([id,label]) => id === 'Screen 1' && label.includes('1920') && label.includes('main')));
  assert.equal(mic.value, 'device:virtual-mic');
  assert.ok(mic.options.some(([id,label]) => id === 'device:virtual-mic' && label === 'Sonar Microphone'));
  assert.ok(mic.options.some(([id]) => id === 'none'));
  assert.ok(mic.options.some(([id]) => id === ''));
  refreshCapturePicker();
  refreshCapturePicker();
  assert.equal(T.requests.filter(r => r.type === 'clip_inputs').length, 1);
  assert.equal(T.commands.filter(([cmd]) => cmd === 'screens').length, 1);
  assert.equal(T.questions.length, 0);
  const before = structuredClone(state.config.capture);
  await mic.edit('device:virtual-mic');
  assert.deepEqual(state.config.capture, before);
  assert.equal(T.questions.length, 0);
});

test('active screen changes: cancel has no side effect, confirm warns temporary capture ends', async () => {
  configured({...paused, enabled: true, games: true, desktop:false}, { manual_desktop_capture: true, game: 'Screen' });
  open();
  await waitPickers();
  const before = structuredClone(state.config.capture);
  T.confirm = false;
  assert.equal(await choiceByName('Screen for desktop').edit('Screen 1'), false);
  assert.deepEqual(state.config.capture, before);
  assert.match(T.questions[0].detail, /ends temporary desktop capture/);
  T.confirm = true;
  assert.equal(await choiceByName('Screen for desktop').edit('Screen 1'), true);
  assert.equal(state.config.capture.screen, 'Screen 1');
  assert.equal(state.config.capture.desktop, false);
  assert.equal(state.config.capture.enabled, true);
  assert.deepEqual(actions(), []);
});

test('clip microphone selection saves include and endpoint atomically, preserves mute and configured display', async () => {
  configured({...paused, enabled: true, games: true, microphone:true, microphone_device:'physical-mic'}, { clip_mic_muted: true, game: 'Game' });
  open();
  await waitPickers();
  T.confirm = false;
  assert.equal(await choiceByName('Microphone input for clips').edit('device:virtual-mic'), false);
  assert.equal(state.config.capture.microphone_device, 'physical-mic');
  T.confirm = true;
  assert.equal(await choiceByName('Microphone input for clips').edit('device:virtual-mic'), true);
  assert.equal(state.config.capture.microphone_device, 'virtual-mic');
  assert.equal(state.config.capture.microphone, true);
  assert.equal(state.status.clip_mic_muted, true);
  assert.equal(state.config.capture.screen, 'Screen 2');
  await choiceByName('Microphone input for clips').edit('none');
  assert.equal(state.config.capture.microphone, false);
  assert.equal(state.config.capture.microphone_device, 'virtual-mic');
  await choiceByName('Microphone input for clips').edit('');
  assert.equal(state.config.capture.microphone, true);
  assert.equal(state.config.capture.microphone_device, '');
  assert.equal(state.status.clip_mic_muted, true);
  assert.deepEqual(actions(), []);
});

test('missing selected mic stays selected, runtime availability and enumeration failures remain distinct', async () => {
  configured({...paused, microphone:true, microphone_device:'unplugged'}, {clip_mic_available:false});
  open();
  await waitPickers();
  const mic = choiceByName('Microphone input for clips');
  assert.equal(mic.value, 'device:unplugged');
  assert.ok(mic.options.some(([id,label]) => id === 'device:unplugged' && label.includes('not connected')));
  const warning = T.nodes.find(n => String(n.textContent).includes('track is silent'));
  assert.equal(warning.hidden, false);
  state.status.clip_mic_available = true;
  refreshCapturePicker();
  assert.equal(warning.hidden, true);
  assert.equal(state.config.capture.microphone_device, 'unplugged');
  configured({...paused, microphone:true, microphone_device:'unplugged'});
  T.requestErrors.clip_inputs = 'Enumeration failed';
  open();
  await waitPickers();
  const unknown = choiceByName('Microphone input for clips');
  assert.equal(unknown.value, 'device:unplugged');
  assert.ok(unknown.options.some(([id,label]) => id === 'device:unplugged' && label === 'Selected microphone'));
  assert.ok(T.nodes.some(n => n.textContent === 'Microphone inputs could not be loaded.'));
  await unknown.edit('none');
  assert.equal(state.config.capture.microphone, false);
  assert.equal(state.config.capture.microphone_device, 'unplugged');
});

test('idle device changes still confirm to protect a buffer that may start concurrently; malformed explicit value is rejected', async () => {
  configured(paused);
  open();
  await waitPickers();
  T.confirm = false;
  assert.equal(await choiceByName('Microphone input for clips').edit('device:physical-mic'), false);
  assert.equal(state.config.capture.microphone, false);
  assert.equal(T.questions.length, 1);
  assert.match(T.questions[0].detail, /If capture is active/);
  T.confirm = true;
  assert.equal(await choiceByName('Microphone input for clips').edit('device:'), false);
  assert.equal(state.config.capture.microphone, false);
  assert.equal(T.questions.length, 1);
});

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

test('Ready to Capture expands without starting capture, Start and Stop are separate ephemeral IPC', async () => {
  configured({ ...paused, enabled: true });
  const before = structuredClone(state.config.capture);
  const ready = open();
  assert.match(ready.ariaLabel, /No automatic capture source/);
  assert.deepEqual(T.requests, []);
  assert.ok(T.nodes.some(n => n.textContent === 'Screen 2'));
  assert.ok(T.nodes.some(n => String(n.textContent).includes('Save the last 60 seconds with Alt+S')));
  await button('Start Desktop Capture').onclick();
  assert.deepEqual(T.requests, [{ type: 'desktop_capture', active: true }]);
  assert.deepEqual(state.config.capture, before);

  state.status.manual_desktop_capture = true;
  state.status.game = 'Screen';
  assert.match(open().ariaLabel, /Capturing Desktop/);
  await button('Stop Desktop Capture').onclick();
  assert.deepEqual(T.requests, [{ type: 'desktop_capture', active: true }, { type: 'desktop_capture', active: false }]);
  assert.deepEqual(state.config.capture, before);
});

test('the master switch reflects a temporary capture over a paused configuration without rewriting it', async () => {
  configured(paused, { manual_desktop_capture: true, game: 'Screen' });
  open();
  assert.equal(recordingActive(state.config.capture, true), true);
  assert.equal(masterRecordingEnabled(state.config.capture, true), true);
  assert.equal(toggleByName('Enable recording').on, true);
  assert.equal(toggleByName('Include microphone track').on, false);
  await toggleByName('Enable recording').edit(false);
  assert.deepEqual(T.requests, [{ type: 'set_recording_enabled', enabled: false }]);
  assert.deepEqual(state.config.capture, paused);

  await toggleByName('Include microphone track').edit(true);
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
  assert.ok(T.nodes.some(n => String(n.textContent).includes('not connected')));
  assert.deepEqual(T.requests, []);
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
  assert.equal(toggleByName('Include microphone track').on, true);
  assert.equal(toggleByName('Mute microphone in clips').on, true);
  await toggleByName('Mute microphone in clips').edit(false);
  assert.deepEqual(T.requests, [{ type: 'microphone', off: false }]);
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

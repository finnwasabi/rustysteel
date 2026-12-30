// The actual Moments status button, popover and controls with the stubbed host.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { T, restart, state } = await import('./host.mjs');
const { captureStatusButton } = await import('../web/capture-controls.js');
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
  assert.match(ready.ariaLabel, /Ready to Capture/);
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
  assert.equal(toggleByName('Capture microphone').on, false);
  await toggleByName('Enable recording').edit(false);
  assert.deepEqual(T.requests, [{ type: 'set_recording_enabled', enabled: false }]);
  assert.deepEqual(state.config.capture, paused);

  await toggleByName('Capture microphone').edit(true);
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

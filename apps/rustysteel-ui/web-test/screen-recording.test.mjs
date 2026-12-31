import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';
if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { T, restart, state } = await import('./host.mjs');
const { captureStatusButton } = await import('../web/capture-controls.js');
const { screenRecordingLabel } = await import('../web/recording.js');
const config = { enabled: false, games: false, desktop: false, microphone: false, screen: 'Screen 2', clip_seconds: 60, save_hotkey: 'Alt+S' };
const open = status => {
  restart();
  state.config.capture = structuredClone(config);
  T.responses.clip_inputs = { inputs: [] };
  T.screens = [['Screen 2', 2560, 1440, true]];
  Object.assign(state.status, status);
  captureStatusButton().onclick();
};
const button = label => T.buttons.findLast(b => b.textContent === label);
const requests = () => T.requests.filter(r => r.type !== 'clip_inputs');
test('full recording is distinct from replay and explicitly confirmed', async () => {
  open({});
  assert.deepEqual(requests(), []);
  T.confirm = false;
  await button('Record Screen').onclick();
  assert.deepEqual(requests(), []);
  T.confirm = true;
  await button('Record Screen').onclick();
  assert.deepEqual(requests(), [{type:'screen_recording', active:true}]);
  assert.deepEqual(state.config.capture, config);
  assert.match(T.questions.at(-1).detail, /60 minutes/);
  assert.ok(button('Start Desktop Capture'));
});
test('stop saves explicitly and never changes saved replay configuration', async () => {
  open({screen_recording:{phase:'recording',elapsed_seconds:83}});
  assert.match(screenRecordingLabel(state.status.screen_recording), /01:23/);
  await button('Stop & Save').onclick();
  assert.deepEqual(requests(), [{type:'screen_recording', active:false}]);
  assert.deepEqual(state.config.capture, config);
});
test('the saving control is disabled and does not start another recording', async () => {
  open({screen_recording:{phase:'saving',elapsed_seconds:12}});
  const b = button('Saving screen recording');
  assert.equal(b.disabled, true);
  await b.onclick();
  assert.deepEqual(requests(), []);
});

for (const [label, type, status] of [
  ['Start Desktop Capture','desktop_capture',{}],
  ['Stop Desktop Capture','desktop_capture',{manual_desktop_capture:true}],
  ['Record Screen','screen_recording',{}],
  ['Stop & Save','screen_recording',{screen_recording:{phase:'recording',elapsed_seconds:1}}],
]) test(label+' closes the picker before sending the request', async () => {
  open(status);
  T.confirm = true;
  await button(label).onclick();
  assert.ok(T.popovers.at(-1).requestsAtClose);
  assert.ok(!T.popovers.at(-1).requestsAtClose.some(r=>r.type===type));
  assert.ok(T.requests.some(r=>r.type===type));
});

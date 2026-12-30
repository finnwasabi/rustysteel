import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { recordingActive, setRecordingSource } = await import('../web/recording.js');

test('game and desktop switches are independent, and both off stops the recorder', () => {
  const c = { enabled: true, games: true, desktop: false };
  setRecordingSource(c, 'desktop', true);
  assert.deepEqual(c, { enabled: true, games: true, desktop: true });
  setRecordingSource(c, 'games', false);
  assert.equal(recordingActive(c), true);
  assert.deepEqual(c, { enabled: true, games: false, desktop: true });
  setRecordingSource(c, 'desktop', false);
  assert.equal(recordingActive(c), false);
  setRecordingSource(c, 'games', true);
  assert.equal(recordingActive(c), true);
  assert.equal(c.desktop, false);
});

test('master pause protects previously configured sources until explicitly resumed', () => {
  const c = { enabled: false, games: true, desktop: true };
  assert.equal(recordingActive(c), false);
  setRecordingSource(c, 'games', false);
  assert.equal(recordingActive(c), false);
  setRecordingSource(c, 'desktop', false);
  assert.equal(recordingActive(c), false);
  setRecordingSource(c, 'desktop', true);
  assert.deepEqual(c, { enabled: true, games: false, desktop: true });
  assert.equal(recordingActive(c), true);
});

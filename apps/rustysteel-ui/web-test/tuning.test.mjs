import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';
if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
await import('./host.mjs');
const { tuningStatus, validCorrection } = await import('../web/changer.js');
const f = { gain: 8.7, highpass: 80, bands: Array.from({length: 5}, () => ({hz: 1000, q: 1, db: -1})) };
test('only a valid correction actually present in the native plan is marked active', () => {
  assert.equal(tuningStatus({on: true, found: f}, {studio_active: true}).kind, 'active');
  assert.match(tuningStatus({on: true, found: f}, {studio_active: true}).label, /8.7 dB/);
  assert.equal(tuningStatus({on: false, found: f}, {studio_active: true}).kind, 'off');
  assert.equal(tuningStatus({on: true, found: f}, {studio_active: false}).kind, 'off');
  assert.equal(tuningStatus({on: true, found: f}, undefined).kind, 'off');
  assert.equal(tuningStatus({}, {}).kind, 'none');
  assert.equal(tuningStatus({on: true, found: {gain: 99}}, {studio_active: true}).kind, 'off');
  assert.equal(validCorrection({...f, bands: []}), false);
  assert.equal(validCorrection({...f, gain: NaN}), false);
});
test('pending corrections are never represented as the active preset correction', () => {
  const pending = { candidate: { generation: 2, found: {...f, gain: 3}}, studio_active: true };
  assert.match(tuningStatus({on: true, found: f}, pending).label, /8.7 dB/);
  assert.equal(tuningStatus({on: false, found: f}, pending).kind, 'off');
});

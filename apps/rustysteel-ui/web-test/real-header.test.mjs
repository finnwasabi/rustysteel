// What the title bar of the real app.js says about the recording.
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './page-hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./page-hooks.mjs', import.meta.url);
const { page } = await import('./page.mjs');
const reset = () => {
  page.config = { general: { theme: '', welcomed: true }, capture: { enabled: true, games: true, desktop: false }, sound: { mic_boost: 0, voice: { on: false } } };
  page.status = { game: 'VALORANT', sound: {} };
};
reset();
const { ready } = await import('../web/app.js');
const { refresh } = await import('../web/ui.js');
await ready;
const live = document.getElementById('live');
beforeEach(async () => { reset(); await refresh(); });

test('a problem takes the place of the game, and paused recording shows neither', async () => {
  assert.equal(live.textContent, 'Recording VALORANT');
  page.status.capture_problem = 'encoder failed';
  await refresh();
  assert.equal(live.textContent, 'Recording unavailable');
  assert.equal(live.querySelector('button').title, 'encoder failed');
  page.config.capture.enabled = false;
  await refresh();
  assert.equal(live.textContent, '');
});

test('a screen recording comes before the game and a problem of the clip buffer', async () => {
  page.status.capture_problem = 'encoder failed';
  page.status.screen_recording = { phase: 'starting', elapsed_seconds: 0 };
  await refresh();
  assert.equal(live.textContent, 'Starting screen recording');
  page.status.screen_recording.phase = 'saving';
  await refresh();
  assert.equal(live.textContent, 'Saving screen recording');
});

test('the time goes on in the same button, which keeps the focus', async () => {
  page.status.screen_recording = { phase: 'recording', elapsed_seconds: 3 };
  await refresh();
  const button = live.querySelector('button'), writes = button.writes;
  button.focus();
  await refresh();
  assert.equal(button.writes, writes);
  page.status.screen_recording.elapsed_seconds = 5;
  await refresh();
  assert.equal(button.textContent, 'Recording screen · 00:05');
  assert.equal(live.querySelector('button'), button);
  page.config.sound.voice.on = true;
  await refresh();
  assert.match(live.textContent, /Voice changer is on/);
  assert.equal(document.activeElement, button);
});

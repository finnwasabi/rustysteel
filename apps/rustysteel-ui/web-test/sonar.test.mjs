// How the channel page loads presets, with the real sonar.js and a stubbed main process.
// Run it with: node --test apps/rustysteel-ui/web-test/sonar.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { T, restart } = await import('./host.mjs');

const TRIES = 3; // as in sonar.js
let fresh = 0;
/// A new copy of sonar.js, so that no test sees what an earlier one left
async function page() {
  restart();
  return import(`${new URL('../web/sonar.js', import.meta.url).href}?${++fresh}`);
}
const flush = async () => { for (let i = 0; i < 10; i++) await new Promise(r => setImmediate(r)); };
/// What the window does every 2 seconds: the settings are read, and everything that listens hears of it
const refresh = async (times = 1) => { for (let i = 0; i < times; i++) { for (const f of T.refreshers) f(); await flush(); } };
const settings = marker => ({
  marker,
  parametricEQ: { enabled: true, ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`filter${i + 1}`, { enabled: true, frequency: 100 * (i + 1), gain: 0, qFactor: 1, type: 'peakingEQ' }])) },
  bassBoostState: { enabled: true, value: 0 }, voiceClarityState: { enabled: true, value: 0 }, trebleBoostState: { enabled: true, value: 0 },
  virtualSurroundState: false, formFactor: 'headphones', reverbGainDB: -6,
  virtualSurroundChannels: Object.fromEntries(['center', 'frontLeft', 'frontRight', 'sideLeft', 'sideRight', 'rearLeft', 'rearRight'].map(k => [k, { position: 0, gain: 0 }])),
  smartVolume: { enabled: false, volumeLevel: 0.5, loudness: 'balanced' }, generalGain: 0,
});
const last = id => T.gets.findLast(g => g.id === id);
const answer = id => { const data = settings(id); last(id).resolve({ data, curve: [0, 0], changed: false, original: structuredClone(data) }); };
const asked = id => T.gets.filter(g => g.id === id).length;
/// Moves the Gain slider that is on the page now, and answers where the change went
async function edit(v) {
  const before = T.saves.length;
  T.sliders.findLast(s => s.label === 'Gain').oninput(v);
  await flush();
  const s = T.saves.at(-1);
  return T.saves.length > before ? `${s.id} with the settings of ${s.data.marker}` : 'not saved';
}
/// The Game page, with A on it
async function game() {
  const sonar = await page();
  sonar.open(1);
  await flush();
  answer('A');
  await flush();
  return sonar;
}
/// B is chosen on the Game page.
async function choose(sonar, id) {
  T.config.sound.game.preset = id;
  sonar.show();
  await flush();
}

test('a preset that fails once is shown after the next refreshes', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  last('B').reject('Busy');
  await flush();
  await refresh(2);
  assert.equal(asked('B'), 2, 'the refresh did not try B again');
  answer('B');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
  assert.equal(T.toasts.length, 1);
});

test('a list that fails once is read again by the next refreshes', async () => {
  const sonar = await game();
  T.listFails = 1;
  await choose(sonar, 'B');
  assert.equal(asked('B'), 0);
  await refresh(2);
  assert.equal(asked('B'), 1, 'the refresh did not read the list again');
  answer('B');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
  assert.equal(T.toasts.length, 1);
});

test('a preset that always fails is asked a few times, with one error', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  for (let i = 0; i < 10; i++) {
    last('B').reject('Damaged');
    await refresh();
  }
  assert.equal(asked('B'), TRIES);
  assert.equal(T.toasts.length, 1);
  assert.equal(await edit(3), 'A with the settings of A', 'the preset that is shown can still be changed');
  await choose(sonar, 'B');
  assert.equal(asked('B'), TRIES + 1, 'choosing B again did not start anew');
});

test('an older answer that comes late changes nothing', async () => {
  const sonar = await page();
  sonar.open(1);
  await flush();
  await choose(sonar, 'B');
  answer('B');
  await flush();
  answer('A');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
});

test('a change while the next preset loads goes to the one that is shown', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  await refresh(2);
  assert.equal(asked('B'), 1, 'a refresh started the load again while it was on its way');
  assert.equal(await edit(3), 'A with the settings of A');
  answer('B');
  await flush();
  assert.equal(await edit(4), 'B with the settings of B');
});

test('a list that always fails is read a few times, with one error', async () => {
  const sonar = await game();
  const before = T.lists.read;
  T.listFails = Infinity;
  await choose(sonar, 'B');
  await refresh(10);
  assert.equal(T.lists.read - before, TRIES);
  assert.equal(T.toasts.length, 1);
  assert.equal(await edit(3), 'A with the settings of A');
});

// Real sonar.js + voice.js + ui.js: Hear yourself must stop immediately on every path away from Mic.
import { beforeEach, test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './page-hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./page-hooks.mjs', import.meta.url);
const { page, runTimers, tick } = await import('./page.mjs');
const { $, refresh } = await import('../web/ui.js');

// Mirror the DOM hierarchy from index.html so checkVisibility() walks sonar -> channel -> mic.
$('sonar').append($('mixer'), $('channel'));
$('offer').append(document.createElement('p'));
$('astray').append(document.createElement('p'));

const sonar = await import('../web/sonar.js');

const micPreset = () => ({
  parametricEQ: { enabled: true, ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`filter${i + 1}`, { enabled: true, frequency: 100 * (i + 1), gain: 0, qFactor: 1, type: 'peakingEQ' }])) },
  noiseCancelingState: { enabled: false, value: 0 }, acousticEchoCancelingState: false,
  noiseReductionState: { enabled: false, value: 0 }, impactNoiseReductionState: { enabled: false, value: 0 },
  noiseGateState: { enabled: false, value: -40 }, automaticNoiseGateState: { enabled: false },
  volumeStabilizerState: { enabled: false, value: 0 },
});
const gamePreset = () => ({
  parametricEQ: { enabled: true, ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`filter${i + 1}`, { enabled: true, frequency: 100 * (i + 1), gain: 0, qFactor: 1, type: 'peakingEQ' }])) },
  bassBoostState: { enabled: true, value: 0 }, voiceClarityState: { enabled: true, value: 0 }, trebleBoostState: { enabled: true, value: 0 },
  virtualSurroundState: false, formFactor: 'headphones', reverbGainDB: -6,
  virtualSurroundChannels: Object.fromEntries(['center', 'frontLeft', 'frontRight', 'sideLeft', 'sideRight', 'rearLeft', 'rearRight'].map(k => [k, { position: 0, gain: 0 }])),
  smartVolume: { enabled: false, volumeLevel: 0.5, loudness: 'balanced' }, generalGain: 0,
});

const flush = async () => { for (let i = 0; i < 8; i++) await tick(); };
const micActions = () => page.requests.filter(r => r.type === 'mic').map(r => r.action);
const findListen = () => $('channel').querySelectorAll('input').find(i => i.ariaLabel === 'Hear yourself');

let micState, presetResolvers;

beforeEach(async () => {
  $('sonar').hidden = false;
  dispatchEvent(new CustomEvent('away', { detail: false }));
  micState = { listening: false, recording: false, playing: false, recorded: 0 };
  presetResolvers = new Map();
  page.config = {
    general: {},
    sound: {
      enabled: true, outputs: [], excluded: [], inputs: ['usb'], excluded_inputs: [], chat_mix: 0, mic_boost: 0,
      game: { preset: 'G', output: '' }, chat: { preset: 'C', output: '' }, mic: { preset: 'M', output: '' },
      media: { preset: 'D', output: '' }, aux: { preset: 'X', output: '' },
      voice: { on: false, kind: 'robot', strength: 0.5, pitch: 0, formant: 0, key: '' },
      studio: { on: false, level: false, sharp: false, plosive: false },
      profiles: { games: [] },
    },
  };
  page.status = { source: { channels: true }, sound: { output: 'out', mic: micState }, update: {} };
  page.requests = [];
  page.answers = {
    inputs: () => ({ inputs: [['usb', 'USB mic']] }),
    outputs: () => ({ outputs: [['out', 'Headset']], heads: ['standard'], hidden: [] }),
    apps: () => ({ apps: [] }),
    presets: ({ channel }) => ({ presets: [{ id: { 1: 'G', 2: 'M', 3: 'C' }[channel], name: 'Preset', favourite: true, built_in: true, curve: [0, 0] }] }),
    get_preset: ({ id }) => {
      if (id === 'M') { const d = micPreset(); return { data: d, curve: [0, 0], changed: false, original: structuredClone(d) }; }
      return new Promise((resolve, reject) => { presetResolvers.set(id, { resolve, reject }); });
    },
    mic: ({ action }) => {
      if (action === 'listen') micState.listening = true;
      if (action === 'deafen') micState.listening = false;
      return {};
    },
  };
  await refresh();
});

async function startHearYourselfOnMic() {
  sonar.open(2);
  await flush();
  runTimers();
  await flush();
  const listen = findListen();
  assert.ok(listen, 'Hear yourself toggle did not render on Mic');
  listen.checked = true;
  await listen.onchange();
  await flush();
  assert.equal(micState.listening, true);
  assert.deepEqual(micActions(), ['listen']);
  return listen;
}

test('leaving Mic to Game with a delayed or rejected preset hushes Hear yourself at once', async () => {
  const listen = await startHearYourselfOnMic();
  // Go to Game while its preset read stays pending
  sonar.open(1);
  await flush();
  for (let i = 0; i < 3; i++) { runTimers(); await flush(); }
  assert.equal(micState.listening, false, 'microphone stayed audible while Game preset was pending');
  assert.equal(listen.checked, false);
  assert.deepEqual(micActions(), ['listen', 'deafen']);

  // Now reject the Game preset read; mic stays deafened and does not resume polling
  presetResolvers.get('G').reject('busy');
  await flush();
  const requestsAfterReject = page.requests.length;
  for (let i = 0; i < 3; i++) { runTimers(); await flush(); }
  assert.equal(micState.listening, false);
  assert.equal(page.requests.length, requestsAfterReject, 'hidden Mic kept polling after rejected Game load');
});

test('leaving Mic to Chat with a delayed or rejected preset hushes Hear yourself at once', async () => {
  const listen = await startHearYourselfOnMic();
  sonar.open(3);
  await flush();
  assert.equal(micState.listening, false, 'microphone stayed audible while Chat preset was pending');
  assert.equal(listen.checked, false);
  assert.deepEqual(micActions(), ['listen', 'deafen']);

  // Reject Chat preset read
  presetResolvers.get('C').reject('offline');
  await flush();
  for (let i = 0; i < 3; i++) { runTimers(); await flush(); }
  assert.equal(micState.listening, false);
  assert.deepEqual(micActions(), ['listen', 'deafen']);
});

test('leaving Mic to Mixer or another app page hushes Hear yourself and stops polling', async () => {
  const listen = await startHearYourselfOnMic();
  sonar.open(0);
  await flush();
  assert.equal(micState.listening, false);
  assert.equal(listen.checked, false);
  assert.deepEqual(micActions(), ['listen', 'deafen']);
  const countAtMixer = page.requests.length;
  for (let i = 0; i < 3; i++) { runTimers(); await flush(); }
  assert.equal(page.requests.filter(r => r.type === 'status').length, page.requests.slice(0, countAtMixer).filter(r => r.type === 'status').length, 'Mic kept polling status on Mixer');

  // Return to Mic, enable Hear yourself, then leave Audio for another app page (Settings/Clips)
  sonar.open(2);
  await flush();
  runTimers();
  await flush();
  const listen2 = findListen();
  listen2.checked = true;
  await listen2.onchange();
  await flush();
  assert.equal(micState.listening, true);

  $('sonar').hidden = true;
  sonar.listen();
  await flush();
  assert.equal(micState.listening, false, 'leaving Audio for another app page did not hush Hear yourself');
  assert.equal(listen2.checked, false);

  // Returning to Audio resumes polling cleanly without turning Hear yourself back on
  $('sonar').hidden = false;
  sonar.listen();
  await flush();
  assert.equal(micState.listening, false);
  assert.equal(listen2.checked, false);
});

test('returning to Mic quickly while listen or deafen is in flight keeps Hear yourself off and suppresses queued listen', async () => {
  sonar.open(2);
  await flush();
  runTimers();
  await flush();
  const listen = findListen();

  // Case 1: listen is in flight when user switches Mic -> Game -> Mic quickly
  const releases = [];
  page.answers.mic = ({ action }) => new Promise(resolve => {
    releases.push(() => {
      if (action === 'listen') micState.listening = true;
      if (action === 'deafen') micState.listening = false;
      resolve({});
    });
  });

  listen.checked = true;
  const pendingListen = listen.onchange();
  await flush();
  assert.deepEqual(micActions(), ['listen']);

  sonar.open(1); // leaves Mic while listen is in flight
  await flush();
  sonar.open(2); // returns to Mic quickly before listen finishes!
  await flush();

  // Finish in-flight listen, then queued deafen
  releases.shift()();
  await flush();
  releases.shift()();
  await pendingListen;
  await flush();
  assert.deepEqual(micActions(), ['listen', 'deafen']);
  assert.equal(micState.listening, false);
  assert.equal(listen.checked, false);

  // Case 2: a listen is still QUEUED (behind an in-flight deafen) when user leaves Mic -> Game -> Mic
  // Start a slow listen + slow deafen + queued listen, then leave and return before the in-flight op ends
  const actionsSent = [];
  const queue = [];
  page.answers.mic = ({ action }) => {
    actionsSent.push(action);
    return new Promise(resolve => {
      queue.push(() => {
        if (action === 'listen') micState.listening = true;
        if (action === 'deafen') micState.listening = false;
        resolve({});
      });
    });
  };
  listen.checked = true;
  const p1 = listen.onchange(); // sends listen #1 (in flight)
  await flush();
  listen.checked = false;
  const p2 = listen.onchange(); // queues deafen #1
  listen.checked = true;
  const p3 = listen.onchange(); // queues listen #2 (STILL QUEUED, not sent!)
  await flush();
  assert.deepEqual(actionsSent, ['listen']);

  // User leaves Mic to Game (hush cancels queued listen #2 and queues deafen #2), then returns to Mic immediately
  sonar.open(1);
  await flush();
  sonar.open(2);
  await flush();

  // Drain all queued IPC operations
  while (queue.length) { queue.shift()(); await flush(); }
  await Promise.all([p1, p2, p3]);
  await flush();

  // Stale queued listen #2 must NEVER have been sent!
  assert.equal(actionsSent.filter(a => a === 'listen').length, 1, `stale queued listen was sent: ${JSON.stringify(actionsSent)}`);
  assert.equal(micState.listening, false);
  assert.equal(listen.checked, false);

  // Resolve Game's delayed preset late (must be ignored since we're back on Mic)
  const d = gamePreset();
  presetResolvers.get('G')?.resolve({ data: d, curve: [0, 0], changed: false, original: structuredClone(d) });
  await flush();
  assert.equal(micState.listening, false);
});

test('delayed status reporting listening:true after leaving Mic still hushes, and leaving before initial timer keeps away listener working', async () => {
  // 1. Open Mic and switch to Game before initial setTimeout(loop) runs; then return and verify away still hushes
  sonar.open(2);
  await flush();
  const listen = findListen();
  listen.checked = true;
  await listen.onchange();
  await flush();
  assert.equal(micState.listening, true);

  sonar.open(1); // runs mic.sync() before initial setTimeout fired
  await flush();
  assert.equal(micState.listening, false);
  sonar.open(2);
  await flush();
  listen.checked = true;
  await listen.onchange();
  await flush();
  assert.equal(micState.listening, true);
  dispatchEvent(new CustomEvent('away', { detail: true }));
  await flush();
  assert.equal(micState.listening, false, 'away listener was lost after early sync');
  dispatchEvent(new CustomEvent('away', { detail: false }));
  await flush();

  // 2. Game preset actually resolves (detaching old mic), then return to Mic, then a delayed status answers listening:true after switching to Chat
  sonar.open(1);
  await flush();
  const d = gamePreset();
  presetResolvers.get('G').resolve({ data: d, curve: [0, 0], changed: false, original: structuredClone(d) });
  await flush();

  let resolveStatus;
  page.answers.status = () => new Promise(resolve => {
    resolveStatus = () => resolve({ status: structuredClone(page.status) });
  });
  sonar.open(2);
  await flush();
  runTimers(); // starts tell() which awaits status
  await flush();
  micState.listening = true; // externally enabled while status was in flight
  sonar.open(3); // leave Mic to Chat while status is still in flight
  await flush();
  const deafensBefore = micActions().filter(a => a === 'deafen').length;
  resolveStatus();
  delete page.answers.status;
  await flush();
  assert.equal(micActions().filter(a => a === 'deafen').length, deafensBefore + 1, 'delayed status with listening:true did not hush after leaving Mic');
  assert.equal(micState.listening, false);
});

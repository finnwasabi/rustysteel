// How the channel page loads presets, with the real sonar.js and a stubbed main process.
// Run it with: node --test apps/rustysteel-ui/web-test/sonar.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { T, restart, state } = await import('./host.mjs');

test('a GG download failure opens the official website on request and keeps Steam available', async () => {
  restart();
  const setup = await import('../web/setup.js');
  state.status.source = { problem: 'the server answered 403', steam: true };
  const offer = setup.missing();
  assert.match(offer.title, /403/);
  assert.equal(offer.label, 'Open GG website');
  assert.equal(T.commands.length, 0);
  await offer.action();
  assert.deepEqual(T.commands, [['open_site', { site: 'gg' }]]);
  assert.equal(localStorage.presetsWanted, 1);
  await offer.instead();
  assert.ok(T.buttons.some(b => b.textContent === 'Set up channels'));
  assert.equal(T.requests.length, 0);
  await T.buttons.find(b => b.textContent === 'Retry download').onclick();
  assert.deepEqual(T.requests, [{ type: 'get_gg' }]);
  state.status.source.fetching = 0;
  assert.equal(setup.missing().label, 'Stop');
});

test('restore is explicit even with Steam installed, and replacement requires confirmation', async () => {
  restart();
  const setup = await import('../web/setup.js');
  state.config.sound.enabled = true;
  state.status.source = { copy: true, steam: true, own: false };
  const offer = setup.missing();
  assert.equal(offer.label, 'Restore Sonar');
  T.confirm = false;
  await offer.action();
  assert.equal(T.requests.length, 0);
  T.confirm = true;
  await offer.action();
  assert.deepEqual(T.requests.pop(), { type: 'restore_sonar', replace_own: false });
  await offer.instead();
  assert.deepEqual(T.requests.pop(), { type: 'install_channels' });
  state.status.source.own = true;
  T.confirm = false;
  await setup.restoreSonar();
  assert.equal(T.requests.length, 0);
  T.confirm = true;
  await setup.restoreSonar();
  assert.deepEqual(T.requests.pop(), { type: 'restore_sonar', replace_own: true });
});

const TRIES = 3; // as in sonar.js
let fresh = 0;
/// A new copy of sonar.js, so that no test sees what an earlier one left
async function page(latest) {
  restart();
  T.latest = latest;
  return import(`${new URL('../web/sonar.js', import.meta.url).href}?${++fresh}`);
}
const flush = async () => { for (let i = 0; i < 10; i++) await new Promise(r => setImmediate(r)); };
/// What the window does every 2 seconds: the settings are read, and everything that listens hears of it
const refresh = async (times = 1) => { for (let i = 0; i < times; i++) { for (const f of T.refreshers) f(); await flush(); } };
test('missing Sonar offers restoration even when a physical speaker is selected', async () => {
  await page();
  const setup = await import('../web/setup.js');
  state.config.sound.enabled = true;
  state.status.source = { copy: true, gg: false, channels: false, steam: false };
  state.status.sound = { output: 'Headphones' };
  T.missing = setup.missing();
  await refresh();
  assert.equal(T.elements.get('offer').hidden, false);
  assert.equal(T.elements.get('restore').hidden, false);
  assert.equal(T.elements.get('restore').textContent, 'Restore Sonar');
  const settings = structuredClone(state.config);
  T.requestError = 'Windows did not restore all endpoints';
  await T.missing.action();
  await refresh(3);
  assert.equal(T.requests.filter(r => r.type === 'restore_sonar').length, 1);
  assert.ok(T.toasts.some(t => t.includes('Sonar not restored')));
  assert.deepEqual(state.config, settings);
  assert.equal(T.elements.get('restore').hidden, false);
  state.status.source.channels = true;
  await refresh();
  assert.equal(T.elements.get('offer').hidden, true);
});

test('a first-time Master-only mixer remains usable without an intrusive restore prompt', async () => {
  await page();
  state.config.sound.enabled = true;
  state.status.source = { copy: false, gg: false, channels: false, steam: false };
  state.status.sound = { output: 'Headphones' };
  await refresh();
  assert.equal(T.elements.get('offer').hidden, true);
  assert.equal(T.requests.filter(r => r.type === 'restore_sonar').length, 0);
});

test('without a saved driver there is no restore request and GG recovery is explained', async () => {
  restart();
  const setup = await import('../web/setup.js');
  state.status.source = { copy: false, gg: false, channels: false, presets: true, steam: false };
  assert.match(setup.missing().detail, /Reinstall SteelSeries GG/);
  state.status.source.presets = false;
  localStorage.sonarDriverExpected = '1';
  assert.match(setup.missing().detail, /Reinstall SteelSeries GG/);
  await setup.restoreSonar();
  assert.equal(T.requests.length, 0);
});

const settings = marker => ({
  marker,
  parametricEQ: { enabled: true, ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`filter${i + 1}`, { enabled: true, frequency: 100 * (i + 1), gain: 0, qFactor: 1, type: 'peakingEQ' }])) },
  bassBoostState: { enabled: true, value: 0 }, voiceClarityState: { enabled: true, value: 0 }, trebleBoostState: { enabled: true, value: 0 },
  virtualSurroundState: false, formFactor: 'headphones', reverbGainDB: -6,
  virtualSurroundChannels: Object.fromEntries(['center', 'frontLeft', 'frontRight', 'sideLeft', 'sideRight', 'rearLeft', 'rearRight'].map(k => [k, { position: 0, gain: 0 }])),
  smartVolume: { enabled: false, volumeLevel: 0.5, loudness: 'balanced' }, generalGain: 0,
});
const last = id => T.gets.findLast(g => g.id === id);

test('each independent playback fader changes only its own channel (issue #29)', async () => {
  const ui = await page();
  // Even if a stale pre-upgrade UI snapshot still has the old option,
  // there is no linked control or linked IPC behavior in the mixer.
  T.config.sound.linked = true;
  T.elements.get('sonarmenu').onclick();
  assert.ok(T.menus.length);
  assert.ok(!T.menus.at(-1).some(item => Array.isArray(item) && (item[1] === 'link' || /move all channels together/i.test(item[0]))));
  T.elements.set('addaux', null);
  ui.listen();
  const levels = T.commands.find(([name]) => name === 'levels')[1].to;
  const frame = (volumes) => levels.onmessage(volumes.map((v, channel) =>
    ({ channel, volume: v / 100, muted: false, sides: [0, 0] })));
  const fader = name => T.faders.get(`${name} volume`);
  const move = (name, value) => { const f = fader(name); f.value = String(value); f.oninput(); };
  const read = () => ['Master', 'Game', 'Chat', 'Media', 'Aux', 'Mic'].map(n => +fader(n).value);
  frame([100, 50, 81, 50, 50, 75]);
  move('Game', 29);
  frame([100, 29, 81, 50, 50, 75]);
  assert.deepEqual(read(), [100, 29, 50, 50, 75, 81]);
  move('Chat', 83);
  frame([100, 29, 81, 83, 50, 75]);
  assert.deepEqual(read(), [100, 29, 83, 50, 75, 81]);
  move('Media', 27);
  frame([100, 29, 81, 83, 27, 75]);
  assert.deepEqual(read(), [100, 29, 83, 27, 75, 81]);
  await flush();
  assert.deepEqual(T.requests.filter(r => r.type === 'set_volume').map(r => [r.channel, r.volume]), [[1, 0.29], [3, 0.83], [4, 0.27]]);
});

test('Master scales every playback level, including the loudest, and ignores stale frames and Mic', async () => {
  const ui = await page();
  T.elements.set('addaux', null);
  ui.listen();
  const levels = T.commands.find(([name]) => name === 'levels')[1].to;
  const frame = () => levels.onmessage([100, 80, 85, 40, 20, 0].map((v, channel) =>
    ({ channel, volume: v / 100, muted: false, sides: [0, 0] })));
  const fader = name => T.faders.get(`${name} volume`);
  const move = (name, value) => { const f = fader(name); f.value = String(value); f.oninput(); };
  const read = () => ['Master', 'Game', 'Chat', 'Media', 'Aux', 'Mic'].map(n => +fader(n).value);
  frame();
  move('Master', 90);
  frame();
  assert.deepEqual(read(), [90, 72, 36, 18, 0, 85]);
  move('Master', 50);
  assert.deepEqual(read(), [50, 40, 20, 10, 0, 85]);
  move('Mic', 95);
  move('Game', 80);
  assert.deepEqual(read(), [80, 80, 20, 10, 0, 95]);
  move('Master', 40);
  assert.deepEqual(read(), [40, 40, 10, 5, 0, 95]);
  move('Aux', 65);
  move('Aux', 70);
  move('Aux', 25);
  assert.deepEqual(read(), [70, 40, 10, 5, 25, 95]);
  await flush();
  assert.deepEqual(T.requests.filter(r => r.type === 'set_volume').map(r => [r.channel, r.volume]),
    [[0, 0.9], [0, 0.5], [2, 0.95], [1, 0.8], [0, 0.4], [5, 0.7], [5, 0.25]]);
});

test('Master keeps fractions through a long drag and resets ratios at zero', async () => {
  const ui = await page();
  T.elements.set('addaux', null);
  ui.listen();
  const levels = T.commands.find(([name]) => name === 'levels')[1].to;
  levels.onmessage([100, 100, 75, 30, 52, 0].map((v, channel) =>
    ({ channel, volume: v / 100, muted: false, sides: [0, 0] })));
  const fader = name => T.faders.get(`${name} volume`);
  const read = () => ['Master', 'Game', 'Chat', 'Media', 'Aux', 'Mic'].map(n => +fader(n).value);
  const master = fader('Master');
  const move = value => { master.value = String(value); master.oninput(); };
  for (let i = 99; i > 0; i -= 1) move(i);
  move(100);
  assert.deepEqual(read(), [100, 100, 30, 52, 0, 75]);
  move(0);
  assert.deepEqual(read(), [0, 0, 0, 0, 0, 75]);
  move(35);
  assert.deepEqual(read(), [35, 35, 35, 35, 35, 75]);
  await flush();
  assert.deepEqual(T.requests.filter(r => r.type === 'set_volume').slice(-2).map(r => r.volume), [0, 0.35]);
});

test('a pending Master drag holds ratios beyond 600ms and a failed write drops dependent edits', async () => {
  const ui = await page();
  T.elements.set('addaux', null);
  ui.listen();
  const levels = T.commands.find(([name]) => name === 'levels')[1].to;
  const frame = (volumes) => levels.onmessage(volumes.map((v, channel) =>
    ({ channel, volume: v / 100, muted: false, sides: [0, 0] })));
  const fader = name => T.faders.get(`${name} volume`);
  const move = (name, value) => { const f = fader(name); f.value = String(value); f.oninput(); };
  const read = () => ['Master', 'Game', 'Chat', 'Media', 'Aux', 'Mic'].map(n => +fader(n).value);
  let reject;
  T.responses.set_volume = new Promise((_, r) => { reject = r; });
  frame([100, 80, 81, 40, 20, 60]);
  move('Master', 50);
  move('Game', 80);
  move('Master', 40);
  assert.deepEqual(read(), [40, 40, 10, 5, 15, 81]);
  const realNow = Date.now;
  try {
    Date.now = () => realNow() + 2000;
    frame([100, 80, 81, 40, 20, 60]);
    assert.deepEqual(read(), [40, 40, 10, 5, 15, 81], 'long IPC wait overwrote optimistic levels');
    reject('device unavailable');
    await flush();
  } finally { Date.now = realNow; }
  assert.deepEqual(T.requests.filter(r => r.type === 'set_volume').map(r => [r.channel, r.volume]), [[0, 0.5]]);
  assert.deepEqual(read(), [100, 80, 40, 20, 60, 81]);
  delete T.responses.set_volume;
  move('Chat', 65);
  await flush();
  assert.deepEqual(read(), [100, 80, 65, 20, 60, 81]);
  assert.deepEqual(T.requests.filter(r => r.type === 'set_volume').at(-1), { type: 'set_volume', channel: 3, volume: 0.65 });
});

test('Master volume shortcuts label increase and decrease, including unset bindings, and open Shortcuts', async () => {
  const ui = await page();
  const routes = [];
  addEventListener('go', e => routes.push(e.detail));
  const inspect = (up, down) => {
    const panel = ui.masterVolumeKeys({ master_up: up, master_down: down });
    const [header, increase, decrease] = panel.children;
    assert.equal(header.children[0].textContent, 'Volume keys');
    assert.equal(increase.children[0].textContent, 'Increase');
    assert.equal(decrease.children[0].textContent, 'Decrease');
    assert.equal(increase.children[1][up ? 'keys' : 'textContent'], up || 'Not set');
    assert.equal(decrease.children[1][down ? 'keys' : 'textContent'], down || 'Not set');
    return header.children[1];
  };
  inspect('Ctrl+F13', 'Ctrl+F14');
  inspect('Ctrl+F13', '');
  inspect('', 'Ctrl+F14');
  const edit = inspect('', '');
  assert.equal(edit.ariaLabel, 'Edit volume keys');
  edit.onclick();
  assert.deepEqual(routes, [{ page: 'settings', section: 'shortcuts' }]);
  assert.equal(T.requests.filter(r => r.type === 'set_config').length, 0, 'display must never assign a binding');
});

test('the mixer gives Apps and empty playback/recording states distinct semantic styles', async () => {
  const ui = await page();
  for (const [number, empty] of [[1, 'Nothing plays here'], [2, 'Nothing records']]) {
    const [title, placeholder] = ui.mixerAppSection(number, []);
    assert.equal(title.tag, 'h3');
    assert.equal(title.className, 'apps-heading');
    assert.equal(title.textContent, 'Apps');
    assert.equal(placeholder.tag, 'p');
    assert.equal(placeholder.className, 'apps-empty');
    assert.equal(placeholder.textContent, empty);
  }
  assert.deepEqual(ui.mixerAppSection(0, []), ['']);
});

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

/// Clicks a preset button in the favourites bar, as the user does on the channel page
async function pick(name) {
  T.buttons.findLast(b => b.title === name).onclick();
  await flush();
}

test('a preset that fails once is shown after the next refreshes', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  last('B').reject('Busy');
  await flush();
  assert.equal(await edit(3), 'A with the settings of A');
  await refresh(2);
  assert.equal(asked('B'), 2, 'the refresh did not try B again');
  answer('B');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
  await refresh(2);
  assert.equal(asked('B'), 2, 'a refresh asked for B again after it was shown');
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
  last('B').reject('Damaged');
  await flush();
  await refresh();
  assert.equal(asked('B'), TRIES + 2, 'refreshes did not try B again after it was chosen anew');
  assert.equal(T.toasts.length, 2, 'the error was not shown again after B was chosen anew');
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

test('clicking a preset asks for it once and recovers after one failure', async () => {
  await game();
  await pick('B');
  assert.equal(asked('B'), 1, 'clicking B asked for it more than once');
  last('B').reject('Busy');
  await flush();
  assert.equal(T.toasts.length, 1);
  assert.equal(await edit(3), 'A with the settings of A');
  await refresh(2);
  assert.equal(asked('B'), 2);
  answer('B');
  await flush();
  assert.equal(await edit(4), 'B with the settings of B');
  assert.equal(T.toasts.length, 1);
});

test('clicking a preset again after TRIES catches a failure and starts anew', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  for (let i = 0; i < 6; i++) {
    last('B').reject('Busy');
    await flush();
    await refresh();
  }
  assert.equal(asked('B'), TRIES);
  await pick('B');
  assert.equal(asked('B'), TRIES + 1);
  last('B').reject('Still busy');
  await flush();
  assert.equal(T.toasts.length, 2);
  await refresh();
  assert.equal(asked('B'), TRIES + 2);
  answer('B');
  await flush();
  assert.equal(await edit(4), 'B with the settings of B');
});

test('a refresh loads a preset that changed in the settings and resets failure count for the new preset', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  for (let i = 0; i < 4; i++) {
    last('B').reject('Damaged');
    await flush();
    await refresh();
  }
  assert.equal(asked('B'), TRIES);
  assert.equal(T.toasts.length, 1);
  T.config.sound.game.preset = 'A';
  await refresh();
  assert.equal(asked('A'), 2);
  last('A').reject('Busy');
  await flush();
  assert.equal(T.toasts.length, 2, 'the new preset did not get its own error');
  await refresh();
  assert.equal(asked('A'), 3, 'the new preset did not get its own retries');
  answer('A');
  await flush();
  assert.equal(await edit(3), 'A with the settings of A');
});

test('an older failure does not break or show an error for the newer load', async () => {
  const sonar = await page();
  sonar.open(1);
  await flush();
  await choose(sonar, 'B');
  last('A').reject('Old');
  await flush();
  assert.equal(T.toasts.length, 0, 'the older failure showed an error');
  await refresh(2);
  assert.equal(asked('B'), 1, 'the older failure made refreshes start B again while it was loading');
  last('B').reject('Busy');
  await flush();
  assert.equal(T.toasts.length, 1, 'the newer load did not show its error');
  await refresh();
  assert.equal(asked('B'), 2);
  answer('B');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
});

test('a presets event during a retry starts anew and recovers', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  last('B').reject('Busy');
  await flush();
  await refresh();
  assert.equal(asked('B'), 2);
  const retry = last('B');
  dispatchEvent(new Event('presets'));
  await flush();
  assert.equal(asked('B'), 3);
  retry.reject('Stale retry');
  await flush();
  assert.equal(T.toasts.length, 1);
  answer('B');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
});

test('a change on another channel before it loads is not saved, and leaving stops a pending load', async () => {
  const sonar = await game();
  sonar.open(3);
  await flush();
  assert.equal(await edit(3), 'not saved');
  sonar.open(0);
  answer('C');
  await flush();
  sonar.open(1);
  await flush();
  assert.equal(await edit(4), 'A with the settings of A', 'the pending Chat load overwrote Game while on the mixer');
  answer('A');
  await flush();
  assert.equal(await edit(5), 'A with the settings of A');
});

test('hidden page does not burn retries, and showing it again recovers', async () => {
  const sonar = await game();
  await choose(sonar, 'B');
  last('B').reject('Busy');
  await flush();
  T.elements.get('sonar').hidden = true;
  await refresh(5);
  assert.equal(asked('B'), 1, 'a hidden page retried in the background');
  T.elements.get('sonar').hidden = false;
  sonar.show();
  await flush();
  assert.equal(asked('B'), 2);
  answer('B');
  await flush();
  assert.equal(await edit(3), 'B with the settings of B');
});

test('switching A, B, A quickly ignores a late B and an older A', async () => {
  const sonar = await page();
  sonar.open(1);
  await flush();
  const firstA = last('A');
  await choose(sonar, 'B');
  const firstB = last('B');
  await choose(sonar, 'A');
  const secondA = last('A');
  firstB.resolve({ data: settings('B'), curve: [0, 0], changed: false, original: settings('B') });
  firstA.resolve({ data: settings('old-A'), curve: [0, 0], changed: false, original: settings('old-A') });
  await flush();
  secondA.resolve({ data: settings('new-A'), curve: [0, 0], changed: false, original: settings('new-A') });
  await flush();
  assert.equal(await edit(3), 'A with the settings of new-A');
});

test('a list that no longer has the wanted preset does not ask for it or retry', async () => {
  const sonar = await game();
  T.lists[1] = [{ id: 'A', name: 'A', favourite: true }];
  await choose(sonar, 'B');
  await refresh(3);
  assert.equal(asked('B'), 0);
  assert.equal(T.toasts.length, 0);
});

test('a failed refresh inside load does not throw, and the next refresh loads the channel', async () => {
  const sonar = await page();
  state.config = undefined;
  sonar.open(1);
  await flush();
  assert.equal(T.toasts.length, 0);
  state.config = T.config;
  await refresh();
  assert.equal(asked('A'), 1, 'the next refresh did not load A after refresh failed inside load');
  answer('A');
  await flush();
  assert.equal(await edit(3), 'A with the settings of A');
});

test('an older load waiting on refresh does not clobber a newer load', async () => {
  const sonar = await page();
  state.config = undefined;
  let resume;
  T.onRefreshCall = () => new Promise(r => { resume = r; });
  sonar.open(1);
  await flush();
  state.config = T.config;
  sonar.open(3);
  await flush();
  last('C').reject('Busy');
  await flush();
  const reads = T.lists.read;
  resume();
  await flush();
  assert.equal(T.lists.read, reads, 'the older load kept running after a newer one started');
  await refresh();
  assert.equal(asked('C'), 2, 'the older load clobbered the newer channel and stopped retries');
  last('C').reject('Busy');
  await flush();
  assert.equal(T.toasts.length, 1, 'the older load reset the failure count of the newer channel');
  await refresh();
  assert.equal(asked('C'), 3);
  answer('C');
  await flush();
  assert.equal(await edit(3), 'C with the settings of C');
});


test('a ready update offers an accessible fresh check, never installation', async () => {
  restart();
  const setup = await import('../web/setup.js');
  state.status.update = { version: '0.13.5', ready: true, looking: false };
  const [message, label, action] = setup.updates();
  assert.match(message, /0\.13\.5 is ready/);
  assert.equal(label, 'Install');
  setup.updateButtons(label, action);
  const refetch = T.buttons.find(b => b.ariaLabel === 'Check for a newer version');
  assert.ok(refetch);
  assert.equal(refetch.title, 'Check for a newer version');
  await refetch.onclick();
  assert.deepEqual(T.requests, [{ type: 'check_update' }]);
  state.status.update.looking = true;
  assert.deepEqual(setup.updates(), ['Looking for a new version']);
  state.status.update = { version: '0.13.7', done: .42, looking: true, ready: false };
  assert.deepEqual(setup.updates(), ['Downloading RustySteel 0.13.7, 42%']);
  state.status.update = { version: '0.13.5', ready: true, problem: 'offline' };
  assert.match(setup.updates()[0], /0\.13\.5 is ready.*offline/);
  state.status.update = { version: '0.13.7', ready: true, looked: true };
  assert.match(setup.updates()[0], /0\.13\.7 is ready/);
  assert.equal(T.requests.length, 1);
});

const setFreq = v => { const f = T.nodes.findLast(n => n.tag === 'input' && n.ariaLabel === 'Frequency'); f.value = String(v); f.valueAsNumber = v; f.onchange(); return f; };
const shownName = () => T.nodes.filter(n => n.tag === 'strong' && n.className === 'cut').at(-1)?.textContent;
const openMenu = (name, item) => {
  const b = T.buttons.findLast(b => b.ariaLabel === `More for ${name}`);
  b.onclick({ currentTarget: b });
  T.menus.at(-1).find(i => Array.isArray(i) && i[0] === item)[2]();
};
const resolveRead = (g, marker, changed = false) => { const d = settings(marker); g.resolve({ data: d, curve: [0, 0], changed, original: structuredClone(d) }); };

test('editing the next Chat preset keeps the last queued edit for each preset', async () => {
  const { latest, settled } = await import('../web/ui.js');
  const sonar = await page(latest);
  T.lists[3].push({ id: 'D', name: 'D', favourite: true });
  const show = id => {
    const data = { ...settings(id), globalEnableState: true, acousticEchoCancelingState: false };
    for (const key of ['noiseReductionState', 'impactNoiseReductionState', 'noiseCancelingState', 'noiseGateState', 'automaticNoiseGateState', 'volumeStabilizerState']) {
      data[key] = { enabled: false, value: 0 };
    }
    last(id).resolve({ data, curve: [0, 0], changed: false, original: structuredClone(data) });
  };
  sonar.open(3);
  await flush();
  show('C');
  await flush();
  T.buttons.findLast(b => b.title === 'D').onclick();
  await flush();
  // C is still visible while the request for D is ahead of its saves.
  let release;
  T.onSave = () => new Promise(r => { release = r; });
  setFreq(250);
  setFreq(500);
  setFreq(3000);
  show('D');
  await flush();
  setFreq(600);
  assert.equal(T.saves.length, 1);
  T.buttons.findLast(b => b.title === 'C').onclick();
  await flush();
  assert.equal(asked('C'), 1, 'returning must not read C ahead of its queued save');
  T.onSave = null;
  release({ curve: [0, 0], changed: true, original: settings('C') });
  await settled();
  await flush();
  assert.equal(asked('C'), 2);
  assert.equal(T.requests.at(-1).type, 'get_preset');
  assert.deepEqual(T.saves.map(s => [s.id, s.data.parametricEQ.filter1.frequency]), [['C', 250], ['C', 3000], ['D', 600]]);
  const data = T.saves[1].data;
  last('C').resolve({ data, curve: [0, 0], changed: true, original: settings('C') });
  await flush();
  assert.equal(Number(T.nodes.findLast(n => n.tag === 'input' && n.ariaLabel === 'Frequency').value), 3000);
  assert.deepEqual(T.toasts, []);
});

test('a failed preset save reloads the real preset, and invalid EQ numbers do not corrupt or save', async () => {
  await game();
  const savesBefore = T.saves.length;
  for (const [raw, num] of [['', NaN], ['1e999', Infinity]]) {
    const f = T.nodes.findLast(n => n.tag === 'input' && n.ariaLabel === 'Frequency');
    f.value = raw; f.valueAsNumber = num; f.onchange();
    assert.equal(T.saves.length, savesBefore);
    assert.equal(f.value, 100);
  }
  const f = setFreq(50000);
  await flush();
  assert.equal(f.value, 20000);
  assert.equal(T.saves.at(-1).data.parametricEQ.filter1.frequency, 20000);

  const getsBefore = asked('A');
  T.requestErrors.save_preset = 'disk full';
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  delete T.requestErrors.save_preset;
  assert.equal(asked('A'), getsBefore + 1);
  assert.ok(T.toasts.some(t => t.includes('Not changed')));
});

test('a delayed recovery read after a failed preset save must not overwrite a newer edit', async () => {
  await game();
  T.requestErrors.save_preset = 'disk full';
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  const recovery = last('A');
  delete T.requestErrors.save_preset;

  setFreq(2000);
  await flush();
  resolveRead(recovery, 'A');
  await flush();

  T.sliders.findLast(s => s.label === 'Gain').oninput(3);
  await flush();
  assert.equal(T.saves.at(-1).data.parametricEQ.filter1.frequency, 2000);
  assert.equal(T.saves.at(-1).data.generalGain, 3);
});

test('newer failed saves and out-of-order concurrent saves still recover the real saved preset', async () => {
  await game();
  T.requestErrors.save_preset = 'disk full';
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  const recovery1 = last('A');
  setFreq(2000);
  await flush();
  const recovery2 = last('A');
  delete T.requestErrors.save_preset;
  resolveRead(recovery1, 'stale-1');
  await flush();
  resolveRead(recovery2, 'real-saved');
  await flush();
  assert.equal(await edit(2), 'A with the settings of real-saved');

  // Out-of-order concurrent saves: newer fails first while older is still in flight
  await game();
  const saves = [];
  T.onSave = () => new Promise((resolve, reject) => saves.push({ resolve, reject }));
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  setFreq(4000);
  await flush();
  saves[1].reject('disk full');
  await flush();
  assert.equal(asked('A'), 1, 'must wait until in-flight save finishes');
  saves[0].reject('also failed');
  T.onSave = null;
  await flush();
  assert.equal(asked('A'), 2);
  resolveRead(last('A'), 'recovered');
  await flush();
  assert.equal(await edit(1), 'A with the settings of recovered');
});

test('recovery stops after TRIES when unreachable, and late retry or presets reloads never clobber a newer edit', async () => {
  await game();
  T.requestErrors.save_preset = 'offline';
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  for (let i = 0; i < 6; i++) { last('A').reject('offline'); await flush(); await refresh(); }
  assert.equal(asked('A'), 1 + TRIES);
  delete T.requestErrors.save_preset;

  // Late refresh retry after a newer edit succeeds
  T.requestErrors.save_preset = 'busy';
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  await flush();
  last('A').reject('busy');
  await flush();
  await refresh();
  const retryRead = last('A');
  delete T.requestErrors.save_preset;
  setFreq(3000);
  await flush();
  resolveRead(retryRead, 'old-retry');
  await flush();

  // Late presets reload started before an edit
  dispatchEvent(new Event('presets'));
  await flush();
  const lateEventRead = last('A');
  T.sliders.findLast(s => s.label === 'Gain').oninput(7);
  await flush();
  resolveRead(lateEventRead, 'old-event');
  await flush();

  T.sliders.findLast(s => s.label === 'Gain').oninput(8);
  await flush();
  assert.equal(T.saves.at(-1).data.parametricEQ.filter1.frequency, 3000);
  assert.equal(T.saves.at(-1).data.generalGain, 8);
});

test('leaving to Mixer or switching presets forgets a remembered reload and does not disturb the new preset', async () => {
  const sonar = await game();
  let finishSave;
  T.onSave = () => new Promise(r => { finishSave = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  await flush();
  dispatchEvent(new Event('presets'));
  await flush();
  sonar.open(0);
  T.onSave = null;
  finishSave({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  assert.equal(asked('A'), 1);

  const sonar2 = await game();
  T.onSave = () => new Promise(r => { finishSave = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  await flush();
  dispatchEvent(new Event('presets'));
  await flush();
  await choose(sonar2, 'B');
  T.onSave = null;
  finishSave({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  T.requestErrors.save_preset = 'disk full';
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  delete T.requestErrors.save_preset;
  assert.equal(asked('A'), 1);
  assert.equal(asked('B'), 1);
  answer('B');
  await flush();
  assert.equal(await edit(2), 'B with the settings of B');
});

test('ChatMix passes external and unsaved updates to mix.set while typing so the latest value is kept', async () => {
  const ui = await page();
  T.elements.set('addaux', null);
  T.config.sound.chat_mix = 0.2;
  ui.listen();
  const mixNode = T.sliders.find(s => /ChatMix/.test(s.label)).node;
  const sets = [];
  mixNode.set = v => { sets.push(v); };
  mixNode.held = 0;
  mixNode.valueAsNumber = 0.2;
  mixNode.typing = true;
  const levels = T.commands.find(([name]) => name === 'levels')[1].to;
  for (const v of [0.6, 0.2]) {
    T.config.sound.chat_mix = v;
    levels.onmessage([{ channel: 0, volume: 1, muted: false, sides: [0, 0] }]);
    assert.equal(sets.at(-1), v);
  }
  T.config.sound.chat_mix = -0.4;
  dispatchEvent(new Event('unsaved'));
  assert.equal(sets.at(-1), -0.4);
});

test('rename during a drag with several saves keeps fresh and shows once the last save settles', async () => {
  await game();
  const saves = [];
  T.onSave = () => new Promise(r => saves.push(r));
  T.sliders.findLast(s => s.label === 'Gain').oninput(2);
  await flush();
  T.onRename = async () => { T.lists[1] = [{ id: 'A', name: 'Renamed', favourite: true }, { id: 'B', name: 'B', favourite: true }]; };
  openMenu('A', 'Rename');
  await flush();
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  T.sliders.findLast(s => s.label === 'Gain').oninput(6);
  await flush();
  const freshBefore = T.freshReads;
  saves[0]({ curve: [0, 0], changed: true, original: settings('A') });
  saves[1]({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  assert.equal(asked('A'), 1);
  T.onSave = null;
  saves[2]({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  assert.equal(T.freshReads, freshBefore + 1);
  assert.equal(asked('A'), 2);
  resolveRead(last('A'), 'post-drag', true);
  await flush();
  assert.equal(shownName(), 'Renamed');
  await refresh(3);
  assert.equal(asked('A'), 2);
});

test('an outside change during a pending save is not lost after a failed save', async () => {
  await game();
  let no;
  T.onSave = () => new Promise((_, r) => { no = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  await flush();
  dispatchEvent(new Event('presets'));
  await flush();
  T.onSave = null;
  no('disk full');
  await flush();
  resolveRead(last('A'), 'outside', true);
  await flush();
  assert.equal(await edit(3), 'A with the settings of outside');
});

test('reset to original answered before or after an in-flight save ends with the original', async () => {
  await game();
  let finishSave;
  T.onSave = () => new Promise(r => { finishSave = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  openMenu('A', 'Reset to original');
  await flush();
  const freshBefore = T.freshReads;
  T.onSave = null;
  finishSave({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  assert.equal(T.freshReads, freshBefore + 1);
  resolveRead(last('A'), 'orig-before');
  await flush();
  assert.equal(await edit(1), 'A with the settings of orig-before');

  await game();
  let finishSave2, finishReset;
  T.onSave = () => new Promise(r => { finishSave2 = r; });
  T.onReset = () => new Promise(r => { finishReset = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  openMenu('A', 'Reset to original');
  await flush();
  T.onSave = null;
  finishSave2({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  assert.equal(asked('A'), 1);
  finishReset();
  await flush();
  resolveRead(last('A'), 'orig-after');
  await flush();
  assert.equal(await edit(2), 'A with the settings of orig-after');
});

test('a made-up reload retries after failure and a newer failed edit during it still recovers', async () => {
  await game();
  let finishSave;
  T.onSave = () => new Promise(r => { finishSave = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  await flush();
  T.lists[1] = [{ id: 'A', name: 'After Retry', favourite: true }, { id: 'B', name: 'B', favourite: true }];
  openMenu('A', 'Rename');
  await flush();
  T.onSave = null;
  finishSave({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  last('A').reject('busy');
  await flush();
  const freshBefore = T.freshReads;
  await refresh();
  assert.equal(T.freshReads, freshBefore + 1);
  resolveRead(last('A'), 'retried', true);
  await flush();
  assert.equal(shownName(), 'After Retry');
  await refresh(3);
  assert.equal(asked('A'), 3);

  // Pending made-up reload superseded by a newer failed edit
  T.onSave = () => new Promise(r => { finishSave = r; });
  T.sliders.findLast(s => s.label === 'Gain').oninput(5);
  await flush();
  T.lists[1] = [{ id: 'A', name: 'Final Name', favourite: true }, { id: 'B', name: 'B', favourite: true }];
  openMenu('A', 'Rename');
  await flush();
  T.onSave = null;
  finishSave({ curve: [0, 0], changed: true, original: settings('A') });
  await flush();
  const pendingMakeup = last('A');
  T.requestErrors.save_preset = 'disk full';
  T.sliders.findLast(s => s.label === 'Gain').oninput(7);
  await flush();
  delete T.requestErrors.save_preset;
  const recovery = last('A');
  resolveRead(pendingMakeup, 'stale-makeup', true);
  await flush();
  resolveRead(recovery, 'real-after-fail');
  await flush();
  assert.equal(shownName(), 'Final Name');
  assert.equal(await edit(1), 'A with the settings of real-after-fail');
});

test('a failed reload of the shown preset is still made up after a following edit succeeds, and stops at TRIES without edits', async () => {
  await game();
  T.lists[1] = [{ id: 'A', name: 'Renamed', favourite: true }, { id: 'B', name: 'B', favourite: true }];
  dispatchEvent(new Event('presets'));
  await flush();
  last('A').reject('busy');
  await flush();

  T.sliders.findLast(s => s.label === 'Gain').oninput(4);
  await flush();
  resolveRead(last('A'), 'A', true);
  await flush();
  await refresh(2);
  assert.equal(shownName(), 'Renamed');

  const before = asked('A');
  dispatchEvent(new Event('presets'));
  await flush();
  for (let i = 0; i < 6; i++) { last('A').reject('offline'); await flush(); await refresh(); }
  assert.equal(asked('A'), before + TRIES);
});

test('a save that finishes while on Mixer, another channel, or hidden still settles so returning reloads the stored preset', async () => {
  const cases = [
    ['mixer + refused', false, s => s.open(0), s => s.open(1)],
    ['mixer + saved', true, s => s.open(0), s => s.open(1)],
    ['chat + refused', false, s => s.open(3), s => s.open(1)],
    ['hidden + refused', false, () => { T.elements.get('sonar').hidden = true; }, s => { T.elements.get('sonar').hidden = false; s.show(); }],
  ];
  for (const [name, ok, leave, back] of cases) {
    const sonar = await game();
    const stored = settings('stored');
    stored.generalGain = ok ? 1 : 0;
    let finish;
    T.onSave = () => new Promise((resolve, reject) => {
      finish = () => ok ? resolve({ curve: [0, 0], changed: true, original: settings('A') }) : reject('disk full');
    });
    T.sliders.findLast(s => s.label === 'Gain').oninput(1);
    await flush();
    leave(sonar);
    await flush();
    T.onSave = null;
    finish();
    await flush();

    const readsBefore = asked('A');
    back(sonar);
    await flush();
    assert.equal(asked('A'), readsBefore + 1, `${name}: returning did not reload preset`);
    last('A').resolve({ data: structuredClone(stored), curve: [0, 0], changed: ok, original: settings('A') });
    await flush();
    assert.equal(T.sliders.findLast(s => s.label === 'Gain').value, stored.generalGain, `${name}: UI did not show stored gain`);

    setFreq(2500);
    await flush();
    assert.equal(T.saves.at(-1).data.generalGain, stored.generalGain, `${name}: next edit sent stale gain`);
    assert.equal(T.saves.at(-1).data.parametricEQ.filter1.frequency, 2500, `${name}: next edit lost new frequency`);
  }
});

test('review reset of another preset wins over its queued earlier drag', async () => {
  const { latest, settled } = await import('../web/ui.js');
  const sonar = await page(latest);
  T.lists[1][0].changed = true;
  sonar.open(1);
  await flush();
  resolveRead(last('A'), 'A', true);
  await flush();
  const backend = { A: 100, B: 100 };
  let finish, n=0;
  T.onSave = request => {
    backend[request.id]=request.data.parametricEQ.filter1.frequency;
    const result={ curve:[0,0], changed:true, original:settings(request.id) };
    if(n++===0) return new Promise(r=> {finish=()=>r(result);});
    return Promise.resolve(result);
  };
  T.onReset = preset => { backend[preset.id]=100; };
  setFreq(250);
  setFreq(500);
  assert.equal(T.saves.length,1);
  await pick('B');
  resolveRead(last('B'), 'B', true);
  await flush();
  setFreq(700);
  const browse=T.buttons.findLast(b=>b.ariaLabel==='Browse presets');
  assert.ok(browse);
  browse.onclick();
  openMenu('A','Reset to original');
  await flush();
  assert.equal(backend.A,250,'reset waits for earlier writes');
  finish();
  await settled();
  await Promise.allSettled(T.durables);
  await flush();
  console.log('cross-preset reset backend',backend,'sent',T.saves.map(s=>[s.id,s.data.parametricEQ.filter1.frequency]));
  assert.equal(backend.A,100,'an earlier A drag must not overwrite the later Reset A');
  assert.equal(backend.B,700);
});
test('review confirmed reset of shown preset freezes its old controls until authoritative reload', async () => {
  const { latest, settled } = await import('../web/ui.js');
  const sonar = await page(latest);
  T.lists[1][0].changed = true;
  sonar.open(1);
  await flush();
  resolveRead(last('A'), 'A', true);
  await flush();
  let finish, resetCount = 0;
  T.onSave = () => new Promise(r=>{finish=r;});
  setFreq(250);
  T.onReset = () => {resetCount++;};
  openMenu('A','Reset to original');
  await flush();
  assert.equal(resetCount,0);
  // The real editor is inert; even a queued/detached event must not save stale data.
  assert.ok(T.nodes.some(n=>n.inert===true));
  setFreq(600);
  assert.equal(T.saves.length,1);
  T.onSave=null;
  finish({curve:[0,0],changed:true,original:settings('A')});
  await settled(); await Promise.allSettled(T.durables); await flush();
  assert.equal(resetCount,1);
  assert.equal(asked('A'),2);
  resolveRead(last('A'),'reset-original',false);
  await flush();
  setFreq(900);
  await settled(); await flush();
  assert.equal(T.saves.length,2);
  assert.equal(T.saves[1].data.marker,'reset-original');
  assert.equal(T.saves[1].data.parametricEQ.filter1.frequency,900);
});

test('review Delete, Copy and Export observe all earlier edits of another preset', async () => {
  const { latest, settled } = await import('../web/ui.js');
  for (const [label,hook] of [['Delete','onRemove'],['Save as a new preset','onCopy'],['Save to a file','onToFile']]) {
    const sonar=await page(latest);
    sonar.open(1);
    await flush();
    resolveRead(last('A'),'A',true);
    await flush();
    const values={A:100,B:100}; let held, count=0, operationValue;
    const operations=[];
    T.onSave = request => {
      const f=request.data.parametricEQ.filter1.frequency;
      values[request.id]=f;operations.push(['save',request.id,f]);
      const reply={curve:[0,0],changed:true,original:settings(request.id)};
      if(count++===0) return new Promise(r=>{held=()=>r(reply);});
      return Promise.resolve(reply);
    };
    T[hook] = preset => {
      operationValue=values[preset.id];operations.push([hook,preset.id,operationValue]);
      if(hook==='onRemove') delete values[preset.id];
    };
    setFreq(250);setFreq(500);
    await pick('B');
    resolveRead(last('B'),'B',true);
    await flush();
    setFreq(700);
    T.buttons.findLast(b=>b.ariaLabel==='Browse presets').onclick();
    openMenu('A',label);
    await flush();
    assert.equal(operationValue,undefined,label+' must wait for the writes');
    held();
    await settled(); await Promise.allSettled(T.durables);await flush();
    assert.equal(operationValue,500,label+' observes the latest A edit');
    assert.deepEqual(operations,[['save','A',250],['save','A',500],['save','B',700],[hook,'A',500]]);
    if(hook==='onRemove') assert.equal(values.A,undefined);
    assert.equal(values.B,700);
  }
});

test('review rapid A→B→A→B return with rejected older save keeps latest selected data', async () => {
  const { latest, settled } = await import('../web/ui.js');
  const sonar=await page(latest);
  sonar.open(1); await flush(); resolveRead(last('A'),'A',true); await flush();
  let failOld, count=0;
  T.onSave = req => {
    const reply={curve:[0,0],changed:true,original:settings(req.id)};
    if(count++===0) return new Promise((r,j)=>{failOld=j;});
    return Promise.resolve(reply);
  };
  setFreq(250);setFreq(500);
  await pick('B');resolveRead(last('B'),'B',true);await flush();
  setFreq(700);
  await pick('A');
  assert.equal(asked('A'),1);
  await pick('B');
  // B is still displayed and its newest optimistic edit must remain visible.
  setFreq(800);
  failOld('older A write failed');
  await settled();await flush();
  assert.equal(shownName(),'B');
  assert.deepEqual(T.saves.map(s=>[s.id,s.data.parametricEQ.filter1.frequency]),[['A',250],['A',500],['B',800]]);
  assert.ok(T.toasts.some(t=>t.includes('older A write failed')));
  assert.equal(Number(T.nodes.findLast(n=>n.tag==='input'&&n.ariaLabel==='Frequency').value),800);
});
test('review a read already in flight when another preset is reset cannot expose stale controls', async () => {
  const { latest } = await import('../web/ui.js');
  const sonar=await page(latest);
  T.lists[1][0].changed=true;
  sonar.open(1);await flush();resolveRead(last('A'),'A',true);await flush();
  await pick('B');resolveRead(last('B'),'B',true);await flush();
  await pick('A');
  const oldRead=last('A');
  assert.equal(asked('A'),2);
  let released;
  T.onReset=()=>new Promise(r=>{released=r;});
  T.buttons.findLast(b=>b.ariaLabel==='Browse presets').onclick();
  openMenu('A','Reset to original');
  await flush();
  assert.ok(released);
  resolveRead(oldRead,'old-before-reset',true);
  await flush();
  assert.equal(shownName(),'B','obsolete read from before confirmed reset must not be drawn');
  released();
  await Promise.allSettled(T.durables);await flush();
  assert.equal(asked('A'),3);
  resolveRead(last('A'),'after-reset',false);
  await flush();
  assert.equal(shownName(),'A');
  T.buttons.findLast(b=>b.ariaLabel==='Close presets').onclick();
  setFreq(900);
  await flush();
  assert.equal(T.saves.at(-1).data.marker,'after-reset');
});
test('review copying a preset while navigating leaves a fresh list on the original channel', async () => {
  const { latest } = await import('../web/ui.js');
  for (const delayed of ['copy','selection']) {
    const sonar=await page(latest); T.cacheLists=true;
    sonar.open(1);await flush();resolveRead(last('A'),'A',true);await flush();
    let finish;
    const made=()=>{ T.lists[1].push({id:'N',name:'N',favourite:true});return 'N'; };
    if(delayed==='copy') T.onCopy=()=>new Promise(r=>{finish=()=>r(made());});
    else {
      T.onCopy=made;
      T.onUse=(n,id,apply)=>new Promise(r=>{finish=()=>r(apply());});
    }
    openMenu('A','Save as a new preset');await flush();
    assert.ok(finish);
    sonar.open(3);await flush();resolveRead(last('C'),'C',true);await flush();
    finish();await Promise.allSettled(T.durables);await flush();
    sonar.open(1);await flush();
    assert.equal(state.config.sound.game.preset,'A');
    assert.equal(state.config.sound.chat.preset,'C');
    resolveRead(last('A'),'A',true);await flush();
    assert.ok(T.buttons.some(b=>b.title==='N'),'new preset must appear in original channel list');
  }
});

test('review finishing a preset reset on the Mixer invalidates the cache without a false error', async () => {
  const { latest }=await import('../web/ui.js');
  const sonar=await page(latest);
  sonar.open(1);await flush();resolveRead(last('A'),'A',true);await flush();
  let finish;T.onReset=()=>new Promise(r=>{finish=r;});
  openMenu('A','Reset to original');await flush();
  assert.ok(finish);
  sonar.open(0);await flush();
  const forgotten=T.forgets;
  finish();await Promise.allSettled(T.durables);await flush();
  assert.ok(T.forgets>forgotten);
  assert.deepEqual(T.toasts,[]);
});
test('review a copied preset never replaces a newer choice on the same channel', async () => {
  const { latest } = await import('../web/ui.js');
  for (const choices of [['B'], ['B','A']]) {
    const sonar=await page(latest);T.cacheLists=true;
    sonar.open(1);await flush();resolveRead(last('A'),'A',true);await flush();
    let finish;
    T.onCopy=()=>new Promise(r=>{finish=()=>{T.lists[1].push({id:'N',name:'N',favourite:true});r('N');};});
    openMenu('A','Save as a new preset');await flush();
    assert.ok(finish);
    for(const name of choices) {
      await pick(name);resolveRead(last(name),name,true);await flush();
    }
    finish();await Promise.allSettled(T.durables);await flush();
    assert.equal(state.config.sound.game.preset,choices.at(-1));
    resolveRead(last(choices.at(-1)),choices.at(-1),true);await flush();
    assert.ok(T.buttons.some(b=>b.title==='N'),'the copied preset still appears');
  }
});

test('review queued copy selection rechecks a newer choice before applying, but ordinary copy selects', async () => {
  const { latest } = await import('../web/ui.js');
  for (const chooseOther of [false,true]) {
    const sonar=await page(latest);
    sonar.open(1);await flush();resolveRead(last('A'),'A',true);await flush();
    let finish;
    T.onCopy=()=>{T.lists[1].push({id:'N',name:'N',favourite:true});return 'N';};
    T.onUse=(n,id,apply)=>id==='N'?new Promise(r=>{finish=()=>r(apply());}):apply();
    openMenu('A','Save as a new preset');await flush();assert.ok(finish);
    if(chooseOther) {await pick('B');resolveRead(last('B'),'B',true);await flush();}
    finish();await Promise.allSettled(T.durables);await flush();
    const selected=chooseOther?'B':'N';
    assert.equal(state.config.sound.game.preset,selected);
    resolveRead(last(selected),selected,true);await flush();
    assert.ok(T.buttons.some(b=>b.title==='N'));
  }
});

test('review copy confirmed after a queued choice wins and cancellation does not supersede', async () => {
  const { latest } = await import('../web/ui.js');
  for (const scenario of ['B-then-copy','first-copy-then-second','first-copy-then-cancel']) {
    const sonar=await page(latest);
    sonar.open(1);await flush();resolveRead(last('A'),'A',true);await flush();
    let finishWrite,finishCopy,copyCount=0;
    T.onUse=(n,id,apply)=>((scenario==='B-then-copy'&&id==='B')||(scenario==='first-copy-then-second'&&id==='N1'))?new Promise(r=>{finishWrite=()=>r(apply());}):apply();
    T.onCopy=()=>{
      const name='N'+ ++copyCount;
      T.lists[1].push({id:name,name,favourite:true});
      if(scenario==='first-copy-then-cancel') return new Promise(r=>{finishCopy=()=>r(name);});
      return name;
    };
    if(scenario==='B-then-copy') {
      T.buttons.findLast(b=>b.title==='B').onclick();await flush(); assert.ok(finishWrite);
      // The newer confirmed operation must run after the older queued choice.
      openMenu('A','Save as a new preset');await flush();
      finishWrite();await flush();
    } else {
      openMenu('A','Save as a new preset');await flush();
      if(scenario==='first-copy-then-cancel') {
        assert.ok(finishCopy);T.confirm=false;
        openMenu('A','Save as a new preset');await flush();
        finishCopy();await flush();
      } else {
        assert.ok(finishWrite);
        openMenu('A','Save as a new preset');await flush();
        finishWrite();await flush();
      }
    }
    await Promise.allSettled(T.durables);await flush();
    assert.equal(state.config.sound.game.preset,scenario==='first-copy-then-second'?'N2':'N1',scenario);
  }
});

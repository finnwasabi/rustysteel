// Real settings.js with stubbed window and main process, no device or driver access.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';

if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { T, restart, state, $ } = await import('./host.mjs');
let fresh = 0;

async function page(saved) {
  restart();
  if (saved) localStorage.settingsSection = saved;
  Object.assign(state.config, {
    general: { theme: '', start_with_windows: true, panel: 'bottom', updates: true },
    sound: {
      enabled: true, outputs: ['speaker'], excluded: [], inputs: ['mic'], excluded_inputs: [],
      fallback: true, mic_raw: false, mic_compatibility: false, extra: 0, head: 'standard', overlay: true,
      next_output: 'Alt+N', previous_output: 'Alt+P', master_up: 'Alt+Up', master_down: 'Alt+Down', master_mute: 'Alt+M',
      profiles: { games: [] },
    },
    capture: {
      enabled: true, games: true, desktop: false, screen: '', cursor: true, codec: 'h264',
      clip_seconds: 60, height: 1080, fps: 60, bitrate_kbps: 20000, microphone: true, media: true,
      chat_apps: ['Discord.exe'], notify: true, notify_volume: 0.5, review: true, show_gg_clips: true,
      clip_dir: '', gg_clip_dir: '', extra_games: [], ignored_games: [], save_hotkey: 'Alt+S',
      hotkey: 'Alt+R', desktop_hotkey: 'Alt+D', mic_hotkey: 'Alt+T',
    },
  });
  Object.assign(state.status, { version: '0.13.5', source: { gg: true, presets: true, copy: true, own: false, channels: true, steam: true },
    capture_pid: 123, capture_restarts: 2, manual_desktop_capture: false,
    update: { ready: true, version: '0.13.6' },
  });
  T.responses.outputs = { heads: ['standard'], outputs: [['speaker', 'Speakers']] };
  T.responses.inputs = { inputs: [['mic', 'Microphone']] };
  T.responses.clip_inputs = { inputs: [['mic','Microphone'], ['virtual','Virtual microphone']] };
  T.screens = [['main', 1920, 1080, true], ['side', 2560, 1440, false]];
  $('settings').scrollTop = 0;
  return import(new URL('../web/settings.js', import.meta.url).href + '?' + ++fresh);
}

function walk(node) {
  return node && Array.isArray(node.children) ? [node, ...node.children.flatMap(walk)] : [];
}
const panel = () => T.nodes.find(n => n.id === 'settings-panel');
const nav = () => T.nodes.find(n => n.ariaLabel === 'Settings sections');
const button = label => nav().children.find(n => n.textContent === label);
const current = () => nav().children.find(n => n.ariaCurrent === 'page')?.textContent;
const rows = () => walk(panel()).filter(n => n.tag === 'h3').map(n => n.textContent);
const find = label => walk(panel()).find(n => n.tag === 'button' && n.textContent === label);
const choice = label => T.choices.findLast(c => c.label === label);
const toggle = label => T.toggles.findLast(t => t.label === label);
const refresh = () => T.refreshers.forEach(f => f());

test('five native categories render only their rows, with current-page semantics and independent scroll', async () => {
  const settings = await page('invalid');
  await settings.show();
  const navigation = nav();
  assert.deepEqual(navigation.children.map(n => n.textContent), ['General', 'Audio', 'Capture', 'Shortcuts', 'Updates & Help']);
  assert.ok(navigation.children.every(n => n.tag === 'button' && n.attributes['aria-controls'] === 'settings-panel'));
  assert.equal(current(), 'General');
  assert.deepEqual(rows(), ['Language', 'Theme', 'Start with Windows', 'Show the volume on screen', 'Place on screen']);
  assert.equal(T.requests.length, 0);
  $('settings').scrollTop = 18;
  await button('Capture').onclick();
  assert.equal(current(), 'Capture');
  assert.equal(localStorage.settingsSection, 'capture');
  assert.equal($('settings').scrollTop, 0);
  assert.ok(rows().includes('Clip length and quality'));
  assert.ok(rows().includes('Recording process'));
  assert.ok(!rows().includes('Theme'));
  $('settings').scrollTop = 240;
  refresh();
  assert.equal($('settings').scrollTop, 240);
  assert.equal(nav(), navigation);
  await button('General').onclick();
  assert.equal($('settings').scrollTop, 18);
  await button('Capture').onclick();
  assert.equal($('settings').scrollTop, 240);
  assert.equal(nav(), navigation);
});

test('device and screen failures stay local; updates and General remain available', async () => {
  const settings = await page();
  T.requestErrors.outputs = Error('Output enumeration failed');
  await settings.show('audio');
  assert.equal(current(), 'Audio');
  assert.ok(rows().includes('Output devices'));
  assert.ok(walk(panel()).some(n => n.textContent === 'Output enumeration failed'));
  assert.ok(rows().includes('Microphones'));
  assert.ok(toggle('Use Microphone'));
  assert.ok(rows().includes('Sound through RustySteel'));
  assert.ok(!rows().includes('New versions'));
  T.screens = Error('Screen enumeration failed');
  await settings.show('capture');
  assert.ok(walk(panel()).some(n => n.textContent === 'Screen enumeration failed'));
  assert.ok(rows().includes('Record games'));
  assert.ok(rows().includes('Clip folder'));
  await settings.show('updates');
  assert.equal(current(), 'Updates & Help');
  assert.ok(rows().includes('New versions'));
  assert.ok(rows().includes('RustySteel 0.13.5'));
  assert.ok(rows().includes('Developed by'));
  assert.ok(walk(panel()).some(n => n.textContent === 'Finn (@finnwasabi). Thanks to everyone who contributes.'));
  const refetch = walk(panel()).find(n => n.ariaLabel === 'Check for a newer version');
  assert.ok(find('Install'));
  assert.ok(refetch);
  await refetch.onclick();
  assert.equal(T.requests.at(-1).type, 'check_update');
  assert.ok(!T.requests.some(r => r.type === 'install_update'));
  await settings.show('general');
  assert.ok(rows().includes('Theme'));
  assert.ok(!rows().includes('Output devices'));
});

test('recording, audio, shortcut, and storage controls retain their actions', async () => {
  const settings = await page('capture');
  await settings.show();
  assert.equal(current(), 'Capture');
  const labels = ['Enable recording', 'Record games', 'Record the desktop', 'Recorded programs', 'Screen for the desktop', 'Show the mouse pointer',
    'Video format', 'Record the microphone', 'Record the Media and Aux channels', 'Chat programs', 'Tell me when a clip is saved', 'Loudness of that sound',
    'Show new clips after a game', 'Show clips from SteelSeries Moments', 'Folder of SteelSeries Moments', 'Clip folder', 'Recording process'];
  assert.ok(labels.every(l => rows().includes(l)));
  assert.ok(find('Choose programs'));
  await toggle('Record the desktop').edit(true);
  assert.equal(state.config.capture.desktop, true);
  await choice('Screen for the desktop').edit('side');
  assert.equal(state.config.capture.screen, 'side');
  assert.equal(choice('Microphone input for clips').options.some(([id,label]) => id === 'device:virtual' && label === 'Virtual microphone'), true);
  await choice('Microphone input for clips').edit('device:virtual');
  assert.equal(state.config.capture.microphone_device, 'virtual');
  assert.equal(state.config.capture.microphone, true);
  await choice('Microphone input for clips').edit('none');
  assert.equal(state.config.capture.microphone, false);
  assert.equal(state.config.capture.microphone_device, 'virtual');

  await choice('Video format').edit('hevc');
  assert.equal(state.config.capture.codec, 'hevc');
  assert.equal(state.config.capture.bitrate_kbps, 15000);
  await toggle('Enable recording').edit(false);
  assert.ok(T.requests.some(r => r.type === 'set_recording_enabled' && r.enabled === false));
  await find('Restart recording').onclick();
  assert.ok(T.requests.some(r => r.type === 'restart_capture'));
  const folder = walk(panel()).find(n => n.ariaLabel === 'Clip folder');
  folder.value = 'D:/Clips';
  await folder.onchange();
  assert.equal(state.config.capture.clip_dir, 'D:/Clips');
  assert.deepEqual(T.commands.at(-1), ['check_folder', { folder: 'D:/Clips', create: true }]);

  await settings.show('audio');
  assert.ok(find('Open installed apps'));
  assert.ok(find('Make own channels'));
  assert.ok(find('Import from GG'));
  await toggle('Use the next device when one is unplugged').edit(false);
  assert.equal(state.config.sound.fallback, false);
  state.status.source.gg = false;
  state.status.source.channels = false;
  refresh();
  assert.ok(find('Restore Sonar'));
  await settings.show('shortcuts');
  assert.deepEqual(rows(), ['Master up', 'Master down', 'Mute master', 'Next output device', 'Previous output device',
    'Key that saves a clip', 'Key for recording on or off', 'Key for automatic desktop capture on or off', 'Key to mute/unmute the microphone in clips']);
  const save = T.hotkeys.findLast(h => h.label === 'Key that saves a clip');
  await save.edit(state.config, 'F9');
  assert.equal(state.config.capture.save_hotkey, 'F9');
});

test('section navigation retains the selected page and does not redraw during an active edit', async () => {
  const settings = await page('capture');
  await settings.show();
  assert.equal(current(), 'Capture');
  const first = panel().children;
  T.editing = true;
  state.config.capture.clip_seconds = 120;
  refresh();
  assert.equal(panel().children, first);
  let blurred = false;
  document.activeElement = { blur() { blurred = true; T.editing = false; } };
  await button('Shortcuts').onclick();
  assert.equal(blurred, true);
  assert.equal(current(), 'Shortcuts');
  await settings.show();
  assert.equal(current(), 'Shortcuts');
  assert.equal(localStorage.settingsSection, 'shortcuts');
  await settings.show('capture');
  assert.notEqual(panel().children, first);
  const routes = [];
  addEventListener('go', e => routes.push(e.detail));
  find('Edit in Clips').onclick();
  assert.deepEqual(routes, [{ page: 'moments', section: 'quality' }]);
});


test('a delayed obsolete device response never replaces the new list or blocks another section', async () => {
  const settings = await page();
  let old;
  T.responses.outputs = new Promise(resolve => { old = resolve; });
  const pending = settings.show('audio');
  await settings.show('updates');
  assert.equal(current(), 'Updates & Help');
  assert.ok(find('Install'));
  T.responses.outputs = { heads: ['standard'], outputs: [['new', 'New speakers']] };
  await settings.show('audio');
  assert.ok(toggle('Use New speakers'));
  old({ heads: ['standard'], outputs: [['old', 'Old speakers']] });
  await pending;
  assert.equal(current(), 'Audio');
  assert.ok(!T.toggles.some(t => t.label === 'Use Old speakers'));
});


test('Vietnamese first-run Welcome preselects the detected language and saves it before the guide', async () => {
  const { chooseLanguage } = await import('../web/i18n.js');
  const { readFile } = await import('node:fs/promises');
  const catalog = JSON.parse(await readFile(new URL('../web/locales.json', import.meta.url), 'utf8'));
  chooseLanguage(catalog, 'vi');
  const settings = await page();
  state.config.general.welcomed = false;
  state.config.general.language = '';
  state.status.source = { channels: true, presets: false };
  let steps = 0;
  try {
    T.dialogHandler = (_, children) => {
      steps++;
      assert.equal(children[0].textContent, 'Chào mừng bạn đến với RustySteel');
      if (steps === 1) {
        const lang = T.segments.findLast(s => s.label === 'Ngôn ngữ');
        assert.deepEqual(lang.options, [['en', 'English'], ['vi', 'Tiếng Việt'], ['tr', 'Türkçe']]);
        assert.equal(lang.value, 'vi');
        T.buttons.findLast(b => b.textContent === 'Tiếp tục').onclick();
      } else {
        assert.equal(state.config.general.language, 'vi');
        T.buttons.findLast(b => b.textContent === 'Bắt đầu').onclick();
      }
    };
    await settings.welcome();
    assert.equal(steps, 2);
    assert.equal(state.config.general.language, 'vi');
    assert.equal(state.config.general.welcomed, true);
    await settings.show();
    assert.ok(T.nodes.some(n => n.textContent === 'Ngôn ngữ'));
    await settings.show('capture');
    assert.ok(T.toggles.some(t => t.label === 'Ghi hình game'));
    assert.ok(T.toggles.some(t => t.label === 'Ghi màn hình'));
    await settings.show('audio');
    assert.ok(T.nodes.some(n => n.textContent === 'Thiết bị phát'));
    await settings.show('updates');
    assert.ok(rows().includes('Phát triển bởi'));
    assert.ok(walk(panel()).some(n => n.textContent === 'Finn (@finnwasabi). Cảm ơn mọi người đã đóng góp cho dự án.'));
    assert.ok(T.buttons.some(b => b.ariaLabel === 'Kiểm tra bản cập nhật mới hơn'));
    const before = structuredClone(state.config);
    let reloaded = 0;
    globalThis.location = { reload: () => { assert.equal(state.config.general.language, 'en'); reloaded++; } };
    await settings.show('general');
    await T.choices.findLast(c => c.label === 'Ngôn ngữ').edit('en');
    assert.equal(reloaded, 1);
    assert.deepEqual(state.config, { ...before, general: { ...before.general, language: 'en' } });
  } finally {
    chooseLanguage(catalog, 'en');
    delete globalThis.location;
    T.dialogHandler = null;
  }
});

/// What each row of a device list says, without its controls: the number if it has one, the name, the role and the state
const ranks = at => walk(panel()).filter(n => n.className === 'priority')[at];
const said = at => walk(ranks(at)).filter(n => n.tag === 'li').map(li => li.children.slice(0, 2).flatMap(walk).map(n => n.textContent).filter(t => typeof t === 'string' && t));
const note = at => ranks(at).children.find(n => n?.tag === 'p')?.textContent;
const press = name => walk(panel()).find(n => n.tag === 'button' && n.ariaLabel === name);

test('only ranked and allowed devices have a number, and moves keep excluded and unplugged places', async () => {
  const settings = await page();
  const sound = state.config.sound;
  Object.assign(sound, { outputs: ['off', 'head', 'away', 'speaker', 'old'], excluded: ['off'] });
  T.responses.outputs = { heads: ['standard'], outputs: [['speaker', 'Speakers'], ['off', 'Monitor'], ['extra', 'Dock'], ['head', 'Headset']] };
  state.status.sound = { output: 'speaker', outputs: [], mic: { input: null } };
  await settings.show('audio');
  assert.deepEqual(said(0), [
    ['1', 'Headset', 'Preferred'], ['2', 'Unavailable device', 'Backup', 'Not connected'], ['3', 'Speakers', 'Backup', 'In use'],
    ['Dock', 'Automatic'], ['Monitor', 'Not used'],
  ]);
  assert.equal(note(0), undefined);
  // No app records, so nothing says that the microphone is in use.
  assert.deepEqual(said(1), [['1', 'Microphone', 'Preferred']]);
  assert.equal(press('Move up Headset').ariaDisabled, 'true');
  assert.equal(press('Move up Headset').onclick, undefined);
  assert.equal(press('Move down Speakers').ariaDisabled, 'true');
  assert.equal(press('Move up Monitor'), undefined);
  await press('Move up Speakers').onclick();
  assert.deepEqual(sound.outputs, ['off', 'head', 'speaker', 'away', 'old']);
  await press('Move up Speakers').onclick();
  assert.deepEqual(sound.outputs, ['off', 'speaker', 'head', 'away', 'old']);
  await press('Add as backup Dock').onclick();
  assert.deepEqual(sound.outputs, ['off', 'speaker', 'head', 'extra', 'away', 'old']);
  assert.deepEqual(said(0).map(r => r[0]), ['1', '2', '3', 'Monitor']);
  assert.deepEqual(sound.excluded, ['off']);
  await toggle('Use Monitor').edit(true);
  assert.deepEqual(said(0)[0], ['1', 'Monitor', 'Preferred']);
  await toggle('Use Monitor').edit(false);
  assert.deepEqual(sound.outputs, ['off', 'speaker', 'head', 'extra', 'away', 'old']);
  // The mark follows the status and never the order.
  Object.assign(state.status.sound, { output: 'extra', mic: { input: 'mic' } });
  refresh();
  assert.deepEqual(said(0).filter(r => r.includes('In use')).map(r => r[1]), ['Dock']);
  assert.deepEqual(said(1), [['1', 'Microphone', 'Preferred', 'In use']]);
});

test('an unplugged preferred device says what happens with and without the next one, and never shows its id', async () => {
  const settings = await page();
  Object.assign(state.config.sound, { outputs: ['gone-id', 'speaker'], inputs: ['gone-mic-id'] });
  await settings.show('audio');
  const next = 'Not connected. RustySteel uses the next available device until it returns.', wait = 'Not connected. RustySteel waits until it returns.';
  assert.deepEqual(said(0), [['1', 'Unavailable device', 'Preferred', next], ['2', 'Speakers', 'Backup']]);
  assert.deepEqual(said(1), [['1', 'Unavailable microphone', 'Preferred', next], ['Microphone', 'Automatic']]);
  assert.ok(!walk(panel()).some(n => /gone-/.test(`${n.textContent} ${n.ariaLabel} ${n.title}`)));
  await toggle('Use the next device when one is unplugged').edit(false);
  assert.deepEqual([said(0)[0][3], said(1)[0][3]], [wait, wait]);
  assert.ok(walk(panel()).some(n => n.textContent === 'RustySteel waits for number 1 in each list instead of using another device. A list without a priority still picks automatically.'));
  // Plugged in after the lists were read: it has no name yet, but it is not missing.
  state.status.sound = { output: 'gone-id', mic: {} };
  refresh();
  assert.deepEqual(said(0)[0], ['1', 'Device not in list yet', 'Preferred', 'In use']);
  await press('Set as preferred Microphone').onclick();
  assert.deepEqual(state.config.sound.inputs, ['mic', 'gone-mic-id']);
});

test('without a usable priority the lists say so and number nothing', async () => {
  const settings = await page();
  const sound = state.config.sound;
  Object.assign(sound, { outputs: [], inputs: ['mic'], excluded_inputs: ['mic'], fallback: false });
  T.responses.outputs = { heads: ['standard'], outputs: [['speaker', 'Speakers'], ['head', 'Headset']] };
  await settings.show('audio');
  assert.deepEqual(said(0), [['Speakers', 'Automatic'], ['Headset', 'Automatic']]);
  assert.match(note(0), /^No priority set\./);
  assert.equal(press('Add as backup Headset'), undefined);
  assert.deepEqual(said(1), [['Microphone', 'Not used']]);
  assert.match(note(1), /^Every connected device is switched off here/);
  await press('Set as preferred Headset').onclick();
  assert.deepEqual(sound.outputs, ['head']);
  assert.deepEqual(said(0), [['1', 'Headset', 'Preferred'], ['Speakers', 'Automatic']]);
  assert.equal(note(0), undefined);
  Object.assign(sound, { inputs: [], excluded_inputs: [] });
  T.responses.inputs = { inputs: [] };
  await settings.show('audio');
  assert.equal(note(1), 'No connected device found.');
  assert.deepEqual(said(1), []);
});

test('all verified routed outputs can be marked in use, without inventing a route from a preference', async () => {
  const settings = await page();
  Object.assign(state.config.sound, { outputs: ['head', 'speaker'] });
  T.responses.outputs = { heads: ['standard'], outputs: [['head', 'Headset'], ['speaker', 'Speakers'], ['dock', 'Dock']] };
  state.status.sound = { output: 'head', outputs: [[1, 'head'], [3, 'speaker']], mic: { input: null } };
  await settings.show('audio');
  assert.deepEqual(said(0).filter(r => r.includes('In use')).map(r => r[1]), ['Headset', 'Speakers']);
  assert.deepEqual(said(1), [['1', 'Microphone', 'Preferred']]);
  const calls = T.requests.length;
  state.status.sound = { output: 'speaker', outputs: [[3, 'speaker'], [4, 'dock']], mic: { input: 'mic' } };
  refresh();
  assert.deepEqual(said(0).filter(r => r.includes('In use')), [['2', 'Speakers', 'Backup', 'In use'], ['Dock', 'Automatic', 'In use']]);
  assert.deepEqual(said(1), [['1', 'Microphone', 'Preferred', 'In use']]);
  // An actual live route may appear before the device list is refreshed. It must not disappear or expose its raw id.
  state.status.sound = { output: 'unknown-output-id', outputs: [[1, 'unknown-output-id'], [3, 'dock']], mic: { input: 'unknown-input-id' } };
  refresh();
  assert.deepEqual(said(0).filter(r => r.includes('In use')), [['Dock', 'Automatic', 'In use'], ['Device not in list yet', 'In use']]);
  assert.deepEqual(said(1).filter(r => r.includes('In use')), [['Device not in list yet', 'In use']]);
  assert.ok(!walk(panel()).some(n => /unknown-(output|input)-id/.test(`${n.textContent} ${n.ariaLabel} ${n.title}`)));
  const unknownRows = walk(panel()).filter(n => n.tag === 'li' && walk(n).some(t => t.textContent === 'Device not in list yet'));
  assert.equal(unknownRows.length, 2);
  assert.ok(unknownRows.every(n => !walk(n).some(t => t.tag === 'button' || t.tag === 'input')));
  state.status.sound = null;
  refresh();
  assert.ok(!said(0).some(r => r.includes('In use')));
  assert.ok(!said(1).some(r => r.includes('In use')));
  assert.equal(T.requests.length, calls, 'status-only change never refetches devices');
});
test('the device lists speak Vietnamese', async () => {
  const { chooseLanguage } = await import('../web/i18n.js');
  const { readFile } = await import('node:fs/promises');
  const catalog = JSON.parse(await readFile(new URL('../web/locales.json', import.meta.url), 'utf8'));
  chooseLanguage(catalog, 'vi');
  try {
    const settings = await page();
    Object.assign(state.config.sound, { outputs: ['speaker', 'head'], excluded: ['off'], inputs: [] });
    T.responses.outputs = { heads: ['standard'], outputs: [['speaker', 'Loa'], ['head', 'Tai nghe'], ['extra', 'Dock'], ['off', 'Màn hình']] };
    state.status.sound = { output: 'speaker', mic: {} };
    await settings.show('audio');
    assert.deepEqual(said(0), [['1', 'Loa', 'Ưu tiên', 'Đang dùng'], ['2', 'Tai nghe', 'Dự phòng'], ['Dock', 'Tự động'], ['Màn hình', 'Không sử dụng']]);
    assert.ok(press('Chuyển lên Tai nghe') && press('Đặt làm ưu tiên Dock') && press('Thêm làm dự phòng Dock'));
    assert.match(note(1), /^Chưa đặt ưu tiên\./);
  } finally { chooseLanguage(catalog, 'en'); }
});

test('clip-folder validation is tracked before its settings save starts', async () => {
  const settings = await page();
  await settings.show('capture');
  const folder = T.nodes.find(n => n.tag === 'input' && n.ariaLabel === 'Clip folder');
  let validate;
  T.folderCheck = () => new Promise(done => { validate = done; });
  folder.value = 'D:/Clips';
  const pending = folder.onchange();
  assert.deepEqual(T.durables, [pending]);
  assert.equal(state.config.capture.clip_dir, '');
  validate();
  await pending;
  assert.equal(state.config.capture.clip_dir, 'D:/Clips');
});

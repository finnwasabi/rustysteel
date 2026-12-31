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
        assert.deepEqual(lang.options, [['en', 'English'], ['vi', 'Tiếng Việt']]);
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

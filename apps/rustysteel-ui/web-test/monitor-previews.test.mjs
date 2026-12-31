import test from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';
if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { decodeMonitorPreviews } = await import('../web/monitor-previews.js');

const MAX_PREVIEW_BYTES = 240 * 240 * 4 + 54;

// Synthetic 32bpp bottom-up BMP filled with a single byte value.
function makeBmp(width, height, fill) {
  const pixelBytes = width * height * 4;
  const bytes = new Uint8Array(54 + pixelBytes);
  const view = new DataView(bytes.buffer);
  bytes[0] = 0x42;
  bytes[1] = 0x4d;
  view.setUint32(2, bytes.length, true);
  view.setUint32(10, 54, true);
  view.setUint32(14, 40, true);
  view.setInt32(18, width, true);
  view.setInt32(22, height, true);
  view.setUint16(26, 1, true);
  view.setUint16(28, 32, true);
  view.setUint32(34, pixelBytes, true);
  bytes.fill(fill, 54);
  return bytes;
}

function encodePreviews(items) {
  const total = items.reduce((sum, item) => sum + 4 + (item ? item.length : 0), 0);
  const bytes = new Uint8Array(total);
  const view = new DataView(bytes.buffer);
  let offset = 0;
  for (const item of items) {
    view.setUint32(offset, item ? item.length : 0, true);
    offset += 4;
    if (item) {
      bytes.set(item, offset);
      offset += item.length;
    }
  }
  return bytes;
}

function assertPreviews(actual, expected) {
  assert.ok(Array.isArray(actual));
  assert.equal(actual.length, expected.length);
  expected.forEach((item, index) => {
    if (item === null) {
      assert.equal(actual[index], null);
      return;
    }
    assert.ok(actual[index] instanceof Uint8Array);
    assert.deepEqual(Array.from(actual[index]), Array.from(item));
  });
}

test('decodeMonitorPreviews decodes an ArrayBuffer', () => {
  const bmp = makeBmp(1, 1, 0x11);
  assertPreviews(decodeMonitorPreviews(encodePreviews([bmp]).buffer, 1), [bmp]);
});

test('decodeMonitorPreviews decodes a Uint8Array', () => {
  const bmp = makeBmp(1, 1, 0x22);
  assertPreviews(decodeMonitorPreviews(encodePreviews([bmp]), 1), [bmp]);
});

test('decodeMonitorPreviews respects subarray bounds and leaves input untouched', () => {
  const items = [makeBmp(1, 1, 0x33), null, makeBmp(2, 1, 0x44)];
  const encoded = encodePreviews(items);
  const backing = new Uint8Array(encoded.length + 12).fill(0xff);
  backing.set(encoded, 7);
  const before = backing.slice();
  const raw = backing.subarray(7, 7 + encoded.length);
  assert.equal(raw.byteOffset, 7);

  assertPreviews(decodeMonitorPreviews(raw, 3), items);
  assert.deepEqual(backing, before);
});

test('decodeMonitorPreviews does not read past a truncated subarray', () => {
  const encoded = encodePreviews([makeBmp(1, 1, 0x55)]);
  // The missing byte exists in the backing buffer but is outside the view.
  assert.throws(() => decodeMonitorPreviews(encoded.subarray(0, encoded.length - 1), 1));
});

test('decodeMonitorPreviews maps a zero-length record to null', () => {
  assertPreviews(decodeMonitorPreviews(encodePreviews([null]), 1), [null]);
});

test('decodeMonitorPreviews preserves the order of multiple entries', () => {
  const items = [null, makeBmp(1, 1, 0x01), makeBmp(2, 2, 0x02), null, makeBmp(1, 3, 0x03), null];
  assertPreviews(decodeMonitorPreviews(encodePreviews(items), items.length), items);
});

test('decodeMonitorPreviews accepts 16 monitors', () => {
  const items = Array.from({ length: 16 }, (_, index) => makeBmp(1, 1, index));
  assertPreviews(decodeMonitorPreviews(encodePreviews(items), 16), items);
});

test('decodeMonitorPreviews rejects invalid counts', () => {
  const oneRecord = encodePreviews([null]);
  for (const count of [-1, 1.5, NaN, Infinity, -Infinity]) {
    assert.throws(() => decodeMonitorPreviews(oneRecord, count), undefined, `count ${count}`);
  }
  const seventeenRecords = encodePreviews(Array(17).fill(null));
  assert.throws(() => decodeMonitorPreviews(seventeenRecords, 17));
});

test('decodeMonitorPreviews rejects input with missing records', () => {
  const encoded = encodePreviews([makeBmp(1, 1, 0x66)]);
  assert.throws(() => decodeMonitorPreviews(new Uint8Array(0), 1));
  assert.throws(() => decodeMonitorPreviews(new ArrayBuffer(0), 1));
  assert.throws(() => decodeMonitorPreviews(encoded, 2));
});

test('decodeMonitorPreviews rejects truncation at every byte', () => {
  const encoded = encodePreviews([makeBmp(1, 1, 0x77), makeBmp(1, 1, 0x88)]);
  for (let length = 0; length < encoded.length; length += 1) {
    const truncated = encoded.slice(0, length);
    assert.throws(() => decodeMonitorPreviews(truncated, 2), undefined, `Uint8Array length ${length}`);
    assert.throws(() => decodeMonitorPreviews(truncated.buffer, 2), undefined, `ArrayBuffer length ${length}`);
  }
});

test('decodeMonitorPreviews rejects absurd record lengths', () => {
  for (const length of [0x7fffffff, 0x80000000, 0xffffffff]) {
    const encoded = encodePreviews([makeBmp(1, 1, 0x99)]);
    new DataView(encoded.buffer).setUint32(0, length, true);
    assert.throws(() => decodeMonitorPreviews(encoded, 1), undefined, `length ${length}`);
  }
});

test('decodeMonitorPreviews enforces the payload limit exactly', () => {
  const largest = makeBmp(240, 240, 0xaa);
  assert.equal(largest.length, MAX_PREVIEW_BYTES);
  assertPreviews(decodeMonitorPreviews(encodePreviews([largest]), 1), [largest]);

  // The payload is fully present, so only the size limit can reject it.
  const oversized = new Uint8Array(MAX_PREVIEW_BYTES + 1);
  oversized.set(largest);
  new DataView(oversized.buffer).setUint32(2, oversized.length, true);
  assert.throws(() => decodeMonitorPreviews(encodePreviews([oversized]), 1));
});

test('decodeMonitorPreviews rejects trailing data', () => {
  const encoded = encodePreviews([makeBmp(1, 1, 0xbb)]);
  const trailing = new Uint8Array(encoded.length + 1);
  trailing.set(encoded);
  assert.throws(() => decodeMonitorPreviews(trailing, 1));
  assert.throws(() => decodeMonitorPreviews(trailing.buffer, 1));
  assert.throws(() => decodeMonitorPreviews(encodePreviews([null, null]), 1));
});

test('decodeMonitorPreviews rejects oversized BMP dimensions even with a small compressed-looking payload', () => {
  const bmp = makeBmp(1, 1, 0xff), view = new DataView(bmp.buffer);
  view.setInt32(18, 10000000, true);
  assert.throws(() => decodeMonitorPreviews(encodePreviews([bmp]), 1));
});

const { monitorPreview } = await import('../web/monitor-previews.js');
const { T, restart, state } = await import('./host.mjs');
const screens = [['DISPLAY1', 1920, 1080, true], ['DISPLAY2', 1080, 1920, false]];
function mounted(enabled = true, selected = '', phase = undefined) {
  restart(); state.config.capture = { enabled, screen: selected }; state.status.manual_desktop_capture = false;
  if (phase) state.status.screen_recording = { phase, generation: 1 };
  const wrapper = monitorPreview(screens, selected, () => {});
  const btn = wrapper.children[0];
  let open = true, onToggle;
  btn.closest = () => ({ matches: () => open, addEventListener: (_, listener) => onToggle = listener });
  return { btn, cards: wrapper.children[3], close: () => { open = false; onToggle?.({newState:'closed'}); } };
}
test('preview never queries on creation or while master is paused', async () => {
  const { btn } = mounted(false);
  assert.equal(btn.disabled, true);
  await btn.onclick();
  assert.deepEqual(T.commands, []);
});
test('explicit preview fetches once, creates transient URL and chooses exact screen through confirmation', async () => {
  const { btn, cards, close } = mounted(true);
  assert.deepEqual(T.commands, []);
  T.previewResult = () => encodePreviews([makeBmp(1,1,0), null]);
  await btn.onclick();
  assert.equal(T.commands.filter(([name]) => name === 'monitor_previews').length, 1);
  assert.deepEqual(T.commands[0][1].ids, ['DISPLAY1','DISPLAY2']);
  assert.equal(cards.hidden, false);
  assert.equal(cards.children[0].ariaPressed,'true');
  assert.equal(cards.children[1].ariaPressed,'false');
  await cards.children[0].onclick();
  assert.equal(T.questions.length, 0);
  T.confirm = false;
  await cards.children[1].onclick();
  assert.equal(state.config.capture.screen, '');
  assert.equal(T.questions.length, 1);
  close();
  assert.equal(cards.hidden,true);
});
test('hide or close cancels a pending batch and drops late images', async () => {
  const { btn, cards, close } = mounted(true);
  let finish;
  T.previewResult = () => new Promise(resolve => finish=resolve);
  const task = btn.onclick();
  close();
  assert.equal(T.commands[1][0], 'cancel_monitor_previews');
  assert.equal(T.commands[1][1].token, T.commands[0][1].token);
  finish(encodePreviews([makeBmp(1,1,0), null]));
  await task;
  assert.equal(cards.hidden, true);
  assert.equal(T.nodes.filter(n => n.tag === 'img').length, 0);
});

test('native away/minimize clears existing thumbnails and revokes the object URL while the popover stays open', async () => {
  const {btn,cards,close} = mounted(true);
  const revoked = [], revoke = URL.revokeObjectURL;
  URL.revokeObjectURL = url => { revoked.push(url); revoke(url); };
  try {
    T.previewResult = () => encodePreviews([makeBmp(1,1,0),null]);
    await btn.onclick();
    assert.equal(cards.hidden,false);
    dispatchEvent(new CustomEvent('away',{detail:true}));
    assert.equal(cards.hidden,true);
    assert.equal(btn.textContent,'Preview screens');
    assert.equal(revoked.length,1);
    dispatchEvent(new CustomEvent('away',{detail:false}));
    assert.equal(T.commands.filter(([name]) => name === 'monitor_previews').length,1);
    close();
    assert.equal(revoked.length,1);
  } finally { URL.revokeObjectURL = revoke; }
});
test('document hidden cancels the batch and ignores the late reply even if the popover remains open', async () => {
  const {btn,cards} = mounted(true);
  const events = new EventTarget(), previous = document.addEventListener;
  let finish;
  document.addEventListener = (...args) => events.addEventListener(...args);
  try {
    T.previewResult = () => new Promise(resolve => finish=resolve);
    const task = btn.onclick();
    document.hidden = true;
    events.dispatchEvent(new Event('visibilitychange'));
    assert.equal(T.commands[1][0],'cancel_monitor_previews');
    finish(encodePreviews([makeBmp(1,1,0),null]));
    await task;
    assert.equal(cards.hidden,true);
    assert.equal(T.nodes.filter(n => n.tag === 'img').length,0);
  } finally { document.hidden=false; document.addEventListener=previous; }
});

test('full recording enables previews only while actually recording, not while saving', async () => {
  for (const [enabled, phase, permitted] of [
    [false,'starting',false], [false,'recording',true], [false,'saving',false],
    [true,'starting',true], [true,'recording',true], [true,'saving',false],
  ]) {
    const {btn, cards, close} = mounted(enabled, '', phase);
    assert.equal(btn.disabled, !permitted);
    T.previewResult = () => encodePreviews([makeBmp(1,1,0), null]);
    await btn.onclick();
    assert.equal(T.commands.filter(([name]) => name === 'monitor_previews').length, Number(permitted));
    assert.equal(cards.hidden, !permitted);
    close();
  }
});
test('a late preview is discarded when full recording reaches saving', async () => {
  const {btn, cards, close} = mounted(false, '', 'recording');
  let finish;
  T.previewResult = () => new Promise(resolve => finish=resolve);
  const task = btn.onclick();
  state.status.screen_recording.phase = 'saving';
  finish(encodePreviews([makeBmp(1,1,0), null]));
  await task;
  assert.equal(cards.hidden, true);
  assert.equal(T.nodes.filter(n => n.tag === 'img').length, 0);
  close();
});

test('losing window focus clears thumbnails without requesting new ones', async () => {
  for (const event of ['blur', 'monitor-preview-clear']) {
    const {btn,cards,close} = mounted(true);
    T.previewResult = () => encodePreviews([makeBmp(1,1,0),null]);
    await btn.onclick();
    assert.equal(cards.hidden,false);
    dispatchEvent(new Event(event));
    assert.equal(cards.hidden,true);
    assert.equal(btn.textContent,'Preview screens');
    dispatchEvent(new Event('focus'));
    assert.equal(T.commands.filter(([name])=>name==='monitor_previews').length,1);
    close();
  }
});

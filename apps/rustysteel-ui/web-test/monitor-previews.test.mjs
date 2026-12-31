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


const { monitorPreview, selectedMonitor } = await import('../web/monitor-previews.js');
const { T, restart, state } = await import('./host.mjs');
const screens = [['DISPLAY1', 1920, 1080, true], ['DISPLAY2', 1080, 1920, false]];
const tick = () => new Promise(resolve => setImmediate(resolve));
function prepare(enabled = true, phase) {
  restart();
  state.config.capture = { enabled, screen: '' };
  state.status.manual_desktop_capture = false;
  if (phase) state.status.screen_recording = { phase, generation: 1 };
  T.previewResult = () => encodePreviews([makeBmp(1, 1, 0)]);
}
function mounted(selected = '') {
  let open = true;
  const owner = new EventTarget();
  owner.matches = () => open;
  const wrapper = monitorPreview(screens, selected, owner);
  return { wrapper, close: () => { open = false; const e = new Event('beforetoggle'); e.newState = 'closed'; owner.dispatchEvent(e); } };
}
const calls = () => T.commands.filter(([name]) => name === 'monitor_previews');

test('selected monitor resolves exact ID or primary and never falls back for missing devices', () => {
  assert.equal(selectedMonitor(screens, '')[0], 'DISPLAY1');
  assert.equal(selectedMonitor(screens, 'DISPLAY2')[0], 'DISPLAY2');
  assert.equal(selectedMonitor(screens, 'disconnected'), undefined);
});
test('on open exactly one selected monitor is requested and never polled', async () => {
  prepare();
  const {wrapper,close} = mounted('DISPLAY2');
  await tick();
  assert.deepEqual(calls().map(([, args]) => args.ids), [['DISPLAY2']]);
  assert.equal(wrapper.hidden, false);
  assert.equal(T.nodes.filter(n => n.tag === 'img').length, 1);
  await tick();
  assert.equal(calls().length, 1);
  close();
});
test('Windows main screen uses precisely its concrete ID', async () => {
  prepare();
  const {close} = mounted('');
  await tick();
  assert.deepEqual(calls().map(([, args]) => args.ids), [['DISPLAY1']]);
  close();
});
test('paused, disconnected, and all active video phases request no preview', async () => {
  for (const [enabled, selected, phase] of [[false,'',undefined],[true,'missing',undefined],[true,'','starting'],[true,'','recording'],[true,'','saving']]) {
    prepare(enabled, phase);
    const {wrapper, close} = mounted(selected);
    await tick();
    assert.equal(wrapper.hidden, true);
    assert.equal(calls().length, 0);
    close();
  }
});
test('close before request starts prevents capture entirely', async () => {
  prepare();
  const {close} = mounted();
  close();
  await tick();
  assert.equal(calls().length, 0);
});
test('close cancels exact token, then stale A drops and queued B loads', async () => {
  prepare();
  let finish;
  T.previewResult = args => args.ids[0] === 'DISPLAY1' ? new Promise(resolve => finish=resolve) : encodePreviews([makeBmp(1,1,0)]);
  const a = mounted();
  await tick();
  a.close();
  assert.equal(T.commands[1][0], 'cancel_monitor_previews');
  assert.equal(T.commands[1][1].token, T.commands[0][1].token);
  const b = mounted('DISPLAY2');
  await tick();
  assert.equal(calls().length, 1);
  finish(encodePreviews([makeBmp(1,1,0)]));
  await tick();
  assert.deepEqual(calls().map(([,args]) => args.ids), [['DISPLAY1'],['DISPLAY2']]);
  assert.equal(a.wrapper.hidden, true);
  assert.equal(b.wrapper.hidden, false);
  assert.equal(T.nodes.filter(n => n.tag === 'img').length, 1);
  b.close();
});
test('away, blur and native clear revoke the URL exactly once without loading again', async () => {
  for (const event of ['away','blur','monitor-preview-clear']) {
    prepare();
    const {wrapper,close}=mounted();
    const revoked=[], revoke=URL.revokeObjectURL;
    URL.revokeObjectURL=url=>{revoked.push(url); revoke(url);};
    try {
      await tick();
      assert.equal(wrapper.hidden,false);
      dispatchEvent(event==='away' ? new CustomEvent('away',{detail:true}) : new Event(event));
      assert.equal(wrapper.hidden,true);
      assert.equal(revoked.length,1);
      close();
      dispatchEvent(new Event('focus'));
      await tick();
      assert.equal(revoked.length,1);
      assert.equal(calls().length,1);
    } finally { URL.revokeObjectURL=revoke; }
  }
});
test('recording starts during preview: late still never appears', async () => {
  prepare();
  let finish;
  T.previewResult=()=>new Promise(resolve=>finish=resolve);
  const {wrapper,close}=mounted();
  await tick();
  state.status.screen_recording={phase:'recording',generation:1};
  finish(encodePreviews([makeBmp(1,1,0)]));
  await tick();
  assert.equal(wrapper.hidden,true);
  assert.equal(T.nodes.filter(n=>n.tag==='img').length,0);
  close();
});
test('unavailable preview keeps screen selection usable and queue recovers', async () => {
  prepare();
  T.previewResult=()=>encodePreviews([null]);
  const a=mounted();
  await tick();
  assert.equal(a.wrapper.children[1].textContent, 'Preview unavailable');
  a.close();
  T.previewResult=()=>encodePreviews([makeBmp(1,1,0)]);
  const b=mounted('DISPLAY2');
  await tick();
  assert.equal(T.nodes.filter(n=>n.tag==='img').length,1);
  b.close();
});

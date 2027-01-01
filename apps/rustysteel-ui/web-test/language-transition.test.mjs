// Deterministic outgoing cover teardown, independent of the real Chrome QA.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import module from 'node:module';
import * as hooks from './hooks.mjs';
if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const { reloadLanguage } = await import('../web/language-transition.js');

async function withPage(run) {
  const previous = Object.fromEntries(['window','document','location','sessionStorage','localStorage','setTimeout','clearTimeout'].map(key => [key, globalThis[key]]));
  const root = { dataset: {}, lang:'en' }, controls = [{ inert: false }, { inert: true }, { inert: false }];
  const stored = new Map(), callbacks = new Map();
  let clock = 0, focus = 0, reloads = 0;
  const select = { focus: () => { focus++; } }, veil = {};
  const document = { documentElement: root, hidden: true,
    getElementById: id => id === 'language-curtain' ? veil : select,
    querySelectorAll: () => controls,
  };
  const target = {
    document, window: { document }, localStorage: { page: 'settings' },
    sessionStorage: { setItem: (k,v) => stored.set(k,v), getItem: k => stored.get(k), removeItem: k => stored.delete(k) },
    location: { reload: () => { reloads++; } },
    setTimeout: (callback, ms) => { callbacks.set(++clock, { callback, ms }); return clock; },
    clearTimeout: id => callbacks.delete(id),
  };
  Object.assign(globalThis, target);
  const tick = ms => { for(const [id, event] of callbacks) if(event.ms===ms) { callbacks.delete(id); event.callback(); } };
  const snapshot = () => ({ root: root.dataset.languageTransition, inert: controls.map(e=>e.inert), marker: stored.get('rustysteelLanguageSwitch'), focus, reloads });
  try { await run({ snapshot, tick, target }); }
  finally { tick(1600); Object.assign(globalThis, previous); }
}
const view = { page:'settings', focus:'settings-language', scroll:35 };
const labels = { loading:'Đang tải…', close:'Đóng' };

test('canceled navigation restores the previous window, preserves original inert states and drops the marker', async () => {
  await withPage(async ({ snapshot, tick }) => {
    await reloadLanguage('vi', () => true, view, labels, async () => {});
    assert.equal(snapshot().root, 'leaving');
    assert.deepEqual(snapshot().inert, [true,true,true]);
    assert.equal(JSON.parse(snapshot().marker).language, 'vi');
    assert.equal(snapshot().reloads, 1);
    tick(1600);
    assert.deepEqual(snapshot(), { root:undefined, inert:[false,true,false], marker:undefined, focus:1, reloads:1 });
  });
});

test('a thrown reload never leaves an inert covered window', async () => {
  await withPage(async ({ snapshot, target }) => {
    target.location.reload = () => { throw Error('synthetic blocked reload'); };
    await assert.rejects(reloadLanguage('vi', () => true, view, labels, async () => {}), /blocked reload/);
    assert.deepEqual(snapshot(), { root:undefined, inert:[false,true,false], marker:undefined, focus:1, reloads:0 });
  });
});

test('late edit stalls: reveal the old window and only reload once the edit is complete', async () => {
  await withPage(async ({ snapshot, tick }) => {
    let finish, done = false;
    const stalled = new Promise(resolve => { finish = () => { done = true; resolve(); }; });
    const running = reloadLanguage('vi', () => true, view, labels, () => done ? Promise.resolve() : stalled);
    assert.deepEqual(snapshot().inert,[true,true,true]);
    tick(1200);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(snapshot(), { root:undefined, inert:[false,true,false], marker:undefined, focus:1, reloads:0 });
    finish();
    await running;
    assert.equal(snapshot().reloads,1);
    assert.equal(JSON.parse(snapshot().marker).language,'vi');
    tick(1600);
  });
});

test('two overlapping covers never restore a stale owner or leave the controls inert', async () => {
  await withPage(async ({ snapshot, tick }) => {
    let current = true, finish;
    const first = reloadLanguage('vi', () => current, view, labels, () => new Promise(resolve => { finish = resolve; }));
    current = false;
    const second = reloadLanguage('en', () => true, view, labels, async () => {});
    await second;
    finish();
    await first;
    assert.equal(snapshot().root, 'leaving');
    assert.deepEqual(snapshot().inert, [true,true,true]);
    assert.equal(JSON.parse(snapshot().marker).language, 'en');
    assert.equal(snapshot().reloads, 1);
    tick(1600);
    assert.deepEqual(snapshot().inert,[false,true,false]);
  });
});

test('a missing or unconfirmed destination marker refuses navigation and uncovers the old language', async () => {
  for (const markerWrite of [() => { throw Error('QuotaExceededError'); }, () => {}]) {
    await withPage(async ({ snapshot, target }) => {
      target.sessionStorage.setItem = markerWrite;
      assert.equal(await reloadLanguage('vi', () => true, view, labels, async () => {}), false);
      assert.deepEqual(snapshot(), { root:undefined, inert:[false,true,false], marker:undefined, focus:1, reloads:0 });
    });
  }
});
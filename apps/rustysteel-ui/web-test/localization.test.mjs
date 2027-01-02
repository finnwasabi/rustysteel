// Catalog tests exercise the real offline locale runtime. No Win32 or network required.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile, readdir } from 'node:fs/promises';
import module from 'node:module';
import * as hooks from './hooks.mjs';
if (module.registerHooks) module.registerHooks(hooks);
else module.register('./hooks.mjs', import.meta.url);
const web = new URL('../web/', import.meta.url);
const catalog = JSON.parse(await readFile(new URL('locales.json', web), 'utf8'));
const { chooseLanguage, currentLanguage, count, t, saveLanguage, setReloadGuard, initialize } = await import('../web/i18n.js');

const placeholders = s => [...new Set([...s.matchAll(/\{([a-zA-Z_][\w]*)\}/g)].map(m => m[1]))].sort();

test('every supported language has every catalog key, equivalent placeholders and intact Unicode', async () => {
  assert.deepEqual(catalog.languages.map(l => l.id), ['en','vi','tr']);
  const baseline = Object.keys(catalog.messages.en).sort();
  assert.ok(baseline.length > 1000);
  for (const section of [catalog.messages, catalog.nativeMessages]) {
    const keys = Object.keys(section.en).sort();
    for (const { id, name } of catalog.languages) {
      assert.ok(name && !name.includes('�'));
      assert.deepEqual(Object.keys(section[id]).sort(), keys);
      for (const key of keys) {
        const text = section[id][key];
        assert.ok(typeof text === 'string' && text.length && !text.includes('�'), key);
        assert.deepEqual(placeholders(text), placeholders(section.en[key]), key);
      }
    }
  }
  for (const file of await readdir(web)) {
    if (!/\.(js|html)$/.test(file)) continue;
    const source = await readFile(new URL(file, web), 'utf8');
    for (const [, key] of source.matchAll(/\btr\(\s*["']([a-z0-9_.-]+)["']/g)) {
      assert.ok(Object.hasOwn(catalog.messages.en, key), `${file}: ${key}`);
    }
    for (const [, key, fallback] of source.matchAll(/\btr\(\s*"([a-z0-9_.-]+)"\s*,\s*("(?:[^"\\]|\\.)*")/g)) {
      assert.equal(JSON.parse(fallback), catalog.messages.en[key], `${file}: ${key} fallback`);
    }
    for (const [, key] of source.matchAll(/data-i18n(?:-aria)?="([^"]+)"/g)) {
      assert.ok(Object.hasOwn(catalog.messages.en, key), `${file}: ${key}`);
    }
    for (const [, key] of source.matchAll(/\b(?:count|trCount)\(\s*["']([a-z0-9_.-]+)["']/g)) {
      assert.ok(Object.hasOwn(catalog.messages.en, key + '.one'), key);
      assert.ok(Object.hasOwn(catalog.messages.en, key + '.other'), key);
    }
  }
});

test('fallback, named parameters, literal user data and plurals', () => {
  chooseLanguage(catalog, 'vi');
  assert.equal(currentLanguage(), 'vi');
  assert.equal(t('settings.record_program', 'Record {name}', { name: 'VALORANT.exe' }), 'Ghi hình VALORANT.exe');
  assert.equal(t('settings.record_program', 'Record {name}', { name: '{other}' }), 'Ghi hình {other}');
  assert.equal(t('missing.key', 'Fallback {name}', {name:'x'}), 'Fallback x');
  assert.equal(count('moments.value_value_deleted', '', 1), 'Đã xóa 1 clip');
  assert.equal(count('moments.value_value_deleted', '', 2), 'Đã xóa 2 clip');
  chooseLanguage(catalog, 'tr');
  assert.equal(currentLanguage(), 'tr');
  assert.equal(t('settings.record_program', 'Record {name}', { name: 'VALORANT.exe' }), 'Kaydet: VALORANT.exe');
  assert.equal(count('moments.value_value_deleted', '', 1), '1 klip silindi');
  assert.equal(count('moments.value_value_deleted', '', 2), '2 klip silindi');
  chooseLanguage(catalog, 'de');
  assert.equal(currentLanguage(), 'en');
  assert.equal(count('moments.value_value_deleted', '', 1), '1 clip deleted');
  assert.equal(count('moments.value_value_deleted', '', 2), '2 clips deleted');
});

test('failed preference saves never reload, a successful choice waits for pending edits', async () => {
  chooseLanguage(catalog, 'en');
  const events = [];
  setReloadGuard(async () => { events.push('clip edits settled'); });
  assert.equal(await saveLanguage('vi', async () => false, () => events.push('settled'), () => events.push('reload')), false);
  assert.deepEqual(events, []);
  assert.equal(await saveLanguage('vi', async id => { events.push(id); return true; }, async () => events.push('settled'), () => events.push('reload')), true);
  assert.deepEqual(events, ['vi', 'settled', 'clip edits settled', 'reload']);
  assert.equal(await saveLanguage('en', async id => { events.push(id); return true; }, async () => events.push('settled'), () => events.push('reload')), true);
  assert.deepEqual(events, ['vi','settled','clip edits settled','reload','en','settled']);
  setReloadGuard(async () => {});
});

test('rapid language choices apply only the latest successful persisted preference', async () => {
  chooseLanguage(catalog, 'en');
  const calls = [], writes = [];
  let resolveFirst, resolveSecond;
  const write = id => {
    writes.push(id);
    return new Promise(done => id === 'vi' ? resolveFirst = done : resolveSecond = done);
  };
  const reload = id => calls.push(id);
  setReloadGuard(async () => calls.push('guard'));
  const one = saveLanguage('vi', write, async () => {}, reload);
  const two = saveLanguage('en', write, async () => {}, reload);
  resolveFirst(true);
  await one;
  resolveSecond(true);
  await two;
  assert.deepEqual(writes, ['vi','en']);
  assert.deepEqual(calls, []);
  // If the second choice fails, the first successful persisted preference still applies.
  const three = saveLanguage('vi', write, async () => {}, reload);
  const four = saveLanguage('en', write, async () => {}, reload);
  resolveFirst(true);
  await three;
  resolveSecond(false);
  assert.equal(await four, false);
  assert.deepEqual(calls, ['guard', 'vi']);
  setReloadGuard(async () => {});
});

test('a newer selection supersedes a language reload while an old clip edit is settling', async () => {
  chooseLanguage(catalog, 'en');
  const calls = [];
  let release, entered;
  const guardEntered = new Promise(done => { entered = done; });
  setReloadGuard(() => { entered(); return new Promise(done => { release = done; }); });
  const first = saveLanguage('vi', async () => true, async () => {}, id => calls.push(id));
  await guardEntered;
  await saveLanguage('en', async () => true, async () => {}, id => calls.push(id));
  release({});
  await first;
  assert.deepEqual(calls, []);
  setReloadGuard(async () => {});
});

test('an in-flight outgoing transition can detect it was superseded before navigating', async () => {
  chooseLanguage(catalog, 'en');
  let entered, proceed;
  const began = new Promise(done => { entered = done; });
  const first = saveLanguage('vi', async () => true, async () => {}, async (id, current) => {
    entered(); await new Promise(done => { proceed = done; });
    assert.equal(current(), false, 'do not navigate to a stale locale');
  });
  await began;
  await saveLanguage('en', async () => true, async () => {}, () => assert.fail('reload to same locale'));
  proceed();
  await first;
});


test('initializing an explicit locale switch rejects a missing catalog instead of revealing English', async () => {
  const old = globalThis.window;
  try {
    globalThis.window = { __TAURI__: { core: { invoke: async () => { throw Error('offline'); } } } };
    chooseLanguage(catalog, 'vi');
    await assert.rejects(initialize({ switching: true }), /offline/);
    assert.equal(currentLanguage(), 'vi');
    globalThis.window = { __TAURI__: { core: { invoke: async name => name === 'locale_catalog' ? ({ catalog: { ...catalog, messages: { en: catalog.messages.en } }, language: 'vi' }) : ({type:'config',config:{general:{language:'vi'}}}) } } };
    await assert.rejects(initialize({ switching: true }), /Locale catalog unavailable/);
    assert.equal(currentLanguage(), 'vi');
  } finally { globalThis.window = old; chooseLanguage(catalog, 'en'); }
});

test('a successful system-language fallback must be corrected by fresh matching config', async () => {
  const oldWindow = globalThis.window, oldDocument = globalThis.document;
  try {
    globalThis.document = { documentElement: {}, querySelectorAll: () => [] };
    const calls = [];
    globalThis.window = { __TAURI__: { core: { invoke: async (name, args) => {
      calls.push(name);
      return name === 'locale_catalog' ? {catalog,language:'en'} : {type:'config',config:{general:{language:'vi'}}};
    } } } };
    chooseLanguage(catalog, 'en');
    assert.equal(await initialize({ switching:true, expected:'vi' }), 'vi');
    assert.equal(currentLanguage(), 'vi');
    assert.equal(globalThis.document.documentElement.lang,'vi');
    assert.deepEqual(calls,['locale_catalog','ask']);
    // Marker loss/manual reload still requires fresh authoritative config.
    chooseLanguage(catalog, 'en');
    assert.equal(await initialize({ switching:true }), 'vi');
    assert.equal(currentLanguage(),'vi');
    // An actually conflicting saved preference is not silently overwritten.
    globalThis.window.__TAURI__.core.invoke = async name => name==='locale_catalog' ? {catalog,language:'en'} : {type:'config',config:{general:{language:'en'}}};
    await assert.rejects(initialize({switching:true,expected:'vi'}), /saved language has changed/);
    assert.equal(currentLanguage(),'vi');
    globalThis.window.__TAURI__.core.invoke = async name => {
      if(name==='locale_catalog') return {catalog,language:'vi'};
      throw Error('config offline');
    };
    await assert.rejects(initialize({switching:true,expected:'vi'}), /config offline/);
  } finally { globalThis.window=oldWindow; globalThis.document=oldDocument; chooseLanguage(catalog,'en'); }
});

test('persisted choice whose window reload was refused can be retried', async () => {
  chooseLanguage(catalog,'en');
  let attempts=0;
  const reload=()=>++attempts>1;
  assert.equal(await saveLanguage('vi', async()=>true,async()=>{},reload),false);
  assert.equal(currentLanguage(),'en');
  assert.equal(await saveLanguage('vi', async()=>true,async()=>{},reload),true);
  assert.equal(attempts,2);
});
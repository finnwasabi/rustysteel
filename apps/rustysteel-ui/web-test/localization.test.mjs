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
const { chooseLanguage, currentLanguage, count, t, saveLanguage, setReloadGuard } = await import('../web/i18n.js');

const placeholders = s => [...new Set([...s.matchAll(/\{([a-zA-Z_][\w]*)\}/g)].map(m => m[1]))].sort();

test('every supported language has every catalog key, equivalent placeholders and intact Unicode', async () => {
  assert.deepEqual(catalog.languages.map(l => l.id), ['en','vi']);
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

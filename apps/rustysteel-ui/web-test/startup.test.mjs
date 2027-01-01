// Exercise startup with a deterministic renderer and no desktop or IPC access.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { runInNewContext } from 'node:vm';

const source = await readFile(new URL('../web/bootstrap.js', import.meta.url), 'utf8');
const flush = () => new Promise(resolve => setImmediate(resolve));

function launch({ light = false, reload = false, theme, storedTheme = 'light', marker, initialize = async () => {}, languageReady = () => true, failShows = 0 } = {}) {
  const actions = [], frames = [], close = {}, status = {}, retry = { hidden:true };
  let markerValue = marker && JSON.stringify(marker), navigations = 0;
  let start, deadline;
  const opening = {
    hidden: true, querySelector: tag => tag === 'button' ? close : tag === '#opening-retry' ? retry : status,
    remove() { this.removed = true; },
  };
  const root = { dataset: { starting: '' } };
  const context = {
    window: { rustySteelLight: light, rustySteelTheme: theme, __TAURI__: { core: { invoke: async (name, args) => {
      actions.push(args.action);
      if (args.action === 'show' && failShows-- > 0) throw Error('native window unavailable');
    } } } },
    document: { documentElement: root, getElementById: () => opening },
    performance: { getEntriesByType: () => [{ type: reload ? 'reload' : 'navigate' }] },
    localStorage: { theme: storedTheme },
    sessionStorage: { getItem: () => markerValue, removeItem: () => { markerValue = undefined; }, setItem: (_, value) => { markerValue = value; } },
    location: { reload: () => { navigations++; } },
    addEventListener: (_, callback) => { start = callback; },
    requestAnimationFrame: callback => frames.push(callback),
    setTimeout: callback => { deadline = callback; },
    clearTimeout: () => { deadline = null; },
    load: async name => name === './i18n.js' ? { initialize } : name === './language-transition.js' ? { revealLanguage: async () => { delete root.dataset.languageTransition; } } : { ready: Promise.resolve(), languageReady, windowReady: () => actions.push('guide') },
  };
  runInNewContext(source.replaceAll('import(', 'load('), context);
  return { actions, frames, close, status, retry, opening, root, start, marker: () => markerValue, navigations: () => navigations, expire: () => deadline?.() };
}

test('normal startup paints before showing once and cancels the slow path', async () => {
  const ui = launch();
  assert.equal(ui.root.dataset.theme, 'dark');
  const done = ui.start();
  await flush();
  assert.deepEqual(ui.actions, []);
  ui.frames.shift()();
  assert.deepEqual(ui.actions, []);
  ui.frames.shift()();
  await done;
  ui.expire();
  assert.deepEqual(ui.actions, ['show']);
  assert.equal(ui.root.dataset.starting, undefined);
  assert.equal(launch({ reload: true }).root.dataset.theme, 'light');
});

test('stalled localization shows a closable light window and recovers without refocusing', async () => {
  let resume;
  const ui = launch({ light: true, initialize: () => new Promise(resolve => { resume = resolve; }) });
  const done = ui.start();
  await flush();
  ui.expire();
  assert.equal(ui.root.dataset.theme, 'light');
  assert.equal(ui.opening.hidden, false);
  assert.deepEqual(ui.actions, ['show']);
  resume();
  await done;
  assert.equal(ui.opening.removed, true);
  assert.deepEqual(ui.actions, ['show']);
});

test('a failed bootstrap leaves a working close button', async () => {
  const ui = launch({ initialize: async () => { throw Error('offline'); } });
  await ui.start();
  assert.equal(ui.opening.hidden, false);
  assert.match(ui.status.textContent, /offline/);
  await ui.close.onclick();
  assert.deepEqual(ui.actions, ['show', 'close']);
});

test('Follow Windows keeps its preference separate from the resolved first-paint ground', () => {
  const ui = launch({ light: true, theme: '' });
  assert.equal(ui.root.dataset.theme, 'light');
  assert.equal(ui.root.dataset.themePreference, '');
  const reload = launch({ reload: true, light: false, theme: '', storedTheme: '' });
  assert.equal(reload.root.dataset.theme, '');
  assert.equal(reload.root.dataset.themePreference, '');
});

test('a transient native show failure retries once, a permanent failure releases the hidden window', async () => {
  for (const failShows of [1, 2]) {
    const ui = launch({ failShows });
    const done = ui.start();
    await flush();
    ui.frames.shift()();
    ui.frames.shift()();
    await done;
    assert.deepEqual(ui.actions, failShows === 1 ? ['show', 'show'] : ['show', 'show', 'gone']);
  }
});

test('closing a stalled bootstrap does not refocus when initialization returns', async () => {
  let resume;
  const ui = launch({ initialize: () => new Promise(resolve => { resume = resolve; }) });
  const done = ui.start();
  await flush();
  ui.expire();
  await ui.close.onclick();
  resume();
  await done;
  assert.deepEqual(ui.actions, ['show', 'close']);
});
test('language reload covers English HTML before parsing, uses target-language slow surface, never refocuses', async () => {
  let release, entered;
  const requested = new Promise(done => { entered = done; });
  const marker = { language: 'vi', labels: { loading: 'Đang tải…', close: 'Đóng', error: 'Lỗi cửa sổ' } };
  const ui = launch({ reload: true, marker, initialize: async ({ switching }) => {
    assert.equal(switching, true); entered(); await new Promise(done => { release = done; });
  } });
  assert.equal(ui.root.dataset.languageTransition, 'loading');
  const done = ui.start();
  await requested;
  ui.expire();
  assert.equal(ui.opening.hidden, false);
  assert.equal(ui.status.textContent, 'Đang tải…');
  assert.equal(ui.close.textContent, 'Đóng');
  assert.deepEqual(ui.actions, []);
  release();
  await done;
  assert.equal(ui.opening.removed, true);
  assert.equal(ui.root.dataset.languageTransition, undefined);
  assert.deepEqual(ui.actions, ['guide']);
  assert.equal(ui.marker(), undefined);
});

test('failed target locale leaves localized closable error without exposing the raw page', async () => {
  const marker = { language: 'vi', labels: { loading: 'Đang tải…', close: 'Đóng', error: 'Lỗi cửa sổ' } };
  const ui = launch({ reload: true, marker, initialize: async () => { throw Error('offline'); } });
  await ui.start();
  assert.equal(ui.root.dataset.languageTransition, 'loading');
  assert.equal(ui.opening.hidden, false);
  assert.equal(ui.status.textContent, 'Lỗi cửa sổ');
  assert.equal(ui.status.title, 'Error: offline');
  assert.equal(ui.retry.hidden, false);
  assert.equal(JSON.parse(ui.marker()).language, 'vi');
  ui.retry.onclick();
  assert.equal(ui.navigations(), 1);
  assert.equal(JSON.parse(ui.marker()).language, 'vi');
  await ui.close.onclick();
  assert.deepEqual(ui.actions, ['close']);
});


test('unmarked reload still verifies backend locale and complete configuration', async () => {
  let switching;
  const ui = launch({ reload:true, initialize: async args => { switching = args.switching; return 'vi'; },
    languageReady: configured => { assert.equal(configured, 'vi'); return false; } });
  await ui.start();
  assert.equal(switching, true);
  assert.equal(ui.opening.hidden, false);
  assert.equal(ui.root.dataset.languageTransition, 'loading');
  assert.equal(ui.retry.hidden, false);
  assert.deepEqual(ui.actions, []);
});
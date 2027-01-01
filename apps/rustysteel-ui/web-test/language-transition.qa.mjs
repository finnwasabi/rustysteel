// Optional real-renderer regression (synthetic IPC, isolated Chrome; never the user's desktop).
// Node 20: node --experimental-websocket .../language-transition.qa.mjs [--web=<web>] [--shots=<dir>]
import assert from 'node:assert/strict';
import { start, madeUp, makeClips, until } from './small-window-harness.mjs';
import { resolve, join } from 'node:path';
import { mkdir, writeFile } from 'node:fs/promises';
const arg = key => process.argv.find(a => a.startsWith('--' + key + '='))?.split('=').slice(1).join('=');
const web = arg('web') || resolve(import.meta.dirname, '../web');
const shots = arg('shots');
const cases = [
  { id: 'dark-en-vi', from: 'en', to: 'vi', theme: 'dark', oldEdit: true },
  { id: 'light-vi-en', from: 'vi', to: 'en', theme: 'light' },
  { id: 'system-reduced', from: 'en', to: 'vi', theme: '', reduced: true },
  { id: 'slow', from: 'en', to: 'vi', theme: 'dark', delay: 1400 },
  { id: 'locale-error', from: 'en', to: 'vi', theme: 'dark', brokenLocale: true },
  { id: 'save-error', from: 'en', to: 'vi', theme: 'dark', brokenSave: true },
  { id: 'rapid', from: 'en', to: 'vi', theme: 'dark', rapid: true },
  { id: 'welcome', from: 'en', to: 'vi', theme: 'dark', welcome: true },
  { id: 'native-system-fallback', from: 'en', to: 'vi', theme: 'dark', systemFallback: true },
  { id: 'conflicting-config', from: 'en', to: 'vi', theme: 'dark', conflicting: true },
  { id: 'config-lost-after-proof', from: 'en', to: 'vi', theme: 'dark', configLost: true },
  { id: 'marker-storage-failure', from: 'en', to: 'vi', theme: 'dark', markerFailure: true },
];
const labels = { en: 'Settings', vi: 'Cài đặt' };
const wait = ms => new Promise(done => setTimeout(done, ms));
const result = await start({ web });
let script;
const output = [];
try {
  if (shots) await mkdir(shots, { recursive: true });
  function instrument(scene) {
    const reload = performance.getEntriesByType('navigation')[0]?.type === 'reload';
    const invoke = window.__TAURI__.core.invoke;
    const prefix = 'fixtureLanguage-' + scene.id + '-';
    const saved = () => sessionStorage.getItem(prefix + 'locale') || scene.from;
    const hold = ms => new Promise(done => setTimeout(done, ms));
    const record = (key, value) => {
      const log = JSON.parse(sessionStorage.getItem(prefix + key) || '[]');
      log.push(value);
      sessionStorage.setItem(prefix + key, JSON.stringify(log));
    };
    window.__localeFixture = { prefix, reload };
    const restored = () => sessionStorage.getItem(prefix + 'restored') === 'yes';
    let configReads = 0;
    if (scene.markerFailure && !reload) {
      const store = Storage.prototype.setItem;
      Storage.prototype.setItem = function(key, value) {
        if (this === sessionStorage && key === 'rustysteelLanguageSwitch' && !restored()) throw new DOMException('synthetic marker quota failure','QuotaExceededError');
        return store.call(this,key,value);
      };
    }
    window.__TAURI__.core.invoke = async (name, args) => {
      if (name === 'locale_catalog') {
        const value = await invoke(name, args);
        await hold(reload ? scene.delay || 240 : 5);
        if (reload && scene.brokenLocale) throw Error('synthetic catalog offline');
        return { ...value, language: reload && scene.systemFallback ? scene.from : saved() };
      }
      if (name === 'ask' && args.request.type === 'set_config') {
        if (scene.rapid) await hold(120);
        if (scene.brokenSave) throw Error('synthetic preference save failed');
        const value = await invoke(name, args);
        sessionStorage.setItem(prefix + 'locale', args.request.config.general.language);
        sessionStorage.setItem(prefix + 'welcomed', String(args.request.config.general.welcomed));
        record('writes', args.request.config.general.language);
        return value;
      }
      if (name === 'edit_clip' && scene.oldEdit) {
        await hold(600);
        const value = await invoke(name, args);
        sessionStorage.setItem(prefix + 'clipSaved', args.what.title);
        return value;
      }
      if (name === 'window') record('window', args.action);
      const value = await invoke(name, args);
      if (name === 'ask' && args.request.type === 'get_config') {
        if (reload || scene.rapid) await hold(80);
        if (reload && scene.configLost && !restored() && ++configReads > 1) throw Error('synthetic ready config offline');
        value.config.general.language = reload && scene.conflicting && !restored() ? scene.from : scene.welcome ? sessionStorage.getItem(prefix + 'locale') || '' : saved();
        value.config.general.welcomed = !scene.welcome || sessionStorage.getItem(prefix + 'welcomed') === 'true';
      } else if (name === 'ask' && args.request.type === 'status' && scene.welcome) value.status.source.presets = false;
      return value;
    };
    window.__languageSamples = [];
    function frame(time) {
      const rail = document.getElementById('rail');
      const settings = document.querySelector('#settings h1');
      const cover = document.getElementById('language-curtain');
      const opening = document.getElementById('opening');
      if (rail) {
        const cs = cover && getComputedStyle(cover);
        __languageSamples.push({ time, lang: document.documentElement.lang, starting: document.documentElement.hasAttribute('data-starting'),
          label: rail.querySelector('[data-page=settings]').textContent.trim(), heading: settings?.textContent || '',
          railVisibility: getComputedStyle(rail).visibility, coverOpacity: cs?.opacity, coverVisibility: cs?.visibility,
          opening: opening && !opening.hidden ? opening.querySelector('span').textContent : null,
          close: opening && !opening.hidden ? opening.querySelector('button').textContent : null,
          rootTransition: document.documentElement.dataset.languageTransition || '',
          dialog: !!document.querySelector('dialog[open]'),
          clipSaved: sessionStorage.getItem(prefix + 'clipSaved') });
      }
      if (__languageSamples.length < 300) requestAnimationFrame(frame);
    }
    requestAnimationFrame(frame);
  }
  for (const scene of cases) {
    const mock = { language: scene.from, theme: scene.theme, clips: makeClips(scene.from, 2), edits: {}, page: 'settings', rows: false };
    if (script) await result.call('Page.removeScriptToEvaluateOnNewDocument', { identifier: script });
    script = (await result.call('Page.addScriptToEvaluateOnNewDocument', { source: '('+madeUp+')('+JSON.stringify(mock)+');('+instrument+')('+JSON.stringify(scene)+')' })).identifier;
    await result.call('Emulation.setDeviceMetricsOverride', { width: 1000, height: 390, deviceScaleFactor: 1, mobile: false });
    await result.call('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: scene.reduced ? 'reduce' : 'no-preference' }, {name:'prefers-color-scheme',value:'light'}] });
    await result.call('Page.navigate', { url: result.origin + '/index.html?scenario=' + scene.id });
    await until(() => result.evaluate("document.readyState==='complete' && !document.documentElement.hasAttribute('data-starting') && !!document.getElementById('settings-language')"), scene.id + ' cold window');
    const coldShows = await result.evaluate("JSON.parse(sessionStorage.getItem(__localeFixture.prefix+'window') || '[]')");
    assert.deepEqual(coldShows, ['show'], scene.id + ' visible cold window');
    let scroll = 0;
    if (scene.welcome) {
      await until(() => result.evaluate("!!document.querySelector('dialog[open] [data-value=\"vi\"]')"), 'first-run locale dialog');
      await result.evaluate("document.querySelector('dialog[open] [data-value=\"vi\"]').click(); [...document.querySelectorAll('dialog[open] button')].find(b=>b.textContent==='Continue').click()");
    } else {
      if (scene.oldEdit) await result.evaluate("(async()=>{const m=await import('/moments.js'); m.edit({id:" + JSON.stringify(mock.clips[0].id) + ",name:" + JSON.stringify(mock.clips[0].name) + ",time:Date.now()}, {title:'Preserved synthetic edit'});})()");
      scroll = await result.evaluate("(()=>{const p=document.querySelector('#settings');p.scrollTop=54; document.getElementById('settings-language').focus({preventScroll:true});return p.scrollTop;})()");
      const first = "(()=>{ const e=document.getElementById('settings-language');e.value=" + JSON.stringify(scene.to) + ";e.dispatchEvent(new Event('change'));"
      await result.evaluate(first + (scene.rapid ? "e.value="+JSON.stringify(scene.from)+";e.dispatchEvent(new Event('change'));" : '') + "})()");
    }
    if (scene.markerFailure) {
      await until(() => result.evaluate("!__localeFixture.reload && !document.documentElement.dataset.languageTransition && sessionStorage.getItem(__localeFixture.prefix+'locale')==='vi' && document.querySelector('#toasts').textContent.includes('Choose the language again')"), 'refused marker refresh');
      const old = await result.evaluate("({lang:document.documentElement.lang,selected:document.getElementById('settings-language').value,saved:sessionStorage.getItem(__localeFixture.prefix+'locale'),inert:document.querySelector('main').inert})");
      assert.deepEqual(old,{lang:'en',selected:'en',saved:'vi',inert:false});
      await result.evaluate("sessionStorage.setItem(__localeFixture.prefix+'restored','yes');{const e=document.getElementById('settings-language');e.value='vi';e.dispatchEvent(new Event('change'));}");
    }
    if (scene.brokenSave || scene.rapid) {
      await wait(900);
      const same = await result.evaluate("({ lang:document.documentElement.lang, reload:__localeFixture.reload, selected:document.getElementById('settings-language').value, writes:JSON.parse(sessionStorage.getItem(__localeFixture.prefix+'writes')||'[]')})");
      assert.equal(same.lang, scene.from, scene.id + ' stays in original language');
      assert.equal(same.reload, false, scene.id + ' avoids reload');
      assert.equal(same.selected, scene.from);
      assert.deepEqual(same.writes, scene.rapid ? [scene.to, scene.from] : []);
      output.push({ id: scene.id, ...same });
      continue;
    }
    if (scene.delay || scene.brokenLocale || scene.conflicting || scene.configLost) {
      await until(() => result.evaluate("__localeFixture.reload && document.getElementById('opening') && !document.getElementById('opening').hidden"), scene.id + ' delayed/error pane');
      const pane = await result.evaluate("({ text:document.querySelector('#opening span').textContent, close:document.querySelector('#opening button').textContent, retry:document.getElementById('opening-retry').hidden ? null : document.getElementById('opening-retry').textContent, visible:getComputedStyle(document.querySelector('#rail')).visibility})");
      assert.equal(pane.close, 'Đóng');
      assert.equal(pane.visible, 'hidden');
      assert.ok(pane.text && !/Loading|Something went wrong/.test(pane.text), scene.id + ' pane translated');
      if (shots) {
        const screenshot = await result.call('Page.captureScreenshot', { format: 'png' });
        await writeFile(join(shots, scene.id + '-pane.png'), Buffer.from(screenshot.data, 'base64'));
      }
      if (scene.brokenLocale) {
        await result.evaluate("document.querySelector('#opening button').click()");
        assert.deepEqual(await result.evaluate("JSON.parse(sessionStorage.getItem(__localeFixture.prefix+'window') || '[]')"), ['show','close']);
        output.push({id:scene.id, pane});
        continue;
      }
      if (scene.conflicting || scene.configLost) {
        assert.equal(pane.retry,'Thử lại');
        const failedFrames = await result.evaluate('window.__languageSamples');
        assert.equal(failedFrames.filter(x=>x.railVisibility==='visible').length,0,'covered throughout failed reload');
        assert.equal(await result.evaluate("JSON.parse(sessionStorage.getItem('rustysteelLanguageSwitch')).language"),'vi','expected marker retained through failure');
        await result.evaluate("sessionStorage.setItem(__localeFixture.prefix+'restored','yes');document.getElementById('opening-retry').click()");
      }
    }
    await until(() => result.evaluate("__localeFixture.reload && document.documentElement.lang === " + JSON.stringify(scene.to) + " && !document.documentElement.hasAttribute('data-starting') && !!document.getElementById('settings-language')"), scene.id + ' translated window');
    if (scene.welcome) await until(() => result.evaluate("!![...document.querySelectorAll('dialog[open] button')].find(b=>b.textContent==='Bắt đầu')"), 'translated first-run guide');
    await wait(220);
    const samples = await result.evaluate("window.__languageSamples");
    const rawFrames = samples.filter(x=>x.label !== labels[scene.to] && x.railVisibility==='visible' && (x.coverVisibility==='hidden' || Number(x.coverOpacity || 0)<0.999));
    assert.equal(rawFrames.length, 0, scene.id + ' raw/wrong-language visible frame');
    assert.ok(samples.some(x=>x.rootTransition==='loading' && x.railVisibility==='hidden'), scene.id + ' covered startup');
    const final = await result.evaluate("({ lang:document.documentElement.lang, active:document.activeElement?.id, scroll:document.querySelector('#settings').scrollTop, selected:document.getElementById('settings-language').value, theme:document.documentElement.dataset.theme, title:document.querySelector('#settings h1').textContent, saved:sessionStorage.getItem(__localeFixture.prefix+'locale'), window:JSON.parse(sessionStorage.getItem(__localeFixture.prefix+'window')||'[]'), edit:sessionStorage.getItem(__localeFixture.prefix+'clipSaved')})");
    assert.equal(final.title, labels[scene.to]);
    assert.equal(await result.evaluate("sessionStorage.getItem('rustysteelLanguageSwitch')"),null,'consumed only after reveal');
    assert.equal(final.selected, scene.to);
    assert.equal(final.theme, scene.theme);
    assert.deepEqual(final.window, ['show'], 'no refocus/native show on language reload');
    if (!scene.welcome) {
      assert.equal(final.active, 'settings-language', 'restore keyboard focus');
      assert.ok(scroll > 0);
      assert.equal(final.scroll, scroll, 'restore scroll before reveal');
    }
    if (scene.oldEdit) {
      assert.equal(final.edit, 'Preserved synthetic edit');
      assert.ok(samples.every(x=>x.clipSaved===final.edit), 'old clip save completed before new document');
    }
    if (scene.reduced) assert.ok(samples.every(x=>!(x.rootTransition==='revealing' && Number(x.coverOpacity)>0 && Number(x.coverOpacity)<1)), 'reduced motion removes fade');
    if (scene.welcome) assert.ok(samples.every(x=>!x.dialog || x.rootTransition===''), 'first-run guide opens after reveal');
    if (shots) {
      const screenshot = await result.call('Page.captureScreenshot', { format:'png' });
      await writeFile(join(shots, scene.id + '-final.png'), Buffer.from(screenshot.data,'base64'));
      await writeFile(join(shots, scene.id + '-frames.json'), JSON.stringify(samples,null,2));
    }
    output.push({id:scene.id, rawFrames:rawFrames.length, frames:samples.length, final});
  }
  assert.deepEqual(result.errors, [], 'no unhandled renderer exceptions');
  console.log(JSON.stringify(output,null,2));
} finally { await result.close(); }

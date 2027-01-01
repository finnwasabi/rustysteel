// Browser regression for small windows. It is no .test.mjs file, so that CI does not run it:
//   node apps/rustysteel-ui/web-test/small-window.qa.mjs [--web=<folder of the window>] [--only=<part of a name>] [--all] [--lines=<n>] [--shots=<folder>]
// It opens the real window (index.html, style.css, editor.css and the page code) in a headless Chrome with an own temporary profile.
// The main process is made up, see small-window-harness.mjs. Every state is looked at in five window sizes, in English and Vietnamese,
// dark and light. For every button, field and select that can be seen:
//   reach: what is at its middle is the control itself, and it lies in the window and in its scroll container. A control that does not
//          stay in its place is scrolled into the middle first. The pages that are scrolled are looked at as they are.
//   tab:   Tab reaches it, and the control that has the focus can be seen and is not covered.
//   wide:  no box that hides what is too wide for it has more content than room.
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { makeClips, makeItems, start } from './small-window-harness.mjs';

const args = Object.fromEntries(process.argv.slice(2).map(a => a.replace(/^--/, '').split(/=(.*)/s).slice(0, 2)));
const web = resolve(args.web || join(dirname(fileURLToPath(import.meta.url)), '../web'));
const SIZES = [[960, 500], [911, 480], [853, 440], [800, 512], [667, 427]];
const LANGUAGES = ['en', 'vi'], THEMES = ['dark', 'light'];

// What brings a page into the state to look at: pieces of script that run in the window, and the box to scroll afterwards.
const click = selector => `document.querySelector(${JSON.stringify(selector)}).click()`;
const pick = n => `[...document.querySelectorAll('#moments .clip .tick')].slice(0, ${n}).forEach(b => b.click())`;
const editor = layer => [click('#moments .clip .open'), `new Promise(ok => { const t = setInterval(() => { if (document.querySelector('#viewer .timeline [data-id="text-1"]')) { clearInterval(t); ok(); } }, 30); })`,
  ...layer ? [click(`#viewer .timeline [data-id="${layer}"] button`)] : []];
const SCENES = {
  'home': { page: 'home' },
  // The Audio page still has faults in a small window (see the pull request). It is only looked at with --all.
  'audio': { page: 'sonar', known: true },
  'audio-game': { page: 'sonar', known: true, steps: [click('#tabs [role=tab]:nth-child(2)')] },
  'audio-mic': { page: 'sonar', known: true, steps: [click('#tabs [role=tab]:nth-child(6)')] },
  'clips': { page: 'moments' },
  'clips-scrolled': { page: 'moments', scroll: 'moments' },
  'clips-list': { page: 'moments', rows: true },
  'clips-selected': { page: 'moments', steps: [pick(4)] },
  'clips-selected-scrolled': { page: 'moments', steps: [pick(4)], scroll: 'moments' },
  'clips-list-selected': { page: 'moments', rows: true, steps: [pick(4)] },
  'clips-list-selected-scrolled': { page: 'moments', rows: true, steps: [pick(4)], scroll: 'moments' },
  'editor': { page: 'moments', edit: true, steps: editor() },
  'editor-text': { page: 'moments', edit: true, steps: editor('text-1') },
  'editor-sticker': { page: 'moments', edit: true, steps: editor('picture-1') },
  'sounds': { page: 'board' },
  'settings': { page: 'settings' },
  'settings-scrolled': { page: 'settings', scroll: 'settings' },
};

/// Runs in the window. The faults, one entry for each control. `mode` is 'reach' or 'wide', see the top of this file.
function audit(mode) {
  const W = innerWidth, H = innerHeight, T = 1.5;
  const NATIVE = 'button, input:not([type=hidden]), select, textarea, summary';
  const name = el => `${el.tagName.toLowerCase()}${el.id ? '#' + el.id : ''}${typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\s+/).join('.') : ''} "${(el.getAttribute('aria-label') || el.title || el.textContent || el.value || '').trim().replace(/\s+/g, ' ').slice(0, 28)}"`;
  const seen = el => el.isConnected && el.checkVisibility({ visibilityProperty: true }) && !el.closest('[inert], [hidden]') && el.getBoundingClientRect().width > 0 && el.getBoundingClientRect().height > 0;
  /// The boxes that cut off what lies outside of them, as far as they hold this one
  const frames = el => {
    const out = [];
    let child = el;
    for (let n = el.parentElement; n; child = n, n = n.parentElement) {
      const where = getComputedStyle(child).position;
      if (where === 'fixed') break;
      if (where === 'absolute') { while (n && getComputedStyle(n).position === 'static') n = n.parentElement; if (!n) break; }
      const s = getComputedStyle(n);
      if (s.overflowX !== 'visible' || s.overflowY !== 'visible') {
        const r = n.getBoundingClientRect();
        out.push([n, { left: r.left + n.clientLeft, top: r.top + n.clientTop, right: r.left + n.clientLeft + n.clientWidth, bottom: r.top + n.clientTop + n.clientHeight }]);
      }
    }
    return out;
  };
  const pinned = el => { for (let n = el; n; n = n.parentElement) { const p = getComputedStyle(n).position; if (p === 'sticky' || p === 'fixed') return true; } return false; };
  const fault = el => {
    const r = el.getBoundingClientRect(), why = [], at = `${Math.round(r.left)},${Math.round(r.top)} to ${Math.round(r.right)},${Math.round(r.bottom)}`;
    if (r.left < -T || r.top < -T || r.right > W + T || r.bottom > H + T) why.push(`outside the window (${at} in ${W}x${H})`);
    for (const [box, f] of frames(el)) if (r.left < f.left - T || r.top < f.top - T || r.right > f.right + T || r.bottom > f.bottom + T) { why.push(`outside ${name(box)} (${at})`); break; }
    const hit = document.elementFromPoint(Math.min(W - 1, Math.max(0, r.left + r.width / 2)), Math.min(H - 1, Math.max(0, r.top + r.height / 2)));
    // A button that is off lets the click through, so it is only looked at for its place.
    if (!el.disabled && (!hit || !(el === hit || el.contains(hit)))) why.push(`covered by ${hit ? name(hit) : 'nothing'}`);
    return why.length ? `${name(el)}: ${why.join('; ')}` : '';
  };
  const found = [];
  if (mode === 'reach') {
    const all = [...document.querySelectorAll(NATIVE)].filter(seen);
    // What stays in its place is looked at where it is. The rest is scrolled into the middle first.
    for (const el of all.filter(pinned)) found.push(fault(el));
    for (const el of all.filter(e => !pinned(e))) { el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' }); found.push(fault(el)); }
  } else {
    for (const el of [document.documentElement, ...document.querySelectorAll('*')]) {
      // What is typed into a field scrolls inside it, and a long line of text is cut by ellipsis on purpose.
      if (el !== document.documentElement && (el.matches('input, textarea, select') || getComputedStyle(el).overflowX === 'visible' || getComputedStyle(el).textOverflow === 'ellipsis' || !seen(el))) continue;
      if (el.scrollWidth > el.clientWidth + 1) found.push(`${name(el)}: scroll width ${el.scrollWidth} is more than client width ${el.clientWidth}`);
    }
  }
  return found.filter(Boolean);
}
/// Runs in the window, for the control that has the focus now. `null` when there is none.
function focus() {
  const el = document.activeElement;
  if (!el || el === document.body) return null;
  const W = innerWidth, H = innerHeight, T = 1.5, why = [];
  // The browser scrolls to the first line of a text box, so for a tall one only its first line counts.
  const box = el.getBoundingClientRect(), r = el.tagName === 'TEXTAREA' ? { left: box.left, right: box.right, top: box.top, bottom: Math.min(box.bottom, box.top + 20), width: box.width, height: Math.min(box.height, 20) } : box;
  const name = e => `${e.tagName.toLowerCase()}${typeof e.className === 'string' && e.className.trim() ? '.' + e.className.trim().split(/\s+/).join('.') : ''} "${(e.getAttribute('aria-label') || e.title || e.textContent || e.value || '').trim().replace(/\s+/g, ' ').slice(0, 28)}"`;
  el.__qa ??= 'c' + (window.__qaCount = (window.__qaCount || 0) + 1);
  if (!el.checkVisibility({ visibilityProperty: true }) || r.width === 0 || r.height === 0) why.push('has no size');
  if (r.left < -T || r.top < -T || r.right > W + T || r.bottom > H + T) why.push('outside the window');
  const hit = document.elementFromPoint(Math.min(W - 1, Math.max(0, r.left + r.width / 2)), Math.min(H - 1, Math.max(0, r.top + r.height / 2)));
  if (!hit || !(el === hit || el.contains(hit))) why.push('covered by ' + (hit ? name(hit) : 'nothing'));
  for (let n = el.parentElement; n; n = n.parentElement) {
    const s = getComputedStyle(n);
    if (s.overflowX === 'visible' && s.overflowY === 'visible') continue;
    const f = n.getBoundingClientRect(), a = f.left + n.clientLeft, b = f.top + n.clientTop;
    if (r.left < a - T || r.right > a + n.clientWidth + T || r.top < b - T || r.bottom > b + n.clientHeight + T) { why.push('outside ' + name(n)); break; }
  }
  return { mark: el.__qa, text: name(el), why };
}
/// Runs in the window: the controls that Tab must reach, each with a mark
function tabbable() {
  const out = [];
  for (const el of document.querySelectorAll('button, input:not([type=hidden]), select, textarea, summary')) {
    if (el.disabled || el.tabIndex < 0 || el.closest('[inert], [hidden]') || !el.checkVisibility({ visibilityProperty: true }) || !el.getBoundingClientRect().width) continue;
    el.__qa ??= 'c' + (window.__qaCount = (window.__qaCount || 0) + 1);
    out.push([el.__qa, `${el.tagName.toLowerCase()}${typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\s+/).join('.') : ''} "${(el.getAttribute('aria-label') || el.title || el.textContent || el.value || '').trim().replace(/\s+/g, ' ').slice(0, 28)}"`]);
  }
  return out;
}

/// Tab from the first control on, until it comes round, and look at each control that gets the focus
async function walk(b) {
  await b.evaluate("(() => { for (const e of document.querySelectorAll('*')) if (e.scrollTop || e.scrollLeft) { e.scrollTop = 0; e.scrollLeft = 0; } })()");
  const should = new Map(await b.evaluate(`(${tabbable})()`)), found = [], got = new Set();
  await b.evaluate("(document.querySelector('dialog[open] button, .pop:popover-open button') || document.querySelector('#bar button:not([hidden])')).focus()");
  const first = await b.evaluate(`(${focus})()`);
  got.add(first.mark);
  for (const why of first.why) found.push(`${first.text}: ${why}`);
  for (let n = 0; n < 500; n++) {
    await b.key('Tab', 'Tab', 9);
    const r = await b.evaluate(`(${focus})()`);
    if (!r || got.has(r.mark)) break;
    got.add(r.mark);
    if (r.why.length) found.push(`${r.text}: ${r.why.join('; ')}`);
  }
  for (const [mark, text] of should) if (!got.has(mark)) found.push(`${text}: Tab does not reach it`);
  return found;
}

/// One state of one page in one size, language and theme. Answers the faults of each kind.
async function look(b, scene, [w, h], language, theme, shot) {
  const clips = makeClips(language), result = { other: [], wide: [], reach: [], tab: [] };
  await b.open({ language, theme, page: scene.page, rows: !!scene.rows, clips, edits: scene.edit ? makeItems(language, clips[0].id) : {} }, w, h);
  for (const step of scene.steps || []) { await b.evaluate(step); await new Promise(r => setTimeout(r, 120)); }
  if (scene.scroll) await b.evaluate(`(() => { const s = document.getElementById(${JSON.stringify(scene.scroll)}); s.scrollTop = Math.min(400, s.scrollHeight - s.clientHeight); })()`);
  const unmocked = await b.evaluate('window.__unmocked'), toasts = await b.evaluate("document.querySelector('#toasts').children.length");
  if (unmocked.length) result.other.push(`the made-up main process lacks: ${unmocked.join(', ')}`);
  if (toasts) result.other.push('a message is on the screen');
  result.other.push(...b.errors.splice(0).map(e => 'script error: ' + e.split('\n')[0]));
  if (shot) await writeFile(shot, Buffer.from((await b.call('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  result.wide = await b.evaluate(`(${audit})('wide')`);
  result.reach = await b.evaluate(`(${audit})('reach')`);
  // A page that was scrolled is not walked: Tab begins at the top, so the same controls are walked in the page that is not.
  if (!scene.scroll) result.tab = await walk(b);
  return result;
}

const only = args.only, rows = [];
if (args.shots) await mkdir(args.shots, { recursive: true });
const b = await start({ web });
try {
  for (const [name, scene] of Object.entries(SCENES)) {
    if (only && !name.includes(only) || scene.known && !args.all) continue;
    for (const size of SIZES) for (const language of LANGUAGES) {
      const row = { name, size: size.join('x'), language, other: [], wide: [], reach: [], tab: [] };
      for (const theme of THEMES) {
        const r = await look(b, scene, size, language, theme, args.shots && join(args.shots, `${name}-${row.size}-${language}-${theme}.png`));
        for (const k of ['other', 'wide', 'reach', 'tab']) row[k].push(...r[k].map(x => `${theme}: ${x}`));
      }
      rows.push(row);
      const n = row.other.length + row.wide.length + row.reach.length + row.tab.length;
      console.log(`${n ? 'FAIL' : 'ok  '} ${name} ${row.size} ${language}: reach ${row.reach.length}, tab ${row.tab.length}, wide ${row.wide.length}${row.other.length ? ', other ' + row.other.length : ''}`);
      for (const line of [...row.other, ...row.reach, ...row.tab, ...row.wide].slice(0, Number(args.lines ?? 4))) console.log('      ' + line);
    }
  }
} finally {
  await b.close();
}
const failed = rows.filter(r => r.other.length + r.wide.length + r.reach.length + r.tab.length);
if (args.json) await writeFile(args.json, JSON.stringify(rows, null, 1));
console.log(`\n${rows.length - failed.length} of ${rows.length} states are fine, ${failed.length} fail`);
process.exitCode = failed.length ? 1 : 0;

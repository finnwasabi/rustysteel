// Run with Node 24 (or Node 20 --experimental-websocket) and Chrome.
// Optional --web=... exercises exactly the same fixture against an earlier web tree.
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { start, makeClips, until } from './small-window-harness.mjs';

const web = resolve(process.argv.find(a => a.startsWith('--web='))?.slice(6) || join(dirname(fileURLToPath(import.meta.url)), '../web'));
const themes = ['dark', 'light'], languages = ['en', 'vi'];
const pause = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
const result = (what, size, lang, theme, okay, evidence) => {
  if (okay) passed++; else failed++;
  console.log(what, size.join('x'), lang, theme, okay ? 'PASS' : 'FAIL', JSON.stringify(evidence));
};
const b = await start({ web });
try {
  const open = async (size, language, theme, rows = false) => {
    await b.open({ page: 'moments', clips: makeClips(language, 15), edits: {}, rows, language, theme }, ...size);
  };
  const diagnostics = async () => ({ unmocked: await b.evaluate('window.__unmocked'), scriptErrors: b.errors.splice(0) });
  const clean = d => !d.unmocked.length && !d.scriptErrors.length;
  const wheel = async selector => {
    const [x, y] = await b.evaluate(`(() => {
      const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
      return [Math.max(3, Math.min(innerWidth - 3, r.x + r.width / 2)), Math.max(3, Math.min(innerHeight - 3, r.y + 10))];
    })()`);
    await b.call('Input.dispatchMouseEvent', { type: 'mouseWheel', x, y, deltaX: 0, deltaY: 1000 });
    await pause(160);
  };
  const controls = (box, selector) => b.evaluate(`(() => {
    const p = document.querySelector(${JSON.stringify(box)}), rect = p.getBoundingClientRect();
    const hits = [...p.querySelectorAll(${JSON.stringify(selector)})].map(e => {
      const r = e.getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2, hit = document.elementFromPoint(x, y);
      return r.height > 0 && x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom && (hit === e || e.contains(hit));
    });
    return { hits, position: [rect.top, rect.bottom], viewport: innerHeight, scroll: [p.scrollTop, p.clientHeight, p.scrollHeight] };
  })()`);
  for (const size of [[667, 427], [853, 440], [960, 500], [1360, 860]]) for (const language of languages) for (const theme of themes) {
    await open(size, language, theme);
    await b.evaluate("[...document.querySelectorAll('#moments .clip .tick')].slice(0,4).forEach(e=>e.click()); document.querySelector('.choosing button.main').click()");
    await until(() => b.evaluate("!!document.querySelector('dialog.montage[open]')"));
    const before = await controls('dialog.montage', '.buttons button');
    if (!before.hits.every(Boolean)) await wheel('.montage .options');
    const after = await controls('dialog.montage', '.buttons button');
    const montageDiag = await diagnostics();
    result('montage', size, language, theme, clean(montageDiag) && after.hits.length === 2 && after.hits.every(Boolean), { before, after, montageDiag });

    await open(size, language, theme);
    await b.evaluate("document.querySelector('#moments .capture .facts').click()");
    await until(() => b.evaluate("!!document.querySelector('.pop.wide:popover-open')"));
    const qualityBefore = await controls('.pop.wide:popover-open', 'select');
    await wheel('.pop.wide:popover-open');
    const qualityAfter = await controls('.pop.wide:popover-open', 'p:last-child');
    const within = qualityAfter.position[0] >= -1 && qualityAfter.position[1] <= qualityAfter.viewport + 1;
    const qualityDiag = await diagnostics();
    result('quality', size, language, theme, clean(qualityDiag) && within && qualityAfter.hits.length === 1 && qualityAfter.hits[0] && qualityBefore.hits.length === 4 && qualityBefore.hits.every(Boolean), { before: qualityBefore, after: qualityAfter, qualityDiag });
  }

  for (const size of [[901, 480], [960, 500], [961, 640], [1024, 640], [1360, 860]]) for (const language of languages) for (const theme of themes) {
    for (const selected of size[0] > 960 ? [true, false] : [true]) {
      await open(size, language, theme);
      const bar = selected ? '.choosing' : '.lib';
      if (selected) await b.evaluate("[...document.querySelectorAll('#moments .clip .tick')].slice(0,4).forEach(e=>e.click())");
      const initial = await b.evaluate(`(() => {
        const p = document.querySelector('#moments'), sticky = document.querySelector(${JSON.stringify(bar)}), target = [...p.querySelectorAll('.clip .tick')][4];
        const next = [...target.closest('.clip').querySelectorAll('button')][2];
        p.scrollTop = Math.min(p.scrollHeight - p.clientHeight, p.scrollTop + target.getBoundingClientRect().y - 60);
        const r = sticky.getBoundingClientRect(), t = target.getBoundingClientRect();
        p.scrollTop += t.y + t.height / 2 - (r.y + r.height / 2);
        next.focus({preventScroll:true});
        const centered = target.getBoundingClientRect(), at = document.elementFromPoint(centered.x + centered.width / 2, centered.y + centered.height / 2);
        return { label: target.getAttribute('aria-label'), covered: !!at?.closest(${JSON.stringify(bar)}) };
      })()`);
      await b.key('Tab', 'Tab', 9, true);
      const after = await b.evaluate(`(() => {
        const e = document.activeElement, r = e.getBoundingClientRect(), hit = document.elementFromPoint(r.x + r.width/2,r.y + r.height/2);
        return { label: e.getAttribute('aria-label'), hit: hit === e || e.contains(hit), coveredBy: hit?.closest('.choosing,.lib')?.className || null };
      })()`);
      const reverseDiag = await diagnostics();
      result(selected ? 'reverse-selection' : 'reverse-library', size, language, theme, clean(reverseDiag) && initial.covered && after.label === initial.label && after.hit, { initial, after, reverseDiag });
      // Focus moves between sticky toolbar buttons without jumping the underlying list.
      const count = await b.evaluate(`(() => {
        const p = document.querySelector('#moments'), buttons = [...document.querySelector(${JSON.stringify(bar)}).querySelectorAll('button:not([disabled]),input:not([disabled]),select:not([disabled])')];
        p.scrollTop = Math.min(500, p.scrollHeight - p.clientHeight);
        buttons[0].focus({preventScroll:true});
        return buttons.length;
      })()`);
      const steps = [];
      for (let i = 1; i < count; i++) {
        const before = await b.evaluate("document.querySelector('#moments').scrollTop");
        await b.key('Tab', 'Tab', 9);
        const focused = await b.evaluate(`(() => {
          const e = document.activeElement, r = e.getBoundingClientRect(), hit = document.elementFromPoint(r.x + r.width/2, r.y + r.height/2);
          return { scroll: document.querySelector('#moments').scrollTop, reachable: hit === e || e.contains(hit) };
        })()`);
        steps.push({ before, ...focused });
      }
      const toolbarDiag = await diagnostics();
      result(selected ? 'focus-selection-toolbar' : 'focus-library-toolbar', size, language, theme, clean(toolbarDiag) && steps.length === count - 1 && steps.every(x => x.reachable && Math.abs(x.scroll - x.before) <= 1), { steps, toolbarDiag });
    }
  }
} finally {
  await b.close();
}
console.log(`${passed} passed, ${failed} failed`);
process.exitCode = failed ? 1 : 0;

// A short same-theme cover during the intentional reload; never a captured desktop or
// a cached image of someone's clips. It is idle (no timers or animations) at all other times.
const STORAGE = 'rustysteelLanguageSwitch';
let activeCover;
const bound = async (work, ms) => {
  let timer;
  try { await Promise.race([Promise.resolve(work).catch(() => {}), new Promise(done => { timer = setTimeout(done, ms); })]); }
  finally { clearTimeout(timer); }
};
const reduced = () => document.hidden || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
const animate = async (veil, from, to, duration) => {
  if (!veil?.animate || reduced()) return;
  let motion;
  try {
    motion = veil.animate([{ opacity: from }, { opacity: to }], { duration, easing: 'cubic-bezier(.2,.8,.2,1)', fill: 'both' });
    await bound(motion.finished, duration + 50);
  } catch { /* some WebView versions cannot animate; the covered reload still works */ }
  finally { motion?.cancel(); }
};

export async function reloadLanguage(language, current, view, labels, settled, failed = () => {}) {
  if (!current()) return;
  // The pure settings tests do not host a renderer. In a real document, the
  // cover and destination marker are required before navigation.
  const d = window.document, veil = d?.getElementById('language-curtain');
  if (!d) { location.reload(); return true; }
  if (!veil) return false;
  const root = d.documentElement, token = {};
  // A second selection can arrive just as the previous fade starts. Only the
  // newest cover may restore these controls; retain the original inert state.
  const cover = activeCover || { controls: [...d.querySelectorAll('#bar, #rail, main')] };
  cover.inert ||= cover.controls.map(e => e.inert);
  cover.token = token;
  activeCover = cover;
  const focus = () => {
    if (view?.focus === 'settings-language' && view.page === localStorage.page) d.getElementById(view.focus)?.focus({ preventScroll: true });
  };
  const reset = () => {
    if (activeCover?.token !== token) return;
    activeCover = undefined;
    delete root.dataset.languageTransition;
    cover.controls.forEach((e, i) => { e.inert = cover.inert[i]; });
    try { sessionStorage.removeItem(STORAGE); } catch { /* storage may be unavailable */ }
    const select = d.getElementById('settings-language');
    if (select && select.value === language) select.value = root.lang;
    focus();
    return true;
  };
  let leaving = false;
  try {
    root.dataset.languageTransition = 'leaving';
    cover.controls.forEach(e => { e.inert = true; });
    // No new keyboard/pointer edits can enter during the fade. Wait for any
    // durable edit queued between the reload guard and the cover.
    let flushed = false;
    const late = settled().then(() => { flushed = true; });
    await Promise.all([animate(veil, 0, 1, 100), bound(late, 1200)]);
    if (!current()) return;
    if (!flushed) {
      // A stalled write must not strand an inert window, but it is not safe to
      // reload either. Uncover the usable old page while the write settles.
      reset();
      await late;
      if (current()) return await reloadLanguage(language, current, view, labels, settled, failed);
      return;
    }
    // Without a confirmed destination marker, keep the coherent old renderer.
    // The preference was saved already; the user can choose it again or reopen.
    try {
      const marker = JSON.stringify({ language, view, labels });
      sessionStorage.setItem(STORAGE, marker);
      if (sessionStorage.getItem(STORAGE) !== marker) return false;
    } catch { return false; }
    location.reload();
    leaving = true;
    // If navigation is canceled by the browser, keep the old window usable.
    setTimeout(() => { if (reset()) failed(); }, 1600);
    return true;
  } finally {
    if (!leaving) reset();
  }
}

export async function revealLanguage(transition) {
  const d = document, root = d.documentElement, veil = d.getElementById('language-curtain');
  // Vietnamese fonts are separate local subsets. Give them a chance to settle
  // before revealing line wraps, but do not block a visible app indefinitely.
  if (d.fonts?.ready) await bound(d.fonts.ready, 360);
  root.dataset.languageTransition = 'revealing';
  const view = transition.view;
  const samePlace = () => view && view.page === localStorage.page && view.section === localStorage.settingsSection;
  if (samePlace()) {
    const page = d.getElementById(view.page);
    if (page && !page.hidden && Number.isFinite(view.scroll)) page.scrollTop = Math.max(0, view.scroll);
  }
  await animate(veil, 1, 0, 140);
  delete root.dataset.languageTransition;
  // Visibility has now changed even in reduced-motion mode. Do not steal focus
  // if the user has already moved it to another control.
  if (samePlace() && view.focus === 'settings-language' && !d.hidden) {
    // A reload can finish the browser's own focus reset just after our modules
    // resolve, especially without a fade. Restore after the new frame has painted.
    await bound(new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))), 80);
    if (samePlace() && d.activeElement === d.body) d.getElementById(view.focus)?.focus({ preventScroll: true });
  }
}
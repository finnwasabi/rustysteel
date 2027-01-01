// Use the tray's resolved theme before CSS loads. A language reload keeps the current selection.
const root = document.documentElement;
const reload = performance.getEntriesByType('navigation')[0]?.type === 'reload';
const ground = window.rustySteelLight ? 'light' : 'dark';
const preference = reload ? localStorage.theme || '' : window.rustySteelTheme ?? ground;
root.dataset.theme = reload ? preference : ground;
// The resolved ground is only for first paint. A backend that has not
// answered yet must not turn Follow Windows into a stored explicit theme.
root.dataset.themePreference = preference;

// Unlike cold startup, the existing HWND is already visible after a language
// reload. Cover the raw English HTML before CSS or modules can paint it.
let transition;
if (reload) {
  try {
    const raw = sessionStorage.getItem('rustysteelLanguageSwitch');
    if (raw) transition = JSON.parse(raw);
  } catch { /* a reload is covered even without session storage */ }
  transition ||= {};
  root.dataset.languageTransition = 'loading';
}

addEventListener('DOMContentLoaded', async () => {
  const opening = document.getElementById('opening'), retry = opening.querySelector('#opening-retry');
  const invoke = window.__TAURI__.core.invoke;
  const clearMarker = () => { try { sessionStorage.removeItem('rustysteelLanguageSwitch'); } catch { /* storage unavailable */ } };
  let shown, closing = false;
  // The language reload must not refocus a window the person has switched away from.
  // This window was shown by the previous document; only cold starts call native show.
  if (transition) {
    shown = Promise.resolve(true);
    const { loading, close, retry: retryLabel } = transition.labels || {};
    if (typeof loading === 'string') opening.querySelector('span').textContent = loading;
    if (typeof close === 'string') opening.querySelector('button').textContent = close;
    if (typeof retryLabel === 'string' && retry) retry.textContent = retryLabel;
  }
  const show = () => shown ??= (async () => {
    if (closing) return false;
    try {
      await invoke('window', { action: 'show' });
      return true;
    } catch {
      // A transient native failure must not leave a forever-invisible UI.
      // Retry once, then release the unusable window so the tray can reopen it.
      if (closing) return false;
      try {
        await invoke('window', { action: 'show' });
        return true;
      } catch {
        closing = true;
        await invoke('window', { action: 'gone' }).catch(() => {});
        return false;
      }
    }
  })();
  opening.querySelector('button').onclick = async () => {
    closing = true;
    try {
      await invoke('window', { action: 'close' });
      if (transition) clearMarker();
    }
    catch (e) { closing = false; opening.querySelector('span').textContent = String(e); }
  };
  // This is a deadline for stalled IPC or suspended frames, never a minimum delay.
  let ready = false;
  const slow = setTimeout(() => {
    opening.hidden = ready;
    show();
  }, 1200);
  try {
    const { initialize } = await import('./i18n.js');
    const configured = await initialize({ switching: !!transition, expected: transition?.language });
    const app = await import('./app.js');
    await app.ready;
    if (transition && !app.languageReady(configured)) throw Error('The background configuration is unavailable or has changed');
    ready = true;
    if (transition) {
      // Stop showing the progress pane while the opaque veil fades away.
      opening.hidden = true;
      const { revealLanguage } = await import('./language-transition.js');
      await revealLanguage(transition);
      clearMarker();
      if (!closing) app.windowReady();
    }
    opening.remove();
    // Give the populated page a rendering opportunity before exposing the HWND.
    if (!shown && !document.hidden) {
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    }
    await show();
    delete root.dataset.starting;
  } catch (error) {
    // The slow/error surface is the only visible UI until the translated page
    // is ready. Keep Close usable, and never reveal untranslated HTML on failure.
    const status = opening.querySelector('span');
    status.textContent = transition ? transition.labels?.error || 'The selected language could not be loaded. Try again or close and reopen RustySteel.' : String(error);
    status.title = String(error);
    opening.hidden = false;
    if (transition && retry) {
      retry.hidden = false;
      retry.onclick = () => {
        if (transition.language) {
          try {
            const marker = JSON.stringify(transition);
            sessionStorage.setItem('rustysteelLanguageSwitch', marker);
            if (sessionStorage.getItem('rustysteelLanguageSwitch') !== marker) return;
          } catch { return; } // keep the closable error page, never lose the intended language
        }
        try { location.reload(); } catch (e) { status.title = String(e); }
      };
    }
    await show();
  } finally {
    clearTimeout(slow);
  }
}, { once: true });

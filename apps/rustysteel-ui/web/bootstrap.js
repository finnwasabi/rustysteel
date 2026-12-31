// Use the tray's resolved theme before CSS loads. A language reload keeps the current selection.
const root = document.documentElement;
const reload = performance.getEntriesByType('navigation')[0]?.type === 'reload';
const ground = window.rustySteelLight ? 'light' : 'dark';
const preference = reload ? localStorage.theme || '' : window.rustySteelTheme ?? ground;
root.dataset.theme = reload ? preference : ground;
// The resolved ground is only for first paint. A backend that has not
// answered yet must not turn Follow Windows into a stored explicit theme.
root.dataset.themePreference = preference;

addEventListener('DOMContentLoaded', async () => {
  const opening = document.getElementById('opening');
  const invoke = window.__TAURI__.core.invoke;
  let shown, closing = false;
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
    try { await invoke('window', { action: 'close' }); }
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
    await initialize();
    const app = await import('./app.js');
    await app.ready;
    ready = true;
    opening.remove();
    // Give the populated page a rendering opportunity before exposing the HWND.
    if (!shown && !document.hidden) {
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    }
    await show();
    delete root.dataset.starting;
  } catch (error) {
    opening.querySelector('span').textContent = String(error);
    opening.hidden = false;
    await show();
  } finally {
    clearTimeout(slow);
  }
}, { once: true });

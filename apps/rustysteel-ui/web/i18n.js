// Offline locale catalog: the native side embeds locales.json and sends it once at startup.
// English fallbacks also keep the window usable if the backend is unavailable.
let language = 'en';
let catalog = { languages: [{ id: 'en', name: 'English' }, { id: 'vi', name: 'Tiếng Việt' }, { id: 'tr', name: 'Türkçe' }], messages: {} };

let beforeReload = async () => {};
let turn = 0, pending = 0, savedLanguage = { id: language, turn: 0 };
export const setReloadGuard = guard => { beforeReload = guard; };

export const currentLanguage = () => language;
export const languages = () => catalog.languages.map(({ id, name }) => [id, name]);
export function chooseLanguage(data, id) {
  if (data?.languages?.some(l => l.id === 'en') && data.messages?.en) catalog = data;
  language = catalog.languages.some(l => l.id === id) ? id : 'en';
  savedLanguage = { id: language, turn };
  if (globalThis.document?.documentElement) document.documentElement.lang = language;
}

// Parameter names are stable and independent of language; insert literally, not as markup.
export function t(key, fallback, args = {}) {
  const template = catalog.messages[language]?.[key] ?? catalog.messages.en?.[key] ?? fallback;
  return template.replace(/\{([a-zA-Z_][\w]*)\}/g, (all, name) => Object.hasOwn(args, name) ? String(args[name]) : all);
}
export function count(key, fallback, n, args = {}) {
  const form = new Intl.PluralRules(language).select(n);
  const candidate = `${key}.${form}`;
  const actual = catalog.messages[language]?.[candidate] || catalog.messages.en?.[candidate] ? candidate : `${key}.other`;
  return t(actual, fallback, { ...args, n: new Intl.NumberFormat(language).format(n) });
}

// Both first-run and later changes await persistence before refreshing the WebView.
// A rejected save never changes the active language or reloads the UI.
export async function saveLanguage(id, save, settled, reload) {
  if (!catalog.languages.some(l => l.id === id)) return false;
  // Config changes are serialized by change(). If several selections arrive before
  // persistence finishes, only the newest successful one may reload the window.
  const mine = ++turn;
  pending++;
  let ok;
  try {
    ok = await save(id);
    if (ok && mine > savedLanguage.turn) savedLanguage = { id, turn: mine };
  } finally { pending--; }
  if (pending || !ok && savedLanguage.id === language) return !!ok;
  const now = turn, destination = savedLanguage.id;
  const current = () => !pending && turn === now && savedLanguage.id === destination && destination !== language;
  await settled();
  if (current()) {
    const view = await beforeReload();
    if (current()) {
      const strings = catalog.messages[destination] || catalog.messages.en || {};
      const reloaded = await reload(destination, current, view, {
        loading: strings['settings.loading'] || 'Loading…',
        close: strings['window.close'] || 'Close',
        retry: strings['settings.try_again'] || 'Try again',
        error: strings['language.reload_failed'] || 'The selected language could not be loaded. Try again or close and reopen RustySteel.',
      });
      if (reloaded === false) return false;
    }
  }
  return !!ok;
}

export async function initialize({ switching = false, expected } = {}) {
  let configured;
  try {
    const invoke = window.__TAURI__.core.invoke;
    const data = await invoke('locale_catalog');
    let choice = data.language;
    if (switching) {
      // locale_catalog deliberately falls back to the Windows language when
      // the background process is offline. Its successful response alone is
      // not proof of the preference. Read the live config before translating.
      if (!data?.catalog?.languages?.some(l => l.id === 'en') || !data.catalog.messages?.en) throw Error('Locale catalog unavailable');
      const answer = await invoke('ask', { request: { type: 'get_config' } });
      if (answer?.type !== 'config' || !answer.config?.general) throw Error('Language preference unavailable');
      configured = answer.config.general.language || '';
      if (expected && configured !== expected) throw Error('The saved language has changed');
      choice = configured || choice;
      if (!data.catalog.languages.some(l => l.id === choice) || !data.catalog.messages[choice]) throw Error('Locale catalog unavailable');
    }
    chooseLanguage(data.catalog, choice);
  } catch (error) {
    // A normal cold start can fall back to English while the backend is unavailable.
    // During an explicit language switch, do not expose a misleading mixed-language page.
    if (switching) throw error;
    chooseLanguage(null, 'en');
  }
  for (const element of document.querySelectorAll('[data-i18n]')) {
    element.textContent = t(element.dataset.i18n, element.textContent);
  }
  for (const element of document.querySelectorAll('[data-i18n-aria]')) {
    element.setAttribute('aria-label', t(element.dataset.i18nAria, element.getAttribute('aria-label')));
  }
  return configured;
}

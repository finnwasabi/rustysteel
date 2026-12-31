// Offline locale catalog: the native side embeds locales.json and sends it once at startup.
// English fallbacks also keep the window usable if the backend is unavailable.
let language = 'en';
let catalog = { languages: [{ id: 'en', name: 'English' }, { id: 'vi', name: 'Tiếng Việt' }], messages: {} };

let beforeReload = async () => {};
export const setReloadGuard = guard => { beforeReload = guard; };

export const currentLanguage = () => language;
export const languages = () => catalog.languages.map(({ id, name }) => [id, name]);
export function chooseLanguage(data, id) {
  if (data?.languages?.some(l => l.id === 'en') && data.messages?.en) catalog = data;
  language = catalog.languages.some(l => l.id === id) ? id : 'en';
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
  if (!await save(id)) return false;
  await settled();
  if (id !== language) {
    await beforeReload();
    reload();
  }
  return true;
}

export async function initialize() {
  try {
    const data = await window.__TAURI__.core.invoke('locale_catalog');
    chooseLanguage(data.catalog, data.language);
  } catch {
    chooseLanguage(null, 'en');
  }
  for (const element of document.querySelectorAll('[data-i18n]')) {
    element.textContent = t(element.dataset.i18n, element.textContent);
  }
  for (const element of document.querySelectorAll('[data-i18n-aria]')) {
    element.setAttribute('aria-label', t(element.dataset.i18nAria, element.getAttribute('aria-label')));
  }
}

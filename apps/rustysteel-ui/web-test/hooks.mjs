// Gives the real sonar.js the stubbed host in place of the modules next to it.
const STUBS = /^\.\/(ui|presets|settings|setup|fit|voice|changer|meter|icons)\.js$/;
const SONAR = /\/web\/(ui|sonar|setup|capture-controls|capture-devices|monitor-previews|settings|changer)\.js(\?.*)?$/;
const SETTINGS = /\/web\/settings\.js(\?.*)?$/;
const RECORDING = /\/web\/(recording|i18n|language-transition)\.js$/;
export function resolve(specifier, context, nextResolve) {
  // Settings tests exercise the actual updater/recovery controls, not a fake setup.js.
  if (specifier === './setup.js' && SETTINGS.test(context.parentURL ?? '')) return nextResolve(specifier, context);
  if (STUBS.test(specifier) && SONAR.test(context.parentURL ?? '')) return { url: new URL('./host.mjs', import.meta.url).href, shortCircuit: true };
  return nextResolve(specifier, context);
}
export function load(url, context, nextLoad) {
  return nextLoad(url, SONAR.test(url) || RECORDING.test(url) ? { ...context, format: 'module' } : context);
}

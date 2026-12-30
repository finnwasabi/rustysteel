// Gives the real sonar.js the stubbed host in place of the modules next to it.
const STUBS = /^\.\/(ui|presets|settings|setup|fit|voice|changer|meter|icons)\.js$/;
const SONAR = /\/web\/(sonar|setup|capture-controls)\.js(\?.*)?$/;
const RECORDING = /\/web\/recording\.js$/;
export function resolve(specifier, context, nextResolve) {
  if (STUBS.test(specifier) && SONAR.test(context.parentURL ?? '')) return { url: new URL('./host.mjs', import.meta.url).href, shortCircuit: true };
  return nextResolve(specifier, context);
}
export function load(url, context, nextLoad) {
  return nextLoad(url, SONAR.test(url) || RECORDING.test(url) ? { ...context, format: 'module' } : context);
}

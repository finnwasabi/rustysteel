// Loads the real modules of the page. Only the pictures, and the pages beside the frame, are left out.
const WEB = /\/web\/[^/]+\.js(\?.*)?$/, FRAME = /\/web\/app\.js(\?.*)?$/, SHARE = /\/web\/share\.js(\?.*)?$/;
const ICONS = 'export const icon = () => "";';
const PAGE = 'export const show = () => {}, listen = show, review = show, welcome = show, saved = async () => {};';
const MOMENTS = 'export const address = () => "", call = async () => {}, clock = () => "0:00", details = async () => ({}), edit = async () => true, fails = () => () => {}, fill = () => {}, library = { clips: [] }, load = async () => {}, lost = async () => false, megabytes = () => "1 MB", refuse = () => false, renew = () => {}, saveWaiting = async () => true, show = async () => {}, stale = () => false, want = () => 0;';
const source = code => ({ url: `data:text/javascript,${encodeURIComponent(code)}`, shortCircuit: true });
export function resolve(specifier, context, nextResolve) {
  const from = context.parentURL ?? '';
  if (specifier === './icons.js' && WEB.test(from)) return source(ICONS);
  if (/^\.\/(home|sonar|board|moments|settings|review)\.js$/.test(specifier) && FRAME.test(from)) return source(PAGE);
  if (specifier === './moments.js' && SHARE.test(from)) return source(MOMENTS);
  return nextResolve(specifier, context);
}
export function load(url, context, nextLoad) {
  return nextLoad(url, WEB.test(url) ? { ...context, format: 'module' } : context);
}

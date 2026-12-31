import { t as tr } from './i18n.js';
import { invoke, make, redraw, state, unseen } from './ui.js';
import { masterRecordingEnabled } from './recording.js';
import { screenName, setCaptureDevice } from './capture-devices.js';

const MAX_MONITORS = 16, MAX_BYTES = 240 * 240 * 4 + 54;
let nextToken = Date.now() * 1000, inFlight = false;
export function decodeMonitorPreviews(raw, count) {
  if (!Number.isInteger(count) || count < 1 || count > MAX_MONITORS) throw Error('Invalid monitor count');
  const data = new Uint8Array(raw), view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  if (data.length > count * (MAX_BYTES + 4)) throw Error('Invalid previews');
  let offset = 0;
  const frames = [];
  for (let i = 0; i < count; i++) {
    if (offset + 4 > data.length) throw Error('Incomplete preview');
    const len = view.getUint32(offset, true); offset += 4;
    if (len > MAX_BYTES || offset + len > data.length || (len && (len < 54 || data[offset] !== 66 || data[offset+1] !== 77))) throw Error('Invalid preview');
    if (len) {
      const w = view.getInt32(offset + 18, true), h = Math.abs(view.getInt32(offset + 22, true));
      if (w < 1 || w > 240 || h < 1 || h > 240 || len !== 54 + w*h*4 || view.getUint32(offset+2,true) !== len ||
          view.getUint32(offset+10,true) !== 54 || view.getUint32(offset+14,true) !== 40 || view.getUint16(offset+26,true) !== 1 ||
          view.getUint16(offset+28,true) !== 32 || view.getUint32(offset+30,true) !== 0) throw Error('Invalid preview image');
    }
    frames.push(len ? data.slice(offset, offset + len) : null);
    offset += len;
  }
  if (offset !== data.length) throw Error('Unexpected preview data');
  return frames;
}

// The normal device dropdown never snapshots anything. Only this explicit, local request does.
export function monitorPreview(screens, selected, close, registerDispose = () => {}) {
  const list = screens?.filter(([id]) => !!id).filter(([id], i, all) => all.findIndex(([other]) => other === id) === i).slice(0, MAX_MONITORS) ?? [];
  const allowed = () => {
    const phase = state.status?.screen_recording?.phase;
    return !!state.config && phase !== 'saving' &&
      masterRecordingEnabled(state.config.capture, state.status?.manual_desktop_capture || phase === 'recording');
  };
  const label = tr('monitor-preview.show', 'Preview screens');
  const hideLabel = tr('monitor-preview.hide', 'Hide previews');
  const privacy = make('p', { className: 'dim', textContent: tr('monitor-preview.privacy', 'One still of the visible content on each screen, only when requested. These stills are not saved separately. Visible previews may appear in an ongoing screen recording.') });
  const message = make('p', { role: 'status', className: 'dim', hidden: true });
  const cards = make('div', { className: 'monitor-preview-grid', hidden: true });
  let epoch = 0, pending = 0, showing = false, urls = [], owner, lifetime;
  const clear = () => {
    ++epoch; showing = false;
    lifetime?.abort(); lifetime = undefined;
    if (pending) { invoke('cancel_monitor_previews', { token: pending }).catch(() => {}); pending = 0; }
    cards.replaceChildren(); cards.hidden = true;
    for (const url of urls) URL.revokeObjectURL(url);
    urls = [];
    message.hidden = true; privacy.hidden = false;
    button.textContent = label;
    button.ariaExpanded = 'false';
  };
  const button = make('button', { className: 'monitor-preview-toggle', textContent: label, type: 'button', ariaExpanded: 'false', disabled: !allowed() || !list.length,
    onclick: async () => {
      if (showing) { clear(); return; }
      if (!allowed() || !list.length || inFlight || unseen()) return;
      const pop = button.closest('[popover]');
      if (!pop?.matches(':popover-open')) return;
      owner = pop;
      // Native hide/minimize may leave a WebView popover open. Dispose sensitive
      // images and pending work on either lifecycle event, not just popover close.
      lifetime = new AbortController();
      const options = { signal: lifetime.signal };
      owner.addEventListener('toggle', e => { if (e.newState === 'closed') clear(); }, options);
      addEventListener('away', e => { if (e.detail) clear(); }, options);
      addEventListener('blur', clear, options);
      addEventListener('monitor-preview-clear', clear, options);
      document.addEventListener('visibilitychange', () => { if (document.hidden) clear(); }, options);
      const request = ++epoch, token = ++nextToken;
      pending = token; inFlight = true;
      showing = true; button.textContent = hideLabel; button.ariaExpanded = 'true';
      message.hidden = false; privacy.hidden = true; message.textContent = tr('monitor-preview.loading', 'Taking one local snapshot per screen…');
      try {
        const result = decodeMonitorPreviews(await invoke('monitor_previews', { ids: list.map(([id]) => id), token }), list.length);
        if (request !== epoch || !owner.matches(':popover-open') || !allowed() || unseen()) { if (request === epoch) clear(); return; }
        const built = list.map(([id, w, h, primary], i) => {
          const frame = result[i];
          const name = screenName(id), chosen = selected ? id === selected : primary;
          const image = frame ? make('img', { alt: '', src: URL.createObjectURL(new Blob([frame], { type: 'image/bmp' })) }) : make('span', { className: 'monitor-preview-unavailable', textContent: tr('monitor-preview.unavailable', 'Preview unavailable') });
          if (frame) urls.push(image.src);
          return make('button', { type: 'button', className: 'monitor-preview-card', ariaPressed: String(chosen), onclick: () => chosen || setCaptureDevice('screen', id, close) },
            make('span', { className: 'monitor-preview-picture' }, image),
            make('b', { textContent: name + (primary ? tr('capture-devices.main_indicator', ' (main)') : '') }),
            make('span', { className: 'dim', textContent: `${w} × ${h}` }));
        });
        redraw(cards, ...built); cards.hidden = false;
        message.textContent = tr('monitor-preview.static', 'Still images only. Cleared when you close this menu.');
      } catch (_) {
        if (request !== epoch) return;
        if (!owner.matches(':popover-open') || !allowed() || unseen()) { clear(); return; }
        message.textContent = tr('monitor-preview.failed', 'Screen previews are unavailable. You can still choose a screen above.');
      } finally { inFlight = false; if (pending === token) pending = 0; }
    } });
  registerDispose(clear);
  return make('div', { className: 'monitor-previews' }, button,
    privacy, message, cards);
}

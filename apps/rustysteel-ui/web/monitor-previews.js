import { t as tr } from './i18n.js';
import { invoke, make, state, unseen } from './ui.js';
import { masterRecordingEnabled } from './recording.js';

const MAX_MONITORS = 16, MAX_BYTES = 240 * 240 * 4 + 54;
let nextToken = Date.now() * 1000, previous = Promise.resolve();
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


// Only the actual selected monitor (or Windows' current primary) gets one local still.
// Never substitute a different monitor for an explicitly selected disconnected one.
export function selectedMonitor(screens, selected) {
  return (screens ?? []).find(([id, , , primary]) => id && (selected ? id === selected : primary));
}
export function monitorPreview(screens, selected, owner, registerDispose = () => {}) {
  const monitor = selectedMonitor(screens, selected);
  const allowed = () => !!state.config && !state.status?.screen_recording &&
    masterRecordingEnabled(state.config.capture, state.status?.manual_desktop_capture);
  const picture = make('div', { className: 'monitor-preview-picture' });
  const message = make('span', { className: 'monitor-preview-caption', role: 'status', textContent: tr('monitor-preview.selected_loading', 'Loading preview…') });
  const panel = make('div', { className: 'monitor-preview', hidden: !allowed() || !monitor }, picture, message);
  let disposed = false, pending = 0, url;
  const lifetime = new AbortController(), options = { signal: lifetime.signal };
  const clear = () => {
    if (disposed) return;
    disposed = true; lifetime.abort();
    if (pending) invoke('cancel_monitor_previews', { token: pending }).catch(() => {});
    pending = 0;
    picture.replaceChildren();
    if (url) { URL.revokeObjectURL(url); url = undefined; }
    panel.hidden = true;
  };
  registerDispose(clear);
  if (panel.hidden) return panel;

  const visible = () => !disposed && owner?.matches(':popover-open') && allowed() && !unseen();
  owner.addEventListener('beforetoggle', e => { if (e.newState === 'closed') clear(); }, options);
  addEventListener('away', e => { if (e.detail) clear(); }, options);
  addEventListener('blur', clear, options);
  addEventListener('monitor-preview-clear', clear, options);
  document.addEventListener('visibilitychange', () => { if (document.hidden) clear(); }, options);
  // Serialize with a cancelling request from the previous selection/open. An
  // obsolete queued request checks the menu's lifetime before any native call.
  previous = previous.catch(() => {}).then(async () => {
    if (!visible()) { clear(); return; }
    const token = ++nextToken;
    pending = token;
    try {
      const [frame] = decodeMonitorPreviews(await invoke('monitor_previews', { ids: [monitor[0]], token }), 1);
      if (!visible()) { clear(); return; }
      if (!frame) throw Error('Unavailable');
      url = URL.createObjectURL(new Blob([frame], { type: 'image/bmp' }));
      picture.replaceChildren(make('img', { alt: '', src: url }));
      message.textContent = tr('monitor-preview.selected_static', 'Preview only · not saved');
    } catch (_) {
      if (!visible()) { clear(); return; }
      picture.replaceChildren();
      picture.hidden = true;
      message.textContent = tr('monitor-preview.unavailable', 'Preview unavailable');
    } finally { if (pending === token) pending = 0; }
  });
  return panel;
}

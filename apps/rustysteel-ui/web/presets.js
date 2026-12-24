// Presets as pictures, and the dialog that picks one.
import { ask, change, dialog, fail, make, once, question, search, square, state, text, toast } from './ui.js';

export const CHANNELS = [[1, 'Game', 'game'], [3, 'Chat', 'chat'], [4, 'Media', 'media'], [5, 'Aux', 'aux'], [2, 'Mic', 'mic']];
export const channel = number => CHANNELS.find(c => c[0] === number);

const known = new Map();
/// The list of a channel. It is kept until something here changes it.
export async function presets(number, fresh = false) {
  if (fresh || !known.has(number)) known.set(number, (await ask({ type: 'presets', channel: number })).presets);
  return known.get(number);
}
export const forget = () => known.clear();

const svg = (tag, attributes) => {
  const e = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const k in attributes) e.setAttribute(k, attributes[k]);
  return e;
};
export { svg };
/// The curve is the picture of a preset: it says more than any drawing could.
export function tile(preset, wide = 100, high = 100) {
  const s = svg('svg', { viewBox: `0 0 ${wide} ${high}`, preserveAspectRatio: 'none', 'aria-hidden': 'true' });
  const y = g => high / 2 - Math.max(-14, Math.min(14, g)) / 14 * high * 0.42;
  const curve = preset?.curve?.length ? preset.curve : [0, 0];
  s.append(svg('path', { class: 'base', d: `M0 ${high / 2}H${wide}` }),
    svg('path', { d: curve.map((g, i) => `${i ? 'L' : 'M'}${(i / (curve.length - 1) * wide).toFixed(1)} ${y(g).toFixed(1)}`).join('') }));
  return make('span', { className: 'tile' }, s);
}
export const origin = p => p.built_in ? 'SteelSeries preset' : 'My preset';

export const use = (number, id) => change(c => { c.sound[channel(number)[2]].preset = id; });

export const rename = p => question({ title: 'Rename preset', value: p.name, action: 'Rename' }).then(name => name && ask({ type: 'edit_preset', id: p.id, name })).catch(fail('Not renamed'));
export const star = p => ask({ type: 'edit_preset', id: p.id, favourite: !p.favourite }).catch(fail('Not changed'));
export async function copy(p) {
  const name = await question({ title: 'New preset', detail: `Starts with the settings of ${p.name}.`, value: `${p.name} copy`, action: 'Create preset' });
  if (!name) return;
  try { return (await ask({ type: 'copy_preset', id: p.id, name })).id; } catch (e) { fail('Not copied')(e); }
}
export async function remove(p) {
  if (await question({ title: `Delete ${p.name}?`, detail: 'Its settings are gone for good. Channels and games that use it are left without a preset.', action: 'Delete preset', bad: true })) {
    await ask({ type: 'delete_preset', id: p.id }).catch(fail('Not deleted'));
  }
}
export async function reset(p) {
  if (await question({ title: `Reset ${p.name}?`, detail: 'Your changes to this preset are lost. It goes back to how it was when it came here.', action: 'Reset preset', bad: true })) {
    await ask({ type: 'reset_preset', id: p.id }).catch(fail('Not reset'));
  }
}

const KIND = { description: 'RustySteel preset', accept: { 'application/json': ['.json'] } };
const cancelled = e => e.name === 'AbortError';
export async function toFile(p) {
  try {
    const file = await showSaveFilePicker({ suggestedName: `${p.name.replace(/[<>:"/\\|?*]/g, '')}.json`, types: [KIND] });
    const { data } = await ask({ type: 'get_preset', id: p.id });
    const out = await file.createWritable();
    await out.write(JSON.stringify({ rustysteel: 1, name: p.name, data }, null, 2));
    await out.close();
    toast('Preset saved to a file', file.name);
  } catch (e) { cancelled(e) || fail('Not saved to a file')(e); }
}
/// Answers the id of the last preset that came in.
export async function fromFile(number) {
  try {
    let id;
    for (const f of await showOpenFilePicker({ multiple: true, types: [KIND] })) {
      const r = JSON.parse(await (await f.getFile()).text());
      id = (await ask({ type: 'add_preset', name: r.name || f.name.replace(/\.json$/i, ''), channel: number, data: r.data || r })).id;
    }
    return id;
  } catch (e) { cancelled(e) || fail('This is not a preset file')(e); }
}

/// Answers the id that was picked, '' for none, or nothing.
export const pick = once(async (number, now, none) => {
  const all = await presets(number);
  return dialog('picker', close => {
    const list = make('div', { className: 'options' });
    const fill = wanted => list.replaceChildren(
      ...!wanted && none ? [make('button', { onclick: () => close(''), ariaPressed: !now }, tile(), text('cut', none))] : [],
      ...all.filter(p => p.name.toLowerCase().includes(wanted)).map(p => make('button', { onclick: () => close(p.id), ariaPressed: p.id === now }, tile(p), text('cut', p.name), p.favourite && make('i', { icon: 'star', className: 'starred' }))));
    fill('');
    setTimeout(() => list.querySelector('[aria-pressed=true]')?.scrollIntoView({ block: 'center' }));
    return [make('header', {}, make('h2', { textContent: `${channel(number)[1]} preset` }), square('close', 'Close', () => close())), search('Search presets', fill), list];
  });
});
export const nameOf = async (number, id) => (await presets(number)).find(p => p.id === id)?.name;
export { state };

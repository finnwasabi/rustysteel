import { t as tr } from './i18n.js';
// Presets as pictures, and the dialog that picks one.
import { ask, change, dialog, fail, make, once, question, search, square, state, text, toast } from './ui.js';

export const CHANNELS = [[1, 'Game', 'game'], [3, 'Chat', 'chat'], [4, 'Media', 'media'], [5, 'Aux', 'aux'], [2, 'Mic', 'mic']];
export const channel = number => CHANNELS.find(c => c[0] === number);

const known = new Map();
let revision = 0;
/// The list of a channel. It is kept until something here changes it.
export async function presets(number, fresh = false) {
  if (!fresh && known.has(number)) return known.get(number);
  const before = revision, all = (await ask({ type: 'presets', channel: number })).presets;
  // A delayed response from before a mutation must not restore its old list.
  if (before === revision) known.set(number, all);
  return all;
}
export const forget = () => { revision++; known.clear(); };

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
export const origin = p => p.built_in ? tr("presets.steelseries_preset", "SteelSeries preset") : tr("presets.my_preset", "My preset");

export const use = (number, id, when = () => true) => change(c => { if (when(c)) c.sound[channel(number)[2]].preset = id; });

const immediately = work => work();
export const rename = (p, order = immediately) => question({ title: tr("presets.rename_preset", "Rename preset"), value: p.name, action: tr("presets.rename", "Rename") }).then(name => name && order(() => ask({ type: 'edit_preset', id: p.id, name }))).catch(fail(tr("presets.not_renamed", "Not renamed")));
export const star = (p, order = immediately) => order(() => ask({ type: 'edit_preset', id: p.id, favourite: !p.favourite })).catch(fail(tr("presets.not_changed", "Not changed")));
export async function copy(p, order = immediately) {
  const name = await question({ title: tr("presets.new_preset", "New preset"), detail: tr("presets.starts_with_the_settings_of_value", "Starts with the settings of {preset}.", { preset: p.name }), value: `${p.name} copy`, action: tr("presets.create_preset", "Create preset") });
  if (!name) return;
  try { return (await order(() => ask({ type: 'copy_preset', id: p.id, name }))).id; } catch (e) { fail(tr("presets.not_copied", "Not copied"))(e); }
}
export async function remove(p, order = immediately) {
  if (await question({ title: tr("presets.delete_value", "Delete {name}?", { name: p.name }), detail: tr("presets.its_settings_are_gone_for_good_channels_and_games_that_use_it_are_left", "Its settings are gone for good. Channels and games that use it are left without a preset."), action: tr("presets.delete_preset", "Delete preset"), bad: true })) {
    await order(() => ask({ type: 'delete_preset', id: p.id })).catch(fail(tr("presets.not_deleted", "Not deleted")));
  }
}
export async function reset(p, order = immediately) {
  if (await question({ title: tr("presets.reset_value", "Reset {name}?", { name: p.name }), detail: tr("presets.your_changes_to_this_preset_are_lost_it_goes_back_to_how_it_was_when_i", "Your changes to this preset are lost. It goes back to how it was when it came here."), action: tr("presets.reset_preset", "Reset preset"), bad: true })) {
    await order(() => ask({ type: 'reset_preset', id: p.id })).catch(fail(tr("presets.not_reset", "Not reset")));
  }
}

const KIND = { description: tr("presets.rustysteel_preset", "RustySteel preset"), accept: { 'application/json': ['.json'] } };
const cancelled = e => e.name === 'AbortError';
export async function toFile(p, order = immediately) {
  try {
    const file = await showSaveFilePicker({ suggestedName: `${p.name.replace(/[<>:"/\\|?*]/g, '')}.json`, types: [KIND] });
    const { data } = await order(() => ask({ type: 'get_preset', id: p.id }));
    const out = await file.createWritable();
    await out.write(JSON.stringify({ rustysteel: 1, name: p.name, data }, null, 2));
    await out.close();
    toast(tr("presets.preset_saved_to_a_file", "Preset saved to a file"), file.name);
  } catch (e) { cancelled(e) || fail(tr("presets.not_saved_to_a_file", "Not saved to a file"))(e); }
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
  } catch (e) { cancelled(e) || fail(tr("presets.this_is_not_a_preset_file", "This is not a preset file"))(e); }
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
    return [make('header', {}, make('h2', { textContent: tr("presets.value_preset", "{channel} preset", { channel: channel(number)[1] }) }), square('close', tr("presets.close", "Close"), () => close())), search(tr("presets.search_presets", "Search presets"), fill), list];
  });
});
export const nameOf = async (number, id) => (await presets(number)).find(p => p.id === id)?.name;
export { state };

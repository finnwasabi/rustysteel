// Auto-clipping: which moments are saved without a key press.
import { change, choose, make, popover, state, text, toggle } from './ui.js';

/// Names as in `events.rs`
const GAMES = [
  ['VALORANT', [
    ['valorant_ace', 'Ace'],
    ['valorant_clutch', 'Clutch', 'You win the round as the last one alive.'],
    ['valorant_three_kills', 'Three or more kills in a round'],
    ['valorant_headshot', 'Headshot kill'],
    ['valorant_kill', 'Every kill'],
    ['valorant_round', 'Round won'],
  ]],
  ['League of Legends', [
    ['league_multikill', 'Double kill or better'],
    ['league_steal', 'Dragon, Herald or Baron stolen'],
    ['league_low_health', 'Kill with little health left', 'Less than 15% of your health.'],
    ['league_kill', 'Every kill'],
    ['league_win', 'Match won'],
  ]],
];

export function rules(anchor) {
  const now = state.config.capture.auto;
  const set = (name, on) => change(c => {
    const a = c.capture.auto;
    a.rules = on ? [...new Set([...a.rules, name])] : a.rules.filter(r => r !== name);
  });
  const keep = [[0, 'All of them'], [20, 'The newest 20'], [50, 'The newest 50'], [100, 'The newest 100'], [200, 'The newest 200']];
  if (!keep.some(k => k[0] === now.keep)) keep.push([now.keep, `The newest ${now.keep}`]);
  popover(anchor, 'wide rules', make('h2', { textContent: 'Auto-clipping' }),
    make('p', { className: 'dim', textContent: 'Saves these moments without a key press. Moments that follow each other share a clip.' }),
    ...GAMES.map(([game, all]) => make('section', {}, make('h3', { textContent: game }), ...all.map(([name, title, detail]) =>
      make('label', { className: 'row' }, make('div', {}, text('', title), detail && make('p', { textContent: detail })), toggle(title, now.rules.includes(name), on => set(name, on)))))),
    make('label', { className: 'stack' }, text('dim', 'Automatic clips to keep'), choose('Automatic clips to keep', keep, now.keep, v => change(c => { c.capture.auto.keep = Number(v); }))),
    make('p', { className: 'dim', textContent: 'Older ones go to the recycle bin. Clips with a star always stay.' }));
}

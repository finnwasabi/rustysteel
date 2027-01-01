import { t as tr } from './i18n.js';
// Auto-clipping: which moments are saved without a key press.
import { change, choose, make, popover, state, text, toggle } from './ui.js';

/// Names as in `events.rs`
const GAMES = [
  ['VALORANT', [
    ['valorant_ace', tr("auto.ace", "Ace")],
    ['valorant_clutch', tr("auto.clutch", "Clutch"), tr("auto.you_win_the_round_as_the_last_one_alive", "You win the round as the last one alive.")],
    ['valorant_three_kills', tr("auto.three_or_more_kills_in_a_round", "Three or more kills in a round")],
    ['valorant_headshot', tr("auto.headshot_kill", "Headshot kill")],
    ['valorant_kill', tr("auto.every_kill", "Every kill")],
    ['valorant_round', tr("auto.round_won", "Round won")],
  ]],
  ['League of Legends', [
    ['league_multikill', tr("auto.double_kill_or_better", "Double kill or better")],
    ['league_steal', tr("auto.dragon_herald_or_baron_stolen", "Dragon, Herald or Baron stolen")],
    ['league_low_health', tr("auto.kill_with_little_health_left", "Kill with little health left"), tr("auto.less_than_15_of_your_health", "Less than 15% of your health.")],
    ['league_kill', tr("auto.every_kill", "Every kill")],
    ['league_win', tr("auto.match_won", "Match won")],
  ]],
];

export function rules(anchor) {
  const now = state.config.capture.auto;
  const set = (name, on) => change(c => {
    const a = c.capture.auto;
    a.rules = on ? [...new Set([...a.rules, name])] : a.rules.filter(r => r !== name);
  });
  const keep = [[0, tr("auto.all_of_them", "All of them")], [20, tr("auto.the_newest_20", "The newest 20")], [50, tr("auto.the_newest_50", "The newest 50")], [100, tr("auto.the_newest_100", "The newest 100")], [200, tr("auto.the_newest_200", "The newest 200")]];
  if (!keep.some(k => k[0] === now.keep)) keep.push([now.keep, tr("auto.the_newest_value", "The newest {n}", { n: now.keep })]);
  popover(anchor, 'wide rules', make('h2', { textContent: tr("auto.auto_clipping", "Auto-clipping") }),
    make('p', { className: 'dim', textContent: tr("auto.saves_these_moments_without_a_key_press_moments_that_follow_each_other", "Saves these moments without a key press. Moments that follow each other share a clip.") }),
    ...GAMES.map(([game, all]) => make('section', {}, make('h3', { textContent: game }), ...all.map(([name, title, detail]) =>
      make('label', { className: 'row' }, make('div', {}, text('', title), detail && make('p', { textContent: detail })), toggle(title, now.rules.includes(name), on => set(name, on)))))),
    make('label', { className: 'stack' }, text('dim', tr("auto.automatic_clips_to_keep", "Automatic clips to keep")), choose(tr("auto.automatic_clips_to_keep", "Automatic clips to keep"), keep, now.keep, v => change(c => { c.capture.auto.keep = Number(v); }))),
    make('p', { className: 'dim', textContent: tr("auto.older_ones_go_to_the_recycle_bin_clips_with_a_star_always_stay", "Older verified automatic clips go to the recycle bin. Starred clips, clips from older versions, and files that no longer match their saved identity stay.") }));
}

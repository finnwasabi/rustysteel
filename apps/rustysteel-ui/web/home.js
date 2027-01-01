import { t as tr } from './i18n.js';
// Game profiles: each game brings its own preset for the Game channel, like QuickSet.
import { $, ask, change, dialog, empty, fail, hotkey, invoke, make, once, onRefresh, question, redraw, search, square, state, text, toggle } from './ui.js';
import { icon } from './icons.js';
import { pick, presets, tile } from './presets.js';

let chosen; // `exe` of the profile on show, '' is the desktop
let drawn, drawRun = 0, choiceRun = 0, loadFailed = false;
const loadFail = e => { if (!loadFailed) { loadFailed = true; fail(tr("home.profiles_not_loaded", "Profiles not loaded"))(e); } };

const pictures = new Map();
/// The icon of a program, or its first letter while there is none
function picture(game) {
  const box = make('span', { className: 'program' });
  if (!game.exe) { box.append(icon('screen')); return box; }
  box.textContent = game.name[0]?.toUpperCase() || '?';
  if (!pictures.has(game.exe)) {
    pictures.set(game.exe, invoke('program_icon', { path: game.exe }).then(b => URL.createObjectURL(new Blob([b], { type: 'image/bmp' })), () => undefined));
  }
  pictures.get(game.exe).then(src => src && box.replaceChildren(make('img', { src, alt: '' })));
  return box;
}

export function show() { drawn = undefined; draw(); }

const profile = (c, exe) => c.sound.profiles.games.find(g => g.exe === exe);

async function draw() {
  if ($('home').hidden || !state.config) return;
  const mine = ++drawRun; // also when nothing is redrawn, so an older load is dropped
  const p0 = state.config.sound.profiles, live0 = state.status.profile || '';
  if (chosen === undefined || (chosen && !profile(state.config, chosen))) chosen = live0;
  const now0 = JSON.stringify([p0, live0, chosen, state.config.sound.game.preset]);
  if (now0 === drawn) return;
  let all;
  try { all = await presets(1); }
  catch (e) {
    if (mine === drawRun && !$('home').hidden) loadFail(e);
    return;
  }
  if (mine !== drawRun || $('home').hidden || !state.config) return;
  loadFailed = false;
  const p = state.config.sound.profiles, live = state.status.profile || '';
  if (chosen === undefined || (chosen && !profile(state.config, chosen))) chosen = live;
  const now = JSON.stringify([p, live, chosen, state.config.sound.game.preset]);
  if (now === drawn) return;
  drawn = now;
  const games = [{ name: tr("home.desktop", "Desktop"), exe: '', preset: p.desktop, key: p.desktop_key }, ...p.games];
  const g = games.find(g => g.exe === chosen) || games[0], preset = all.find(x => x.id === g.preset);
  const exe = g.exe;
  const set = edit => change(c => {
    if (!exe) edit({ set preset(v) { c.sound.profiles.desktop = v; }, set key(v) { c.sound.profiles.desktop_key = v; } });
    else { const target = profile(c, exe); if (target) edit(target); }
  });
  const inUse = g.preset && g.preset === state.config.sound.game.preset;

  redraw($('home'),
    make('div', { className: 'head' }, make('h1', { textContent: tr("home.game_profiles", "Game profiles") })),
    make('p', { className: 'lead', textContent: tr("home.start_a_game_and_its_preset_goes_on_the_game_channel_by_itself_leave_i", "Start a game and its preset goes on the Game channel by itself. Leave it and the desktop preset comes back.") }),
    make('div', { className: 'box row profiles' }, make('div', {}, make('h3', { textContent: tr("home.follow_the_game_i_play", "Follow the game I play") }), make('p', { textContent: tr("home.looking_at_another_window_during_a_game_changes_nothing", "Looking at another window during a game changes nothing.") })),
      toggle(tr("home.follow_the_game_i_play", "Follow the game I play"), p.enabled, v => change(c => { c.sound.profiles.enabled = v; }))),
    make('div', { className: 'games', role: 'group', ariaLabel: tr("home.profiles", "Profiles") }, ...games.map(x => make('button', { ariaPressed: x.exe === chosen, onclick: () => { choiceRun++; chosen = x.exe; draw(); } },
      picture(x), text('cut', x.name), text('status', ...p.enabled && x.exe === live ? [make('i', { className: 'dot on' }), tr("home.live", "Live")] : []))),
      make('button', { className: 'add', onclick: add, icon: 'plus' }, text('', tr("home.add_a_game", "Add a game")))),
    make('div', { className: 'box profile', data: { channel: 'game' } },
      make('header', {}, picture(g), make('div', {}, make('h2', { className: 'cut', textContent: g.name }), make('p', { className: 'dim cut', textContent: g.exe || tr("home.while_no_game_is_running", "While no game is running") })),
        make('button', { textContent: inUse ? tr("home.in_use", "In use") : tr("home.use_now", "Use now"), disabled: !g.preset || inUse, onclick: () => ask({ type: 'use_profile', exe: g.exe }).then(show, fail(tr("home.not_switched", "Not switched"))) }),
        g.exe && square('bin', tr("home.remove_value", "Remove {name}", { name: g.name }), () => remove(exe))),
      make('div', { className: 'sound' }, tile(preset, 400, 140),
        make('div', {}, make('p', { className: 'dim', textContent: tr("home.preset_for_the_game_channel", "Preset for the Game channel") }), make('h2', { textContent: preset?.name || (g.exe ? tr("home.no_preset", "No preset") : tr("home.the_one_from_before_the_game", "The one from before the game")) }),
          make('div', { className: 'buttons' },
            make('button', { className: 'main', textContent: tr("home.choose_preset", "Choose preset"), onclick: async () => { const id = await pick(1, g.preset, g.exe ? tr("home.no_preset", "No preset") : tr("home.the_one_from_before_the_game", "The one from before the game")); if (id !== undefined) set(t => { t.preset = id; }); } }))),
        make('label', { className: 'stack' }, text('dim', tr("home.key_to_switch_by_hand", "Key to switch by hand")), hotkey(tr("home.key_for_value", "Key for {name}", { name: g.name }), () => (exe ? profile(state.config, exe)?.key : state.config.sound.profiles.desktop_key) ?? '', (c, v) => { if (!exe) c.sound.profiles.desktop_key = v; else { const target = profile(c, exe); if (target) target.key = v; } })))));
}

async function remove(exe) {
  const g = profile(state.config, exe);
  if (!g) return;
  if (await question({ title: tr("home.remove_value_2", "Remove {name}?", { name: g.name }), detail: tr("home.the_game_keeps_working_but_it_no_longer_changes_your_preset_the_preset", "The game keeps working, but it no longer changes your preset. The preset itself stays."), action: tr("home.remove_profile", "Remove profile"), bad: true })) {
    const saved = await change(c => { c.sound.profiles.games = c.sound.profiles.games.filter(x => x.exe !== g.exe); });
    if (saved === false) return;
    if (chosen === g.exe) chosen = '';
    const pic = pictures.get(g.exe);
    if (pic) { pictures.delete(g.exe); pic.then(src => src && URL.revokeObjectURL(src)); }
    await draw();
    // Its button is gone, and the keyboard would begin at the top of the window.
    if (!$('home').hidden && document.activeElement === document.body) $('home').querySelector('.games button')?.focus();
  }
}

const add = once(async () => {
  let found;
  try { found = (await ask({ type: 'games' })).games; } catch (e) { return fail(tr("home.games_not_found", "Games not found"))(e); }
  found = found.filter(g => !profile(state.config, g.exe));
  const g = await dialog('picker', close => {
    const list = make('div', { className: 'options' });
    const fill = wanted => {
      const shown = found.filter(g => g.name.toLowerCase().includes(wanted));
      list.replaceChildren(...shown.length ? shown.map(g => make('button', { onclick: () => close(g) }, picture(g), make('span', { className: 'two' }, text('cut', g.name), text('cut dim', g.exe)))) : [empty('search', tr("home.nothing_found", "Nothing found"), tr("home.start_the_game_then_open_this_list_again", "Start the game, then open this list again."))]);
    };
    fill('');
    return [make('header', {}, make('h2', { textContent: tr("home.add_a_game", "Add a game") }), square('close', tr("home.close", "Close"), () => close())), make('p', { textContent: tr("home.installed_games_and_programs_that_are_open_now", "Installed games, and programs that are open now.") }), search(tr("home.search_games", "Search games"), fill), list];
  });
  // Keep the new game's icon while its preset is being chosen.
  for (const [exe, picture] of pictures) if (exe !== g?.exe && !profile(state.config, exe)) {
    pictures.delete(exe);
    picture.then(src => src && URL.revokeObjectURL(src));
  }
  if (!g) return;
  const id = await pick(1, '', tr("home.no_preset", "No preset"));
  const pickRun = choiceRun;
  const saved = await change(c => { if (!profile(c, g.exe)) c.sound.profiles.games.push({ ...g, preset: id || '' }); });
  if (saved !== false && choiceRun === pickRun) { chosen = g.exe; await draw(); }
});

onRefresh(() => draw());

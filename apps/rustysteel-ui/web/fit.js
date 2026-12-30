import { t as tr } from './i18n.js';
// Finds the measured ears that suit the user, by listening to two of them at a time.
import { ask, change, choose, dialog, fail, make, square, state, text } from './ui.js';
import { icon } from './icons.js';
import { svg } from './presets.js';

/// Six that stand for the others: D1 is a dummy head made after many people, and from each of the rest one of these is not far.
const SOME = ['D1', 'H7', 'H12', 'H13', 'H14', 'H16'];
const STEP = 450; // ms, as in tones.rs
const ROUND = [[0, tr("fit.in_front", "In front")], [-30, tr("fit.in_front_right", "In front, right")], [-90, tr("fit.right", "Right")], [-150, tr("fit.behind_right", "Behind, right")], [150, tr("fit.behind_left", "Behind, left")], [90, tr("fit.left", "Left")], [30, tr("fit.in_front_left", "In front, left")]];
export const title = head => head === 'D1' ? tr("fit.standard", "Standard") : tr("fit.fit_value", "Fit {n}", { n: head.replace(/\D/g, '') });
export const HEAD = 'M32 6l5 9a18 18 0 0 1 12.5 14h2.5a3 3 0 0 1 3 3v6a3 3 0 0 1-3 3h-2.5a18 18 0 0 1-35 0H12a3 3 0 0 1-3-3v-6a3 3 0 0 1 3-3h2.5A18 18 0 0 1 27 15z';
const save = head => change(c => { c.sound.head = head; });

/// The list with all of them, and the way to find the right one
export const pick = (heads, now, done) => make('div', { className: 'fits' }, choose(tr("fit.surround_fit", "Surround fit"), heads.map(h => [h, title(h)]), now, save), make('button', { icon: 'sound', textContent: tr("fit.find_my_fit", "Find my fit"), onclick: () => find().then(done) }));

export const find = () => {
  let timer, run = 0;
  const hush = () => { clearTimeout(timer); run++; ask({ type: 'audition', head: null }).catch(() => {}); };
  return dialog('fit', close => {
    const ring = make('div', { className: 'ring', ariaHidden: 'true' }), where = make('p', { className: 'where', ariaHidden: 'true' }), body = make('div');
    const face = svg('svg', { viewBox: '0 0 64 64' });
    face.append(svg('path', { d: HEAD }));
    const dots = ROUND.map(([a]) => make('i', { css: { left: `${50 - Math.sin(a * Math.PI / 180) * 42}%`, top: `${50 - Math.cos(a * Math.PI / 180) * 42}%` } }));
    ring.append(face, ...dots, where);
    const light = i => { dots.forEach((d, k) => d.classList.toggle('heard', k === i)); where.textContent = ROUND[i]?.[1] ?? ''; };
    /// Answers true when it was heard to its end.
    const play = async (head, button) => {
      clearTimeout(timer);
      const mine = ++run;
      for (const b of body.querySelectorAll('.heard')) b.classList.remove('heard');
      try { await ask({ type: 'audition', head }); } catch (e) { fail(tr("fit.not_played", "Not played"))(e); return false; }
      if (mine !== run) return false;
      button?.classList.add('heard');
      return new Promise(done => {
        const next = i => {
          if (mine !== run) return done(false);
          light(i);
          if (i < ROUND.length) { timer = setTimeout(next, STEP, i + 1); return; }
          button?.classList.remove('heard');
          done(true);
        };
        next(0);
      });
    };
    const before = state.config.sound.head, others = SOME.filter(h => h !== before);
    let best = before;

    const end = () => {
      light(-1);
      const same = best === before, again = make('button', { className: 'plain first', icon: 'play', textContent: tr("fit.play", "Play"), onclick: () => play(best) });
      body.replaceChildren(make('h2', { textContent: same ? tr("fit.value_suits_you_best", "{name} suits you best", { name: title(best) }) : tr("fit.value_suits_you_better", "{name} suits you better", { name: title(best) }) }),
        make('p', { textContent: tr("fit.value_you_hear_it_wherever_spatial_audio_is_on_for_headphones", "{detail} You hear it wherever Spatial audio is on, for headphones.", { detail: same ? tr("fit.you_have_it_already_so_nothing_changes", "You have it already, so nothing changes.") : tr("fit.it_takes_the_place_of_the_one_you_had", "It takes the place of the one you had.") }) }),
        make('div', { className: 'buttons' }, again, !same && make('button', { textContent: tr("fit.keep_value", "Keep {name}", { name: title(before) }), onclick: () => close() }),
          make('button', { className: 'main', textContent: same ? tr("fit.done", "Done") : tr("fit.use_value", "Use {name}", { name: title(best) }), autofocus: true, onclick: async () => { if (!same) await save(best); close(!same); } })));
      body.querySelector('.main').focus();
    };
    const compare = async i => {
      if (i === others.length) { hush(); return end(); }
      // Which one comes first is left to chance, or the first would win more often than it should.
      const pair = Math.random() < .5 ? [best, others[i]] : [others[i], best], took = h => { hush(); best = h; compare(i + 1); };
      const heard = new Set(), answers = [];
      const hear = async k => { const all = await play(pair[k], listen[k]); if (all) heard.add(k); if (heard.size === 2) for (const a of answers) a.disabled = false; return all; };
      const listen = [tr("fit.first", "First"), tr("fit.second", "Second")].map((name, k) => make('button', { onclick: () => hear(k) }, icon('play'), text('', name)));
      answers.push(...[tr("fit.first", "First"), tr("fit.second", "Second")].map((name, k) => make('button', { textContent: tr("fit.value_is_clearer", "{name} is clearer", { name: name }), disabled: true, onclick: () => took(pair[k]) })), make('button', { className: 'plain', textContent: tr("fit.no_difference", "No difference"), disabled: true, onclick: () => took(best) }));
      body.replaceChildren(make('h2', { textContent: tr("fit.which_one_is_clearer", "Which one is clearer?") }), make('p', { textContent: tr("fit.the_sound_goes_round_your_head_once_pick_the_one_that_follows_the_dot_", "The sound goes round your head once. Pick the one that follows the dot better, above all behind you.") }),
        make('div', { className: 'two' }, ...listen), make('div', { className: 'two' }, ...answers.slice(0, 2)), make('div', { className: 'buttons' }, make('p', { className: 'first', textContent: tr("fit.value_of_value", "{current} of {total}", { current: i + 1, total: others.length }) }), answers[2]));
      listen[0].focus();
      if (await hear(0)) await hear(1);
    };
    body.append(make('h2', { textContent: tr("fit.find_your_surround_fit", "Find your surround fit") }),
      make('p', { textContent: tr("fit.your_ears_tell_front_from_behind_by_their_shape_and_no_two_people_have", "Your ears tell front from behind by their shape, and no two people have the same. RustySteel comes with 20 measured pairs. Compare a few of them, and keep the one that is closest to yours.") }),
      make('p', { textContent: tr("fit.put_on_your_headphones_and_sit_still_it_takes_about_a_minute", "Put on your headphones and sit still. It takes about a minute.") }),
      make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: tr("fit.start", "Start"), autofocus: true, onclick: () => compare(0) })));
    return [square('close', tr("fit.close", "Close"), () => close(), 'square plain out'), ring, body];
  }).then(done => { hush(); return done; });
};

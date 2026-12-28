// Finds the measured ears that suit the user, by listening to two of them at a time.
import { ask, change, choose, dialog, fail, make, square, state, text } from './ui.js';
import { icon } from './icons.js';
import { svg } from './presets.js';

/// Six that stand for the others: D1 is a dummy head made after many people, and from each of the rest one of these is not far.
const SOME = ['D1', 'H7', 'H12', 'H13', 'H14', 'H16'];
const STEP = 450; // ms, as in tones.rs
const ROUND = [[0, 'In front'], [-30, 'In front, right'], [-90, 'Right'], [-150, 'Behind, right'], [150, 'Behind, left'], [90, 'Left'], [30, 'In front, left']];
export const title = head => head === 'D1' ? 'Standard' : `Fit ${head.replace(/\D/g, '')}`;
export const HEAD = 'M32 6l5 9a18 18 0 0 1 12.5 14h2.5a3 3 0 0 1 3 3v6a3 3 0 0 1-3 3h-2.5a18 18 0 0 1-35 0H12a3 3 0 0 1-3-3v-6a3 3 0 0 1 3-3h2.5A18 18 0 0 1 27 15z';
const save = head => change(c => { c.sound.head = head; });

/// The list with all of them, and the way to find the right one
export const pick = (heads, now, done) => make('div', { className: 'fits' }, choose('Surround fit', heads.map(h => [h, title(h)]), now, save), make('button', { icon: 'sound', textContent: 'Find my fit', onclick: () => find().then(done) }));

export const find = () => {
  let timer, run = 0;
  const hush = () => { clearTimeout(timer); run++; ask({ type: 'audition', head: null }).catch(() => {}); };
  return dialog('fit', close => {
    const ring = make('div', { className: 'ring', ariaHidden: 'true' }), where = make('p', { className: 'where', ariaHidden: 'true' }), body = make('div');
    const face = svg('svg', { viewBox: '0 0 64 64' });
    face.append(svg('path', { d: HEAD }));
    const dots = ROUND.map(([a]) => make('i', { css: { left: `${50 - Math.sin(a * Math.PI / 180) * 42}%`, top: `${50 - Math.cos(a * Math.PI / 180) * 42}%` } }));
    ring.append(face, ...dots);
    const light = i => { dots.forEach((d, k) => d.classList.toggle('heard', k === i)); where.textContent = ROUND[i]?.[1] ?? ''; };
    /// Answers true when it was heard to its end.
    const play = async (head, button) => {
      clearTimeout(timer);
      const mine = ++run;
      for (const b of body.querySelectorAll('.heard')) b.classList.remove('heard');
      try { await ask({ type: 'audition', head }); } catch (e) { fail('Not played')(e); return false; }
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
      const same = best === before, again = make('button', { className: 'plain first', icon: 'play', textContent: 'Play', onclick: () => play(best) });
      body.replaceChildren(make('h2', { textContent: same ? `${title(best)} suits you best` : `${title(best)} suits you better` }),
        make('p', { textContent: `${same ? 'You have it already, so nothing changes.' : 'It takes the place of the one you had.'} You hear it wherever Spatial audio is on, for headphones.` }),
        make('div', { className: 'buttons' }, again, !same && make('button', { textContent: `Keep ${title(before)}`, onclick: () => close() }),
          make('button', { className: 'main', textContent: same ? 'Done' : `Use ${title(best)}`, autofocus: true, onclick: async () => { if (!same) await save(best); close(!same); } })));
      body.querySelector('.main').focus();
    };
    const compare = async i => {
      if (i === others.length) { hush(); return end(); }
      // Which one comes first is left to chance, or the first would win more often than it should.
      const pair = Math.random() < .5 ? [best, others[i]] : [others[i], best], took = h => { hush(); best = h; compare(i + 1); };
      const heard = new Set(), answers = [];
      const hear = async k => { const all = await play(pair[k], listen[k]); if (all) heard.add(k); if (heard.size === 2) for (const a of answers) a.disabled = false; return all; };
      const listen = ['First', 'Second'].map((name, k) => make('button', { onclick: () => hear(k) }, icon('play'), text('', name)));
      answers.push(...['First', 'Second'].map((name, k) => make('button', { textContent: `${name} is clearer`, disabled: true, onclick: () => took(pair[k]) })), make('button', { className: 'plain', textContent: 'No difference', disabled: true, onclick: () => took(best) }));
      body.replaceChildren(make('h2', { textContent: 'Which one is clearer?' }), make('p', { textContent: 'The sound goes round your head once. Pick the one that follows the dot better, above all behind you.' }),
        make('div', { className: 'two' }, ...listen), make('div', { className: 'two' }, ...answers.slice(0, 2)), make('div', { className: 'buttons' }, make('p', { className: 'first', textContent: `${i + 1} of ${others.length}` }), answers[2]));
      listen[0].focus();
      if (await hear(0)) await hear(1);
    };
    body.append(make('h2', { textContent: 'Find your surround fit' }),
      make('p', { textContent: 'Your ears tell front from behind by their shape, and no two people have the same. RustySteel comes with 20 measured pairs. Compare a few of them, and keep the one that is closest to yours.' }),
      make('p', { textContent: 'Put on your headphones and sit still. It takes about a minute.' }),
      make('div', { className: 'buttons' }, make('button', { className: 'main', textContent: 'Start', autofocus: true, onclick: () => compare(0) })));
    return [square('close', 'Close', () => close(), 'square plain out'), make('div', { className: 'around' }, ring, where), body];
  }).then(done => { hush(); return done; });
};

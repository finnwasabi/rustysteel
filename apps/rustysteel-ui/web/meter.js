// The sound on a fader: two columns, left and right, that end at the cap when the sound is as loud as it can be.
//
// The service tells some thirty times a second how loud it was. For every new peak the page works out the whole way from there,
// up at once and then down to nothing, and leaves it to the compositor. That runs at the full rate of the screen without a line of
// script, and with no new peak it simply ends, so silence costs nothing and no level can get stuck.
import { make, state } from './ui.js';

/// Where a level in dB is on a meter, from 0 to 1, as in IEC 60268-18: the upper half belongs to the loudest 20 dB.
const SCALE = [[-60, 0], [-50, 0.075], [-40, 0.15], [-30, 0.3], [-20, 0.5], [0, 1]];
const FLOOR = SCALE[0][0];
const decibels = v => v > 0 ? Math.max(FLOOR, Math.min(0, 20 * Math.log10(v))) : FLOOR;
const place = db => {
  const i = Math.max(1, SCALE.findIndex(s => db <= s[0])), [a, from] = SCALE[i - 1], [b, to] = SCALE[i];
  return from + (to - from) * (db - a) / (b - a);
};

/// Milliseconds up to a new peak: the time from one message to the next, so that one rise ends where another begins
const RISE = 33;
/// How long each part stays up, and how fast it falls, in dB a second. The body follows every beat, the peak can be read.
const BODY = { stay: 50, fall: 34 }, PEAK = { stay: 900, fall: 17 };

const calm = matchMedia('(prefers-reduced-motion: reduce)');
/// Milliseconds from one step to the next instead of a smooth way: slowly for people who do not want motion, and a little faster
/// beside a game, which can use the pictures better.
const steps = () => calm.matches ? 500 : state.status?.game && !document.hasFocus() ? 100 : 0;

/// One part of a column. It is as tall as the column and is pushed down out of sight. `tall` answers how much that is: the
/// compositor cannot work with percent, and an animation with percent would run on the page again, for every picture.
function part(className, { stay, fall }, tall) {
  const e = make('i', { className }), put = at => `translateY(${((1 - at) * tall()).toFixed(1)}px)`;
  let way, start = 0, from = FLOOR, top = FLOOR, step, most = FLOOR;
  /// How loud it shows at a time, in dB
  const now = t => {
    const gone = t - start;
    return gone < RISE ? from + (top - from) * gone / RISE : Math.max(FLOOR, top - fall * Math.max(0, gone - RISE - stay) / 1000);
  };
  const paint = () => { step = undefined; e.style.transform = most > FLOOR ? put(place(most)) : ''; most = FLOOR; };
  e.push = db => {
    const every = steps();
    if (every) { if (className === 'body') { most = Math.max(most, db); step ??= setTimeout(paint, every); } return; }
    if (step || e.style.transform) { clearTimeout(step); most = FLOOR; paint(); }
    const t = document.timeline.currentTime, was = now(t);
    // It is above this already, and on its way down.
    if (db <= FLOOR || db < was) return;
    [start, from, top] = [t, was, db];
    // Straight in dB is a bend on the scale, so there is a stop at each of its corners.
    const down = [...SCALE.map(s => s[0]).filter(s => s < db), db].reverse(), end = RISE + stay + (db - FLOOR) / fall * 1000;
    const next = e.animate([{ transform: put(place(was)), offset: 0, easing: 'ease-out' }, ...down.map((d, i) => ({ transform: put(place(d)), offset: (RISE + (i ? stay + (db - d) / fall * 1000 : 0)) / end })).toSpliced(1, 0, { transform: put(place(db)), offset: (RISE + stay) / end })], end);
    next.startTime = t;
    way?.cancel();
    way = next;
  };
  e.stop = () => { way?.cancel(); clearTimeout(step); way = step = undefined; start = -1e9; top = most = FLOOR; e.style.transform = ''; };
  e.stop();
  return e;
}

/// `set` takes the volume from 0 to 1, `hear` the loudest sample of both sides since the last call.
export function meter() {
  let height = 0;
  const tall = () => height, sides = [0, 1].map(() => [part('peak', PEAK, tall), part('body', BODY, tall)]);
  const box = make('div', { className: 'meter' }, ...sides.map(all => make('div', {}, ...all)));
  // What is on its way when the size changes ends a little off, and the next peak is right again.
  new ResizeObserver(([e]) => { height = e.contentRect.height; }).observe(box);
  box.set = v => { box.style.height = `${v * 100}%`; };
  box.hear = levels => levels.forEach((v, i) => { const db = decibels(v); for (const p of sides[i]) p.push(db); });
  box.stop = () => { for (const p of sides.flat()) p.stop(); };
  return box;
}

import { count as trCount, t as tr } from './i18n.js';
// After a game: the new clips of the match, to keep, look at, share or delete.
import { ask, dialog, fail, invoke, make, square, state, text, toast, toggle } from './ui.js';
import { address, ago, clock, details, forget, library, load, lost, megabytes, refuse, star, withLength } from './moments.js';
import { play } from './editor.js';
import { share } from './share.js';

let open = false;
/// Shows the dialog when a match has ended with clips.
export async function review() {
  const paths = state.status.review;
  if (open || !paths?.length || document.querySelector('dialog[open]')) return;
  open = true;
  try {
    await load();
    await ask({ type: 'reviewed' });
    const clips = library.clips.filter(c => paths.includes(c.path));
    if (clips.length) await show(clips);
  } catch (e) { fail(tr("review.clips_not_shown", "Clips not shown"))(e); } finally { open = false; }
}

/// `drop` are the clips that were switched off already.
async function show(clips, drop = new Set()) {
  let look;
  const answer = await dialog('picker review', close => {
    const done = make('button', { className: 'main', onclick: () => close(true) });
    const label = () => {
      const n = clips.length - drop.size;
      done.textContent = !drop.size ? tr("review.keep_all", "Keep all") : n ? tr("review.keep_value_delete_value", "Keep {keep}, delete {remove}", { keep: n, remove: drop.size }) : tr("review.delete_value", "Delete {what}", { what: drop.size === 1 ? tr("review.the_clip", "the clip") : 'all' });
      done.classList.toggle('danger', !n);
    };
    const rows = clips.map(c => {
      const time = make('time');
      details(c.id).then(d => { if (d.seconds) time.textContent = clock(d.seconds); });
      const img = make('img', { alt: '', src: address('thumb', c.id) });
      // Windows needs a moment before it has a picture of a new clip.
      img.onerror = () => { if (!img.src.endsWith('?')) setTimeout(() => { img.src += '?'; }, 1500); };
      const row = make('div', { className: 'row' }, make('button', { className: 'shot', ariaLabel: tr("review.open_value", "Open {name}", { name: c.label }), onclick: () => { look = c; close(); } }, img, time),
        make('div', {}, make('h3', { className: 'cut', textContent: c.label }), make('p', { textContent: `${ago(c.date)}, ${megabytes(c.size)}` })),
        star(c), square('share', tr("review.share_value", "Share {name}", { name: c.label }), () => withLength(c, share)),
        toggle(tr("review.keep_value", "Keep {name}", { name: c.label }), !drop.has(c), on => { on ? drop.delete(c) : drop.add(c); row.classList.toggle('off', !on); label(); }));
      row.classList.toggle('off', drop.has(c));
      return row;
    });
    label();
    return [make('header', {}, make('h2', { textContent: trCount("review.value_new_value_from_value", clips.length === 1 ? "{n} new clip from {game}" : "{n} new clips from {game}", clips.length, { game: clips[0].game }) }), square('close', tr("review.close", "Close"), () => close())),
      make('p', { textContent: tr("review.switch_off_what_you_do_not_want_to_keep_it_goes_to_the_recycle_bin", "Switch off what you do not want to keep. It goes to the recycle bin.") }),
      make('div', { className: 'match' }, ...rows), make('div', { className: 'buttons' }, done)];
  });
  if (look) {
    dispatchEvent(new CustomEvent('go', { detail: { page: 'moments', then: () => play(look) } }));
    // Back to the choice once it was watched
    addEventListener('watched', () => {
      const left = clips.filter(c => library.clips.includes(c));
      if (left.length) show(left, new Set([...drop].filter(c => left.includes(c))));
    }, { once: true });
    return;
  }
  if (!answer || !drop.size) return;
  let gone = 0;
  for (const c of drop) if (!refuse(c)) try { await invoke('delete_clip', { id: c.id }); gone++; forget(c); } catch (e) { if (await lost(c)) { gone++; forget(c); } else fail(tr("review.value_not_deleted", "{name} not deleted", { name: c.label }))(e); }
  if (gone) toast(trCount("review.value_value_deleted", gone === 1 ? "{n} clip deleted" : "{n} clips deleted", gone), tr("review.you_can_still_get_them_back_from_the_recycle_bin", "You can still get them back from the recycle bin."));
  await load();
}

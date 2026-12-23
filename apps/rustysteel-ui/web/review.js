// After a game: the new clips of the match, to keep, look at, share or delete.
import { ask, dialog, fail, invoke, make, square, state, text, toast, toggle } from './ui.js';
import { address, ago, clock, details, library, load, megabytes, star } from './moments.js';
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
  } catch (e) { fail('Clips not shown')(e); } finally { open = false; }
}

/// `drop` are the clips that were switched off already.
async function show(clips, drop = new Set()) {
  let look;
  const answer = await dialog('picker review', close => {
    const done = make('button', { className: 'main', onclick: () => close(true) });
    const label = () => {
      const n = clips.length - drop.size;
      done.textContent = !drop.size ? 'Keep all' : n ? `Keep ${n}, delete ${drop.size}` : `Delete ${drop.size === 1 ? 'the clip' : 'all'}`;
      done.classList.toggle('danger', !n);
    };
    const rows = clips.map(c => {
      const time = make('time');
      details(c.id).then(d => { if (d.seconds) time.textContent = clock(d.seconds); });
      const img = make('img', { alt: '', src: address('thumb', c.id) });
      // Windows needs a moment before it has a picture of a new clip.
      img.onerror = () => { if (!img.src.endsWith('?')) setTimeout(() => { img.src += '?'; }, 1500); };
      const row = make('div', { className: 'row' }, make('button', { className: 'shot', ariaLabel: `Open ${c.label}`, onclick: () => { look = c; close(); } }, img, time),
        make('div', {}, make('h3', { className: 'cut', textContent: c.label }), make('p', { textContent: `${ago(c.date)}, ${megabytes(c.size)}` })),
        star(c), square('share', `Share ${c.label}`, () => details(c.id).then(d => share(c, d.seconds))),
        toggle(`Keep ${c.label}`, !drop.has(c), on => { on ? drop.delete(c) : drop.add(c); row.classList.toggle('off', !on); label(); }));
      row.classList.toggle('off', drop.has(c));
      return row;
    });
    label();
    return [make('header', {}, make('h2', { textContent: `${clips.length} new ${clips.length === 1 ? 'clip' : 'clips'} from ${clips[0].game}` }), square('close', 'Close', () => close())),
      make('p', { textContent: 'Switch off what you do not want to keep. It goes to the recycle bin.' }),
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
  for (const c of drop) try { await invoke('delete_clip', { id: c.id }); gone++; } catch (e) { fail(`${c.label} not deleted`)(e); }
  if (gone) toast(`${gone} ${gone === 1 ? 'clip' : 'clips'} deleted`, 'You can still get them back from the recycle bin.');
  await load();
}

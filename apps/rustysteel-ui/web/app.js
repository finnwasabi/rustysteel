const $ = id => document.getElementById(id);
let config;

function problem(text) {
  $('problem').hidden = !text;
  $('problem').textContent = text || '';
}

async function ask(request) {
  const r = await window.__TAURI__.core.invoke('ask', { request });
  if (r.type === 'error') throw r.message;
  return r;
}

async function refresh() {
  try {
    config = (await ask({ type: 'get_config' })).config;
    const s = (await ask({ type: 'status' })).status;
    $('autostart').checked = config.general.start_with_windows;
    $('capture').checked = config.capture.enabled;
    $('version').textContent = s.version;
    $('pid').textContent = s.capture_pid ? `running, pid ${s.capture_pid}` : 'not running';
    $('restarts').textContent = s.capture_restarts;
    $('game').textContent = s.game || 'no game running';
    $('clip').textContent = s.last_clip ? s.last_clip.Ok || `failed: ${s.last_clip.Err}` : 'none yet';
    $('save').disabled = !s.game;
    fill();
    window.sonarStatus?.(s.sound);
    problem(s.sound?.problem && `Sonar's own effect is still on: ${s.sound.problem}`);
  } catch (e) {
    problem(`Cannot reach the background process: ${e}`);
  }
}

// One change after the other, or two quick ones would overwrite each other.
let queue = Promise.resolve();
const change = edit => queue = queue.then(() => apply(edit));
async function apply(edit) {
  try {
    // Ask again first: the volume knob may have changed the settings since the last look.
    const next = (await ask({ type: 'get_config' })).config;
    edit(next);
    await ask({ type: 'set_config', config: next });
    await refresh();
  } catch (e) {
    await refresh();
    problem(`Setting not saved: ${e}`);
  }
}

$('autostart').onchange = e => change(c => { c.general.start_with_windows = e.target.checked; });
$('capture').onchange = e => change(c => { c.capture.enabled = e.target.checked; });

// Recording settings and hotkeys
const captureInputs = document.querySelectorAll('[data-capture]'), keyInputs = document.querySelectorAll('[data-key]');
function fill() {
  for (const i of captureInputs) {
    if (i === document.activeElement) continue;
    const v = config.capture[i.dataset.capture];
    if (i.type === 'checkbox') i.checked = v; else i.value = i.dataset.scale ? v / i.dataset.scale : v;
  }
  for (const i of keyInputs) if (i !== document.activeElement) { const [a, b] = i.dataset.key.split('.'); i.value = config[a][b] || 'None'; }
  const c = config.capture;
  // Picture plus three sound tracks of 192 kbit/s
  $('clipsize').textContent = `A clip takes about ${Math.round((c.bitrate_kbps + 576) * c.clip_seconds / 8000)} MB.`;
}
for (const i of captureInputs) i.onchange = () => change(c => {
  const k = i.dataset.capture;
  if (i.type === 'checkbox') c.capture[k] = i.checked;
  else if (i.type === 'text') c.capture[k] = i.value.trim();
  else if (i.value !== '') c.capture[k] = Math.round(Math.max(i.min || 0, Math.min(i.max || Infinity, i.value)) * (i.dataset.scale || 1));
});
const NAMES = { Insert: 1, Delete: 1, Home: 1, End: 1, PageUp: 1, PageDown: 1, Pause: 1, PrintScreen: 1 };
for (const i of keyInputs) {
  const set = v => { const [a, b] = i.dataset.key.split('.'); i.blur(); change(c => { c[a][b] = v; }); };
  i.title = 'Click, then press the keys. Backspace clears it.';
  i.onfocus = () => { i.value = 'Press keys'; };
  i.onblur = () => config && fill();
  i.onkeydown = e => {
    if (e.key === 'Tab') return;
    e.preventDefault();
    if (e.key === 'Escape') return i.blur();
    if (e.key === 'Backspace') return set('');
    const key = e.code.replace(/^(Key|Digit)/, '');
    if (!/^([A-Z0-9]|F\d+)$/.test(key) && !NAMES[key]) return;
    set([e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Win', key].filter(Boolean).join('+'));
  };
}

$('save').onclick = () => ask({ type: 'save_clip' }).then(refresh, e => problem(`Clip not saved: ${e}`));

for (const b of document.querySelectorAll('nav button')) {
  b.onclick = () => {
    document.querySelector('nav [aria-current]').removeAttribute('aria-current');
    b.setAttribute('aria-current', 'page');
    for (const s of document.querySelectorAll('main section')) s.hidden = s.id !== b.dataset.page;
  };
}

refresh();
setInterval(refresh, 2000);

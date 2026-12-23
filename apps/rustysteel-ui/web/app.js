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
    window.sonarStatus?.(s.sound);
    problem(s.sound?.problem && `Sonar's own effect is still on: ${s.sound.problem}`);
  } catch (e) {
    problem(`Cannot reach the background process: ${e}`);
  }
}

async function change(edit) {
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

// Used by small-window.qa.mjs. Runs the real window (index.html, style.css, editor.css and all of the page code) in a headless Chrome
// with an own temporary profile. The main process is replaced by a made-up one that answers with made-up clips, presets and settings.
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { extname, join, normalize, resolve, sep } from 'node:path';

const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.json': 'application/json', '.woff2': 'font/woff2' };
const delay = ms => new Promise(r => setTimeout(r, ms));
export const until = async (f, what = 'the page') => {
  for (let i = 0; i < 150; i++) {
    try { const result = await f(); if (result) return result; } catch { /* not yet */ }
    await delay(50);
  }
  throw Error('Timed out waiting for ' + what);
};

/// What the made-up main process says. It runs inside the page, so that it needs nothing from outside. `scene` is plain data.
function madeUp(scene) {
  const { language, theme, clips: all, edits, page, rows } = scene;
  const unmocked = window.__unmocked = [];
  localStorage.page = page;
  localStorage.rows = rows ? '1' : '0';
  localStorage.problem = '';
  window.rustySteelTheme = theme;
  window.rustySteelLight = theme === 'light';
  const channel = () => ({ preset: 'warm', output: '', up: '', down: '', mute: '', next_output: '', previous_output: '' });
  const config = {
    general: { start_with_windows: true, theme, panel: '', welcomed: true, language, own_default: false, gg_may_start: false, updates: true },
    capture: {
      enabled: true, games: true, clip_seconds: 60, height: 1080, fps: 60, bitrate_kbps: 20000, save_hotkey: 'Alt+S', clip_dir: 'D:\\Videos\\RustySteel',
      microphone: true, microphone_device: '', media: true, notify: true, show_gg_clips: true, chat_apps: ['Discord.exe'], extra_games: [], ignored_games: ['wallpaper64.exe'],
      codec: 'h264', cursor: true, desktop: false, desktop_hotkey: 'Ctrl+Alt+D', screen: '', hotkey: 'Ctrl+Alt+R', mic_hotkey: 'Ctrl+Alt+M', notify_volume: 1, review: true, gg_notes: false,
      gg_clip_dir: '', auto: { enabled: true, rules: ['valorant_ace', 'valorant_clutch', 'league_multikill'], keep: 20 },
    },
    sound: {
      enabled: true, take_over: true, master: 1, master_muted: false, extra: 0, chat_mix: 0, overlay: true, master_up: 'Ctrl+F13', master_down: 'Ctrl+F14', master_mute: '', outputs: ['dev1'], excluded: [],
      fallback: true, next_output: '', previous_output: '', head: 'D1', game: channel(), chat: channel(), media: channel(), aux: channel(), with_aux: true, mic: channel(), mic_boost: 0, mic_raw: false,
      mic_compatibility: false, voice: { on: false, kind: 'deep', strength: 1, pitch: 0, formant: 0, key: '' }, studio: { on: false, sharp: false, plosive: false, level: false, found: null },
      inputs: ['mic1'], excluded_inputs: [], exclusions_taken: true,
      profiles: { enabled: true, desktop: 'warm', desktop_key: '', games: [
        { name: 'VALORANT', exe: 'C:\\Riot Games\\VALORANT\\live\\VALORANT.exe', folder: 'C:\\Riot Games\\VALORANT', launchers: [], preset: 'warm', key: 'Ctrl+1' },
        { name: 'League of Legends', exe: 'C:\\Riot Games\\League of Legends\\LeagueClient.exe', folder: '', launchers: [], preset: 'bright', key: '' },
        { name: 'Overwatch 2', exe: 'C:\\Games\\Overwatch\\Overwatch.exe', folder: '', launchers: [], preset: '', key: '' }], before: null },
      routes: {},
    },
    board: { mic: 0.8, own: 0.5, even: true, overlap: false, stop_key: 'Ctrl+Alt+S', sounds: [
      { id: 'a.wav', name: 'Airhorn', key: 'Ctrl+Alt+1', volume: 1, even: 1, seconds: 2.4 }, { id: 'b.wav', name: 'Sad trombone', key: '', volume: 1, even: 1, seconds: 3.1 },
      { id: 'c.wav', name: 'Applause for the whole team after the match', key: 'Ctrl+Alt+3', volume: 1, even: 1, seconds: 5 }, { id: 'd.wav', name: 'Rimshot', key: '', volume: 1, even: 1, seconds: 1 }] },
  };
  const status = {
    version: '0.13.15', uptime_seconds: 5000, capture_pid: 4242, capture_restarts: 0, capture_problem: null, manual_desktop_capture: false, screen_recording: null, screen_recording_result: null,
    clip_mic_muted: false, clip_mic_available: true, game: 'VALORANT', last_clip: null, review: [], profile: 'C:\\Riot Games\\VALORANT\\live\\VALORANT.exe', sonar: false, problem: null,
    sound: { output: 'dev1', outputs: [[1, 'dev1'], [3, 'dev1'], [4, 'dev1'], [5, 'dev1']], underruns: 0, problem: null, astray: [], mic: { input: 'mic1', problem: null, tune_generation: 0 } },
    source: { channels: true, gg: false, gg_starts: false, presets: true, copy: false, steam: false, own: true, fetching: null, installing: false, problem: null },
    update: { version: '', done: 0, ready: false, looking: false, looked: true, problem: null },
  };
  const curve = Array.from({ length: 40 }, (_, i) => Math.sin(i / 5) * 3);
  const presets = ['warm', 'bright', 'flat', 'bass', 'night', 'voice', 'film', 'music'].map((id, i) => ({ id, name: ['Warm and full', 'Bright for shooters', 'Flat', 'Bass up', 'Night time', 'Clear voices', 'Film', 'Music'][i], favourite: i < 5, built_in: i % 2 === 0, changed: false, curve }));
  const settings = {
    parametricEQ: { enabled: true, ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`filter${i + 1}`, { enabled: true, frequency: [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000][i], gain: [3, 2, 0, -1, 0, 1, 2, 0, -2, 1][i], qFactor: 1, type: 'peakingEQ' }])) },
    bassBoostState: { enabled: true, value: 0 }, voiceClarityState: { enabled: true, value: 0 }, trebleBoostState: { enabled: true, value: 0 }, virtualSurroundState: false, formFactor: 'headphones', reverbGainDB: -6,
    virtualSurroundChannels: Object.fromEntries([['center', 0], ['frontLeft', -30], ['frontRight', 30], ['sideLeft', -90], ['sideRight', 90], ['rearLeft', -135], ['rearRight', 135]].map(([k, position]) => [k, { position, gain: 0 }])),
    smartVolume: { enabled: false, volumeLevel: 0.5, loudness: 'balanced' }, generalGain: 0,
  };
  const clips = structuredClone(all).map(c => ({ ...c, time: Date.parse(c.time) }));
  for (const c of clips) if (edits[c.id]) c.edit = edits[c.id];
  const answer = {
    get_config: () => ({ type: 'config', config: structuredClone(config), revision: 1 }),
    set_config: r => { Object.assign(config, structuredClone(r.config)); return { type: 'ok' }; },
    status: () => ({ type: 'status', status: structuredClone(status) }),
    presets: () => ({ type: 'presets', presets }),
    get_preset: () => ({ type: 'preset', data: structuredClone(settings), changed: false, original: null, curve: Array.from({ length: 200 }, (_, i) => Math.sin(i / 20) * 4) }),
    outputs: () => ({ type: 'outputs', outputs: [['dev1', 'Headphones (Arctis Nova Pro Wireless Game)'], ['dev2', 'Speakers (Realtek High Definition Audio)']], heads: ['D1', 'D2'], hidden: [] }),
    inputs: () => ({ type: 'inputs', inputs: [['mic1', 'Microphone (Arctis Nova Pro Wireless)'], ['mic2', 'Line in (Realtek High Definition Audio)']] }),
    clip_inputs: () => ({ type: 'inputs', inputs: [['mic1', 'Microphone (Arctis Nova Pro Wireless)']] }),
    apps: () => ({ type: 'apps', apps: [{ channel: 1, name: 'VALORANT', exe: 'valorant.exe', stubborn: false, active: true }, { channel: 3, name: 'Discord', exe: 'discord.exe', stubborn: false, active: true }, { channel: 4, name: 'Spotify', exe: 'spotify.exe', stubborn: false, active: false }] }),
    games: () => ({ type: 'games', games: structuredClone(config.sound.profiles.games) }),
    voices: () => ({ type: 'voices', voices: [['deep', 'Deep'], ['robot', 'Robot'], ['high', 'Chipmunk']] }),
    board: () => ({ type: 'board', playing: [], used: false }),
    set_volume: () => ({ type: 'ok' }), set_mute: () => ({ type: 'ok' }), mic: () => ({ type: 'ok' }), free_keys: () => ({ type: 'ok' }), stop_sounds: () => ({ type: 'ok' }),
  };
  const commands = {
    locale_catalog: async () => ({ catalog: await (await fetch('/locales.json')).json(), language }),
    window: () => undefined, no_levels: () => undefined, note: () => undefined, program_icon: () => { throw 'no icon'; }, open_logs: () => undefined,
    levels: ({ to }) => setTimeout(() => to.onmessage?.([0, 1, 3, 4, 5, 2].map(channel => ({ channel, volume: 0.6, muted: false, peak: 0.2, sides: [0.2, 0.15] }))), 0),
    screens: () => [['DISPLAY1', 1920, 1080, true], ['DISPLAY2', 2560, 1440, false]],
    monitor_previews: () => new Uint8Array(0), cancel_monitor_previews: () => undefined,
    check_folder: () => undefined,
    clips: () => ({ folder: 'D:\\Videos\\RustySteel', clips: structuredClone(clips), free: 3e11, total: 1e12, memory: 8e9 }),
    clip_details: () => ({ seconds: 60, fps: 60 }),
    clip_tracks: () => ({ width: 1920, height: 1080, seconds: 60, sounds: ['Game', 'Chat', 'Mic'] }),
    clip_loudness: () => [-20, -30, -25],
    edit_clip: ({ id, what }) => { Object.assign(clips.find(c => c.id === id), what); },
    delete_clip: () => undefined, reveal_clip: () => undefined, open_clip: () => undefined, open_folder: () => undefined,
    add_sticker: () => 'sticker1',
  };
  window.__TAURI__ = { core: {
    Channel: class { },
    async invoke(name, args) {
      if (name === 'ask') {
        const f = answer[args.request.type];
        if (!f) { unmocked.push('ask ' + args.request.type); return { type: 'ok' }; }
        return f(args.request);
      }
      const f = commands[name];
      if (!f) { unmocked.push(name); return undefined; }
      return f(args);
    },
  } };
  // No picture of a video is made, and no sound is played: only the boxes that the page makes are looked at.
  Object.defineProperty(HTMLMediaElement.prototype, 'src', { get() { return ''; }, set() { } });
  HTMLMediaElement.prototype.load = function () { };
  // The pictures of the clips are drawn by the browser from a small made-up one.
  const draw = document.createElement('canvas');
  draw.width = 320; draw.height = 180;
  const g = draw.getContext('2d');
  g.fillStyle = '#2a4458'; g.fillRect(0, 0, 320, 180); g.fillStyle = '#6b8ea5'; g.fillRect(40, 40, 120, 90);
  window.__thumb = draw.toDataURL('image/png');
  const real = fetch;
  window.fetch = (url, ...rest) => String(url).startsWith('http://clip.localhost/') ? Promise.reject(new Error('no file')) : real(url, ...rest);
  Object.defineProperty(HTMLImageElement.prototype, 'src', { configurable: true, get() { return this.getAttribute('src') ?? ''; },
    set(v) { this.setAttribute('src', String(v).startsWith('http://clip.localhost/') ? window.__thumb : v); } });
  window.__edits = edits;
}

/// A tiny server for the folder of the real files of the window
async function serve(web) {
  const root = resolve(web);
  const server = createServer(async (req, res) => {
    try {
      const path = normalize(join(root, decodeURIComponent(new URL(req.url, 'http://x').pathname)));
      if (path !== root && !path.startsWith(root + sep)) throw 0;
      const data = await readFile(path);
      res.writeHead(200, { 'content-type': TYPES[extname(path)] || 'application/octet-stream', 'cache-control': 'no-store' }).end(data);
    } catch { res.writeHead(404).end(); }
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  return { server, origin: 'http://127.0.0.1:' + server.address().port };
}

/// Starts one Chrome with an own temporary profile, and ends it again with `close`
export async function start({ web, chrome = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe' }) {
  const { server, origin } = await serve(web);
  const profile = await mkdtemp(join(tmpdir(), 'rustysteel-qa-'));
  const proc = spawn(chrome, ['--headless=new', '--disable-gpu', '--disable-extensions', '--no-first-run', '--no-default-browser-check', '--disable-background-networking',
    '--remote-debugging-port=0', '--user-data-dir=' + profile, 'about:blank'], { windowsHide: true, stdio: 'ignore' });
  let ws, id = 0, script;
  const errors = [];
  const pending = new Map();
  const close = async () => {
    try { ws?.close(); } catch { /* gone */ }
    proc.kill();
    server.close();
    for (let i = 0; i < 20; i++) { try { await rm(profile, { recursive: true, force: true }); break; } catch { await delay(250); } }
  };
  try {
    const port = await until(async () => Number((await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).split(/\r?\n/)[0]), 'Chrome');
    const target = await until(async () => (await (await fetch('http://127.0.0.1:' + port + '/json/list')).json()).find(t => t.type === 'page'), 'a tab');
    ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((done, fail) => { ws.addEventListener('open', done, { once: true }); ws.addEventListener('error', fail, { once: true }); });
    ws.addEventListener('message', e => {
      const m = JSON.parse(e.data);
      if (m.id && pending.has(m.id)) { const [done, fail] = pending.get(m.id); pending.delete(m.id); m.error ? fail(Error(JSON.stringify(m.error))) : done(m.result); }
      else if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
    });
    const call = (method, params = {}) => new Promise((done, fail) => { const n = ++id; pending.set(n, [done, fail]); ws.send(JSON.stringify({ id: n, method, params })); });
    const evaluate = async expression => {
      const r = await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
      if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
      return r.result.value;
    };
    await call('Page.enable');
    await call('Runtime.enable');
    const key = async (name, code, vk, shift = false) => {
      const base = { key: name, code, windowsVirtualKeyCode: vk, modifiers: shift ? 8 : 0 };
      await call('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...base });
      await call('Input.dispatchKeyEvent', { type: 'keyUp', ...base });
    };
    /// Opens the window as it is on the screen at that size, in the language and theme of the scene.
    const open = async (scene, width, height) => {
      if (script) await call('Page.removeScriptToEvaluateOnNewDocument', { identifier: script });
      script = (await call('Page.addScriptToEvaluateOnNewDocument', { source: `(${madeUp})(${JSON.stringify(scene)})` })).identifier;
      await call('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
      await call('Page.navigate', { url: origin + '/index.html' });
      await until(() => evaluate("document.readyState === 'complete' && !!document.querySelector('main') && !document.getElementById('opening') && !document.documentElement.dataset.starting"), 'the window');
      // Nothing moves by itself, so that what is measured stands still.
      await evaluate("(() => { const s = document.createElement('style'); s.textContent = '*, ::before, ::after { animation: none !important; transition: none !important; }'; document.head.append(s); })()");
      await delay(150);
    };
    return { call, evaluate, key, open, close, origin, errors };
  } catch (e) { await close(); throw e; }
}

export { madeUp };

// Made-up clips with long titles, as people write them. The titles are in the language of the person.
const TITLES = {
  en: ['Ace on Ascent: five kills in a row after the retake on B site', 'Clutch 1v3 with the Vandal in the last round and the whole team screams', 'Funny moment when my teammate walks into the spike and we lose the round',
    'Triple kill at the end of the match, ranked game on Haven with friends', 'Penta kill with Ahri after thirty minutes of a very long game', 'Late night session with the whole squad, quick play and a lot of laughing', '', '', '', ''],
  vi: ['Ace trên bản đồ Ascent: năm mạng liên tiếp sau khi giành lại điểm B', 'Pha clutch 1 đấu 3 bằng Vandal ở hiệp cuối khiến cả đội hò reo', 'Khoảnh khắc hài hước khi đồng đội đi vào bom và cả đội thua hiệp đấu',
    'Ba mạng liên tiếp cuối trận, xếp hạng trên bản đồ Haven cùng bạn bè', 'Penta kill với Ahri sau ba mươi phút của một trận đấu rất dài', 'Buổi chơi đêm khuya cùng cả nhóm, chế độ chơi nhanh và cười thật nhiều', '', '', '', ''],
};
const GAMES = ['VALORANT', 'VALORANT', 'VALORANT', 'VALORANT', 'League of Legends', 'Overwatch 2', 'VALORANT', 'League of Legends', 'Overwatch 2', 'VALORANT'];
export function makeClips(language, count = 10) {
  const now = Math.floor(Date.now() / 3600e3) * 3600e3; // a whole hour, so that two runs draw the same
  return Array.from({ length: count }, (_, i) => {
    const when = new Date(now - i * 5.5 * 3600e3), p = n => String(n).padStart(2, '0');
    const stamp = `${when.getFullYear()}-${p(when.getMonth() + 1)}-${p(when.getDate())}__${p(when.getHours())}-${p(when.getMinutes())}-${p(when.getSeconds())}`;
    const name = `${GAMES[i % 10]}__${stamp}`;
    return { id: name, name, title: TITLES[language][i % 10], time: when.toISOString(), size: 40e6 + i * 13e6, path: `D:\\Videos\\RustySteel\\${GAMES[i % 10]}\\${name}.mp4`, starred: i === 1, trimmed: i === 3, gg: false, auto: i === 2, tags: i === 0 ? ['ace', 'clutch'] : [], shared: [], description: '', edit: {} };
  });
}
/// A text on the video and a picture on it, as somebody has made them, for the clip with this id
export function makeItems(language, id) {
  const text = language === 'vi' ? 'Quá đỉnh! Pha clutch 1 đấu 4 ở điểm B\nCả đội hò reo' : 'GG, that was unreal! Clutch 1v4 on B site\nThe whole team screamed';
  return { [id]: { from: 0, to: 0, items: [
    { id: 'text-1', text, style: 'plain', size: 0.093, x: 0.5, y: 0.8, from: 2, to: 8 },
    { id: 'picture-1', sticker: 'sticker1', name: language === 'vi' ? 'huy-hieu-chien-thang-cua-doi.png' : 'victory-badge-of-the-whole-team.png', width: 0.2, x: 0.2, y: 0.25, from: 2, to: 8 }] } };
}

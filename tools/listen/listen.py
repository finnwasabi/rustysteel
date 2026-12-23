"""Blind listening test for virtual surround. Plays straight to one real device, so nothing else processes the sound.
Usage: listen.py <folder> [port]     The folder holds <name>.f32 from `surround dump`, and baseline.npy (8 x n x 2)
if there is a renderer to compare with. Answers go to <folder>/answers-<time>.json. Needs numpy, scipy, sounddevice, soundfile."""
import http.server, io, json, os, queue, random, sys, threading, time
import numpy as np, sounddevice as sd, soundfile as sf
from scipy.signal import fftconvolve, resample_poly, sosfilt

RATE = 48000
FOLDER = sys.argv[1]
PORT = int(sys.argv[2]) if len(sys.argv) > 2 else 8765
PLACES = {0: 30, 1: -30, 2: 0, 4: 150, 5: -150, 6: 90, 7: -90}  # channel: degrees to the left
RING = [2, 0, 6, 4, 5, 7, 1]  # channels in the order of their direction
REPEATS = 2
rng = np.random.default_rng(7)
K = np.array([[1.53512485958697, -2.69169618940638, 1.19839281085285, 1, -1.69065929318241, 0.73248077421585],
              [1, -2, 1, 1, -1.99004745483398, 0.99007225036621]])  # loudness weighting of ITU-R BS.1770 at 48 kHz

def loudness(x):
    return np.sqrt(np.mean(sosfilt(K, x, axis=0) ** 2))

def load():
    out = {}
    for n in sorted(os.listdir(FOLDER)):
        if n.endswith('.f32'):
            out[n[:-4]] = np.fromfile(os.path.join(FOLDER, n), '<f4').reshape(8, 2, -1).transpose(0, 2, 1).astype(float)
    p = os.path.join(FOLDER, 'baseline.npy')
    if os.path.exists(p):
        h = np.load(p)
        speakers = np.abs(h[list(PLACES)]).max(2)
        first = min(np.argmax(s > 0.05 * s.max()) for s in speakers)
        out['baseline'] = h[:, first - 20:first - 20 + 8192]
    return out

def render(scene, h):
    n = scene.shape[0] + h.shape[1] - 1
    out = np.zeros((n, 2))
    for c in PLACES:
        if scene[:, c].any():
            out += fftconvolve(scene[:, c][:, None], h[c], axes=0)
    return out

def noise(n, lo, hi):
    f = np.fft.rfftfreq(n, 1 / RATE)
    s = np.fft.rfft(rng.standard_normal(n)) / np.sqrt(np.maximum(f, 20)) * (f > lo) * (f < hi)
    x = np.fft.irfft(s, n)
    return x / np.abs(x).max()

def env(n, attack, decay):
    t = np.arange(n) / RATE
    return np.minimum(t / attack, 1) * np.exp(-t / decay)

def step():
    n = int(.16 * RATE)
    return noise(n, 60, 400) * env(n, .002, .03) * .8 + noise(n, 800, 14000) * env(n, .001, .018) + np.roll(noise(n, 1500, 12000) * env(n, .004, .03), int(.05 * RATE)) * .5

def shot():
    n = int(.5 * RATE)
    return noise(n, 40, 16000) * env(n, .0005, .03) + noise(n, 40, 1500) * env(n, .001, .12) * .5

def put(x, at, sound, angle, gain=1.0):
    """Between two speakers the power is shared, as games do it."""
    a = [PLACES[c] % 360 for c in RING]
    i = max(range(7), key=lambda k: (a[k] <= angle % 360, a[k]))
    lo, hi = a[i], a[(i + 1) % 7] or 360
    k = (angle % 360 - lo) / ((hi - lo) % 360) * np.pi / 2
    n = min(len(sound), len(x) - at)
    x[at:at + n, RING[i]] += sound[:n] * np.cos(k) * gain
    x[at:at + n, RING[(i + 1) % 7]] += sound[:n] * np.sin(k) * gain

def scenes():
    walk = np.zeros((RATE * 12, 8))
    for i in range(24):
        put(walk, int((i * .5 + .02) * RATE), step(), i * 15)
    fight = np.zeros((RATE * 12, 8))
    for t, a in [(.3, 150), (.42, 150), (.54, 150), (2.2, -30), (2.32, -30), (4, -120), (4.12, -120), (4.24, -120), (6, 15), (7.6, 180), (7.72, 180), (9.4, 80), (9.52, 80)]:
        put(fight, int(t * RATE), shot(), a)
    for i in range(20):
        put(fight, int((i * .56 + .25) * RATE), step(), 135 if i < 10 else -45, .35)
    for x in (walk, fight):
        for c in PLACES:
            x[:, c] += noise(len(x), 100, 6000) * .012
    music = np.zeros((RATE * 12, 8))
    t = np.arange(RATE * 12) / RATE
    chords = [(110, 220, 261.63, 329.63), (87.31, 174.61, 220, 261.63), (130.81, 196, 261.63, 329.63), (98, 196, 246.94, 293.66)]
    for b in range(24):
        at, chord = int(b * .5 * RATE), chords[b // 6]
        kick = np.sin(2 * np.pi * (50 * t[:9600] + 6 * (1 - np.exp(-t[:9600] * 30)))) * env(9600, .001, .08)
        for c in (0, 1):
            if b % 2 == 0: music[at:at + 9600, c] += kick * .7
            else: music[at:at + 7000, c] += noise(7000, 200, 9000) * env(7000, .001, .05) * .45
        hat = noise(3000, 6000, 18000) * env(3000, .0005, .015) * .3
        for k in (0, 12000): music[at + k:at + k + 3000, (b + k // 12000) % 2] += hat[:len(music) - at - k]
        for k, f in enumerate(chord):
            n = min(RATE, len(music) - at)
            note = sum(np.sin(2 * np.pi * f * (1 + b % 2) * h * t[:n]) / h ** 1.3 for h in range(1, 9)) * env(n, .003, .25) * .16
            music[at:at + n, 0] += note * (.9 - .25 * k); music[at:at + n, 1] += note * (.15 + .25 * k)
    return {'walk': walk, 'fight': fight, 'music': music}

VARIANTS = load()
NAMES = list(VARIANTS)
assert len(NAMES) >= 2, 'nothing to compare'

def burst():
    x = np.zeros(int(1.5 * RATE))
    for k in range(3):
        s = step() if k < 2 else noise(int(.25 * RATE), 100, 16000) * env(int(.25 * RATE), .005, .1)
        at = int(k * .4 * RATE); x[at:at + len(s)] += s
    return x

def finish(all_):
    """Same loudness for all, and no clipping."""
    all_ = {n: x / loudness(x) for n, x in all_.items()}
    top = max(np.abs(x).max() for x in all_.values())
    return {n: (x / top * .5).astype(np.float32) for n, x in all_.items()}

class Player:
    def __init__(self):
        self.lock, self.stream, self.device = threading.Lock(), None, None
        self.sounds, self.which, self.at, self.loop, self.gain, self.fade = None, 0, 0, False, .0, None
        self.volume = .25
        self.asked = queue.Queue()
    def open(self, device):
        """Hands over to `work`: Windows audio only opens on a thread that has COM ready."""
        done = queue.Queue(); self.asked.put((device, done)); error = done.get(timeout=10)
        if error: raise error
    def work(self):
        while True:
            device, done = self.asked.get()
            try: self.open_here(device); done.put(None)
            except Exception as e: done.put(e)
    def open_here(self, device):
        with self.lock: self.sounds = None
        if self.stream: self.stream.close()
        self.stream = sd.OutputStream(samplerate=RATE, device=device, channels=2, dtype='float32', callback=self.fill, latency='high',
                                      extra_settings=sd.WasapiSettings(auto_convert=True))
        self.stream.start(); self.device = device
    def fill(self, out, frames, *_):
        out[:] = 0
        with self.lock:
            if self.sounds is None: return
            n = len(self.sounds[0])
            i = self.at + np.arange(frames)
            ok = np.ones(frames) if self.loop else (i < n)
            i %= n
            y = self.sounds[self.which][i] * ok[:, None]
            if self.fade is not None:
                r = np.linspace(0, 1, frames)[:, None]
                y = y * r + self.sounds[self.fade][i] * ok[:, None] * (1 - r); self.fade = None
            out[:] = y * np.linspace(self.gain, self.volume, frames)[:, None]
            self.gain = self.volume; self.at += frames
            if not self.loop and self.at >= n: self.sounds = None
    def play(self, sounds, which, loop):
        with self.lock:
            same = self.sounds is not None and self.sounds is sounds and loop
            if same: self.fade, self.which = self.which, which
            else: self.sounds, self.which, self.at, self.loop, self.fade, self.gain = sounds, which, 0, loop, None, 0
    def stop(self):
        with self.lock: self.sounds = None

player = Player()
api = next(i for i, a in enumerate(sd.query_hostapis()) if 'WASAPI' in a['name'])
DEVICES = {i: d['name'] for i, d in enumerate(sd.query_devices()) if d['hostapi'] == api and d['max_output_channels'] >= 2 and 'Sonar' not in d['name']}

trials = [(v, c) for v in NAMES for c in PLACES for _ in range(REPEATS)]
random.shuffle(trials)
single = {(v, c): None for v, c in trials}
mix = {}

def prepare():
    x = burst()
    for v in NAMES:
        all_ = {}
        for c in PLACES:
            s = np.zeros((len(x), 8)); s[:, c] = x
            all_[c] = render(s, VARIANTS[v])[:int(1.8 * RATE)]
        # One gain per renderer, so that a side may still sound louder than the front, as it really does.
        level = np.sqrt(np.mean([loudness(y) ** 2 for y in all_.values()]))
        for c, y in all_.items(): single[v, c] = [np.clip(y / level * .05, -1, 1).astype(np.float32)]
    for n, s in scenes().items(): add_scene(n, s)

def add_scene(name, s):
    out = finish({v: render(s, VARIANTS[v])[:len(s)] for v in NAMES})
    order = random.sample(NAMES, len(NAMES))
    mix[name] = {'order': order, 'sounds': [out[v] for v in order], 'pick': None}

answers = []
started = time.strftime('%Y%m%d-%H%M%S')

def result():
    r = {}
    for v in NAMES:
        a = [(c, g) for w, c, g in answers if w == v]
        back = lambda c: abs(PLACES[c]) > 90
        fb = [(c, g) for c, g in a if abs(PLACES[c]) != 90]
        err = [abs((PLACES[c] - PLACES[g] + 180) % 360 - 180) for c, g in a]
        r[v] = {'trials': len(a), 'right': sum(c == g for c, g in a), 'front_back_wrong': sum(back(c) != back(g) for c, g in fb), 'front_back_trials': len(fb),
                'mean_error': float(np.mean(err)) if err else None}
    return {'direction': r, 'liked': {n: {'order': m['order'], **(m['pick'] or {})} for n, m in mix.items()}, 'device': DEVICES.get(player.device), 'answers': answers}

def save():
    with open(os.path.join(FOLDER, f'answers-{started}.json'), 'w', encoding='utf-8') as f: json.dump(result(), f, indent=1)

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def reply(self, data, kind='application/json', code=200):
        body = data if isinstance(data, bytes) else json.dumps(data).encode()
        self.send_response(code); self.send_header('Content-Type', kind); self.send_header('Content-Length', str(len(body))); self.end_headers(); self.wfile.write(body)
    def state(self):
        return {'devices': DEVICES, 'device': player.device, 'volume': player.volume, 'done': len(answers), 'total': len(trials), 'count': len(NAMES),
                'scenes': {n: m['pick'] for n, m in mix.items()}}
    def do_GET(self):
        if self.path == '/': self.reply(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'page.html'), 'rb').read(), 'text/html; charset=utf-8')
        elif self.path == '/state': self.reply(self.state())
        else: self.reply({}, code=404)
    def do_POST(self):
        # Only this page may drive the player. Other sites cannot send this header without permission.
        if self.headers.get('X-Listen') != '1': return self.reply({}, code=403)
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        try: self.reply(self.act(self.path, body))
        except Exception as e: self.reply({'error': str(e)}, code=500)
    def act(self, path, body):
        if path == '/song':
            x, rate = sf.read(io.BytesIO(body), always_2d=True)
            x = resample_poly(x, RATE, rate) if rate != RATE else x
            skip = min(len(x) // 4, 40 * RATE); x = x[skip:skip + 25 * RATE]
            s = np.zeros((len(x), 8)); s[:, 0] = x[:, 0]; s[:, 1] = x[:, min(1, x.shape[1] - 1)]
            add_scene('song', s); return self.state()
        d = json.loads(body or b'{}')
        if path == '/device': player.open(int(d['id']))
        elif path == '/volume': player.volume = min(max(float(d['value']), 0), 1)
        elif path == '/example': player.play(single[NAMES[int(d.get('n', 0)) % len(NAMES)], int(d['channel'])], 0, False)
        elif path == '/trial': player.play(single[trials[len(answers)]], 0, False)
        elif path == '/answer':
            if d['n'] == len(answers) < len(trials): answers.append((*trials[len(answers)], int(d['channel']))); save()
        elif path == '/undo':
            if answers: answers.pop(); save()
        elif path == '/scene': player.play(mix[d['name']]['sounds'], int(d['which']), True)
        elif path == '/pick': mix[d['name']]['pick'] = {k: mix[d['name']]['order'][int(d[k])] for k in ('best', 'worst') if d.get(k) is not None}; save()
        elif path == '/stop': player.stop()
        elif path == '/result': save(); return result()
        return self.state()

if __name__ == '__main__':
    prepare()
    print('ready', NAMES, DEVICES, flush=True)
    threading.Thread(target=http.server.ThreadingHTTPServer(('127.0.0.1', PORT), Handler).serve_forever, daemon=True).start()
    player.work()

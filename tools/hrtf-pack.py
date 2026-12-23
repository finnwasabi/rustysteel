"""Packs the horizontal ring of SOFA head measurements into one small file for the surround renderer.
Usage: hrtf-pack.py <folder with SADIE II *_48K *.sofa, named D1.sofa, H3.sofa ...> <out.bin>
Layout, little endian: b'RSHR', u16 version, u16 heads; per head 8 byte name, then for azimuth 0, 5 .. 355 (to the left) and
ear left, right: i16 delay in 1/256 samples, 129 x i16 magnitude in 1/100 dB (0 .. 24 kHz)."""
import h5py, numpy as np, struct, sys, glob, os
RATE, N, STEP = 48000, 256, 5
UP = 16

def minimum_phase(mag):
    """Impulse response with this magnitude (N/2+1 bins) and minimum phase."""
    c = np.fft.irfft(np.log(np.maximum(mag, 1e-6)), N)
    c[1:N // 2] *= 2; c[N // 2 + 1:] = 0
    return np.fft.irfft(np.exp(np.fft.rfft(c)), N)

def delay(h, m):
    """Time of h against its minimum phase version, below 3 kHz where the ear uses it, in samples."""
    L = 1024
    f = np.fft.rfftfreq(L, 1 / RATE); w = np.exp(-(f / 3000) ** 4)
    c = np.fft.irfft(np.fft.rfft(h, L) * np.conj(np.fft.rfft(m, L)) * w, L * UP)
    return float(np.argmax(c)) / UP

out = []
files = sorted(glob.glob(sys.argv[1] + '/*.sofa'), key=lambda p: (os.path.basename(p)[0], int(os.path.basename(p)[1:-5])))
for p in files:
    with h5py.File(p) as f:
        assert f['Data.SamplingRate'][0] == RATE and f['Data.IR'].shape[2] == N
        pos, ir = f['SourcePosition'][:], f['Data.IR'][:]
    ring = np.flatnonzero(np.abs(pos[:, 1]) < 0.6)
    ring = ring[np.argsort(pos[ring, 0])]
    a = pos[ring, 0]
    mag = np.abs(np.fft.rfft(ir[ring], axis=2))
    db = 20 * np.log10(np.maximum(mag, 1e-6))
    t = np.array([[delay(ir[r, e], minimum_phase(mag[i, e])) for e in (0, 1)] for i, r in enumerate(ring)])
    rows = []
    for az in range(0, 360, STEP):
        d = (az - a) % 360
        lo = int(np.argmin(d)); hi = (lo + 1) % len(a); span = (a[hi] - a[lo]) % 360 or 360
        k = d[lo] / span
        rows.append((t[lo] * (1 - k) + t[hi] * k, db[lo] * (1 - k) + db[hi] * k))
    first = min(r[0].min() for r in rows)
    out.append(os.path.basename(p)[:-5].encode().ljust(8, b'\0') + b''.join(
        struct.pack('<h', round((r[0][e] - first) * 256)) + np.round(r[1][e] * 100).clip(-32000, 32000).astype('<i2').tobytes() for r in rows for e in (0, 1)))
    itd = lambda az: (rows[az // STEP][0][1] - rows[az // STEP][0][0]) / RATE * 1e6
    print(p, len(a), 'azimuths, ITD us at 30/90/150:', [round(itd(x)) for x in (30, 90, 150)])
open(sys.argv[2], 'wb').write(struct.pack('<4sHH', b'RSHR', 1, len(out)) + b''.join(out))
print(os.path.getsize(sys.argv[2]), 'bytes')

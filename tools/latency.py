"""Finds the delay between the two files of the `latency` example: latency.py <file> <start sent> <start heard>. Needs numpy."""
import sys

import numpy as np

file, sent_at, heard_at = sys.argv[1], float(sys.argv[2]), float(sys.argv[3])
sent = np.fromfile(file + "-sent.f32", "<f4")
heard = np.fromfile(file + "-heard.f32", "<f4")
n = 2 ** int(np.ceil(np.log2(len(sent) + len(heard))))
# The noise is far below other sounds, but only it matches what was sent.
match = np.fft.irfft(np.fft.rfft(heard, n) * np.conj(np.fft.rfft(sent, n)), n)
peak = int(np.argmax(abs(match)))
late = peak - n if peak > n // 2 else peak
clear = abs(match[peak]) / np.sqrt(np.mean(match**2))
print(f"{(heard_at + late / 48000 - sent_at) * 1000:.2f} ms, peak {clear:.0f} times the rest")

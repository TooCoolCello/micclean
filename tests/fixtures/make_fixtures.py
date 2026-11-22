"""Synthetic test signals for the audio pass: 48 kHz mono 16-bit PCM (TPDF dither), the format
the MC_WAV tests read. Deterministic (fixed seed), so running it again writes the same files.

    python tests/fixtures/make_fixtures.py

Levels are sine peaks in dBFS unless a name says RMS.
- tone_1k.wav    1 kHz at -18 dBFS, 3 s (Warmth harmonics, Air, limiter, latency)
- sweep.wav      log sweep 20 Hz to 20 kHz at -12 dBFS, 10 s, 10 ms fades (EQ)
- pink.wav       pink noise at -20 dBFS RMS, 8 s (EQ band energy, denoisers)
- steps.wav      1 kHz: 2 s each at -40, -20, -6, then -40 dBFS again (compressor attack and
                 release, limiter); steps land on zero crossings
- gaps.wav       1 kHz at -20 dBFS in bursts (1 s, 0.3 s, 50 ms, 1 s) with gaps of 0.5 to
                 1 s, pink noise at -70 dBFS RMS underneath throughout (gate opening, floor)
"""

import os
import numpy as np

SR = 48000
HERE = os.path.dirname(os.path.abspath(__file__))
rng = np.random.default_rng(20261121)


def db(x):
    return 10 ** (x / 20)


def write(name, x):
    d = (rng.random(len(x)) - rng.random(len(x))) / 32768.0  # TPDF, +-1 LSB
    pcm = np.clip(np.round((x + d) * 32767), -32768, 32767).astype("<i2")
    with open(os.path.join(HERE, name), "wb") as f:
        n = pcm.nbytes
        f.write(b"RIFF" + (36 + n).to_bytes(4, "little") + b"WAVE")
        f.write(b"fmt " + (16).to_bytes(4, "little") + (1).to_bytes(2, "little") + (1).to_bytes(2, "little"))
        f.write(SR.to_bytes(4, "little") + (SR * 2).to_bytes(4, "little") + (2).to_bytes(2, "little") + (16).to_bytes(2, "little"))
        f.write(b"data" + n.to_bytes(4, "little") + pcm.tobytes())
    print(f"{name}: {len(x) / SR:.2f} s, peak {20 * np.log10(np.max(np.abs(x)) + 1e-12):.2f} dBFS")


def tone(secs, peak_db, hz=1000.0):
    t = np.arange(int(secs * SR)) / SR
    return db(peak_db) * np.sin(2 * np.pi * hz * t)


def pink(n, rms_db):
    # 1/f power: white noise shaped by 1/sqrt(f) in the frequency domain, DC removed.
    spec = np.fft.rfft(rng.standard_normal(n))
    f = np.fft.rfftfreq(n, 1 / SR)
    spec[1:] /= np.sqrt(f[1:])
    spec[0] = 0
    x = np.fft.irfft(spec, n)
    return x * db(rms_db) / np.sqrt(np.mean(x * x))


def fade(x, ms=10):
    k = int(ms * SR / 1000)
    w = 0.5 - 0.5 * np.cos(np.pi * np.arange(k) / k)
    x[:k] *= w
    x[-k:] *= w[::-1]
    return x


write("tone_1k.wav", tone(3, -18))

secs, f0, f1 = 10, 20.0, 20000.0
t = np.arange(secs * SR) / SR
k = np.log(f1 / f0)
write("sweep.wav", fade(db(-12) * np.sin(2 * np.pi * f0 * secs / k * (np.exp(t / secs * k) - 1))))

write("pink.wav", fade(pink(8 * SR, -20)))

# 2 s is 2000 whole periods of 1 kHz, so each step starts on a zero crossing.
write("steps.wav", np.concatenate([tone(2, lv) for lv in (-40, -20, -6, -40)]))

parts = [(0.5, None), (1.0, -20), (0.5, None), (0.3, -20), (1.0, None), (0.05, -20), (1.0, None), (1.0, -20), (0.5, None)]
g = np.concatenate([tone(s, lv) if lv is not None else np.zeros(int(s * SR)) for s, lv in parts])
write("gaps.wav", g + pink(len(g), -70))

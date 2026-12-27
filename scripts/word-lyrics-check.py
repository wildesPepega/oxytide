"""The check for word times from LRCLIB, as the tests of 2026-12-27 ran it, on a made-up song.

`norm`, `fixed`, `curve`, `gate`, `short_gaps` and `accept` are the functions of those tests, unchanged. The song and its
words are made from whole numbers and one stream of dice, so that `src/onsets.rs` can make the same samples and must
reach the numbers this prints. Needs numpy and scipy.

    python3 scripts/word-lyrics-check.py                 the numbers
    python3 scripts/word-lyrics-check.py --emit <folder> [seconds]
        song.wav (275 s unless told otherwise), fits.json and early.json for the demo mode
"""
import numpy as np, scipy.signal as sg

HOP = 0.010
SHIFTS = np.arange(-1.5, 1.5001, 0.010)
WINDOW = (-0.053, 0.057)

def norm(flux):
    mean = sg.fftconvolve(flux, np.hanning(301) / np.hanning(301).sum(), 'same')
    dev = np.sqrt(np.maximum(sg.fftconvolve((flux - mean) ** 2, np.hanning(301) / np.hanning(301).sum(), 'same'), 1e-6))
    return np.clip((flux - mean) / (dev + 0.3 * np.median(dev)), -1, 4)
def fixed(x, rate, size=1024):
    p = np.pad(x, (size // 2, size)); at = (np.arange(int((len(p) - size) / (HOP * rate))) * HOP * rate).astype(int); q = np.fft.rfftfreq(size, 1 / rate); band = (q >= 200) & (q <= 4000)
    s = np.concatenate([np.abs(np.fft.rfft(p[a[:, None] + np.arange(size)] * np.hanning(size), axis=1))[:, band] for a in np.array_split(at, 8)])
    level = s.mean(1); run = sg.lfilter([1 / 300], [1, -299 / 300], level) + 1e-6; s = np.log1p(s / run[:, None] * 5)
    return norm(np.concatenate([[0], np.maximum(s[2:] - s[:-2], 0).sum(1), [0]]))
def curve(on, times, shifts=SHIFTS):
    grid = np.arange(len(on)) * HOP
    return np.array([np.interp(times + s, grid, on, left=0, right=0) for s in shifts])
def gate(on, w, window):
    c = np.convolve(curve(on, w).mean(1), [.25, .5, .25], 'same'); near = (SHIFTS > window[0]) & (SHIFTS < window[1])
    return float((c[near].max() - np.median(c)) / c.std()), float(SHIFTS[near][c[near].argmax()]), float((c > c[near].max()).mean()), c, near
def short_gaps(L):
    gaps = np.concatenate([np.diff([w['start_ms'] for w in l['words']]) for l in L if l['words']]); return float(np.mean(gaps < 100)) if len(gaps) else 0.
def accept(gate, short):
    return gate >= 2 and short <= .07

# ---- the made-up song: whole numbers and one stream of dice, so that Rust can make the same samples
class Dice:
    def __init__(self, seed): self.x = seed
    def roll(self):
        self.x = (self.x * 6364136223846793005 + 1442695040888963407) & (2 ** 64 - 1)
        return (self.x >> 11) / 2 ** 53

def lyric():
    dice, lines, t = Dice(7), [], 5000
    for _ in range(14):
        words = []
        for _ in range(6):
            words.append(t); t += 180 + int(dice.roll() * 420)
        lines.append(words); t += 900 + int(dice.roll() * 1600)
    return lines

def song(rate, seconds=70):
    n = rate * seconds; env = np.full(n, 0.02)
    def burst(start, amp, length):
        for i in range(length):
            if start + i < n: env[start + i] += amp * (1 - i / length)
    for k in range(seconds * 2): burst(k * rate // 2, 0.25, rate // 20)
    for words in lyric():
        for t in words: burst(t * rate // 1000, 0.6, rate // 10)
    dice = Dice(3); u = np.array([2 * dice.roll() - 1 for _ in range(n)])
    return (u * env).astype(np.float32)

def heard(move=0):
    """The words as a lyricsfile would give them: up to 20 ms beside the sound, then moved."""
    dice = Dice(11)
    return [dict(words=[dict(start_ms=t + int(dice.roll() * 41) - 20 + move) for t in words]) for words in lyric()]

def emit(folder, seconds=275):
    """A file to play and two answers of LRCLIB for it: `fits.json` passes the check, `early.json` (300 ms early) does not."""
    import json, pathlib, wave
    out = pathlib.Path(folder); out.mkdir(parents=True, exist_ok=True)
    x = song(22050, seconds); on = fixed(x, 22050)
    with wave.open(str(out / 'song.wav'), 'wb') as f:
        f.setnchannels(2); f.setsampwidth(2); f.setframerate(22050); f.writeframes(np.repeat((x * 32767).astype('<i2'), 2).tobytes())
    names = ['paper ', 'boats ', 'drift ', 'under ', 'green ', 'lamps']; text = ''.join(names)
    for label, move in (('fits', 0), ('early', -300)):
        L = heard(move); w = np.array([w['start_ms'] for l in L for w in l['words']]) / 1000
        lines = ''.join(f"- text: {text}\n  start_ms: {l['words'][0]['start_ms']}\n  end_ms: {l['words'][-1]['start_ms'] + 400}\n  words:\n"
                        + ''.join(f"  - text: '{n}'\n    start_ms: {w['start_ms']}\n" for n, w in zip(names, l['words'])) for l in L)
        json.dump({'instrumental': False, 'plainLyrics': (text + '\n') * len(L), 'lyricsfile': "version: '1.0'\nlines:\n" + lines}, open(out / f'{label}.json', 'w'))
        print(f'{label}.json: gate {gate(on, w, WINDOW)[0]:.4f}, short gaps {short_gaps(L):.4f}')

if __name__ == '__main__':
    import sys
    if sys.argv[1:2] == ['--emit']: sys.exit(emit(sys.argv[2], *map(int, sys.argv[3:4])))
    for rate, size in ((22050, 1024), (44100, 2048)):
        x = song(rate); on = fixed(x, rate, size)
        print(f'rate {rate} size {size}: samples {len(x)} first {[float(v) for v in x[:3]]} sum of squares {float((x.astype(float) ** 2).sum()):.6f}')
        print(f'  curve: {len(on)} values; at 500, 1234, 3000, 5000, 6999: {[round(float(on[i]), 4) for i in (500, 1234, 3000, 5000, 6999)]} mean {float(on.mean()):.5f}')
        for move in (0, 300, -30, 80, -80):
            L = heard(move); w = np.array(sorted(w['start_ms'] for l in L for w in l['words'])) / 1000
            z, at, *_ = gate(on, w, WINDOW); short = short_gaps(L)
            print(f'  words moved by {move:4} ms: gate {z:.4f} at {at * 1000:4.0f} ms, short gaps {short:.4f}, accepted {accept(z, short)}')
    L = heard(); print('first line of the lyric, ms:', [w['start_ms'] for w in L[0]['words']], 'last word:', L[-1]['words'][-1]['start_ms'], 'words:', sum(len(l['words']) for l in L))

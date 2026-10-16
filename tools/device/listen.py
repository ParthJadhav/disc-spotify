#!/usr/bin/env python3
"""Listen to the DISC through the Mac's microphone and judge whether music is playing.

    tools/device/listen.py [--seconds 5] [--label NAME] [--baseline-db -60]

Records mono 16 kHz from the default AVFoundation microphone with ffmpeg, then reports per-second loudness (dBFS),
how much of the energy sits in the music band (150 Hz - 6 kHz) and a verdict:
  MIC_BLOCKED  every sample identical (macOS gives silence when microphone access is denied)
  QUIET        loudness at or below the room baseline
  SOUND        clearly louder than the room, with music-band energy
Prints one JSON line. Keeps the WAV in /tmp/disc-listen/<label>.wav for comparisons (e.g. before/after Next).
Compare two recordings with --compare A.wav B.wav: reports whether the spectra differ (a different song).
"""
import argparse, array, json, math, os, subprocess, sys, wave

RATE = 16000
OUT = '/tmp/disc-listen'


def record(seconds, path):
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-f', 'avfoundation', '-i', ':0',
                    '-t', str(seconds), '-ac', '1', '-ar', str(RATE), '-y', path], check=True, timeout=seconds + 20)


def samples(path):
    with wave.open(path) as w:
        raw = w.readframes(w.getnframes())
    a = array.array('h'); a.frombytes(raw)
    return a


def db(rms):
    return -120.0 if rms <= 0 else 20 * math.log10(rms / 32768.0)


def band_share(chunk):
    """Fraction of energy between 150 Hz and 6 kHz, via a small DFT over a 1024-sample window (no numpy needed)."""
    n = 1024
    if len(chunk) < n: return 0.0
    x = chunk[:n]
    total = band = 0.0
    for k in range(1, n // 2, 4):            # every 4th bin is plenty for a coarse share
        re = im = 0.0
        w = 2 * math.pi * k / n
        for i in range(0, n, 2):
            re += x[i] * math.cos(w * i); im -= x[i] * math.sin(w * i)
        p = re * re + im * im; f = k * RATE / n
        total += p
        if 150 <= f <= 6000: band += p
    return band / total if total else 0.0


def spectrum(a):
    """Coarse 16-band log spectrum over the whole recording, for comparing two songs."""
    n = 1024; bands = [0.0] * 16; frames = 0
    for start in range(0, len(a) - n, n * 8):
        x = a[start:start + n]; frames += 1
        for b in range(16):
            k = 2 + b * 30
            re = im = 0.0; w = 2 * math.pi * k / n
            for i in range(0, n, 2):
                re += x[i] * math.cos(w * i); im -= x[i] * math.sin(w * i)
            bands[b] += re * re + im * im
    return [math.log10(v / frames + 1) for v in bands] if frames else bands


def analyse(path, baseline):
    a = samples(path)
    if len(a) == 0 or min(a) == max(a):
        return {'verdict': 'MIC_BLOCKED', 'note': 'all samples identical: allow microphone access for this app'}
    per = []
    for s in range(0, len(a), RATE):
        c = a[s:s + RATE]
        per.append(round(db(math.sqrt(sum(v * v for v in c) / len(c))), 1))
    mean = round(db(math.sqrt(sum(v * v for v in a) / len(a))), 1)
    share = round(band_share(a[len(a) // 2:]), 2)
    verdict = 'SOUND' if mean > baseline + 8 and share > 0.5 else 'QUIET'
    return {'verdict': verdict, 'mean_db': mean, 'per_second_db': per, 'music_band_share': share, 'baseline_db': baseline}


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--seconds', type=float, default=5)
    p.add_argument('--label', default='take')
    p.add_argument('--baseline-db', type=float, default=-60)
    p.add_argument('--compare', nargs=2)
    a = p.parse_args()
    if a.compare:
        s1, s2 = spectrum(samples(a.compare[0])), spectrum(samples(a.compare[1]))
        dist = math.sqrt(sum((x - y) ** 2 for x, y in zip(s1, s2)))
        print(json.dumps({'spectral_distance': round(dist, 2), 'different': dist > 2.0}))
        return
    os.makedirs(OUT, exist_ok=True)
    path = os.path.join(OUT, a.label + '.wav')
    record(a.seconds, path)
    r = analyse(path, a.baseline_db); r['wav'] = path; r['label'] = a.label
    print(json.dumps(r))


if __name__ == '__main__':
    main()

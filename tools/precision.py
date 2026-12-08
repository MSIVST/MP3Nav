r"""End-to-end precision gate (SPEC 1 T1, T2; SPEC 8): decode_raw against FFmpeg's float decoder.

Builds the `decode_raw` example in release, decodes every Layer III valid fixture
(valid/m1_*, m2_*, m25_*), every container/ fixture and, if MP3NAV_MUSIC is set, the two music
files, and compares each with FFmpeg (aligned by cross-correlation, 2,304 samples dropped at each
end). Prints one line per file, then PRECISION GATE PASS or FAIL.
Gates: RMS <= 0.31 LSB and max <= 2 LSB on every file.

reference() and compare() are copied verbatim from the spec author's
C:\.Claude_Garmin\scripts\mp3_bench\run_bench.py (relicensed here; PROVENANCE.md).

usage: python -P tools/precision.py
"""
import json, os, pathlib, subprocess, sys, tempfile

import numpy as np

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = pathlib.Path(os.environ.get('MP3NAV_FIXTURES',
                                       r'C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures'))
MUSIC = ('music_128k_stereo.mp3', 'music_320k_stereo.mp3')
RMS_GATE, MAX_GATE = 0.31, 2.0


def reference(path):
    codec = subprocess.run(['ffprobe', '-v', 'error', '-select_streams', 'a:0', '-show_entries',
                            'stream=codec_name,channels', '-of', 'csv=p=0', str(path)],
                           capture_output=True, text=True, check=True).stdout.strip().split(',')
    raw = subprocess.run(['ffmpeg', '-v', 'error', '-c:a', f'{codec[0]}float', '-i', str(path), '-f', 'f32le',
                          '-c:a', 'pcm_f32le', '-'], capture_output=True, check=True).stdout
    return codec[0], int(codec[1]), np.frombuffer(raw, dtype='<f4').reshape(-1, int(codec[1]))


def compare(pcm, ch, ref):
    """Align decoder output with the reference; RMS and max error in 16-bit LSB, ends trimmed."""
    if ch != ref.shape[1] or len(pcm) == 0:
        return {'error': f'channels {ch} vs reference {ref.shape[1]}'}
    x = pcm.reshape(-1, ch).astype(np.float64)
    y = np.clip(ref.astype(np.float64) * 32768.0, -32768, 32767)
    lmax, seg = 4608, min(16384, len(x) // 2)
    s0 = max(0, len(x) // 2 - seg // 2)
    xs = x[s0:s0 + seg, 0]
    best = None
    lo, hi = max(-lmax, -s0), min(lmax, len(y) - s0 - seg)
    if hi < lo:
        return {'error': 'outputs too short to align'}
    ys = y[s0 + lo:s0 + hi + seg, 0]
    corr = np.correlate(ys, xs, 'valid')
    for k in np.argsort(corr)[::-1][:8]:
        lag = lo + int(k)
        e = np.mean((y[s0 + lag:s0 + lag + seg, 0] - xs) ** 2)
        if best is None or e < best[1]:
            best = (lag, e)
    lag = best[0]
    i0, i1 = max(0, -lag) + 2304, min(len(x), len(y) - lag) - 2304
    if i1 <= i0:
        return {'error': 'no overlap'}
    d = x[i0:i1] - y[i0 + lag:i1 + lag]
    return {'lag': lag, 'rms_lsb': float(np.sqrt(np.mean(d ** 2))), 'max_lsb': float(np.max(np.abs(d))),
            'compared_samples': (i1 - i0), 'dec_len': len(x), 'ref_len': len(y)}


def files():
    valid = sorted(p for p in (FIXTURES / 'valid').glob('*.mp3')
                   if p.name.startswith(('m1_', 'm2_', 'm25_')))
    out = valid + sorted((FIXTURES / 'container').glob('*.mp3'))
    music = os.environ.get('MP3NAV_MUSIC')
    if music:
        out += [pathlib.Path(music) / n for n in MUSIC]
    return out


def build():
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-core', '--example', 'decode_raw'],
                   cwd=ROOT, check=True)
    exe = ROOT / 'target' / 'release' / 'examples' / ('decode_raw.exe' if os.name == 'nt' else 'decode_raw')
    if not exe.is_file():
        sys.exit(f'missing {exe}')
    return exe


def main():
    exe = build()
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        raw = pathlib.Path(tmp) / 'out.raw'
        for path in files():
            stats = json.loads(subprocess.run([str(exe), str(path), str(raw)], capture_output=True,
                                              text=True, check=True).stdout)
            pcm = np.fromfile(raw, dtype='<i2')
            _, _, ref = reference(path)
            r = compare(pcm, stats['channels'], ref)
            name = f'{path.parent.name}/{path.name}'
            if 'error' in r:
                ok = False
                print(f'{name:48} FAIL {r["error"]} {stats}')
                continue
            passed = r['rms_lsb'] <= RMS_GATE and r['max_lsb'] <= MAX_GATE
            ok &= passed
            print(f'{name:48} rms {r["rms_lsb"]:.4f}  max {r["max_lsb"]:.0f}  lag {r["lag"]:5d}  '
                  f'frames {stats["frames"]}  bad {stats["bad"]}  {"ok" if passed else "FAIL"}')
    print('PRECISION GATE PASS' if ok else 'PRECISION GATE FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

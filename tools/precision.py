r"""End-to-end precision gate (SPEC 1 T1, T2; SPEC 8): decode_raw against FFmpeg's float decoder.

Builds the `decode_raw` and `gen_l12` examples in release and compares two sets with FFmpeg
(aligned by cross-correlation, 2,304 samples dropped at each end):
- Layer III: every Layer III valid fixture (valid/m1_*, m2_*, m25_*), every container/ fixture
  and, if MP3NAV_MUSIC is set, the two music files.
- Layers I and II: the Layer II valid fixtures (valid/l2_*), `gen_l12`'s streams (written to
  target/l12/gen) and libtwolame encodes of a deterministic source (target/l12/twolame).
Prints one line per file and a worst-case line per set, then PRECISION GATE PASS or FAIL.
Gates, on every file of both sets: RMS <= 0.31 LSB and max <= 2 LSB (T1, T2), no failing CRC,
and a checked CRC on every protected (`_crc`) file. A file FFmpeg cannot decode fails. On the
Layer I/II set also: no dropped frame (`bad` 0) and the decoded length less than one frame (384
samples per channel for Layer I, 1152 for Layer II) of FFmpeg's, so a frame lost at either end,
which the aligned and trimmed comparison cannot see, fails. The Layer I/II set must be complete:
gen/ holds `.mp1` and `.mp2` streams and twolame/ one `.mp2` per entry of TWOLAME.

reference() and compare() are copied verbatim from the spec author's
C:\.Claude_Garmin\scripts\mp3_bench\run_bench.py (relicensed here; PROVENANCE.md).

usage: python -P tools/precision.py
"""
import json, os, pathlib, shutil, subprocess, sys, tempfile, wave

import numpy as np

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIXTURES = pathlib.Path(os.environ.get('MP3NAV_FIXTURES',
                                       r'C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures'))
MUSIC = ('music_128k_stereo.mp3', 'music_320k_stereo.mp3')
RMS_GATE, MAX_GATE = 0.31, 2.0
L12 = ROOT / 'target' / 'l12'
# libtwolame encodes: (rate, channels, kbit/s, options, name suffix; `_crc` when protected).
TWOLAME = (
    (44100, 2, 192, ['-mode', 'joint_stereo', '-error_protection', '1'], '_joint_crc'),
    (44100, 2, 256, ['-mode', 'stereo'], '_stereo'),
    (44100, 2, 384, ['-mode', 'dual_channel'], '_dual'),
    (48000, 1, 64, [], ''),
    (48000, 2, 64, [], ''),
    (32000, 2, 64, [], ''),
    (24000, 2, 96, ['-mode', 'joint_stereo', '-error_protection', '1'], '_joint_crc'),
    (22050, 2, 64, [], ''),
    (16000, 1, 32, [], ''),
)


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


def source_wav(path):
    """6 s, 44.1 kHz, 16-bit stereo: 3 s of log sweep from 20 Hz to 20 kHz at -6 dBFS peak, then
    3 s of uniform white noise (numpy seed 1) at -12 dBFS peak; the right channel is the left
    delayed by 37 samples."""
    fs, n, f0, f1 = 44100, 3 * 44100, 20.0, 20000.0
    t = np.arange(n) / fs
    k = np.log(f1 / f0)
    sweep = 10 ** (-6 / 20) * np.sin(2 * np.pi * f0 * 3.0 / k * (np.exp(t * k / 3.0) - 1))
    noise = 10 ** (-12 / 20) * np.random.default_rng(1).uniform(-1.0, 1.0, n)
    left = np.concatenate([sweep, noise])
    right = np.concatenate([np.zeros(37), left[:-37]])
    pcm = np.round(np.stack([left, right], axis=1) * 32767).astype('<i2')
    with wave.open(str(path), 'wb') as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(fs)
        w.writeframes(pcm.tobytes())


def l12_files():
    """Regenerates target/l12/gen (gen_l12's streams) and target/l12/twolame (libtwolame encodes)."""
    for d in ('gen', 'twolame'):
        shutil.rmtree(L12 / d, ignore_errors=True)
        (L12 / d).mkdir(parents=True)
    subprocess.run([str(example('gen_l12')), str(L12 / 'gen')], check=True, stdout=subprocess.DEVNULL)
    src = L12 / 'twolame' / 'source.wav'
    source_wav(src)
    for rate, ch, kbps, opts, suffix in TWOLAME:
        out = L12 / 'twolame' / f'tl_{rate}_{ch}ch_{kbps}k{suffix}.mp2'
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', str(src), '-ar', str(rate), '-ac', str(ch),
                        '-c:a', 'libtwolame', '-b:a', f'{kbps}k', *opts, str(out)], check=True)


def l12_set(root=None):
    """The Layer I/II set found under `root` (default target/l12), without generating anything:
    (files, problems). `problems` is empty when the set is complete: gen/ holds `.mp1` and `.mp2`
    streams and twolame/ at least len(TWOLAME) `.mp2` files."""
    root = root or L12
    gen = sorted((root / 'gen').glob('*.mp[12]'))
    tl = sorted((root / 'twolame').glob('*.mp2'))
    problems = []
    for ext in ('.mp1', '.mp2'):
        if not any(p.suffix == ext for p in gen):
            problems.append(f'no {ext} stream in {root / "gen"}')
    if len(tl) < len(TWOLAME):
        problems.append(f'{len(tl)} of {len(TWOLAME)} libtwolame encodes in {root / "twolame"}')
    return sorted((FIXTURES / 'valid').glob('l2_*.mp3')) + gen + tl, problems


def example(name):
    return ROOT / 'target' / 'release' / 'examples' / (f'{name}.exe' if os.name == 'nt' else name)


def build():
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-core', '--example', 'decode_raw',
                    '--example', 'gen_l12'], cwd=ROOT, check=True)
    for name in ('decode_raw', 'gen_l12'):
        if not example(name).is_file():
            sys.exit(f'missing {example(name)}')
    return example('decode_raw')


def check_set(title, paths, exe, raw, l12):
    """Prints one line per file and the set's worst case; returns whether every file passed."""
    ok, worst_rms, worst_max = True, (0.0, '-'), (0.0, '-')
    for path in paths:
        stats = json.loads(subprocess.run([str(exe), str(path), str(raw)], capture_output=True,
                                          text=True, check=True).stdout)
        pcm = np.fromfile(raw, dtype='<i2')
        name = f'{path.parent.name}/{path.name}'
        crc_ok = stats['crc_bad'] == 0 and (stats['crc_checked'] > 0 or '_crc' not in path.stem)
        crc = f'  crc {stats["crc_checked"]}/{stats["crc_bad"]}' if l12 or not crc_ok else ''
        try:
            _, _, ref = reference(path)
        except subprocess.CalledProcessError as e:
            ok = False
            print(f'{name:48} FAIL FFmpeg cannot decode it: {e.stderr!r} {stats}')
            continue
        r = compare(pcm, stats['channels'], ref)
        if 'error' in r:
            ok = False
            print(f'{name:48} FAIL {r["error"]} {stats}')
            continue
        passed = r['rms_lsb'] <= RMS_GATE and r['max_lsb'] <= MAX_GATE and crc_ok
        lens = ''
        if l12:
            frame = 384 if path.suffix == '.mp1' else 1152
            passed &= stats['bad'] == 0 and abs(r["dec_len"] - r["ref_len"]) < frame
            lens = f'  len {r["dec_len"]}/{r["ref_len"]}'
        ok &= passed
        worst_rms = max(worst_rms, (r['rms_lsb'], name))
        worst_max = max(worst_max, (r['max_lsb'], name))
        print(f'{name:48} rms {r["rms_lsb"]:.4f}  max {r["max_lsb"]:.0f}  lag {r["lag"]:5d}  '
              f'frames {stats["frames"]}  bad {stats["bad"]}{crc}{lens}  {"ok" if passed else "FAIL"}')
    print(f'worst {title}: rms {worst_rms[0]:.4f} ({worst_rms[1]})  max {worst_max[0]:.0f} '
          f'({worst_max[1]})  {len(paths)} files')
    return ok


def main():
    exe = build()
    with tempfile.TemporaryDirectory() as tmp:
        raw = pathlib.Path(tmp) / 'out.raw'
        ok = check_set('Layer III', files(), exe, raw, l12=False)
        l12_files()
        paths, problems = l12_set()
        for pr in problems:
            print(f'FAIL Layer I/II set incomplete: {pr}')
        ok &= check_set('Layers I/II', paths, exe, raw, l12=True) and not problems
    print('PRECISION GATE PASS' if ok else 'PRECISION GATE FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

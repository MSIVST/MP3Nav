r"""Stream sample-count gate (SPEC 8, Stream checks): `stream_dump`'s total samples against the
length of FFmpeg's output (`ffmpeg -i F -f s16le -`, bytes / (2 * channels)), as a black box.

Files: every valid fixture except `ff_*` (free format), every `container/` and `stream/` fixture
and the Layer I/II set of tools/precision.py (generated here with its l12_files()). An empty set
or a missing file fails. Prints one line per file, then STREAM GATE PASS or STREAM GATE FAIL.

usage: python -P tools/stream_checks.py
"""
import json, pathlib, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))  # python -P leaves the script's directory off sys.path
import precision  # noqa: E402

ROOT, FIXTURES = precision.ROOT, precision.FIXTURES
# 16 valid + 8 container + 1 stream + 42 Layer I/II.
EXPECTED = 16 + 8 + 1 + 42


def build():
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-core', '--example', 'stream_dump',
                    '--example', 'gen_l12'], cwd=ROOT, check=True)
    exe = precision.example('stream_dump')
    if not exe.is_file():
        sys.exit(f'missing {exe}')
    return exe


def fixture_files():
    out = [p for p in sorted((FIXTURES / 'valid').glob('*.mp3')) if not p.name.startswith('ff_')]
    for d in ('container', 'stream'):
        out += sorted((FIXTURES / d).glob('*.mp3'))
    return out


def ffmpeg_samples(path, channels):
    raw = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(path), '-f', 's16le', '-'],
                         capture_output=True, check=True).stdout
    return len(raw) // (2 * channels)


def ffprobe_channels(path):
    """The channel count FFmpeg decodes the file to, from ffprobe (not from stream_dump, whose
    count is part of what is being checked)."""
    out = subprocess.run(['ffprobe', '-v', 'error', '-select_streams', 'a:0', '-show_entries',
                          'stream=channels', '-of', 'csv=p=0', str(path)],
                         capture_output=True, text=True, check=True).stdout.strip()
    return int(out.split(',')[-1])


def main():
    exe = build()
    precision.l12_files()
    l12, problems = precision.l12_set()
    ok = not problems
    for pr in problems:
        print(f'FAIL Layer I/II set incomplete: {pr}')
    paths = fixture_files() + l12
    if len(paths) != EXPECTED:
        ok = False
        print(f'FAIL {len(paths)} files, expected {EXPECTED}')
    with tempfile.TemporaryDirectory() as tmp:
        out = pathlib.Path(tmp) / 'out.pcm'
        for path in paths:
            name = f'{path.parent.name}/{path.name}'
            if not path.is_file():
                ok = False
                print(f'{name:48} FAIL missing')
                continue
            res = subprocess.run([str(exe), str(path), str(out)], capture_output=True, text=True)
            try:
                s = json.loads(res.stdout)
            except ValueError:
                ok = False
                print(f'{name:48} FAIL stream_dump: {res.stderr.strip()!r}')
                continue
            try:
                want = ffmpeg_samples(path, ffprobe_channels(path))
            except subprocess.CalledProcessError as e:
                ok = False
                print(f'{name:48} FAIL FFmpeg cannot decode it: {e.stderr!r}')
                continue
            good = s['open'] == 0 and s['end'] == 0 and s['samples'] == want
            ok &= good
            print(f'{name:48} samples {s["samples"]:7d}  ffmpeg {want:7d}  duration {s["duration"]:7d}  '
                  f'exact {s["exact"]}  skipped {s["skipped"]}  {"ok" if good else "FAIL"}')
    print(f'{len(paths)} files')
    print('STREAM GATE PASS' if ok else 'STREAM GATE FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

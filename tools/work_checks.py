r"""Work gate (SPEC 7, Bounded work, shown three ways; docs/bounded-work.md): every call's work
counters against the invariants, on the host.

Builds `work_dump` (release, `--features work`) and `stream_dump` (release, without the feature),
writes the junk kinds of tools/arm/make_junk.py to a temp dir, and runs `work_dump` on each set:
- fixtures: every file of MP3Nav's fixture directories (SPEC 8: valid/, container/, stream/,
  malformed/, fuzz/, cve/, is_topband/) and the Layer I/II set of tools/precision.py;
- junk: the 16 junk inputs;
- music: MP3NAV_MUSIC's two excerpts, when it is set;
- ha: the HydrogenAudio pack in MP3NAV_HA (its .mp1/.mp2/.mp3 files), when it is set;
each through the frame API, and through the stream at windows 4,096 and 8,192 with seeks to
1000, 30000 and 4000000000 after the decode to the end. `work_dump` checks every call
(`Work::check`). On every stream run the SHA-256 of the PCM decoded before the seeks must equal
that of `stream_dump`'s output at the same window: the counters change nothing.
Prints one line per set and mode, then WORK GATE PASS or WORK GATE FAIL. An empty set, a missing
file or a `work_dump` line missing fails.

usage: python -P tools/work_checks.py
"""
import hashlib, os, pathlib, re, subprocess, sys, tempfile

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))  # python -P leaves the script's directory off sys.path
sys.path.insert(0, str(HERE / 'arm'))
import make_junk  # noqa: E402
import precision  # noqa: E402

ROOT, FIXTURES = precision.ROOT, precision.FIXTURES
DIRS = ('valid', 'container', 'stream', 'malformed', 'fuzz', 'cve', 'is_topband')
WINDOWS = (4096, 8192)
SEEKS = ('1000', '30000', '4000000000')
BATCH = 40  # files per work_dump run: keeps the command line short
LINE = re.compile(r'^(?P<name>\S+) calls=(?P<calls>\d+) worst_scan=(?P<s0>\d+)/(?P<s1>\d+) '
                  r'worst_moved=(?P<m0>\d+)/(?P<m1>\d+) pcm=(?P<pcm>[0-9a-f]{64}) ok$')


def build():
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-core', '--example', 'stream_dump',
                    '--example', 'gen_l12'], cwd=ROOT, check=True)
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-core', '--features', 'work',
                    '--example', 'work_dump'], cwd=ROOT, check=True)
    for name in ('stream_dump', 'gen_l12', 'work_dump'):
        if not precision.example(name).is_file():
            sys.exit(f'missing {precision.example(name)}')
    return precision.example('work_dump'), precision.example('stream_dump')


def fixture_files():
    out = []
    for d in DIRS:
        out += sorted(p for p in (FIXTURES / d).glob('*') if p.is_file() and p.suffix in ('.mp3', '.mp2', '.mp1'))
    l12, problems = precision.l12_set()
    if problems:
        precision.l12_files()
        l12, problems = precision.l12_set()
    return out + l12, problems


def env_files(var, names=None):
    """The files of the directory in `var`, or None when it is not set."""
    d = os.environ.get(var)
    if not d:
        return None
    d = pathlib.Path(d)
    if names:
        return [d / n for n in names]
    return sorted(p for p in d.rglob('*') if p.is_file() and p.suffix.lower() in ('.mp1', '.mp2', '.mp3'))


def work_dump(exe, args, paths):
    """{path: (ok, match or FAIL line)} for every path, in batches."""
    out = {}
    for i in range(0, len(paths), BATCH):
        part = paths[i:i + BATCH]
        res = subprocess.run([str(exe), *args, *map(str, part)], capture_output=True, text=True)
        lines = res.stdout.splitlines()
        for k, path in enumerate(part):
            line = lines[k] if k < len(lines) else f'FAIL no line (exit {res.returncode}: {res.stderr.strip()[-200:]!r})'
            m = LINE.match(line)
            out[path] = (m is not None and m['name'] == path.name, m or line)
    return out


def stream_hash(exe, path, window, tmp):
    pcm = pathlib.Path(tmp) / 'out.pcm'
    pcm.unlink(missing_ok=True)
    subprocess.run([str(exe), str(path), str(pcm), '--window', str(window)], capture_output=True)
    return hashlib.sha256(pcm.read_bytes()).hexdigest() if pcm.is_file() else None


def check_set(title, paths, wexe, sexe, tmp):
    """Runs one set through the three modes; prints a line per mode; returns ok."""
    ok = True
    if not paths:
        print(f'{title:8} FAIL empty set')
        return False
    for p in paths:
        if not p.is_file():
            ok = False
            print(f'{title:8} FAIL missing {p}')
    paths = [p for p in paths if p.is_file()]
    modes = [('frame', ['--frame'], None)] + [
        (f'stream w{w}', ['--stream', '--window', str(w)] + [a for t in SEEKS for a in ('--seek', t)], w)
        for w in WINDOWS]
    for mode, args, window in modes:
        res = work_dump(wexe, args, paths)
        good, calls, scan, moved, diff = True, 0, (0.0, '-'), (0.0, '-'), 0
        for p, (fine, m) in res.items():
            if not fine:
                good = False
                print(f'  {title} {mode} {p.parent.name}/{p.name}: {m if isinstance(m, str) else m.group(0)}')
                continue
            calls += int(m['calls'])
            s, mv = int(m['s0']) / max(int(m['s1']), 1), int(m['m0']) / max(int(m['m1']), 1)
            scan = (s, p.name) if s > scan[0] else scan
            moved = (mv, p.name) if mv > moved[0] else moved
            if window is not None and stream_hash(sexe, p, window, tmp) != m['pcm']:
                diff += 1
                good = False
                print(f'  {title} {mode} {p.parent.name}/{p.name}: PCM differs from stream_dump')
        ok &= good
        print(f'{title:8} {mode:12} files {len(paths):4d}  calls {calls:8d}  '
              f'worst scan {scan[0]:.3f} ({scan[1]})  worst moved {moved[0]:.3f} ({moved[1]})  '
              f'pcm differs {diff if window is not None else "-"}  {"ok" if good else "FAIL"}')
    return ok


def main():
    wexe, sexe = build()
    fixtures, problems = fixture_files()
    ok = not problems
    for pr in problems:
        print(f'FAIL Layer I/II set incomplete: {pr}')
    junk = make_junk.build()
    if len(junk) != 16:
        ok = False
        print(f'FAIL {len(junk)} junk inputs, expected 16')
    with tempfile.TemporaryDirectory() as tmp:
        jd = pathlib.Path(tmp) / 'junk'
        jd.mkdir()
        for n, b in junk.items():
            (jd / n).write_bytes(b)
        sets = [('fixtures', fixtures), ('junk', sorted(jd.glob('*.mp3')))]
        music = env_files('MP3NAV_MUSIC', precision.MUSIC)
        ha = env_files('MP3NAV_HA')
        sets += [('music', music)] if music is not None else []
        sets += [('ha', ha)] if ha is not None else []
        for title, paths in sets:
            ok &= check_set(title, paths, wexe, sexe, tmp)
    skipped = [v for v in ('MP3NAV_MUSIC', 'MP3NAV_HA') if not os.environ.get(v)]
    if skipped:
        print(f'not set, not run: {", ".join(skipped)}')
    print('WORK GATE PASS' if ok else 'WORK GATE FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

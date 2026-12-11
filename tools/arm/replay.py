r"""ARM replay gate (plan 4, task 5; SPEC 7, ARM replay): the fuzz corpus ($MP3NAV_CORPUS), the
malformed set, the junk kinds and, with --ha, the HydrogenAudio pack, replayed on ARM1176
emulation in both profiles (mp3nav_rs_O3 and mp3nav_rs_s) through both APIs and compared with
the host (`decode_raw` for the frame API, `stream_dump` for the stream API) under identical
settings. Prints a gate line per set, profile and API, then `ARM REPLAY PASS` or
`ARM REPLAY FAIL`.

Sets and settings: corpus `frame/` files and malformed/junk/HA files replay whole; corpus
`stream/` files drop their 8 settings bytes for the frame API and replay with their own window,
seekability and seeks (whole reads) for the stream API; every other stream replay uses window
8192, a seekable source and seeks to 1000, 30000 and 4000000000.

Every input must show: no fault, T7 <= 2048 on every call, every call within its SPEC 7 limit
(`gates.call_limits` for the stream, 2,000,000 + 16 * file bytes per frame-API call), and PCM,
`tell` and post-seek `skipped` equal to the host's. Unaligned accesses are checked with
run_bench's `check='unaligned'` on every junk input, every input of at most 16384 bytes and
every 32nd larger one (the per-access Unicorn hook costs ~12x the plain run, measured: checking
every byte of the malformed set would take days; the checked counts are printed per line).

Inputs run in parallel worker processes (one emulator start per input: measured start overhead
is ~0.02 s against seconds of emulation on full-size inputs). `--require-corpus` fails when
either corpus directory is empty; `--ha` without MP3NAV_HA fails likewise.

usage: python -P tools/arm/replay.py RESULTS_DIR [--require-corpus] [--ha] [--selftest] [--workers N]
"""
import hashlib
import importlib.util
import json
import os
import pathlib
import random
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ProcessPoolExecutor, as_completed

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(ROOT / 'tools'))
sys.path.insert(0, str(ROOT / 'tools' / 'fuzz'))
import precision  # noqa: E402
import settings as settings_twin  # noqa: E402  (tools/fuzz/settings.py, the Settings::parse twin)


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


GATES = load_module('mp3nav_gates', HERE / 'gates.py')
SEEKS = (1000, 30000, 4_000_000_000)
CHECK_MAX = 16384
T7 = 2048

# --- workers -----------------------------------------------------------------------------

RB = GATES_MOD = MANIFEST = None
DECODE_RAW = STREAM_DUMP = WORK_DUMP = None
TMP = None
FRAMES_CACHE = {}


def _init(results_dir, decode_raw, stream_dump, work_dump):
    global RB, GATES_MOD, MANIFEST, DECODE_RAW, STREAM_DUMP, WORK_DUMP, TMP
    RB = load_module('mp3nav_run_bench', HERE / 'run_bench.py')
    GATES_MOD = GATES
    MANIFEST = json.loads((pathlib.Path(results_dir) / 'manifest.json').read_text())
    DECODE_RAW, STREAM_DUMP, WORK_DUMP = decode_raw, stream_dump, work_dump
    TMP = pathlib.Path(tempfile.mkdtemp(prefix=f'mp3nav-replay-{os.getpid()}-'))


def _emulate(fn, *args, **kw):
    """One Unicorn run, retried once on an emulator exception or a non-timeout error result:
    under parallel load Unicorn intermittently fails to allocate ('can't start new thread',
    UcError) on inputs that pass in isolation (plan 4 task 5 corpus, 2026-12-11). A genuine
    decoder fault (bad PCM, fault, unaligned) is in the result dict, not an exception, and a
    timeout stop is not retried."""
    try:
        r = fn(*args, **kw)
    except Exception:
        return fn(*args, **kw)
    if isinstance(r, dict) and 'error' in r and 'timeout' not in str(r['error']):
        return fn(*args, **kw)
    return r


def _host_frames(path, window, forward, seeks):
    """Per-call Work.frames of the host stream run (work_dump --frames), or None."""
    key = (str(path), window, forward, seeks)
    if key not in FRAMES_CACHE:
        cmd = [WORK_DUMP, '--stream', '--window', str(window), '--frames']
        if forward:
            cmd.append('--forward')
        for t in seeks:
            cmd += ['--seek', str(t)]
        cmd.append(str(path))
        res = subprocess.run(cmd, capture_output=True, text=True)
        frames = None
        if res.returncode == 0:
            for tok in res.stdout.split():
                if tok.startswith('frames='):
                    try:
                        frames = [int(x) for x in tok[7:].split(',') if x]
                    except ValueError:
                        frames = None
        FRAMES_CACHE[key] = frames
    return FRAMES_CACHE[key]


def _checked(setname, idx, nbytes):
    return setname == 'junk' or nbytes <= CHECK_MAX or idx % 32 == 0


def _frame_task(task):
    setname, variant, idx, path = task
    data = pathlib.Path(path).read_bytes()
    checked = _checked(setname, idx, len(data))
    bad = []
    try:
        r = _emulate(RB.run, MANIFEST[variant], data, check='unaligned' if checked else False)
    except Exception as e:  # emulator failure on this input is a finding, not a crash of the gate
        return (task, False, checked, f'emulator error: {e!r}')
    if 'error' in r:
        bad.append(r['error'])
    if r.get('rc') != 0:
        bad.append(f"rc {r.get('rc')}")
    if r.get('faults'):
        bad.append(f"faults {r['faults'][:2]}")
    if checked and r.get('unaligned'):
        bad.append(f"unaligned {r['unaligned'][:2]}")
    if r.get('stack', 0) > T7:
        bad.append(f"stack {r['stack']}")
    calls = r.get('calls') or []
    limit = 2_000_000 + 16 * len(data)
    worst = max((c[0] for c in calls), default=0)
    if worst > limit:
        bad.append(f'call {worst} instr > {limit}')
    raw = TMP / 'frame.pcm'
    res = subprocess.run([DECODE_RAW, path, str(raw)], capture_output=True, text=True)
    if res.returncode != 0:
        bad.append(f'host decode_raw exit {res.returncode}')
    elif 'error' in r:
        pass  # already recorded; there is no ARM PCM to compare
    else:
        # PCM equality only (as in gates.py): run()'s samples/channels/rate are the harness
        # ctx's totals/final values, not decode_raw's per-channel stats on mixed inputs.
        host_pcm = raw.read_bytes()
        arm_pcm = r.get('pcm')
        arm_bytes = arm_pcm.tobytes() if hasattr(arm_pcm, 'tobytes') else bytes(arm_pcm or b'')
        if hashlib.sha256(arm_bytes).hexdigest() != hashlib.sha256(host_pcm).hexdigest():
            bad.append('pcm differs')
    return (task, not bad, checked, '; '.join(bad[:3]))


class _Host2:
    """stream_dump under one run's settings (window, seekability), cached per (path, seek)."""

    def __init__(self, exe, tmp):
        self.exe, self.raw, self.cache = exe, pathlib.Path(tmp) / 'host.pcm', {}

    def run(self, path, window, forward, seek=None):
        key = (str(path), window, forward, seek)
        if key not in self.cache:
            cmd = [self.exe, str(path), str(self.raw), '--window', str(window)]
            if forward:
                cmd.append('--forward')
            if seek is not None:
                cmd += ['--seek', str(seek)]
            r = subprocess.run(cmd, capture_output=True, text=True)
            ok = r.returncode == 0
            self.cache[key] = (json.loads(r.stdout) if ok else None, self.raw.read_bytes() if ok else b'')
        return self.cache[key]


def _stream_task(task):
    setname, variant, idx, path, window, forward, seeks = task
    data = pathlib.Path(path).read_bytes()
    checked = _checked(setname, idx, len(data))
    bad = []
    try:
        # The ctx seek targets are unsigned long (32-bit); u64::MAX clamps in the stream, so
        # 0xFFFFFFFF (which clamps identically on any file shorter than 2^32 samples) is equal.
        arm_seeks = tuple(min(t, 0xFFFFFFFF) for t in seeks)
        r = _emulate(RB.run_stream, MANIFEST[variant + '_stream'], data, True, arm_seeks, False,
                     check='unaligned' if checked else False, window=window, forward=forward)
    except Exception as e:
        return (task, False, checked, f'emulator error: {e!r}')
    if not GATES_MOD.run_ok(r):
        bad.append(f"run not ok (rc {r.get('rc')}, error {r.get('error')})")
    if r.get('faults'):
        bad.append(f"faults {r['faults'][:2]}")
    if checked and r.get('unaligned'):
        bad.append(f"unaligned {r['unaligned'][:2]}")
    if GATES_MOD.run_ok(r):
        calls = r['calls']
        peak = max((c[2] for c in calls), default=0)
        if peak > T7:
            bad.append(f'stack {peak}')
        if any(c[3] for c in calls):
            bad.append('private stack used')
        r = dict(r)
        r['cand'] = GATES_MOD.cands(data)
        frames = _host_frames(path, window, forward, arm_seeks)
        over = [(k, i, lim) for k, i, lim in GATES_MOD.call_limits(r, True, frames) if i > lim]
        if over:
            bad.append(f'over limit {over[:2]}')
        host = _Host2(STREAM_DUMP, TMP)
        h, pcm = host.run(path, window, forward)
        if h is None:
            bad.append('host stream_dump failed')
        else:
            same = (r['open_rc'], r['end_rc'], r['samples'], r['skipped'], r['pcm_sha256']) == (
                h['open'], h['end'], h['samples'], h['skipped'], hashlib.sha256(pcm).hexdigest())
            if same and h['open'] == 0:
                same = (r['channels'], r['rate'], r['duration'], r['exact']) == (
                    h['channels'], h['rate'], h['duration'], h['exact'])
            if not same:
                bad.append(f"full mismatch arm {(r['open_rc'], r['end_rc'], r['samples'], r['skipped'])} "
                           f"host {(h['open'], h['end'], h['samples'], h['skipped'])}")
            if r['open_rc'] == 0 and [q['target'] for q in r['seeks']] != list(arm_seeks):
                bad.append('seek targets missing')
            for q in r['seeks']:
                hs, pcm_s = host.run(path, window, forward, q['target'])
                n = q['samples'] * r['channels'] * 2
                # The adapter ctx stores tell in a 32-bit unsigned long (the core tell is u64;
                # a Xing F=0xFFFFFFFF tell exceeds 2^32): compare the low 32 bits.
                if hs is None or q['rc'] != hs['seek'] or len(pcm_s) < n \
                        or hashlib.sha256(pcm_s[:n]).hexdigest() != q['sha256'] \
                        or q['tell'] != (hs['seek_tell'] & 0xFFFFFFFF) \
                        or q.get('skipped') != hs.get('seek_skipped'):
                    bad.append(f"seek {q['target']} mismatch (arm rc/tell/skipped {q['rc']}/{q['tell']}/{q.get('skipped')}, "
                               f"host {None if hs is None else (hs['seek'], hs['seek_tell'], hs.get('seek_skipped'))})")
                    break
    return (task, not bad, checked, '; '.join(bad[:3]))


# --- sets --------------------------------------------------------------------------------

def _files(directory):
    p = pathlib.Path(directory)
    return sorted(f for f in p.iterdir() if f.is_file()) if p.is_dir() else []


def build_sets(tmp, ha, require_corpus):
    """(sets, ok) with sets = [(name, [(path, stream_settings_or_None)])]; stream settings None
    means the other-set rule (8192, seekable, SEEKS). Corpus stream files are also written
    stripped (settings dropped) under tmp for the frame API."""
    sets = []
    ok = True
    corpus = pathlib.Path(os.environ.get('MP3NAV_CORPUS', ROOT.parent / 'mp3nav-rs-corpus'))
    frame_files, stream_files = _files(corpus / 'frame'), _files(corpus / 'stream')
    if require_corpus and (not frame_files or not stream_files):
        print(f'corpus FAIL empty corpus under {corpus} (frame {len(frame_files)}, stream {len(stream_files)})')
        ok = False
    stripped_dir = pathlib.Path(tmp) / 'corpus-stripped'
    stripped_dir.mkdir(exist_ok=True)
    corpus_items = [(p, None) for p in frame_files]
    for p in stream_files:
        settings, rest = settings_twin.parse(p.read_bytes())
        sp = stripped_dir / p.name
        sp.write_bytes(rest)
        corpus_items.append((sp, settings))
    # frame-api paths: stripped for stream files (second element marks them); handled by caller
    sets.append(('corpus', corpus_items, frame_files, stream_files))
    import make_malformed
    import work_checks

    l12, problems = precision.l12_set()
    if problems:
        precision.l12_files()
        l12, problems = precision.l12_set()
    mdir = pathlib.Path(tmp) / 'malformed'
    mdir.mkdir(exist_ok=True)
    for name, blob in make_malformed.build(precision.FIXTURES, l12):
        (mdir / f'{name}.mp3').write_bytes(blob)
    sets.append(('malformed', [(p, None) for p in _files(mdir)], None, None))
    mj = GATES.module(HERE / 'make_junk.py')
    jdir = pathlib.Path(tmp) / 'junk'
    jdir.mkdir(exist_ok=True)
    for name, blob in mj.build().items():
        (jdir / name).write_bytes(blob)
    sets.append(('junk', [(p, None) for p in _files(jdir)], None, None))
    if ha:
        ha_files = work_checks.env_files('MP3NAV_HA')
        if not ha_files:
            print('ha FAIL --ha given but MP3NAV_HA is unset or empty')
            ok = False
        sets.append(('ha', [(p, None) for p in ha_files], None, None))
    return sets, ok


def selftest():
    """1,000 seeded random 8-byte prefixes through the Python twin and check_files
    --print-settings; the decoded settings must agree exactly."""
    exe = precision.example('check_files')
    if not exe.is_file():
        subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-check', '--example', 'check_files'],
                       cwd=ROOT, check=True)
        exe = precision.example('check_files')
    rng = random.Random(20261210)
    prefixes = [bytes(rng.getrandbits(8) for _ in range(8)) for _ in range(1000)]
    res = subprocess.run([str(exe), '--print-settings', *[p.hex() for p in prefixes]],
                         capture_output=True, text=True)
    if res.returncode != 0:
        print(f'selftest FAIL check_files --print-settings exit {res.returncode}: {res.stderr[-300:]!r}')
        return False
    lines = res.stdout.splitlines()
    if len(lines) != len(prefixes):
        print(f'selftest FAIL {len(lines)} lines for {len(prefixes)} prefixes')
        return False
    for raw, line in zip(prefixes, lines):
        want = json.loads(line)
        got = settings_twin.parse(raw)[0]
        if got != want:
            print(f'selftest FAIL prefix {raw.hex()}: twin {got} != rust {want}')
            return False
    print('selftest PASS 1000 prefixes (settings.py == check_files --print-settings)')
    return True


def main():
    args = sys.argv[1:]
    workers = min(8, os.cpu_count() or 4)
    if '--workers' in args:
        i = args.index('--workers')
        workers, args = int(args[i + 1]), args[:i] + args[i + 2:]
    flags = {a for a in args if a.startswith('--')}
    rest = [a for a in args if not a.startswith('--')]
    if '--selftest' in flags:
        return 0 if selftest() else 1
    if len(rest) != 1:
        sys.exit(__doc__)
    results_dir = pathlib.Path(rest[0])
    manifest = json.loads((results_dir / 'manifest.json').read_text())
    ok = True
    for v in ('O3', 's'):
        for suffix in ('', '_stream'):
            if f'mp3nav_rs_{v}{suffix}' not in manifest:
                print(f'FAIL variant mp3nav_rs_{v}{suffix} missing from {results_dir}/manifest.json (run build_arm.py)')
                ok = False
    if not ok:
        print('ARM REPLAY FAIL')
        return 1
    decode_raw = str(precision.build())
    stream_dump = str(precision.example('stream_dump'))
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-core', '--features', 'work',
                    '--example', 'work_dump'], cwd=ROOT, check=True)
    work_dump = str(precision.example('work_dump'))
    with tempfile.TemporaryDirectory(prefix='mp3nav-replay-') as tmp:
        sets, sets_ok = build_sets(tmp, '--ha' in flags, '--require-corpus' in flags)
        ok &= sets_ok
        with ProcessPoolExecutor(max_workers=workers, initializer=_init,
                                 initargs=(str(results_dir), decode_raw, stream_dump, work_dump)) as pool:
            for setname, items, frame_files, stream_files in sets:
                if setname == 'corpus':
                    print(f'corpus: {len(frame_files)} frame files, {len(stream_files)} stream files', flush=True)
                    if not items:
                        continue
                for variant in ('O3', 's'):
                    for api in ('frame', 'stream'):
                        if setname == 'corpus' and api == 'frame':
                            # whole frame files + stripped stream files (items holds both)
                            tasks = [(setname, f'mp3nav_rs_{variant}', i, str(p))
                                     for i, (p, _s) in enumerate(items)]
                            fn = _frame_task
                        elif api == 'frame':
                            tasks = [(setname, f'mp3nav_rs_{variant}', i, str(p))
                                     for i, (p, _s) in enumerate(items)]
                            fn = _frame_task
                        else:
                            tasks = []
                            for i, (p, st) in enumerate(items):
                                if st is None:
                                    tasks.append((setname, f'mp3nav_rs_{variant}', i, str(p), 8192, False, SEEKS))
                                else:
                                    tasks.append((setname, f'mp3nav_rs_{variant}', i, str(p),
                                                  st['window'], st['forward'], tuple(st['seeks'])))
                            fn = _stream_task
                        t0 = time.time()
                        results = {}

                        def collect(pool, pending):
                            futs = {pool.submit(fn, tasks[i]): i for i in pending}
                            for fut in as_completed(futs):
                                i = futs[fut]
                                try:
                                    results[i] = fut.result()[1:]
                                except Exception as e:  # a worker exception is this input's failure
                                    results[i] = (False, False, f'worker error: {e!r}')

                        pending = list(range(len(tasks)))
                        for _attempt in range(3):
                            try:
                                collect(pool, pending)
                                break
                            except Exception as e:  # BrokenProcessPool: a worker died abruptly
                                print(f'  note: worker pool broke ({e!r}); recreating and resuming', flush=True)
                                pool.shutdown(wait=False, cancel_futures=True)
                                pool = ProcessPoolExecutor(
                                    max_workers=workers, initializer=_init,
                                    initargs=(str(results_dir), decode_raw, stream_dump, work_dump))
                                pending = [i for i in pending if i not in results]
                        for i in pending:
                            if i not in results:
                                results[i] = (False, False, 'worker died repeatedly')
                        secs = time.time() - t0
                        ok_count = sum(1 for good, _c, _d in results.values() if good)
                        checked = sum(1 for _g, c, _d in results.values() if c)
                        good_all = ok_count == len(tasks) and len(tasks) > 0
                        ok &= good_all
                        print(f'{setname} mp3nav_rs_{variant} {api}: {ok_count}/{len(tasks)} ok, '
                              f'checked {checked}, {secs:.1f}s {"PASS" if good_all else "FAIL"}', flush=True)
                        shown = 0
                        for i, (good, _c, detail) in sorted(results.items()):
                            if not good and shown < 10:
                                print(f'  FAIL {pathlib.Path(tasks[i][3]).name}: {detail}', flush=True)
                                shown += 1
    print('ARM REPLAY PASS' if ok else 'ARM REPLAY FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

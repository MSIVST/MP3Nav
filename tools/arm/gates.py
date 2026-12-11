r"""ARM1176 gates of plans 1 and 2 (SPEC 1, 3, 7) from the run_bench.py results in RESULTS_DIR.

RESULTS_DIR is build_arm.py's OUT (built with --thumb-harness). Besides manifest.json it must hold
these run_bench.py outputs, for V = O3 and s (variant mp3nav_rs_V):
  r_V.json          the files of tools/precision.py (the host precision gate): the Layer III valid
                    fixtures valid/m1_*, m2_*, m25_*, container/*.mp3 and, if MP3NAV_MUSIC is set,
                    the two music files
  r_V_check.json    --check on valid/m1_cbr128_stereo_tone.mp3 and valid/m2_cbr64_22k_mono_sweep.mp3
  r_damaged.json (O3), r_s_damaged.json: malformed/*.mp3, fuzz/*.mp3 and cve/*.mp3
  r_V_l12.json      the Layer I/II set of tools/precision.py (run it first, it writes target/l12;
                    the set must be complete, see precision.l12_set, or the gates FAIL):
                    $F/valid/l2_*.mp3, target/l12/gen/*.mp[12] and target/l12/twolame/*.mp2
  r_V_l12_check.json  --check on the same files (the first 4096 B of each; for 0 unaligned accesses)
For V = O3 (bash; F = MP3NAV_FIXTURES, M = MP3NAV_MUSIC; for s, the damaged run writes r_s_damaged.json):
  R="python -P tools/arm/run_bench.py target/arm/manifest.json mp3nav_rs_$V"
  $R target/arm/r_$V.json $F/valid/m1_*.mp3 $F/valid/m2_*.mp3 $F/valid/m25_*.mp3 $F/container/*.mp3 \
     $M/music_128k_stereo.mp3 $M/music_320k_stereo.mp3
  $R target/arm/r_${V}_check.json $F/valid/m1_cbr128_stereo_tone.mp3 $F/valid/m2_cbr64_22k_mono_sweep.mp3 --check
  $R target/arm/r_damaged.json $F/malformed/*.mp3 $F/fuzz/*.mp3 $F/cve/*.mp3
  L="$F/valid/l2_*.mp3 target/l12/gen/*.mp[12] target/l12/twolame/*.mp2"
  $R target/arm/r_${V}_l12.json $L
  $R target/arm/r_${V}_l12_check.json $L --check

Gates (plan 1 interim values of SPEC 1):
  T1, T2   RMS <= 0.31 LSB and max <= 2 LSB against FFmpeg on every file of r_V.json
  T3, T4   <= 23.8 and <= 28.2 M instructions per audio second on the 128 and 320 kbit/s music
           files; T5 <= 33.8 for the worst single frame of any file of r_V.json. Gated on
           mp3nav_rs_O3; mp3nav_rs_s is reported. With MP3NAV_MUSIC unset, T3 and T4 are skipped
           and the verdict line names the skip; --require-music makes them FAIL instead.
  T6, T7   heap <= 24,576 B and stack <= 2,048 B in every run
  T8       decoder code + tables (text + rodata + data) of mp3nav_rs_s: reported
  check    block count = per-instruction count, and 0 unaligned accesses
  SPEC 7   bounded work: max_call_instr <= 2,000,000 + 16 * file_len on every damaged file (the
           run must complete; a PCM mismatch against FFmpeg is noted, not gated)
  PCM      the ARM PCM equals the host decode_raw PCM on every file of r_V.json (emulated again
           here: run_bench.py keeps no PCM)
  Layer I/II (plan 2; no MPEG-2.5 skip, every file is gated; SPEC has no Layer I/II speed target)
           every file decoded, T1 and T2 as above, count and 0 unaligned accesses on the --check
           run, the ARM PCM equal to the host decode_raw PCM, and T6 and T7 over these runs too.
           Reported: M instr per audio second of the worst file, and the worst single frame.
  Thumb    the PCM of <variant>_thumb (bench_main.c and the adapter built -mthumb) equals the
           ARM harness's on the 2 check files
Each gate counts its files or runs as n/N. N comes from the fixtures found (MP3NAV_FIXTURES, see
tools/precision.py), and a gate with N = 0 fails, so an empty or missing corpus cannot pass; SPEC 7
also fails when any one of malformed/, fuzz/ and cve/ is empty or missing.
Prints the toolchain that build_arm.py recorded, each gate with its value, then ARM GATES PASS or
ARM GATES FAIL; the verdict line names skipped gates and numbers from a nightly other than the
pinned one (build_arm.py --any-nightly), which are not from the published toolchain.

Stream API (plan 3; SPEC 6.1, 7, 8, 9). RESULTS_DIR must also hold the run_bench.py --stream outputs
of the <variant>_stream builds and of the _stream_thumb builds, for V = O3 and s. With F, M, L and
R as above, SB="python -P tools/arm/run_bench.py target/arm/manifest.json mp3nav_rs_${V}_stream"
and TB the same with mp3nav_rs_${V}_stream_thumb:
  $SB target/arm/r_${V}_stream.json --stream $F/valid/[!f]*.mp3 $F/container/*.mp3 $F/stream/*.mp3       $M/music_128k_stereo.mp3 $M/music_320k_stereo.mp3
      (the valid files without ff_*, which are free format: the 16 of tools/stream_checks.py)
  $SB target/arm/r_${V}_stream_l12.json --stream $L
  $SB target/arm/r_${V}_stream_seek.json --seek 30000,12000,66000 $F/container/lame_cbr128_stereo.mp3       $F/container/lame_t_cbr160.mp3 $F/valid/l2_m1_192_stereo_sweep.mp3
  C="$F/container/lame_cbr128_stereo.mp3 $F/container/lame_vbr2_joint.mp3      $F/valid/m2_cbr64_22k_mono_sweep.mp3 $F/valid/l2_m1_192_stereo_sweep.mp3"
  $SB target/arm/r_${V}_stream_check.json --stream --seek 1000,3000 --check $C
  $SB target/arm/r_${V}_stream_onstack.json --stream --seek 30000,12000 --onstack $C
  $SB target/arm/r_${V}_stream_damaged.json --stream --seek 1000,30000,4000000000 $F/malformed/*.mp3 $F/fuzz/*.mp3 $F/cve/*.mp3
  Q="$F/valid/m1_cbr128_stereo_tone.mp3 $F/valid/m2_cbr64_22k_mono_sweep.mp3"
  $TB target/arm/r_${V}_stream_thumb.json --stream --seek 5000,20000 $Q
  $TB target/arm/r_${V}_stream_thumb_onstack.json --stream --seek 5000,20000 --onstack $Q
Slope gate (SPEC 7: 2,000,000 + 16 instr per byte of junk, however long the run; rulings R20, R21): the
long-junk inputs of tools/arm/make_junk.py, 8 kinds (ffmdb, ff, zero, d1, d2, rescan, alt, desc; see its docstring) at
512 KiB and 2 MiB of junk between 20,000 B of music at each end, J = target/arm/junk:
  python -P tools/arm/make_junk.py target/arm/junk
  python -P tools/arm/run_bench.py target/arm/manifest.json mp3nav_rs_$V target/arm/r_${V}_junk.json J/*.mp3
  $SB target/arm/r_${V}_stream_junk.json --stream --seek 1000,30000,4000000000 J/*.mp3
  junk     per API (frame, stream) and kind: (instr(2 MiB) - instr(512 KiB) - 1,024 * candidate difference) /
           (bytes difference) <= 16, and every call <= 2,000,000 + 16 * file bytes + 1,024 * candidates
           (stream only, R22; candidates = positions where a header passes parse_header's field tests), both
           lengths; T7 over all of these runs; the stream's seeks (R19 bound, R22 term, not in the slope) and
           their PCM against the host. Reported only: frame d1, and alt and desc (R24, SPEC 6.1 Known gap, plan 4)
Every results file must come from the build the gate expects (`variant`, `thumb_code`).
Stream gates, per variant:
  PCM      the ARM stream's PCM, open and end results, format, duration and skipped count equal those
           of the host `stream_dump` on every file of every run above except --check (truncated
           input); the PCM of each seek's 4 reads equals the prefix of `stream_dump --seek T`, `mp3nav_tell` right
           after the seek equals its `seek_tell`, and the frames the seek itself dropped equal its
           `seek_skipped`; the
           --onstack and Thumb runs equal the plain runs of the same files
  T7       open, read and seek each <= 2,048 B in every run; in --onstack runs the private stack
           <= 2,048 B and the main stack <= 256 B, both measured per call below stream_main's SP
  check    block count = per-instruction count, and 0 unaligned accesses, on the --check runs
  SPEC 6.1 Limits, bounded work: valid files: every read <= 2,000,000 instr, every open <=
           2,000,000 + 16 * file bytes, every seek <= 2,000,000 * 22 + 16 * file bytes (ruling R19:
           a seek decodes or drops up to 21 frames, and its search skips bytes at 16 instr each);
           damaged files (SPEC 7): every run completes, every read <= 2,000,000 * (1 + the frames it
           skipped) + 16 * file bytes, every open as for valid files
  memory   mp3nav_memsize(8192) <= 38,312
  reported T8 of the stream build, instr per audio second of the stream on the music files
A stream set with N = 0, a missing run or a missing build fails.

usage: python -P tools/arm/gates.py RESULTS_DIR [--require-music]
"""
import hashlib, importlib.util, json, pathlib, subprocess, sys, tempfile

import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
MUSIC = ('music_128k_stereo.mp3', 'music_320k_stereo.mp3')
CHECK = ('m1_cbr128_stereo_tone.mp3', 'm2_cbr64_22k_mono_sweep.mp3')
RUNS = {'mp3nav_rs_O3': ('r_O3.json', 'r_O3_check.json', 'r_damaged.json', 'r_O3_l12.json', 'r_O3_l12_check.json'),
        'mp3nav_rs_s': ('r_s.json', 'r_s_check.json', 'r_s_damaged.json', 'r_s_l12.json', 'r_s_l12_check.json')}
GATED = 'mp3nav_rs_O3'
RMS_GATE, MAX_GATE, T3, T4, T5, T6, T7 = 0.31, 2.0, 23.8, 28.2, 33.8, 24_576, 2_048
WORK_BASE, WORK_PER_BYTE = 2_000_000, 16
WORK_PER_CAND = 1_024   # per rejected header candidate, stream API only (SPEC 6.1 Limits, R22)
SLOPE = 16
SEEK_FRAMES = 22                 # ruling R19: a seek decodes or drops up to 21 frames, plus its search
T7_PRIV, T7_MAIN, MEMSIZE = 2_048, 256, 38_312
STREAM_CHECK = ('lame_cbr128_stereo.mp3', 'lame_vbr2_joint.mp3', 'm2_cbr64_22k_mono_sweep.mp3',
                'l2_m1_192_stereo_sweep.mp3')
STREAM_SEEK = ('lame_cbr128_stereo.mp3', 'lame_t_cbr160.mp3', 'l2_m1_192_stereo_sweep.mp3')
SEEKS, CHECK_SEEKS, ONSTACK_SEEKS, THUMB_SEEKS = (30000, 12000, 66000), (1000, 3000), (30000, 12000), (5000, 20000)
DAMAGED_SEEKS = (1000, 30000, 4_000_000_000)   # the damaged and junk stream runs (T7 and SPEC 7 for the seek)
OPEN, READ, SEEK = 1, 2, 3       # kinds of run_bench.py's calls: [kind, instr, stack, private stack, result, skipped]
KIND = {OPEN: 'open', READ: 'read', SEEK: 'seek'}


def module(path):
    spec = importlib.util.spec_from_file_location(path.stem, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class Gates:
    ok = True

    def __init__(self, require_music):
        self.require_music, self.skipped = require_music, []

    def gate(self, name, value, limit, passed, note=''):
        self.ok &= bool(passed)
        print(f'{name:30s} {value:>16} {limit:>12}  {"PASS" if passed else "FAIL"}  {note}'.rstrip())

    def info(self, name, value, note=''):
        print(f'{name:30s} {value:>16} {"reported":>12}        {note}'.rstrip())


def load(g, path, variant=None, thumb=None):
    """The `files` of a run_bench.py output; with `variant` (and `thumb`, whether the build links Thumb
    code), a file made by another build fails."""
    if not path.is_file():
        g.gate(f'{path.name}', 'missing', 'present', False)
        return {}
    j = json.loads(path.read_text())
    if variant is not None and (j.get('variant') != variant or (thumb is not None and j.get('thumb_code') != thumb)):
        g.gate(f'{path.name} build', f'{j.get("variant")} thumb {j.get("thumb_code")}', f'{variant} thumb {thumb}', False)
        return {}
    return j['files']


def decoded(files, names):
    """Names missing from the results or whose run failed (error, skipped, rc != 0)."""
    return [n for n in names if n not in files or 'error' in files[n] or 'skipped' in files[n]
            or files[n].get('rc') != 0]


def precision_gates(g, prefix, v, files, names):
    """Files decoded, T1 and T2 over `names` of one run, labelled with `prefix` ('' or 'L12 ').
    Returns (the decoded names, 'n/N files'); no decoded name fails T1 and T2."""
    bad = decoded(files, names)
    g.gate(f'{prefix}{v} files decoded', f'{len(names) - len(bad)}/{len(names)}', 'all', names and not bad,
           ' '.join(bad))
    ok = [n for n in names if n not in bad]
    count = f'{len(ok)}/{len(names)} files'
    if not ok:
        for t in ('T1', 'T2'):
            g.gate(f'{t} {prefix}{v}', 'none', 'all', False, f'{count}: no decoded file')
        return ok, count
    noref = [n for n in ok if 'rms_lsb' not in files[n]]
    rms = max(ok, key=lambda n: files[n].get('rms_lsb', -1))
    mx = max(ok, key=lambda n: files[n].get('max_lsb', -1))
    g.gate(f'T1 {prefix}{v} RMS (LSB)', f'{files[rms].get("rms_lsb", -1):.4f}', f'<= {RMS_GATE}',
           not noref and files[rms]['rms_lsb'] <= RMS_GATE,
           f'{rms}; {count}' + (f'; no reference: {noref}' if noref else ''))
    g.gate(f'T2 {prefix}{v} max (LSB)', f'{files[mx].get("max_lsb", -1):.2f}', f'<= {MAX_GATE:.0f}',
           not noref and files[mx]['max_lsb'] <= MAX_GATE, f'{mx}; {count}')
    return ok, count


def speed_and_precision(g, v, files, names):
    ok, count = precision_gates(g, '', v, files, names)
    if not ok:
        if v == GATED:
            g.gate(f'T5 {v}', 'none', 'all', False, f'{count}: no decoded file')
        return
    for t, name, limit in (('T3', MUSIC[0], T3), ('T4', MUSIC[1], T4)):
        label, gated = f'{t} {v} M instr/s', v == GATED
        if name not in names and not (gated and g.require_music):
            print(f'{t} {v}: skipped, {name} not in the corpus (MP3NAV_MUSIC unset)')
            if gated:
                g.skipped.append(t)
        elif name not in ok:
            g.gate(label, 'not decoded' if name in names else 'no music', f'<= {limit}', False,
                   name if name in names else f'{name}: MP3NAV_MUSIC unset, --require-music')
        elif gated:
            g.gate(label, f'{files[name]["mips_avg"]:.2f}', f'<= {limit}', files[name]['mips_avg'] <= limit, name)
        else:
            g.info(label, f'{files[name]["mips_avg"]:.2f}', name)
    peak = max(ok, key=lambda n: files[n]['mips_peak'])
    if v == GATED:
        g.gate(f'T5 {v} worst frame', f'{files[peak]["mips_peak"]:.2f}', f'<= {T5}',
               files[peak]['mips_peak'] <= T5, f'{peak}; {count}')
    else:
        g.info(f'T5 {v} worst frame', f'{files[peak]["mips_peak"]:.2f}', f'{peak}; {count}')


def check_runs(g, v, files):
    bad = decoded(files, CHECK)
    g.gate(f'check {v} runs', f'{len(CHECK) - len(bad)}/{len(CHECK)}', 'all', not bad, ' '.join(bad))
    for n in CHECK:
        if n in bad:
            continue
        r = files[n]
        g.gate(f'check {v} count', f'{r["total"]}={r["icount"]}', 'equal', r.get('count_match') is True, n)
        g.gate(f'check {v} unaligned', len(r['unaligned']), '0', not r['unaligned'], f'{n} {r["unaligned"][:3]}')


def l12_gates(g, v, files, check, names):
    """Layer I/II set: decoded, T1/T2, 0 unaligned accesses on the --check run; speed is reported."""
    ok, count = precision_gates(g, 'L12 ', v, files, names)
    if ok:
        avg = max(ok, key=lambda n: files[n]['mips_avg'] or 0)
        peak = max(ok, key=lambda n: files[n]['mips_peak'])
        g.info(f'L12 {v} M instr/s (worst)', f'{files[avg]["mips_avg"]:.2f}', f'{avg}; {count}')
        g.info(f'L12 {v} worst frame', f'{files[peak]["mips_peak"]:.2f}', f'{peak}; {count}')
    cbad = decoded(check, names)
    g.gate(f'check L12 {v} runs', f'{len(names) - len(cbad)}/{len(names)}', 'all', names and not cbad, ' '.join(cbad))
    cok = [n for n in names if n not in cbad]
    dirty = [n for n in cok if check[n]['unaligned']]
    mismatch = [n for n in cok if check[n].get('count_match') is not True]
    g.gate(f'check L12 {v} unaligned', sum(len(check[n]['unaligned']) for n in cok), '0',
           names and not cbad and not dirty, ' '.join(dirty))
    g.gate(f'check L12 {v} count', f'{len(cok) - len(mismatch)}/{len(names)}', 'equal',
           names and not cbad and not mismatch, ' '.join(mismatch))


def l12_corpus(g, l12, problems):
    g.gate('L12 corpus complete', len(l12), 'complete', l12 and not problems, '; '.join(problems))


def bounded_work(g, v, files, names, empty):
    # A damaged file's run counts when it completed; a mismatch against the FFmpeg reference
    # ('error' next to the run's fields, e.g. a file whose PCM FFmpeg's does not match) is only noted. `empty`:
    # the corpus directories without a file, each of which fails the gate.
    bad = [n for n in names if n not in files or 'skipped' in files[n] or files[n].get('rc') != 0
           or 'max_call_instr' not in files[n]]
    mismatch = [n for n in names if n not in bad and 'error' in files[n]]
    over = [n for n in names if n not in bad
            and files[n]['max_call_instr'] > WORK_BASE + WORK_PER_BYTE * files[n]['file_len']]
    ok = [n for n in names if n not in bad]
    worst = max(ok, key=lambda n: files[n]['max_call_instr'] / (WORK_BASE + WORK_PER_BYTE * files[n]['file_len']),
                default=None)
    note = f'worst {worst}: {files[worst]["max_call_instr"]} instr, {files[worst]["file_len"]} B' if worst else ''
    g.gate(f'SPEC 7 {v} bounded work', f'{len(ok) - len(over)}/{len(names)}', 'all',
           names and not bad and not over and not empty,
           note + (f'; failed {bad + over}' if bad or over else '')
           + (f'; no files in {", ".join(f"{d}/" for d in empty)}' if empty else '')
           + (f'; {len(mismatch)} without PCM comparable to FFmpeg' if mismatch else ''))


class Host:
    """The host stream_dump, cached per (file, seek): its JSON line and the PCM bytes."""

    def __init__(self, exe, tmp):
        self.exe, self.raw, self.cache = exe, pathlib.Path(tmp) / 'host.pcm', {}

    def run(self, path, seek=None):
        key = (path, seek)
        if path is None:
            return None, b''
        if key not in self.cache:
            cmd = [str(self.exe), str(path), str(self.raw)] + ([] if seek is None else ['--seek', str(seek)])
            r = subprocess.run(cmd, capture_output=True, text=True)
            ok = r.returncode == 0
            self.cache[key] = (json.loads(r.stdout) if ok else None, self.raw.read_bytes() if ok else b'')
        return self.cache[key]


def run_ok(r):
    """A stream run that completed (no emulator error, harness rc 0)."""
    return isinstance(r, dict) and 'error' not in r and r.get('rc') == 0 and 'calls' in r


def full_match(r, path, host):
    """One run's read-to-the-end results equal stream_dump's: calls' results, format, PCM."""
    h, pcm = host.run(path)
    if not run_ok(r) or h is None or not r.get('full'):
        return False
    same = (r['open_rc'], r['end_rc'], r['samples'], r['skipped'], r['pcm_sha256']) == (
        h['open'], h['end'], h['samples'], h['skipped'], hashlib.sha256(pcm).hexdigest())
    if same and h['open'] == 0:
        same = (r['channels'], r['rate'], r['duration'], r['exact']) == (h['channels'], h['rate'], h['duration'], h['exact'])
    return same


def seek_match(r, path, host, targets):
    """Every seek of a run: its result, tell, the frames it dropped (stream_dump's
    `seek_skipped`, seek-first) and the PCM of its 4 reads equal stream_dump --seek T's."""
    if run_ok(r) and r['open_rc'] != 0:          # no stream, no seeks: the host's open fails the same way
        h, _ = host.run(path)
        return h is not None and h['open'] == r['open_rc'] and not r['seeks']
    if not run_ok(r) or [q['target'] for q in r['seeks']] != list(targets):
        return False
    for q in r['seeks']:
        h, pcm = host.run(path, q['target'])
        n = q['samples'] * r['channels'] * 2
        if h is None or q['rc'] != h['seek'] or len(pcm) < n or hashlib.sha256(pcm[:n]).hexdigest() != q['sha256'] \
                or q['tell'] != (h['seek_tell'] & 0xFFFFFFFF) or q.get('skipped') != h.get('seek_skipped'):
            # The adapter ctx stores tell in a 32-bit unsigned long; the core tell is u64
            # (a Xing F=0xFFFFFFFF file's tell exceeds 2^32). Compare the low 32 bits.
            return False
        reads = q['reads']
        if q['rc'] == 0 and not ((len(reads) == 4 and all(x > 0 for x in reads)) or
                                 (reads and reads[-1] <= 0 and len(pcm) == n)):
            return False            # the reads ended before the host's output did
    return True


def call_limits(r, damaged, frames=None):
    """[(kind, instructions, limit)] per call of a run: SPEC 6.1 Limits (R19 for the seek).

    `frames`, when given and aligned with r['calls'], is the host work counters' per-call frame
    count (decoded, dropped or scanned; work_dump --frames): open/read limits then use it, as
    SPEC 6.1 bounds per frame decoded — a read discarding a large LAME trim decodes several
    frames while returning one frame's samples, which the skipped-delta model misses."""
    use_frames = frames if frames is not None and len(frames) == len(r['calls']) else None
    out, prev = [], 0
    cand = WORK_PER_CAND * r.get('cand', 0)   # set by stream_gates only: the frame API returns at each candidate
    for i, (kind, instr, _stack, _priv, _res, skipped) in enumerate(r['calls']):
        if kind == OPEN:
            limit = WORK_BASE + WORK_PER_BYTE * r['file_len'] + cand
        elif kind == SEEK:
            limit = WORK_BASE * SEEK_FRAMES + WORK_PER_BYTE * r['file_len'] + cand
        elif use_frames is not None:
            limit = WORK_BASE * max(1, frames[i]) + WORK_PER_BYTE * r['file_len'] + cand
        elif damaged:
            limit = WORK_BASE * (1 + max(0, skipped - prev)) + WORK_PER_BYTE * r['file_len'] + cand
        else:
            limit = WORK_BASE + cand
        out.append((kind, instr, limit))
        prev = skipped
    return out


def worst(pairs, kind, damaged):
    """(instructions, file, limit) of the call of `kind` closest to its limit, and the files over it."""
    best, over = (0, '', 1), []
    for n, r in pairs:
        for k, instr, limit in call_limits(r, damaged):
            if k == kind:
                if instr > limit:
                    over.append(f'{n}:{KIND[kind]}')
                if instr / limit >= best[0] / best[2]:
                    best = (instr, n, limit)
    return best, over


# Reported, not gated: frame d1 (a valid header every third byte: the frame API decodes or drops a frame
# per header; its calls return at each candidate, so the per-call bound holds, and the slope is not a
# SPEC 7 term, R21, R22) and frame `alt`/`desc`. The stream's `alt`/`desc` slopes were gated from plan 4
# task 5: with the zero-run table (task 1) they measure ~12.5 and ~11.6 instr/B, within the 16 bound
# (R24's known gap is closed for the slopes; the runs still must end within T7 and match the host).
JUNK_PENDING = {('frame', 'd1'), ('frame', 'alt'), ('frame', 'desc')}
_mj = None


def cands(path_or_bytes):
    """Header candidates of a file (make_junk.candidates), the term of the stream's per-call bound."""
    global _mj
    _mj = _mj or module(HERE / 'make_junk.py')
    return _mj.candidates(path_or_bytes if isinstance(path_or_bytes, bytes) else pathlib.Path(path_or_bytes).read_bytes())


def junk_gates(g, out, v, mj, host=None, paths=None):
    """The slope gate (module docstring) of variant `v`; `mj` is the make_junk module, `paths` the input
    files by name for the host's `stream_dump --seek`."""
    short = v.removeprefix('mp3nav_rs_')
    data = mj.build()
    cand = {n: mj.candidates(b) for n, b in data.items()}
    for api, fname, variant in (('frame', f'r_{short}_junk.json', v), ('stream', f'r_{short}_stream_junk.json', v + '_stream')):
        files = load(g, out / fname, variant, False)

        def get(kind, length):
            r = files.get(mj.name(kind, length))
            ok = isinstance(r, dict) and r.get('rc') == 0 and 'total' in r and ('calls' in r or 'max_call_instr' in r)
            return r if ok else None

        def stack(r):
            return max((c[2] for c in r['calls']), default=0) if 'calls' in r else r['stack']

        def work(r):
            """Instructions of the run, without a stream's seeks (their own bound, below)."""
            return sum(c[1] for c in r['calls'] if c[0] != SEEK) if api == 'stream' else r['total']

        def factor(r, name):
            """The largest call over its limit: SPEC 6.1 Limits, with R19's seek and R22's candidates (stream)."""
            if api == 'frame':
                return r['max_call_instr'] / (WORK_BASE + WORK_PER_BYTE * r['file_len'])
            return max((c[1] / ((SEEK_FRAMES if c[0] == SEEK else 1) * WORK_BASE + WORK_PER_BYTE * r['file_len']
                                + WORK_PER_CAND * cand[name]) for c in r['calls']), default=0)
        runs = {(k, n): get(k, n) for k in mj.KINDS for n in mj.LENGTHS}
        bad = [mj.name(k, n) for (k, n), r in runs.items() if r is None]
        short_ok = all(r is not None and r['file_len'] >= mj.SHORT for (k, n), r in runs.items() if n == '512k')
        long_ok = all(r is not None and r['file_len'] >= 4 * mj.SHORT for (k, n), r in runs.items() if n == '2m')
        g.gate(f'junk {v} {api} runs', f'{len(runs) - len(bad)}/{len(runs)}', 'all, >= 512 KiB, 4x', not bad and short_ok and long_ok,
               ' '.join(bad))
        peak = max((stack(r) for r in runs.values() if r), default=None)
        g.gate(f'T7 {v} junk {api} (B)', 'none' if peak is None else peak, f'<= {T7}',
               not bad and peak is not None and peak <= T7)
        if api == 'stream':
            names = [mj.name(k, n) for k in mj.KINDS for n in mj.LENGTHS]
            diff = [n for n in names if not (host and seek_match(files.get(n), paths.get(n), host, DAMAGED_SEEKS))]
            g.gate(f'junk {v} stream seek PCM = host', f'{len(names) - len(diff)}/{len(names)}', 'all', not diff, ' '.join(diff))
        for kind in mj.KINDS:
            a, b = runs[kind, '512k'], runs[kind, '2m']
            label = f'junk {v} {api} {kind} (instr/B)'
            if a is None or b is None or b['file_len'] <= a['file_len']:
                g.gate(label, 'none', '<= 16', False, 'not run')
                continue
            na, nb = mj.name(kind, '512k'), mj.name(kind, '2m')
            c = cand[nb] - cand[na] if api == 'stream' else 0
            term = WORK_PER_CAND if api == 'stream' else 0
            dwork, dlen = work(b) - work(a), b['file_len'] - a['file_len']
            slope = (dwork - term * c) / dlen
            per = (dwork - WORK_PER_BYTE * dlen) / c if c else 0
            f = max(factor(a, na), factor(b, nb))
            note = f'worst call {f:.2f} of its limit' + (f'; {c} more candidates, {per:.0f} instr each' if c else '')
            if (api, kind) in JUNK_PENDING:
                g.info(label, f'{slope:.1f}', f'reported; {note}')
            else:
                g.gate(label, f'{slope:.1f}', '<= 16', slope <= SLOPE and f <= 1, note)


def stream_gates(g, out, v, manifest, spec, paths, host, empty):
    """The stream gates of variant `v` (mp3nav_rs_V). `spec`: (suffix, names, onstack, full, seeks, check)
    per run file r_V_<suffix>.json; `paths`: name -> fixture path; `empty`: corpus directories without a
    file."""
    short = v.removeprefix('mp3nav_rs_')
    for b in (v + '_stream', v + '_stream_thumb'):
        g.gate(f'stream build {b}', 'built' if b in manifest else 'missing', 'built', b in manifest,
               'build_arm.py OUT --thumb-harness' if b not in manifest else '')
    if v + '_stream_thumb' in manifest:
        t = manifest[v + '_stream_thumb']['thumb_code']
        g.gate(f'stream build {v}_stream_thumb', f'thumb code {t}', 'linked', t is True)
    runs = {}
    for suffix, names, onstack, full, seeks, check in spec:
        thumb = 'thumb' in suffix
        files = load(g, out / f'r_{short}_{suffix}.json', v + ('_stream_thumb' if thumb else '_stream'), thumb)
        bad = [n for n in names if not run_ok(files.get(n)) or files[n].get('onstack') != onstack
               or files[n].get('full') != full
               or ([q['target'] for q in files[n]['seeks']] != list(seeks) and files[n].get('open_rc') == 0)]
        g.gate(f'stream {v} {suffix} runs', f'{len(names) - len(bad)}/{len(names)}', 'all', names and not bad,
               ' '.join(bad))
        for n in names:     # header candidates of the input, for the per-call bound (R22)
            if run_ok(files.get(n)) and paths.get(n) is not None:
                files[n]['cand'] = cands(paths[n])
        runs[suffix] = (files, names, onstack)

    # PCM against the host's stream_dump (every run but --check: its input is truncated)
    for label, suffixes in (('PCM', ('stream', 'stream_l12', 'stream_damaged')),
                            ('seek PCM', ('stream_seek', 'stream_damaged', 'stream_onstack', 'stream_thumb', 'stream_thumb_onstack'))):
        total, diff = 0, []
        for suffix in suffixes:
            files, names, _ = runs[suffix]
            seeks = next(sp[4] for sp in spec if sp[0] == suffix)
            for n in names:
                total += 1
                ok = full_match(files.get(n), paths.get(n), host) if label == 'PCM' else \
                    seek_match(files.get(n), paths.get(n), host, seeks)
                if not ok:
                    diff.append(f'{suffix}/{n}')
        g.gate(f'stream {v} {label} = host', f'{total - len(diff)}/{total}', 'all', total and not diff, ' '.join(diff))
    for suffix, label in (('stream_onstack', 'onstack'), ('stream_thumb', 'Thumb'), ('stream_thumb_onstack', 'Thumb onstack')):
        files, names, _ = runs[suffix]
        plain = runs['stream'][0]
        diff = [n for n in names if not (run_ok(files.get(n)) and run_ok(plain.get(n)) and all(
            files[n][k] == plain[n][k] for k in ('open_rc', 'end_rc', 'samples', 'skipped', 'pcm_sha256')))]
        g.gate(f'stream {v} {label} = plain', f'{len(names) - len(diff)}/{len(names)}', 'all', names and not diff,
               ' '.join(diff))

    # T7: the stack of every call; --onstack runs have a private stack and a main stack
    every = [(n, files.get(n), onstack) for files, names, onstack in runs.values() for n in names]
    for label, sel, idx, limit in (('', False, 2, T7), ('onstack private ', True, 3, T7_PRIV),
                                   ('onstack main ', True, 2, T7_MAIN)):
        rs = [(n, r) for n, r, onstack in every if onstack == sel]
        measured = [(n, r) for n, r in rs if run_ok(r)]
        for kind in (OPEN, READ, SEEK):
            peak = max(((c[idx], n) for n, r in measured for c in r['calls'] if c[0] == kind), default=None)
            g.gate(f'T7 {v} {label}{KIND[kind]} (B)', 'none' if peak is None else peak[0], f'<= {limit}',
                   rs and len(measured) == len(rs) and peak is not None and peak[0] <= limit,
                   f'{len(measured)}/{len(rs)} runs' + ('' if peak is None else f'; {peak[1]}'))
    leak = [n for n, r, onstack in every if not onstack and run_ok(r) and any(c[3] for c in r['calls'])]
    g.gate(f'stream {v} private stack unused', len(leak), '0', not leak and every, ' '.join(leak))

    # --check runs: block count = per-instruction count, 0 unaligned accesses
    files, names, _ = runs['stream_check']
    cok = [n for n in names if run_ok(files.get(n))]
    dirty = [n for n in cok if files[n]['unaligned']]
    g.gate(f'stream check {v} unaligned', sum(len(files[n]['unaligned']) for n in cok), '0',
           names and len(cok) == len(names) and not dirty, f'{len(cok)}/{len(names)} runs ' + ' '.join(dirty))
    mismatch = [n for n in cok if files[n].get('count_match') is not True]
    g.gate(f'stream check {v} count', f'{len(cok) - len(mismatch)}/{len(names)}', 'equal',
           names and len(cok) == len(names) and not mismatch, ' '.join(mismatch))

    # bounded work: valid files (reads, opens, seeks) and the damaged corpus
    valid = [(n, files[n]) for s in ('stream', 'stream_l12', 'stream_seek', 'stream_onstack')
             for files, names, _ in (runs[s],) for n in names if run_ok(files.get(n))]
    total = sum(len(runs[s][1]) for s in ('stream', 'stream_l12', 'stream_seek', 'stream_onstack'))
    for kind, text in ((READ, f'<= {WORK_BASE} + 1024 C'), (OPEN, f'<= {WORK_BASE} + 16 B + 1024 C'),
                       (SEEK, f'<= {WORK_BASE * SEEK_FRAMES} + 16 B + 1024 C')):
        (instr, name, limit), over = worst(valid, kind, False)
        g.gate(f'SPEC 6.1 {v} {KIND[kind]} instr', instr, text, total and len(valid) == total and not over,
               f'worst {name} (limit {limit}); {len(valid)}/{total} runs' + (f'; over {over}' if over else ''))
    files, names, _ = runs['stream_damaged']
    dok = [(n, files[n]) for n in names if run_ok(files.get(n))]
    over = {}
    for kind in (OPEN, READ, SEEK):
        (instr, name, limit), o = worst(dok, kind, True)
        over[kind] = (instr, name, limit, o)
    allover = over[OPEN][3] + over[READ][3] + over[SEEK][3]
    g.gate(f'SPEC 7 {v} stream damaged', f'{len(dok) - len(set(x.split(":")[0] for x in allover))}/{len(names)}', 'all',
           names and len(dok) == len(names) and not allover and not empty,
           f'worst read {over[READ][1]}: {over[READ][0]} instr (limit {over[READ][2]}), worst open '
           f'{over[OPEN][1]}: {over[OPEN][0]} (limit {over[OPEN][2]}), worst seek {over[SEEK][1]}: {over[SEEK][0]} '
           f'(limit {over[SEEK][2]})' + (f'; over {allover}' if allover else '')
           + (f'; no files in {", ".join(f"{d}/" for d in empty)}' if empty else ''))

    # memory (SPEC 6.1): mp3nav_memsize(8192), measured on the target
    sizes = {r['memsize'] for n, r, _ in every if run_ok(r)}
    g.gate(f'memsize(8192) {v} (B)', max(sizes, default='none'), f'<= {MEMSIZE}',
           every and sizes and len(sizes) == 1 and max(sizes) <= MEMSIZE, f'{len(sizes)} distinct value(s)')

    # reported: speed, heap, size
    main = runs['stream'][0]
    for name in MUSIC:
        if run_ok(main.get(name)):
            r = main[name]
            secs = r['samples'] / r['rate']
            g.info(f'stream {v} M instr/s', f'{sum(c[1] for c in r["calls"]) / secs / 1e6:.2f}', name)
    heap = max((r['heap'] for n, r, _ in every if run_ok(r)), default='none')
    g.info(f'stream {v} heap (B)', heap, 'mem of memsize(8192) bytes, bump-allocated')
    if v + '_stream' in manifest:
        d = manifest[v + '_stream']['sizes'].get('decoder', {})
        g.info(f'{"T8" if v == "mp3nav_rs_s" else "size"} {v}_stream (B)',
               d.get('text', 0) + d.get('rodata', 0) + d.get('data', 0),
               f'text {d.get("text", 0)} rodata {d.get("rodata", 0)} data {d.get("data", 0)} bss {d.get("bss", 0)}')


def main():
    args = [a for a in sys.argv[1:] if a != '--require-music']
    if len(args) != 1:
        sys.exit(__doc__)
    out = pathlib.Path(args[0])
    precision = module(ROOT / 'tools' / 'precision.py')
    run_bench = module(HERE / 'run_bench.py')
    manifest = json.loads((out / 'manifest.json').read_text())
    valid = precision.files()
    corpus = {d: sorted((precision.FIXTURES / d).glob('*.mp3')) for d in ('malformed', 'fuzz', 'cve')}
    damaged = sorted(p for ps in corpus.values() for p in ps)
    l12, l12_problems = precision.l12_set()
    l12_names = [p.name for p in l12]
    dup = sorted({n for n in l12_names if l12_names.count(n) > 1})
    empty = [d for d, ps in corpus.items() if not ps]
    g = Gates('--require-music' in sys.argv)
    tc = manifest.get('toolchain')
    print(f'toolchain: {tc["rustc"][0]} (commit-date {tc["nightly"]}, pinned {tc["pinned_nightly"]}); {tc["gcc"]}'
          if tc else 'toolchain: not recorded in manifest.json')
    print(f'{"gate":30s} {"value":>16} {"limit":>12}')
    l12_corpus(g, l12, l12_problems)
    for v, (main_json, check_json, damaged_json, l12_json, l12_check_json) in RUNS.items():
        files = load(g, out / main_json, v, False)
        speed_and_precision(g, v, files, [p.name for p in valid])
        l12_files, l12_check = load(g, out / l12_json, v, False), load(g, out / l12_check_json, v, False)
        g.gate(f'L12 {v} unique names', len(dup), '0', not dup, ' '.join(dup))
        l12_gates(g, v, l12_files, l12_check, l12_names)
        runs = [files, load(g, out / check_json, v, False), load(g, out / damaged_json, v, False), l12_files, l12_check]
        check_runs(g, v, runs[1])
        bounded_work(g, v, runs[2], [p.name for p in damaged], empty)
        rs = [r for f in runs for r in f.values()]
        hs = [r for r in rs if 'heap' in r and 'stack' in r]
        heap, stack = (max(r['heap'] for r in hs), max(r['stack'] for r in hs)) if hs else ('none', 'none')
        measured = bool(hs) and len(hs) == len(rs)
        g.gate(f'T6 {v} heap (B)', heap, f'<= {T6}', measured and heap <= T6, f'{len(hs)}/{len(rs)} runs measured')
        g.gate(f'T7 {v} stack (B)', stack, f'<= {T7}', measured and stack <= T7, f'{len(hs)}/{len(rs)} runs measured')
        if v in manifest:
            d = manifest[v]['sizes'].get('decoder', {})
            g.info(f'{"T8" if v == "mp3nav_rs_s" else "size"} {v} (B)',
                   d.get('text', 0) + d.get('rodata', 0) + d.get('data', 0),
                   f'text {d.get("text", 0)} rodata {d.get("rodata", 0)} data {d.get("data", 0)} '
                   f'bss {d.get("bss", 0)}; thumb code {manifest[v]["thumb_code"]}')

    exe = precision.build()
    arm = {}
    with tempfile.TemporaryDirectory() as tmp:
        raw = pathlib.Path(tmp) / 'host.raw'
        for v in RUNS:
            if v not in manifest:
                g.gate(f'PCM {v} = host', 'not built', 'all', False)
                continue
            for label, paths in (('', valid), ('L12 ', l12)):
                diff = []
                for p in paths:
                    if not p.is_file():
                        diff.append(p.name)
                        continue
                    subprocess.run([str(exe), str(p), str(raw)], capture_output=True, check=True)
                    host = np.fromfile(raw, dtype='<i2')
                    r = run_bench.run(manifest[v], p.read_bytes())
                    arm[v, p.name] = r.get('pcm')
                    if r.get('pcm') is None or r['rc'] != 0 or not np.array_equal(r['pcm'], host):
                        diff.append(p.name)
                g.gate(f'PCM {label}{v} = host', f'{len(paths) - len(diff)}/{len(paths)}', 'all', paths and not diff,
                       ' '.join(diff))

    for v in RUNS:
        t = v + '_thumb'
        if t not in manifest:
            g.gate(f'Thumb {t}', 'not built', 'built', False, 'build_arm.py OUT --thumb-harness')
            continue
        same = 0
        for p in (q for q in valid if q.name in CHECK):
            r = run_bench.run(manifest[t], p.read_bytes())
            same += r.get('pcm') is not None and arm.get((v, p.name)) is not None \
                and np.array_equal(r['pcm'], arm[v, p.name])
        g.gate(f'Thumb {t} = ARM', f'{same}/{len(CHECK)}', 'all', same == len(CHECK) and manifest[t]['thumb_code'],
               f'thumb code linked: {manifest[t]["thumb_code"]}')
    stream_checks = module(ROOT / 'tools' / 'stream_checks.py')
    fixtures = stream_checks.fixture_files() + [p for p in valid if p.name in MUSIC]
    by_name = {p.name: p for p in fixtures + l12 + damaged + valid}
    names = [p.name for p in fixtures]
    spec = [('stream', names, False, True, (), False),
            ('stream_l12', l12_names, False, True, (), False),
            ('stream_seek', list(STREAM_SEEK), False, False, SEEKS, False),
            ('stream_check', list(STREAM_CHECK), False, True, CHECK_SEEKS, True),
            ('stream_onstack', list(STREAM_CHECK), True, True, ONSTACK_SEEKS, False),
            ('stream_damaged', [p.name for p in damaged], False, True, DAMAGED_SEEKS, False),
            ('stream_thumb', list(CHECK), False, True, THUMB_SEEKS, False),
            ('stream_thumb_onstack', list(CHECK), True, True, THUMB_SEEKS, False)]
    missing = sorted({n for sp in spec for n in sp[1]} - set(by_name))
    g.gate('stream fixtures found', len(names), 'all', not missing and names, ' '.join(missing))
    with tempfile.TemporaryDirectory() as tmp:
        host = Host(stream_checks.build(), tmp)
        for v in RUNS:
            stream_gates(g, out, v, manifest, spec, by_name, host, empty)
    make_junk = module(HERE / 'make_junk.py')
    g.gate('junk inputs found', len(make_junk.build()), len(make_junk.NAMES), len(make_junk.build()) == len(make_junk.NAMES))
    with tempfile.TemporaryDirectory() as tmp:
        jdir = pathlib.Path(tmp) / 'junk'
        jdir.mkdir()
        for n, b in make_junk.build().items():
            (jdir / n).write_bytes(b)
        host = Host(stream_checks.build(), tmp)
        for v in RUNS:
            junk_gates(g, out, v, make_junk, host, {n: jdir / n for n in make_junk.NAMES})
    notes = [f'{", ".join(g.skipped)} skipped: MP3NAV_MUSIC unset'] if g.skipped else []
    if tc is None:
        notes.append('toolchain not recorded')
    elif tc['nightly'] != tc['pinned_nightly']:
        notes.append(f'not from the published toolchain: nightly {tc["nightly"]}, published {tc["pinned_nightly"]}')
    print(('ARM GATES PASS' if g.ok else 'ARM GATES FAIL') + (f' ({"; ".join(notes)})' if notes else ''))
    return 0 if g.ok else 1


if __name__ == '__main__':
    sys.exit(main())

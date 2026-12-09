r"""ARM1176 gates of plans 1 and 2 (SPEC 1, 3, 7) from the run_bench.py results in RESULTS_DIR.

RESULTS_DIR is build_arm.py's OUT (built with --thumb-harness). Besides manifest.json it must hold
these run_bench.py outputs, for V = O3 and s (variant mp3nav_rs_V):
  r_V.json          the files of tools/precision.py (the host precision gate): the Layer III valid
                    fixtures valid/m1_*, m2_*, m25_*, container/*.mp3 and, if MP3NAV_MUSIC is set,
                    the two music files
  r_V_check.json    --check on valid/m1_cbr128_stereo_tone.mp3 and valid/m2_cbr64_22k_mono_sweep.mp3
  r_damaged.json (O3), r_s_damaged.json: malformed/*.mp3, fuzz/*.mp3 and cve/*.mp3
  r_V_l12.json      the Layer I/II set of tools/precision.py (run it first, it writes target/l12):
                    $F/valid/l2_*.mp3, target/l12/gen/*.mp[12] and target/l12/twolame/*.mp2
  r_V_l12_check.json  --check on the same files (the first 4096 B of each; for 0 unaligned accesses)
For V = O3 (bash; F = MP3NAV_FIXTURES, M = MP3NAV_MUSIC; for s, the last file is r_s_damaged.json):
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

usage: python -P tools/arm/gates.py RESULTS_DIR [--require-music]
"""
import importlib.util, json, pathlib, subprocess, sys, tempfile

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


def load(g, path):
    if not path.is_file():
        g.gate(f'{path.name}', 'missing', 'present', False)
        return {}
    return json.loads(path.read_text())['files']


def decoded(files, names):
    """Names missing from the results or whose run failed (error, skipped, rc != 0)."""
    return [n for n in names if n not in files or 'error' in files[n] or 'skipped' in files[n]
            or files[n].get('rc') != 0]


def speed_and_precision(g, v, files, names):
    bad = decoded(files, names)
    g.gate(f'{v} files decoded', f'{len(names) - len(bad)}/{len(names)}', 'all', names and not bad, ' '.join(bad))
    ok = [n for n in names if n not in bad]
    count = f'{len(ok)}/{len(names)} files'
    if not ok:
        for t in ('T1', 'T2') + (('T5',) if v == GATED else ()):
            g.gate(f'{t} {v}', 'none', 'all', False, f'{count}: no decoded file')
        return
    noref = [n for n in ok if 'rms_lsb' not in files[n]]
    rms = max(ok, key=lambda n: files[n].get('rms_lsb', -1))
    mx = max(ok, key=lambda n: files[n].get('max_lsb', -1))
    g.gate(f'T1 {v} RMS (LSB)', f'{files[rms].get("rms_lsb", -1):.4f}', f'<= {RMS_GATE}',
           not noref and files[rms]['rms_lsb'] <= RMS_GATE,
           f'{rms}; {count}' + (f'; no reference: {noref}' if noref else ''))
    g.gate(f'T2 {v} max (LSB)', f'{files[mx].get("max_lsb", -1):.2f}', f'<= {MAX_GATE:.0f}',
           not noref and files[mx]['max_lsb'] <= MAX_GATE, f'{mx}; {count}')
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
    bad = decoded(files, names)
    g.gate(f'L12 {v} files decoded', f'{len(names) - len(bad)}/{len(names)}', 'all', names and not bad, ' '.join(bad))
    ok = [n for n in names if n not in bad]
    count = f'{len(ok)}/{len(names)} files'
    if not ok:
        for t in ('T1', 'T2'):
            g.gate(f'{t} L12 {v}', 'none', 'all', False, f'{count}: no decoded file')
    else:
        noref = [n for n in ok if 'rms_lsb' not in files[n]]
        rms = max(ok, key=lambda n: files[n].get('rms_lsb', -1))
        mx = max(ok, key=lambda n: files[n].get('max_lsb', -1))
        g.gate(f'T1 L12 {v} RMS (LSB)', f'{files[rms].get("rms_lsb", -1):.4f}', f'<= {RMS_GATE}',
               not noref and files[rms]['rms_lsb'] <= RMS_GATE,
               f'{rms}; {count}' + (f'; no reference: {noref}' if noref else ''))
        g.gate(f'T2 L12 {v} max (LSB)', f'{files[mx].get("max_lsb", -1):.2f}', f'<= {MAX_GATE:.0f}',
               not noref and files[mx]['max_lsb'] <= MAX_GATE, f'{mx}; {count}')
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


def bounded_work(g, v, files, names, empty):
    # A damaged file's run counts when it completed; a mismatch against the FFmpeg reference
    # ('error' next to the run's fields, e.g. a Layer II file plan 1 drops) is only noted. `empty`:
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
    l12 = sorted((precision.FIXTURES / 'valid').glob('l2_*.mp3')) + sorted(
        p for pat in ('gen/*.mp[12]', 'twolame/*.mp2') for p in (precision.L12).glob(pat))
    l12_names = [p.name for p in l12]
    dup = sorted({n for n in l12_names if l12_names.count(n) > 1})
    empty = [d for d, ps in corpus.items() if not ps]
    g = Gates('--require-music' in sys.argv)
    tc = manifest.get('toolchain')
    print(f'toolchain: {tc["rustc"][0]} (commit-date {tc["nightly"]}, pinned {tc["pinned_nightly"]}); {tc["gcc"]}'
          if tc else 'toolchain: not recorded in manifest.json')
    print(f'{"gate":30s} {"value":>16} {"limit":>12}')
    for v, (main_json, check_json, damaged_json, l12_json, l12_check_json) in RUNS.items():
        files = load(g, out / main_json)
        speed_and_precision(g, v, files, [p.name for p in valid])
        l12_files, l12_check = load(g, out / l12_json), load(g, out / l12_check_json)
        g.gate(f'L12 {v} unique names', len(dup), '0', not dup, ' '.join(dup))
        l12_gates(g, v, l12_files, l12_check, l12_names)
        runs = [files, load(g, out / check_json), load(g, out / damaged_json), l12_files, l12_check]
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
    notes = [f'{", ".join(g.skipped)} skipped: MP3NAV_MUSIC unset'] if g.skipped else []
    if tc is None:
        notes.append('toolchain not recorded')
    elif tc['nightly'] != tc['pinned_nightly']:
        notes.append(f'not from the published toolchain: nightly {tc["nightly"]}, published {tc["pinned_nightly"]}')
    print(('ARM GATES PASS' if g.ok else 'ARM GATES FAIL') + (f' ({"; ".join(notes)})' if notes else ''))
    return 0 if g.ok else 1


if __name__ == '__main__':
    sys.exit(main())

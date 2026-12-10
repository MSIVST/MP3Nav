r"""Malformed gate (SPEC 7, Malformed set; plan 4 task 3): the generated malformed set through
the SPEC 7 oracles and the work counters, on the host.

Builds `check_files` (mp3nav-check) and `work_dump`, generates the set of
`tools/make_malformed.py` into a temp dir, and runs on it:
- `check_files --both` (frame checks + stream checks under the six fixed prefixes);
- `work_dump` through both APIs, at windows 4,096 and 8,192, with seeks to 1000, 30000 and
  4000000000 after the decode to the end.

With `--ha` and `MP3NAV_HA` set, the same over the HydrogenAudio pack, plus a precision report
against FFmpeg (`tools/precision.py`'s reference decode and comparison): each file's RMS and
maximum error in LSB, the median of each, and the files over 1 LSB RMS. The precision figures
are reported, not gated; a file `decode_raw` fails on fails the gate. An empty set fails.

Printed per stage; ends with MALFORMED GATE PASS or MALFORMED GATE FAIL.

usage: python -P tools/malformed_checks.py [--ha]   (MP3NAV_HA=... for the pack)
"""
import json
import os
import pathlib
import statistics
import subprocess
import sys
import tempfile

import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import make_malformed  # noqa: E402
import precision  # noqa: E402
import work_checks  # noqa: E402

ROOT = precision.ROOT
BATCH = 40
SEEK_ARGS = [a for t in ('1000', '30000', '4000000000') for a in ('--seek', t)]


def build_check_files():
    subprocess.run(['cargo', 'build', '--release', '-p', 'mp3nav-check', '--example', 'check_files'],
                   cwd=ROOT, check=True)
    exe = precision.example('check_files')
    if not exe.is_file():
        sys.exit(f'missing {exe}')
    return exe


def l12():
    files, problems = precision.l12_set()
    if problems:
        precision.l12_files()
        files, problems = precision.l12_set()
    for p in problems:
        print(f'FAIL Layer I/II set incomplete: {p}')
    return files, not problems


def run_check_files(exe, paths):
    """check_files --both over every path, batched; returns ok. Prints the FAIL lines."""
    ok = True
    for i in range(0, len(paths), BATCH):
        part = paths[i:i + BATCH]
        res = subprocess.run([str(exe), '--both', *map(str, part)], capture_output=True, text=True)
        lines = res.stdout.splitlines()
        bad = [ln for ln in lines if ' FAIL ' in ln]
        for ln in bad:
            print(f'  {ln}')
        if bad or res.returncode != 0 or len(lines) != 7 * len(part):
            ok = False
            if not bad:
                print(f'  check_files batch at {part[0].name}: exit {res.returncode}, '
                      f'{len(lines)} lines for {len(part)} files: {res.stderr.strip()[-300:]!r}')
    print(f'check_files --both: {len(paths)} files {"ok" if ok else "FAIL"}')
    return ok


def run_work_modes(wexe, title, paths):
    """work_dump frame + stream at both windows with the three seeks; returns ok."""
    ok = True
    modes = [('frame', ['--frame'])] + [
        (f'stream w{w}', ['--stream', '--window', str(w), *SEEK_ARGS]) for w in (4096, 8192)]
    for mode, args in modes:
        res = work_checks.work_dump(wexe, args, paths)
        good, calls = True, 0
        for p, (fine, m) in res.items():
            if not fine:
                good = False
                print(f'  {title} {mode} {p.parent.name}/{p.name}: '
                      f'{m if isinstance(m, str) else m.group(0)}')
            else:
                calls += int(m['calls'])
        print(f'{title} {mode:12} files {len(paths):5d}  calls {calls:8d}  {"ok" if good else "FAIL"}')
        ok &= good
    return ok


def precision_report(exe, paths, tmp):
    """RMS/max of every file against FFmpeg (reported, not gated) and the over-1-LSB list.
    Returns False only when decode_raw itself fails on a file."""
    ok = True
    raw = pathlib.Path(tmp) / 'ha.raw'
    rows, errors = [], []
    for path in paths:
        res = subprocess.run([str(exe), str(path), str(raw)], capture_output=True, text=True)
        if res.returncode != 0:
            ok = False
            print(f'  ha precision {path.name}: decode_raw FAIL {res.stderr.strip()[-200:]!r}')
            continue
        stats = json.loads(res.stdout)
        if stats['channels'] == 0:
            errors.append((path.name, 'no frames decoded'))
            continue
        try:
            _, _, ref = precision.reference(path)
        except subprocess.CalledProcessError:
            errors.append((path.name, 'FFmpeg cannot decode it'))
            continue
        r = precision.compare(np.fromfile(raw, dtype='<i2'), stats['channels'], ref)
        if 'error' in r:
            errors.append((path.name, r['error']))
            continue
        rows.append((path.name, r['rms_lsb'], r['max_lsb']))
    if rows:
        rms = [r[1] for r in rows]
        mx = [r[2] for r in rows]
        print(f'ha precision: {len(rows)} files compared, median rms {statistics.median(rms):.4f} LSB, '
              f'median max {statistics.median(mx):.0f} LSB, worst rms {max(rms):.4f} '
              f'({max(rows, key=lambda r: r[1])[0]}), worst max {max(mx):.0f} '
              f'({max(rows, key=lambda r: r[2])[0]})')
        over = [r for r in rows if r[1] > 1.0]
        print(f'ha precision: {len(over)} files over 1 LSB RMS:')
        for name, r, m in sorted(over, key=lambda r: -r[1]):
            print(f'  {name} rms {r:.4f} max {m:.0f}')
    if errors:
        print(f'ha precision: {len(errors)} files not compared:')
        for name, why in errors:
            print(f'  {name}: {why}')
    return ok


def main():
    ha = '--ha' in sys.argv[1:]
    wexe, _ = work_checks.build()
    cexe = build_check_files()
    files, ok = l12()
    with tempfile.TemporaryDirectory() as tmp:
        items = make_malformed.build(precision.FIXTURES, files)
        mdir = pathlib.Path(tmp) / 'malformed'
        mdir.mkdir()
        for name, blob in items:
            (mdir / f'{name}.mp3').write_bytes(blob)
        paths = sorted(mdir.glob('*.mp3'))
        if not paths:
            print('malformed FAIL empty set')
            ok = False
        else:
            print(f'malformed: {len(paths)} files')
            ok &= run_check_files(cexe, paths)
            ok &= run_work_modes(wexe, 'malformed', paths)
        if ha:
            ha_paths = work_checks.env_files('MP3NAV_HA')
            if not ha_paths:
                print('ha FAIL --ha given but MP3NAV_HA is unset or empty')
                ok = False
            else:
                print(f'ha: {len(ha_paths)} files')
                ok &= run_check_files(cexe, ha_paths)
                ok &= run_work_modes(wexe, 'ha', ha_paths)
                ok &= precision_report(precision.build(), ha_paths, tmp)
    print('MALFORMED GATE PASS' if ok else 'MALFORMED GATE FAIL')
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())

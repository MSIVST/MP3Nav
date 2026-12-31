"""Writes the fuzz seed corpora (SPEC 8, Fuzzing seeds) under OUT (default ./seeds):

- frame seeds: every fixture of valid/, container/, stream/, malformed/, fuzz/, cve/ and
  is_topband/ (ours to share; MP3Nav's fixtures per SPEC 2 rule 3), the Layer I/II set
  (tools/precision.py's l12_set), and the 16 junk inputs (tools/arm/make_junk.build), each cut
  to its first 32,768 bytes;
- stream seeds: the same inputs, each also prefixed with the six fixed setting prefixes below
  (the twin of FIXED_PREFIXES in crates/mp3nav-check/src/settings.rs; keep in step).

Music excerpts (MP3NAV_MUSIC) and the HydrogenAudio pack (MP3NAV_HA) are never seeds.
With MP3NAV_GEN_L12=1 an incomplete Layer I/II set is regenerated first; otherwise what is
found (at least the l2_* fixtures) is used and the gaps are warned about on stderr.

usage: python3 -P tools/fuzz/seeds.py [OUT_DIR]
"""
import os
import pathlib
import re
import shutil
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]


def fixture_root() -> pathlib.Path:
    raw = os.environ.get('MP3NAV_FIXTURES', str(ROOT.parent / 'libmad-arm1176-starter' / 'tests' / 'fixtures'))
    if os.name == 'posix' and re.match(r'^[A-Za-z]:', raw):  # a Windows path inside WSL
        raw = '/mnt/' + raw[0].lower() + raw[2:].replace('\\', '/')
    return pathlib.Path(raw)


FIXTURES = fixture_root()
os.environ['MP3NAV_FIXTURES'] = str(FIXTURES)
sys.path.insert(0, str(ROOT / 'tools'))
sys.path.insert(0, str(ROOT / 'tools' / 'arm'))
import make_junk  # noqa: E402

# tools/precision.py is imported lazily, only to regenerate the Layer I/II set: it needs numpy
# (and ffmpeg), which the WSL fuzz environment may not have; collecting the set needs neither.

DIRS = ('valid', 'container', 'stream', 'malformed', 'fuzz', 'cve', 'is_topband')
MAX_LEN = 32768
# The six fixed prefixes of plan 4 task 2 (Settings layout in crates/mp3nav-check/src/settings.rs).
PREFIXES = (
    bytes([0x03, 0x00]),
    bytes([0x03, 0xF0, 0x7D, 0x00, 0xA6, 0x0E, 0xFE, 0xFF]),
    bytes([0x00, 0x25]),
    bytes([0x01, 0x52, 0x78, 0x00]),
    bytes([0x02, 0xB0, 0xFF, 0xFF, 0x00, 0x08]),
    bytes([0x00, 0x12]),
)


def collect() -> dict:
    """{seed name: bytes cut to MAX_LEN} from the fixture dirs, the Layer I/II set and junk."""
    out = {}
    for d in DIRS:
        for p in sorted((FIXTURES / d).glob('*.mp3')):
            out[f'{d}-{p.name}'] = p.read_bytes()[:MAX_LEN]
    def l12_files():
        # precision.l12_set's collection and completeness, without importing precision.
        root = ROOT / 'target' / 'l12'
        gen = sorted((root / 'gen').glob('*.mp[12]'))
        tl = sorted((root / 'twolame').glob('*.mp2'))
        problems = [f'no .{ext} stream in {root / "gen"}' for ext in ('mp1', 'mp2')
                    if not any(p.suffix == '.' + ext for p in gen)]
        if len(tl) < 9:  # precision.TWOLAME holds 9 encodes
            problems.append(f'{len(tl)} of 9 libtwolame encodes in {root / "twolame"}')
        return sorted((FIXTURES / 'valid').glob('l2_*.mp3')) + gen + tl, problems

    files, problems = l12_files()
    if problems and os.environ.get('MP3NAV_GEN_L12') == '1':
        try:
            import precision

            precision.l12_files()
            files, problems = l12_files()
        except Exception as e:  # generation is an optimisation; the l2 fixtures remain
            print(f'seeds: regenerating the Layer I/II set failed ({e}); using what is found', file=sys.stderr)
    if problems:
        print(f'seeds: Layer I/II set incomplete ({problems}); using what is found', file=sys.stderr)
    for p in files:
        out.setdefault(f'l12-{p.parent.name}-{p.name}', p.read_bytes()[:MAX_LEN])
    junk = make_junk.build()
    if not junk:
        print(f'seeds: junk inputs unavailable (fixtures missing under {FIXTURES})', file=sys.stderr)
    for name, data in junk.items():
        out[name] = data[:MAX_LEN]
    return out


def main():
    out = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / 'seeds'
    items = collect()
    if not items:
        sys.exit(f'seeds: no inputs found (fixtures under {FIXTURES})')
    for sub in ('frame', 'stream'):
        shutil.rmtree(out / sub, ignore_errors=True)
        (out / sub).mkdir(parents=True)
    for name, data in items.items():
        (out / 'frame' / name).write_bytes(data)
        for i, prefix in enumerate(PREFIXES):
            (out / 'stream' / f'{i}-{name}').write_bytes((prefix + data)[:MAX_LEN])
    print(f'seeds: {len(items)} inputs -> {out}/frame, {len(items) * len(PREFIXES)} -> {out}/stream')
    return 0


if __name__ == '__main__':
    sys.exit(main())

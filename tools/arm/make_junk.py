r"""Writes the long-junk inputs of the slope gate (SPEC 7: 16 instructions per byte of junk skipped,
whatever the length of the run) to OUT_DIR: each is the first 20,000 B and the last 20,000 B of
valid/m1_cbr128_stereo_tone.mp3 around at least 512 KiB of one kind of junk:
  junk_ffmdb.mp3  malformed/ff_mdb_max_last_m1.mp3 (a free-format file) repeated
  junk_ff.mp3     0xFF bytes: every byte passes the first test of the header check
  junk_zero.mp3   zero bytes (skipped silently, but the stream layer confirms the frame after them)
Deterministic. The frame API skips the run in one call, the stream API in one read.

usage: python -P tools/arm/make_junk.py OUT_DIR
"""
import os, pathlib, sys

FIXTURES = pathlib.Path(os.environ.get('MP3NAV_FIXTURES', r'C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures'))
MIN_JUNK = 512 * 1024
NAMES = ('junk_ffmdb.mp3', 'junk_ff.mp3', 'junk_zero.mp3')


def build():
    """{name: bytes}; empty when the fixtures are missing."""
    tone = FIXTURES / 'valid' / 'm1_cbr128_stereo_tone.mp3'
    ff = FIXTURES / 'malformed' / 'ff_mdb_max_last_m1.mp3'
    if not tone.is_file() or not ff.is_file():
        return {}
    d, f = tone.read_bytes(), ff.read_bytes()
    kinds = (f * (MIN_JUNK // len(f) + 1), b'\xff' * MIN_JUNK, b'\x00' * MIN_JUNK)
    return {n: d[:20000] + k + d[-20000:] for n, k in zip(NAMES, kinds)}


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    files = build()
    if not files:
        sys.exit(f'fixtures missing under {FIXTURES}')
    out = pathlib.Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    for n, b in files.items():
        (out / n).write_bytes(b)
    return 0


if __name__ == '__main__':
    sys.exit(main())

r"""Writes the long-junk inputs of the slope gate (SPEC 7: 16 instructions per byte of junk skipped,
whatever the length of the run) to OUT_DIR. Each input is the first 20,000 B and the last 20,000 B of
valid/m1_cbr128_stereo_tone.mp3 around a run of one kind of junk, at two lengths: KINDS_BYTES
(512 KiB) and 4 times that, named junk_<kind>_<length>.mp3 (`512k`, `2m`):
  ffmdb  the first 121,000 B of malformed/ff_mdb_max_last_m1.mp3 (a free-format file, no valid header
         in them), repeated
  ff     0xFF bytes: every byte passes the first test of the header check
  zero   zero bytes (skipped silently)
  d1     FF E3 10 repeated: a valid header (MPEG 2.5 Layer III, 52 B) at every third byte, never
         followed by another
  d2     FF FF E0 repeated: a valid header (MPEG 1 Layer I, 448 kbit/s) at every third byte
  alt    ALT below, repeated: look-aheads alternate between a long zero run and short ones (R24)
  desc   DESC below, repeated: look-aheads move backwards through one zero run (R24)
  rescan 313 headers (FF FD E0 00, MPEG 1 Layer II, 1,253 B) four bytes apart, so that the end of every
         one lands in a run of 5,800 zero bytes that ends in 0x01 (not a header); repeated. The
         stream layer's `confirmed()` scanned that zero run once per header (O(candidates x window))
Deterministic. The frame API skips a run in one call or one call per header, the stream API in reads.

usage: python -P tools/arm/make_junk.py OUT_DIR
"""
import os, pathlib, re, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
FIXTURES = pathlib.Path(os.environ.get('MP3NAV_FIXTURES', str(ROOT.parent / 'libmad-arm1176-starter' / 'tests' / 'fixtures')))
SHORT = 512 * 1024
LENGTHS = {'512k': SHORT, '2m': 4 * SHORT}
KINDS = ('ffmdb', 'ff', 'zero', 'd1', 'd2', 'rescan', 'alt', 'desc')
RESCAN = b'\xff\xfd\xe0\x00' * 313 + b'\x00' * 5800 + b'\x01'
# alt (R24): 0x01, 32 x (FF FB E8 00: 1,440 B; FF FB 7A 00: 433 B), 182 x 0x01, 1,000 B of 01 00, 5,700
# zeros, 0x01. The look-aheads of the long headers fall in the zero run, those of the short ones in the
# 01 00 zone, so the single zero-run memo of `confirmed()` is overwritten between two long scans.
ALT = (b'\x01' + b'\xff\xfb\xe8\x00\xff\xfb\x7a\x00' * 32 + b'\x01' * 182 + b'\x01\x00' * 500
       + b'\x00' * 5700 + b'\x01')
# desc (R24): 0x01, MPEG-1 Layer III 44.1 kHz headers of bitrate 320 down to 32 kbit/s (1,044 to 104 B),
# 4 B apart, then 1,100 zeros and 0x01: the look-aheads move backwards through the one zero run.
DESC = b'\x01' + b''.join(bytes([0xff, 0xfb, i << 4, 0]) for i in range(14, 0, -1)) + b'\x00' * 1100 + b'\x01'


def _cls(ok):
    return b'[' + b''.join(re.escape(bytes([i])) for i in range(256) if ok(i)) + b']'


# Byte positions where a header passes parse_header's field tests: sync, version not reserved, layer not
# reserved, bitrate index not 0 (free format) or 15, sample-rate index not 3 (SPEC 3). An upper bound on
# the header candidates a stream call can reject (SPEC 6.1 Limits).
_HEADER = re.compile(b'(?=\xff' + _cls(lambda b: b & 0xE0 == 0xE0 and (b >> 3) & 3 != 1 and (b >> 1) & 3 != 0)
                     + _cls(lambda b: (b >> 4) not in (0, 15) and (b >> 2) & 3 != 3) + b'.)', re.S)


def candidates(data):
    return sum(1 for _ in _HEADER.finditer(data))


def name(kind, length):
    return f'junk_{kind}_{length}.mp3'


NAMES = tuple(name(k, n) for k in KINDS for n in LENGTHS)


def unit(kind, ff):
    return {'ffmdb': ff[:121000], 'ff': b'\xff', 'zero': b'\x00', 'd1': b'\xff\xe3\x10', 'd2': b'\xff\xff\xe0',
            'rescan': RESCAN, 'alt': ALT, 'desc': DESC}[kind]


def build():
    """{name: bytes}; empty when the fixtures are missing."""
    tone = FIXTURES / 'valid' / 'm1_cbr128_stereo_tone.mp3'
    ff = FIXTURES / 'malformed' / 'ff_mdb_max_last_m1.mp3'
    if not tone.is_file() or not ff.is_file():
        return {}
    d, f = tone.read_bytes(), ff.read_bytes()
    out = {}
    for kind in KINDS:
        u = unit(kind, f)
        for length, n in LENGTHS.items():
            out[name(kind, length)] = d[:20000] + u * (n // len(u) + 1) + d[-20000:]
    return out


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

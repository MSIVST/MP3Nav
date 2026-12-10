r"""The malformed set (SPEC 7, Malformed set): deterministic damaged inputs generated from the
valid (except free-format `ff_*`), container and stream fixtures and the Layer I/II set
(`tools/precision.py`'s `l12_set`), for the host gate of `tools/malformed_checks.py` and the ARM
replay of plan 4 task 5. Names are unique, `<category>-<base>-<detail>`; the same bytes come out
on every run.

Categories and counts (B = bases found, F = bases with a parseable first frame, T = bases whose
first frame is a Layer III Xing/Info tag with a LAME/Lavf/Lavc extension inside the frame):

- `cut`: each base cut at the union of 16 evenly spaced points `(L*(i+1))//17` (i = 0..15), the
  positions 1..64 of its first frame (its first 64 bytes), and 8 evenly spaced points in the rest
  of that frame (`S+64+(flen-64)*(i+1)//9`, i = 0..7); a position in several groups is emitted
  once, under the first group that contains it. Count: the union size, summed over bases.
- `id3v2`: 5 per base (size 0, size past the end, a size byte with bit 7 set, the footer flag
  without a footer, two tags back to back), prepended to the base file. Count: 5B.
- `ape`: 6 per base (footer size 16, size past the start of the file, item count 2^32-1, each
  with and without an ID3v1 tag after it), appended. Count: 6B.
- `xing`: 12 per tagged base (F = 0, F = 2^32-1, B = 0, B past the end, TOC all 0, all 255 and
  decreasing, delay and padding 4095 each, and each of the four flags set with its field cut
  off). Count: 12T. The damage touches only the tag, never the frame header.
- `header`: the first frame's header with each field (version, layer, bitrate index, sample-rate
  index, mode, emphasis) set to each of its other values in turn. Count: 30F.

The header, frame-length and Xing-offset rules below mirror `crates/mp3nav-core/src/header.rs`
and `stream/xing.rs`; `--check` verifies determinism (two builds byte-identical), unique names,
the counts above, and that every `xing` variant still parses as a frame header at its first frame.

usage: python -P tools/make_malformed.py [--out DIR | --count | --check]
"""
import pathlib
import re
import struct
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))  # python -P leaves the script's directory off sys.path

# Mirror of header.rs: bitrate tables (kbit/s, index 1..14) and sample-rate tables.
BR = {
    (1, 1): [32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    (1, 2): [32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    (1, 3): [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
    (2, 1): [32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
}
BR_LSF_L23 = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
SR = {1: [44100, 48000, 32000], 2: [22050, 24000, 16000], 25: [11025, 12000, 8000]}


def parse_header(b):
    """(version, layer, protected, bitrate, rate, padding, mode, emphasis, frame_len, side_len)
    for 4 header bytes, or None; version 1, 2 or 25, layer 1, 2 or 3 (mirror of header.rs)."""
    if len(b) < 4 or b[0] != 0xFF or b[1] & 0xE0 != 0xE0:
        return None
    version = {3: 1, 2: 2, 0: 25}.get((b[1] >> 3) & 3)
    layer = {3: 1, 2: 2, 1: 3}.get((b[1] >> 1) & 3)
    if version is None or layer is None:
        return None
    protected = b[1] & 1 == 0
    br_idx, sr_idx = b[2] >> 4, (b[2] >> 2) & 3
    padding = (b[2] >> 1) & 1
    if br_idx in (0, 15) or sr_idx == 3:
        return None
    table = BR.get((version, layer), BR_LSF_L23)
    bitrate = table[br_idx - 1] * 1000
    rate = SR[version][sr_idx]
    mode = b[3] >> 6
    emphasis = b[3] & 3
    if layer == 1:
        frame_len = (12 * bitrate // rate + padding) * 4
    elif layer == 3 and version != 1:
        frame_len = 72 * bitrate // rate + padding
    else:
        frame_len = 144 * bitrate // rate + padding
    side_len = 0
    if layer == 3:
        side_len = {(False, False): 32, (False, True): 17, (True, False): 17, (True, True): 9}[
            (version != 1, mode == 3)]
    return version, layer, protected, bitrate, rate, padding, mode, emphasis, frame_len, side_len


def find_first_frame(data):
    """(offset, header) of the first parseable frame header, or None."""
    for i in range(len(data) - 3):
        h = parse_header(data[i:i + 4])
        if h is not None:
            return i, h
    return None


def xing_tag(data, start, h):
    """Mirror of xing.rs::parse over data[start:]: (at, flags) relative to the frame start, plus
    the LAME extension offset or None. None when the base has no Xing/Info tag."""
    _, layer, protected, _, _, _, _, _, frame_len, side_len = h
    if layer != 3:
        return None
    plain = 4 + side_len
    frame = data[start:start + frame_len]
    magic = lambda at: frame[at:at + 4] in (b'Xing', b'Info')
    if magic(plain):
        at = plain
    elif protected and magic(plain + 2):
        at = plain + 2
    else:
        return None
    if at + 8 > len(frame):
        return None
    flags = struct.unpack('>I', frame[at + 4:at + 8])[0]
    p = at + 8
    if flags & 1:
        p += 4
    if flags & 2:
        p += 4
    if flags & 4:
        p += 100
    if flags & 8:
        p += 4
    ext = p if frame[p:p + 4] in (b'LAME', b'Lavf', b'Lavc') and p + 24 <= len(frame) else None
    return at, flags, ext


def base_files(fixtures, l12):
    """The base files: valid/ (except ff_*), container/, stream/, then the Layer I/II set,
    deduplicated by resolved path."""
    out, seen = [], set()
    paths = [p for d in ('valid', 'container', 'stream') for p in sorted((fixtures / d).glob('*.mp3'))
             if not (d == 'valid' and p.name.startswith('ff_'))] + list(l12)
    for p in paths:
        key = str(p.resolve()).lower()
        if p.is_file() and key not in seen:
            seen.add(key)
            out.append(p)
    return out


def label(path):
    return re.sub(r'[^A-Za-z0-9]+', '-', f'{path.parent.name}-{path.stem}').strip('-')


def cut_positions(data, first):
    """[(position, detail)] for one base file: the union of the three cut groups (SPEC 7)."""
    n = len(data)
    groups = [('even', [(n * (i + 1)) // 17 for i in range(16)])]
    if first is not None:
        start, h = first
        groups.append(('first64', [start + k for k in range(1, 65)]))
        flen = h[8]
        if flen > 64:
            groups.append(('frame', [start + 64 + (flen - 64) * (i + 1) // 9 for i in range(8)]))
    seen, out = set(), []
    for gname, positions in groups:
        for i, pos in enumerate(positions):
            if 0 < pos <= n and pos not in seen:
                seen.add(pos)
                detail = f'{gname}{i}-at{pos}' if gname == 'even' else f'{gname}-at{pos}'
                out.append((pos, detail))
    return out


def syncsafe(n):
    return bytes([(n >> 21) & 0x7F, (n >> 14) & 0x7F, (n >> 7) & 0x7F, n & 0x7F])


def id3v2_header(flags, size_bytes, payload=b''):
    return b'ID3\x04\x00' + bytes([flags]) + size_bytes + payload


def ape_footer(size, count):
    return b'APETAGEX' + struct.pack('<IIIII', 2000, size, count, 0, 0) + b'\x00' * 4


ID3V1 = b'TAG' + b'\x00' * 125


def xing_variants(data, start, h, tag):
    """The 12 damaged-tag byte strings of one tagged base (tag damage only)."""
    at, flags, ext = tag
    out = []

    for detail, bit, value in (('f0', 1, 0), ('fmax', 1, 0xFFFFFFFF), ('b0', 2, 0)):
        new = bytearray(data)
        nf = flags | bit
        struct.pack_into('>I', new, start + at + 4, nf)
        p = at + 8 + (4 if nf & 1 and bit != 1 else 0)
        if bit == 1:
            p = at + 8
        struct.pack_into('>I', new, start + p, value)
        out.append((f'x-{detail}', bytes(new)))
    # B past the end of the file.
    new = bytearray(data)
    nf = flags | 2
    struct.pack_into('>I', new, start + at + 4, nf)
    p = at + 8 + (4 if nf & 1 else 0)
    struct.pack_into('>I', new, start + p, len(data) + 1_000_000)
    out.append(('x-bpast', bytes(new)))
    # TOC variants.
    for detail, toc in (('toc0', bytes(100)), ('toc255', b'\xff' * 100),
                        ('tocdesc', bytes(255 * (99 - i) // 99 for i in range(100)))):
        new = bytearray(data)
        nf = flags | 4
        struct.pack_into('>I', new, start + at + 4, nf)
        p = at + 8 + (4 if nf & 1 else 0) + (4 if nf & 2 else 0)
        new[start + p:start + p + 100] = toc
        out.append((f'x-{detail}', bytes(new)))
    # Delay and padding 4095 each: ext+21..23 all ones.
    new = bytearray(data)
    new[start + ext + 21:start + ext + 24] = b'\xff\xff\xff'
    out.append(('x-delaypad4095', bytes(new)))
    # Each flag set with its field cut off: the file ends where the field would start.
    for bit, size in ((1, 4), (2, 4), (4, 100), (8, 4)):
        nf = flags | bit
        p = at + 8
        for b2, s2 in ((1, 4), (2, 4), (4, 100), (8, 4)):
            if b2 == bit:
                break
            if nf & b2:
                p += s2
        out.append((f'x-flagcut{bit}-at{start + p}', data[:start + p]))
    return [(d, b) for d, b in out]


# Header field mutations: (name, shift, [(value, label)]); the original value is skipped.
HEADER_FIELDS = (
    ('version', 19, [(v, str(v)) for v in range(4)]),
    ('layer', 17, [(v, str(v)) for v in range(4)]),
    ('bitrate', 12, [(v, str(v)) for v in range(16)]),
    ('srate', 10, [(v, str(v)) for v in range(4)]),
    ('mode', 6, [(v, str(v)) for v in range(4)]),
    ('emphasis', 0, [(v, str(v)) for v in range(4)]),
)


def build(fixtures: pathlib.Path, l12: list) -> list:
    """[(name, bytes)] of the whole malformed set (module docstring gives the rules and counts)."""
    fixtures = pathlib.Path(fixtures)
    out, seen = [], {}

    def emit(name, blob):
        if name in seen and seen[name] != blob:
            raise ValueError(f'duplicate malformed name {name} with different bytes')
        if name not in seen:
            seen[name] = blob
            out.append((name, blob))

    for path in base_files(fixtures, l12):
        data = path.read_bytes()
        base = label(path)
        first = find_first_frame(data)
        for pos, detail in cut_positions(data, first):
            emit(f'cut-{base}-{detail}', data[:pos])
        tags = [
            ('size0', id3v2_header(0, syncsafe(0))),
            ('sizepastend', id3v2_header(0, syncsafe(0x0FFFFFFF))),
            ('sizebit7', id3v2_header(0, b'\x80\x00\x00\x00')),
            ('footerflag', id3v2_header(0x10, syncsafe(10), b'\x00' * 10)),
        ]
        hdr0 = id3v2_header(0, syncsafe(0))
        tags.append(('twotags', hdr0 + hdr0))
        for detail, tag in tags:
            emit(f'id3v2-{base}-{detail}', tag + data)
        for detail, foot in (('size16', ape_footer(16, 0)),
                             ('sizepast', ape_footer(len(data) + 4096, 1)),
                             ('countmax', ape_footer(32, 0xFFFFFFFF))):
            emit(f'ape-{base}-{detail}', data + foot)
            emit(f'ape-{base}-{detail}-id3v1', data + foot + ID3V1)
        if first is not None:
            start, h = first
            for detail, blob in xing_variants_checked(data, start, h):
                emit(f'xing-{base}-{detail}', blob)
            word = struct.unpack('>I', data[start:start + 4])[0]
            for fname, shift, values in HEADER_FIELDS:
                orig = (word >> shift) & (0xF if fname == 'bitrate' else 3)
                for value, vlabel in values:
                    if value == orig:
                        continue
                    new = bytearray(data)
                    mutated = word & ~(0x3 << shift if fname != 'bitrate' else 0xF << shift) | value << shift
                    struct.pack_into('>I', new, start, mutated)
                    emit(f'header-{base}-{fname}{vlabel}', bytes(new))
    return out


def xing_variants_checked(data, start, h):
    tag = xing_tag(data, start, h)
    if tag is None or tag[2] is None:
        return []
    return xing_variants(data, start, h, tag)


def counts_raw(fixtures, l12):
    """(bases, with_frame, tagged) of the fixtures found, for the --check formulas."""
    bases = base_files(pathlib.Path(fixtures), l12)
    with_frame = tagged = 0
    cut_total = 0
    for p in bases:
        data = p.read_bytes()
        first = find_first_frame(data)
        cut_total += len(cut_positions(data, first))
        if first is not None:
            with_frame += 1
            if xing_variants_checked(data, first[0], first[1]):
                tagged += 1
    return len(bases), with_frame, tagged, cut_total


def self_check(fixtures, l12):
    """The --check verdicts: determinism, unique names, the documented counts, Xing headers."""
    problems = []
    a = build(fixtures, l12)
    b = build(fixtures, l12)
    if a != b:
        problems.append('two builds are not byte-identical')
    names = [n for n, _ in a]
    if len(set(names)) != len(names):
        problems.append('names are not unique')
    nb, nf, nt, ncut = counts_raw(fixtures, l12)
    got = {}
    for n, _ in a:
        cat = n.split('-', 1)[0]
        got[cat] = got.get(cat, 0) + 1
    want = {'cut': ncut, 'id3v2': 5 * nb, 'ape': 6 * nb, 'xing': 12 * nt, 'header': 30 * nf}
    for cat in want:
        if got.get(cat, 0) != want[cat]:
            problems.append(f'{cat}: {got.get(cat, 0)} files, formula gives {want[cat]}')
    for n, blob in a:
        if n.startswith('xing-'):
            first = find_first_frame(blob)
            if first is None:
                problems.append(f'{n}: no parseable frame header')
                break
    print(f'bases {nb} (with first frame {nf}, Xing-tagged {nt}); '
          + ' '.join(f'{c} {got.get(c, 0)}' for c in ('cut', 'id3v2', 'ape', 'xing', 'header')))
    for p in problems:
        print(f'FAIL {p}')
    print('MALFORMED SELF-CHECK PASS' if not problems else 'MALFORMED SELF-CHECK FAIL')
    return not problems


def main():
    args = sys.argv[1:]
    out_dir = None
    mode = 'count'
    if '--check' in args:
        mode = 'check'
    elif '--count' in args:
        mode = 'count'
    elif '--out' in args:
        mode = 'out'
        out_dir = pathlib.Path(args[args.index('--out') + 1])
    else:
        print(__doc__.split('usage:')[-1].strip())
        return 2
    import precision

    fixtures = precision.FIXTURES
    l12, problems = precision.l12_set()
    if problems:
        precision.l12_files()
        l12, problems = precision.l12_set()
    if mode == 'check':
        return 0 if self_check(fixtures, l12) else 1
    items = build(fixtures, l12)
    if mode == 'out':
        out_dir.mkdir(parents=True, exist_ok=True)
        for name, blob in items:
            (out_dir / f'{name}.mp3').write_bytes(blob)
    cats = {}
    for n, _ in items:
        c = n.split('-', 1)[0]
        cats[c] = cats.get(c, 0) + 1
    print(' '.join(f'{c} {cats.get(c, 0)}' for c in ('cut', 'id3v2', 'ape', 'xing', 'header')),
          f'total {len(items)}')
    return 0


if __name__ == '__main__':
    sys.exit(main())

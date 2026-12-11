"""The Python twin of `Settings::parse` (crates/mp3nav-check/src/settings.rs): the first 8 bytes
of a stream fuzz input select the window, read pattern, seekability, read capacity and up to
three seek targets; missing bytes read as 0. `tools/arm/replay.py --selftest` checks this twin
against `check_files --print-settings` on 1,000 seeded prefixes.
"""
WINDOWS = (4096, 4099, 6144, 8192)
READS = ('whole', 'one', 'ragged', 'whole')
CAPACITIES = (1, 577, 1152, 4608)


def parse(data: bytes):
    """(settings, rest): settings as check_files --print-settings prints it, rest = data[8:]."""
    def byte(i):
        return data[i] if i < len(data) else 0

    b0, b1 = byte(0), byte(1)
    forward = bool(b1 & 4)
    nseeks = 0 if forward else b1 >> 6
    seeks = []
    for i in range(nseeks):
        v = byte(2 + 2 * i) | byte(3 + 2 * i) << 8
        seeks.append(0xFFFFFFFFFFFFFFFF if v == 0xFFFF else 4_000_000_000 if v == 0xFFFE else v * 8)
    settings = {
        'window': WINDOWS[b0 & 3],
        'reads': READS[b1 & 3],
        'forward': forward,
        'capacity': CAPACITIES[(b1 >> 4) & 3],
        'seeks': seeks,
    }
    return settings, data[8:]

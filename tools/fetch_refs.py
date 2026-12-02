"""Fetch pinned reference sources (table sources only) into DEST.

usage: python -P tools/fetch_refs.py DEST
"""
import hashlib
import sys
import urllib.request
from pathlib import Path

PDMP3_COMMIT = "2a206a3ada78ec4d13434847f05f50097c60c36a"
MINIMP3_COMMIT = "48e3a085f0e1a99446b34614e1e7f17f09dc2e82"
FILES = [
    # (name, url, expected sha256 or None = record on first run)
    ("pdmp3.c",
     f"https://raw.githubusercontent.com/technosaurus/PDMP3/{PDMP3_COMMIT}/pdmp3.c",
     "3fa7df3b90d47696e656cb0d277296f19048832432c4b2a0584b64c71bfc1ff7"),
    ("minimp3.h",
     f"https://raw.githubusercontent.com/lieff/minimp3/{MINIMP3_COMMIT}/minimp3.h",
     None),
]


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    dest = Path(sys.argv[1])
    dest.mkdir(parents=True, exist_ok=True)
    for name, url, want in FILES:
        with urllib.request.urlopen(url, timeout=60) as r:
            data = r.read()
        got = hashlib.sha256(data).hexdigest()
        pin = dest / (name + ".sha256")
        if want is None and pin.exists():
            want = pin.read_text().strip()
        if want is None:
            pin.write_text(got + "\n")
            print(f"{name}: recorded sha256 {got}")
        elif got != want:
            print(f"{name}: SHA-256 MISMATCH got {got} want {want}", file=sys.stderr)
            return 1
        else:
            print(f"{name}: ok {got}")
        (dest / name).write_bytes(data)
    return 0


if __name__ == "__main__":
    sys.exit(main())

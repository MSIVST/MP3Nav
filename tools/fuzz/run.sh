#!/usr/bin/env bash
# One fuzz campaign run (plan 4, task 2) in the WSL-side clone ~/mp3nav-rs-fuzz (never /mnt/c):
# fetch COMMIT from the Windows repo, check it out, copy target/l12 over when present (the Layer
# I/II seeds), write seeds, then run TARGET for SECONDS with WORKERS libFuzzer forks.
#
# usage: tools/fuzz/run.sh <commit> <frame|stream> <seconds> <workers>
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "usage: $0 <commit> <frame|stream> <seconds> <workers>" >&2
  exit 2
fi
COMMIT=$1 TARGET=$2 SECONDS=$3 WORKERS=$4
SRC="${MP3NAV_SRC:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
DST=$HOME/mp3nav-rs-fuzz
export MP3NAV_FIXTURES="${MP3NAV_FIXTURES:-$SRC/../libmad-arm1176-starter/tests/fixtures}"

if [ ! -d "$DST/.git" ]; then
  git clone -q "$SRC" "$DST"
fi
cd "$DST"
git remote remove windows-src 2>/dev/null || true
git remote add windows-src "$SRC"
git fetch -q windows-src
RESOLVED=$COMMIT
if [ "$COMMIT" = HEAD ]; then
  RESOLVED=$(git -C "$SRC" rev-parse HEAD)
fi
git checkout -q "$RESOLVED"
echo "run.sh: $TARGET at $(git rev-parse --short HEAD) for ${SECONDS}s x ${WORKERS} workers"

if [ -d "$SRC/target/l12" ]; then
  mkdir -p target/l12
  cp -r "$SRC/target/l12/." target/l12/
fi
python3 -P tools/fuzz/seeds.py

mkdir -p "corpus/$TARGET" "artifacts/$TARGET" logs
STAMP=$(date -u +%Y%m%dT%H%M%SZ)
LOG="logs/$TARGET-$STAMP.log"
echo "run.sh: log $LOG"
cargo +nightly fuzz run -a "$TARGET" "corpus/$TARGET" "seeds/$TARGET" -- \
  -fork="$WORKERS" -ignore_crashes=1 -ignore_timeouts=1 -ignore_ooms=1 \
  -max_total_time="$SECONDS" -max_len=32768 -timeout=10 -rss_limit_mb=2048 \
  -dict=fuzz/mp3.dict -artifact_prefix="artifacts/$TARGET/" 2>&1 | tee "$LOG"

echo "run.sh: tail of $LOG:"
grep -E '^(#|stat::|DONE|error:)' "$LOG" | tail -20 || true
echo "run.sh: corpus/$TARGET files: $(find "corpus/$TARGET" -type f | wc -l)"
echo "run.sh: artifacts/$TARGET files: $(find "artifacts/$TARGET" -type f | wc -l)"
find "artifacts/$TARGET" -type f -print

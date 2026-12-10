#!/usr/bin/env bash
# Minimizes the clone's corpus/<TARGET> into $MP3NAV_CORPUS/<TARGET> (default
# ~/mp3nav-rs-corpus; a Windows path is converted with wslpath). cargo fuzz cmin's merge
# argument order minimizes into its temporary corpus and leaves the output empty (cargo-fuzz
# 0.13.2), so the merge is run on the built target binary directly:
# -merge=1 <output> <input> writes the smallest subset of <input> covering its coverage.
#
# usage: tools/fuzz/export.sh <frame|stream>
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: $0 <frame|stream>" >&2
  exit 2
fi
TARGET=$1
DST=$HOME/mp3nav-rs-fuzz
cd "$DST"

CORPUS="${MP3NAV_CORPUS:-$HOME/mp3nav-rs-corpus}"
case "$CORPUS" in
  [A-Za-z]:\\*) CORPUS=$(wslpath -u "$CORPUS") ;;
esac
OUT="$CORPUS/$TARGET"
mkdir -p "$OUT"
find "$OUT" -type f -delete

cargo +nightly fuzz build "$TARGET" -- -dict=fuzz/mp3.dict -max_len=32768 -rss_limit_mb=2048 >/dev/null
BIN=$(find fuzz/target -type f -name "$TARGET" -perm -u=x | head -1)
if [ -z "$BIN" ]; then
  echo "export.sh: built target $TARGET not found under fuzz/target" >&2
  exit 1
fi
echo "export.sh: minimizing corpus/$TARGET into $OUT with $BIN"
"$BIN" -merge=1 "$OUT" "corpus/$TARGET" \
  -dict=fuzz/mp3.dict -max_len=32768 -rss_limit_mb=2048
echo "export.sh: $OUT files: $(find "$OUT" -type f | wc -l)"

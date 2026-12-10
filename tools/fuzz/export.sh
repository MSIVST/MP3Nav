#!/usr/bin/env bash
# Minimizes the clone's corpus/<TARGET> into $MP3NAV_CORPUS/<TARGET> (default
# ~/mp3nav-rs-corpus; a Windows path is converted with wslpath):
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
mkdir -p "$CORPUS/$TARGET"
# cargo fuzz cmin reads its input corpus from fuzz/corpus/<target>; run.sh keeps it at
# corpus/<target> in the clone root, so link it in.
mkdir -p fuzz/corpus
ln -sfn "../../corpus/$TARGET" "fuzz/corpus/$TARGET"
echo "export.sh: minimizing corpus/$TARGET into $CORPUS/$TARGET"
cargo +nightly fuzz cmin "$TARGET" "$CORPUS/$TARGET" -- \
  -dict=fuzz/mp3.dict -max_len=32768 -rss_limit_mb=2048
echo "export.sh: $CORPUS/$TARGET files: $(find "$CORPUS/$TARGET" -type f | wc -l)"

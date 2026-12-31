#!/usr/bin/env bash
# usage: scan-errors.sh <out-dir> <log>...
# Greps ' ERROR ' (tracing fmt level) in each log, writes matches to <out-dir>/errors.txt, exits 1 on any hit.
set -u
OUT=${1:?usage: scan-errors.sh <out-dir> <log>...}; shift
mkdir -p "$OUT"; : > "$OUT/errors.txt"
for f in "$@"; do
  [ -f "$f" ] && grep -H ' ERROR ' "$f" >> "$OUT/errors.txt"
done
if [ -s "$OUT/errors.txt" ]; then
  echo "ERROR log lines found ($(wc -l < "$OUT/errors.txt")), see $OUT/errors.txt" >&2; exit 1
fi
exit 0

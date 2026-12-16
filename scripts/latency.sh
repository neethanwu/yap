#!/bin/sh
# Measure time to first sound with the current voice: says N short lines (default 10)
# and prints the median. Uses whatever `yap` is first on PATH, or YAP_BIN.
set -eu
yap="${YAP_BIN:-yap}"
n="${1:-10}"
lines="Tests pass. Done with the refactor. I need a decision on the schema. Build is green. One question for you."
out=$(mktemp)
i=0
while [ "$i" -lt "$n" ]; do
  i=$((i + 1))
  line=$(echo "$lines" | tr '.' '\n' | sed -n "$(( (i - 1) % 5 + 1 ))p")
  "$yap" say "$line." | sed -n 's/^First sound after \([0-9]*\) ms\.$/\1/p' >> "$out"
done
sort -n "$out" | awk '{ a[NR] = $1 } END {
  if (NR == 0) { print "no measurements"; exit 1 }
  m = (NR % 2) ? a[(NR + 1) / 2] : (a[NR / 2] + a[NR / 2 + 1]) / 2
  printf "%d lines · median %d ms · fastest %d ms · slowest %d ms\n", NR, m, a[1], a[NR]
}'
rm -f "$out"

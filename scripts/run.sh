#!/usr/bin/env bash
# One experiment: pack an archive from a fit cache, verify every token
# against the original fonts, and render review pages.
# usage: scripts/run.sh NAME FITS "PACK KEYS" "JUDGE KEYS"
# Binaries come from $BIN (default out/bin), copied after building, so rebuilding while a
# run is going does not kill it.
set -euo pipefail
name=$1 fits=$2 pack_keys=$3 judge_keys=$4
d=out/runs/$name
mkdir -p "$d"
# shellcheck disable=SC2086
{ time ${BIN:-out/bin}/pack "$fits" "$d/archive.mpa" $pack_keys $judge_keys; } > "$d/pack.log" 2>&1
# shellcheck disable=SC2086
{ time ${BIN:-out/bin}/verify "$d/archive.mpa" $judge_keys; } > "$d/verify.log" 2>&1 || true
${BIN:-out/bin}/compare "$d/archive.mpa" "$d" 3 226 450 > /dev/null 2>&1 || true
echo "$name: $(rg -o '^[0-9]+ bytes \([0-9.]+ MB\)' "$d/pack.log" || echo 'pack failed') | $(rg -o '[0-9]+ tokens pass, [0-9]+ fail' "$d/verify.log" || echo 'verify failed')" | tee -a out/runs/summary.txt

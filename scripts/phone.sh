#!/usr/bin/env bash
# Whole pages at a phone's width, original and each archive as separate
# PNGs, to flip between on the phone itself.
# usage: scripts/phone.sh OUT_DIR WIDTH_PX "PAGE ..." NAME=ARCHIVE ...
# Pages are drawn at WIDTH_PX / 1200 of Hifz's 1,200 px row.
set -euo pipefail
out=$1 width=$2 pages=$3; shift 3
# compare reads a zoom only when it has a decimal point.
zoom=$(awk "BEGIN { printf \"%.4f\", $width / 1200 }")
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for pair in "$@"; do
  name=${pair%%=*} archive=${pair#*=}
  # shellcheck disable=SC2086
  ${BIN:-out/bin}/compare "$archive" "$tmp/$name" "$zoom" $pages > /dev/null
  for p in $pages; do
    # compare draws original | archive | difference side by side.
    ffmpeg -loglevel error -y -i "$tmp/$name/page-$p.png" -vf "crop=$width:ih:$width:0" "$out/p$p-$name.png"
    [ -f "$out/p$p-0-original.png" ] || ffmpeg -loglevel error -y -i "$tmp/$name/page-$p.png" -vf "crop=$width:ih:0:0" "$out/p$p-0-original.png"
  done
done
ls "$out"

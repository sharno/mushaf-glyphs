#!/usr/bin/env bash
# Builds an archive from your own copy of the QPC V2 page fonts at a named
# preset (src/cli.rs, PRESETS), then verifies every token against them.
# usage: [MUSHAF_BOOK=DIR] scripts/build.sh PRESET OUT.mpa
set -euo pipefail
cd "$(dirname "$0")/.."
preset=$1 out=$2
cargo build --release --bin encode --bin pack --bin verify
fits=out/fits-$preset.bin
mkdir -p out
# The fit cache is the slow step (10 to 20 minutes on 16 cores); it is
# made once per preset.
[[ -f $fits ]] || target/release/encode "$fits" "fit=$preset"
target/release/pack "$fits" "$out" levels=piece,piece,piece,piece size=inf "preset=$preset"
target/release/verify "$out" "preset=$preset"

#!/usr/bin/env bash
# Builds an archive from your own copy of the QPC V2 page fonts at a named
# preset (src/cli.rs, PRESETS), then verifies every token against them.
# usage: scripts/build.sh PRESET OUT.mpa
set -euo pipefail
cd "$(dirname "$0")/.."
preset=$1 out=$2
cargo build --release --bin encode --bin pack --bin verify
fits=out/fits-faithful.bin
mkdir -p out
# Every preset packs from the fits made at `faithful`. They are the slow
# step (about 10 minutes on 16 cores), so they are made once.
[[ -f $fits ]] || target/release/encode "$fits" preset=faithful
target/release/pack "$fits" "$out" levels=piece,piece,piece,piece size=inf "preset=$preset"
target/release/verify "$out" "preset=$preset"

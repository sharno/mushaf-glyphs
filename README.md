# mushaf-glyphs

One archive that replaces Hifz's 604 per-page QPC V2 fonts. Every token those fonts draw (77,433 words and 6,236 verse markers) is judged against its original outline, never against an earlier archive. Distances are in display pixels of Hifz's 1,200 px row (`Scale` in `src/source.rs`), at 4 subpixels per pixel.

## Non-negotiables

- **Random access:** any single page decodes without decoding the others. Per page is enough; single words need no index. `out/mushaf.mpa` (MPA1) broke this: one range-coded stream whose models adapt across all pages. MPA2 (`src/archive.rs`) codes each page alone, its models starting from shared trained priors, and costs no more: 23,551,608 vs 23,577,705 bytes without sharing. Shared data (shape library, coding tables) may be read once up front; nothing may refer to another page.

## Result

| | Bytes | vs fonts |
| --- | ---: | ---: |
| 604 WOFF2 page fonts | 97,748,500 | 1.00× |
| Archive, exact original points (lossless) | 93,684,007 | 1.04× |
| Archive, refitted outlines | 23,577,705 | 4.15× |
| Archive, refitted + shared shape library (`out/mushaf.mpa`) | 22,063,951 | 4.43× |
| **Letters shared, 1 px shift, joins within 0.25 px** (`preset=faithful`; the accepted target) | **15,934,699** | **6.1×** |
| Same, joins within 0.5 px (`preset=compact`) | 13,830,425 | 7.1× |
| 2 px shift, joins within 0.5 px (`preset=small`) | 8,429,989 | 11.6× |
| 2 px shift, no join check (accepted until 2026-12-19) | 7,462,476 | 13.1× |
| 6 px shift, 1 px placement, no join check (`out/runs/letter-t6g-n3.5-p1`) | 4,433,104 | 22.0× |

`verify` decodes each archive and judges all 83,669 tokens against the original fonts at its limits: all pass. The first three rows use strict limits; the rest the loose stroke limits, a shift limit and, where named, the join check (see below). Advances and page scales come back identical. The page JSON stays as it is (text, locations, row kinds); the archive holds each token's advance and outline, matched to the JSON by order.

## Building an archive

The code is MIT licensed ([LICENSE](LICENSE)). The QPC V2 page fonts belong to the King Fahd Glorious Quran Printing Complex, and archives built from them are derived from those fonts, so neither is published here; the images in `proof/` are renders of them for comparison. Build an archive from your own copy:

```sh
MUSHAF_BOOK=DIR scripts/build.sh faithful out/faithful.mpa
```

`DIR` (default `./book`) holds the book [Hifz](https://github.com/sharno/hifz) generates with `cargo run --locked -p xtask -- assets` into `build/generated/book`: `pages/N.json` (rows of tokens with their glyph codes) and `pages/N.woff2` (the page's QPC V2 font) for N = 1..604. `build.sh` refits every token (10–20 minutes on 16 cores), packs, and verifies every token against the fonts. Builds are deterministic.

| Preset | Shift: letters | Joins | Stroke check | Bytes | vs fonts |
| --- | --- | --- | --- | ---: | ---: |
| `faithful` (accepted) | 1 px | 0.25 px | max(15%, 0.5 px), 3 samples | 15,934,699 | 6.1× |
| `compact` | 1 px | 0.5 px | same | 13,830,425 | 7.1× |
| `small` | 2 px | 0.5 px | same | 8,429,989 | 11.6× |
| `smallest` | 2 px | 0.5 px | max(15%, 1 px), 6 samples | 7,640,300 | 12.8× |

On a phone at full width, `faithful` reads like the original. `compact` shows small teeth where letters join. `small` and `smallest` keep joins clean but long curves wobble visibly (median ripple 0.49 px against 0.23 px). The keys behind each preset are in `src/cli.rs` (`PRESETS`).

## The yardstick (`src/judge.rs`)

A token passes when all of these hold:

| Check | Limit |
| --- | --- |
| Outline shift, both ways, each dot or mark against its own counterpart | ≤ 1 px |
| Stroke width at every 1 px along the original's strokes | within max(10%, 0.25 px); 3 failing samples in a row fail |
| Straight candidate segment ≥ 3 px over an original bend | bend ≤ 0.3 px |
| Dots, marks and openings | same set, paired one to one |
| Letter joins (`join=PX`, off by default) | no crack; edge step across each cut within the limit beyond the original's |

`mark_shift=PX` gives dots, marks and small openings (contours under 12 px) their own shift limit. `verify` also reports wobble: how much rougher a letter body's edge is than the original's against a local parabola over 6 px. It is a measure only; it still reads rounded tips of larger marks as ripples.

Gaps and openings under 0.5 px are closed on both sides before counting parts, and slivers under 1 px² are ignored. Both are invisible at display size, and keeping them made the result depend on raster phase.

`cargo test --release` runs 21 synthetic judge cases with known answers and a range-coder round trip. `selftest` runs the judge over all words with known edits:

| Edit | Should | Passes |
| --- | --- | ---: |
| original vs itself | pass | 77,433 |
| move 0.5, 0.5 px | pass | 77,433 |
| move 0.9 px | pass | 77,414 |
| move 1.5 px, either axis | fail | 0 |

A few tokens have two marks whose gap sits exactly on a raster boundary, so a 0.01 px move flips the part count. Those keep their exact original points (below).

## Pipeline

1. **Refit** (`src/fit.rs`, `encode`). Each contour becomes TrueType quadratic chains: off-curve points with implied midpoint joins, so curves are tangent-continuous and cost one point each. Corners (≥ 35° over ±1.5 px) are explicit points. Tolerance per side is 10% of the local stroke width, clamped to 0.25–0.6 px. Each span takes the fewest points that fit (grow, then binary search), then drops points one at a time while it still fits. Points snap to a quarter-pixel grid, the outline is rebuilt exactly as a reader would, and the judge decides. Where it fails, tolerance halves within those spots only (up to 4 attempts), then the same on a 1/16 px grid, then the exact original points in font units. Result: 14,555,908 points, 19.7% of the original; 2 tokens keep their originals.
2. **Shared shapes** (`src/share.rs`, `pack`). Small pieces (an outer contour with its openings, ≤ 24 px) are grouped by their *original* outlines within 0.5 px, translation only, never scaled. Each group stores one tighter fit (half tolerance) of its leader; members place it by id and offset. Every token that uses a shape is judged; uses near a failure spot are dropped, and a shape is kept only if its uses save more points than it costs. Result: 8,829 shapes used 120,303 times.
3. **Coding** (`src/rc.rs`, `src/archive.rs`). One adaptive binary range coder (LZMA design, two-rate probabilities). Each point is predicted as the previous point plus half the previous step; residuals are Exp-Golomb with contexts by axis, point kinds and previous step size. One generic code path serves encoder and decoder. `pack` reads the archive back and checks it is identical.

## Research

[RESEARCH.md](RESEARCH.md) has how this came about, every trial with its numbers, what did not work and why, and open ideas.

## Reproduce

```sh
cargo test --release
cargo run --release --bin selftest                 # judge over all words
cargo run --release --bin encode -- out/fits.bin   # refit every token, ~12 min
cargo run --release --bin pack -- out/fits.bin out/mushaf.mpa             # ~9 min, 3.6 GB
cargo run --release --bin pack -- out/fits.bin out/plain.mpa share=false  # no library
cargo run --release --bin verify -- out/mushaf.mpa                       # judge the decoded archive
cargo run --release --bin sheet -- out/mushaf.mpa proof/archive          # 40 review words
cargo run --release --bin sheet -- out/mushaf.mpa proof/archive 3:5:3    # one word at 10×
cargo run --release --bin encode -- /tmp/o.bin original                  # lossless baseline
cargo run --release --bin astra -- PATH/mushaf-ornaments.qpc  # judge a QGR3 archive
cargo run --release --bin refit -- 40 limits=loose share=0.15 min=0.4 max=0.9      # outline refit, loose limits
cargo run --release --bin strokes -- 80 radius=0.2                                  # stroke model trial
cargo run --release --bin strokes -- sheet proof/strokes.png 3:5:3 1:1:1 1:5:4 3:1:4
```

Diagnostics: `refit STRIDE [key=value]` tries fitter settings on every STRIDE-th page; `spans`, `texts`, `census`, `cluster`, `joints`, `inspect` measure the data.

The review words (`proof/archive/review.txt`) are picked by fixed rules: most frequent texts, most marks, longest kashida, most glyphs, thinnest strokes, smallest dots and four evenly spaced words. Each sheet row shows original, decoded, difference (red original only, blue decoded only) and stored points.

A reader calls `archive::unpack` and `Archive::outline`.

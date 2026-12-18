# mushaf-parts

One archive that replaces Hifz's 604 per-page QPC V2 fonts. Every token those fonts draw (77,433 words and 6,236 verse markers) is judged against its original outline, never against an earlier archive. Distances are in display pixels of Hifz's 1,200 px row (`src/page.rs` scale), at 4 subpixels per pixel.

## Non-negotiables

- **Random access:** any single page decodes without decoding the others. Per page is enough; single words need no index. `out/mushaf.mpa` (MPA1) broke this: one range-coded stream whose models adapt across all pages. MPA2 (`src/archive.rs`) codes each page alone, its models starting from shared trained priors, and costs no more: 23,551,608 vs 23,577,705 bytes without sharing. Shared data (shape library, coding tables) may be read once up front; nothing may refer to another page.

## Result

| | Bytes | vs fonts |
| --- | ---: | ---: |
| 604 WOFF2 page fonts | 97,748,500 | 1.00× |
| Archive, exact original points (lossless) | 93,684,007 | 1.04× |
| Archive, refitted outlines | 23,577,705 | 4.15× |
| **Archive, refitted + shared shape library** (`out/mushaf.mpa`) | **22,063,951** | **4.43×** |

`verify` decodes the archive and judges all 83,669 tokens against the original fonts: all pass. Advances and page scales come back identical. The page JSON stays as it is (text, locations, row kinds); the archive holds each token's advance and outline, matched to the JSON by order.

## The yardstick (`src/judge.rs`)

A token passes when all of these hold:

| Check | Limit |
| --- | --- |
| Outline shift, both ways, each dot or mark against its own counterpart | ≤ 1 px |
| Stroke width at every 1 px along the original's strokes | within max(10%, 0.25 px); 3 failing samples in a row fail |
| Straight candidate segment ≥ 3 px over an original bend | bend ≤ 0.3 px |
| Dots, marks and openings | same set, paired one to one |

Gaps and openings under 0.5 px are closed on both sides before counting parts, and slivers under 1 px² are ignored. Both are invisible at display size, and keeping them made the result depend on raster phase.

`cargo test --release` runs 15 synthetic judge cases with known answers and a range-coder round trip. `selftest` runs the judge over all words with known edits:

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

## What was tried and measured

| Lever | Measured | Kept |
| --- | --- | --- |
| Point pruning in the fitter | points 22.2% → 20.7% on every 300th page | yes |
| Half-pixel grid | +40% points, −2.7 bits each: ≈ 25.5 MB vs 22.8 MB | no |
| 1/8 px grid | −5% points, +2.1 bits each: ≈ 26.8 MB vs 24.3 MB | no |
| Predictors: none, ½, ¾, full step, constant turn | 24.20 / 23.69 / 23.71 / 23.90 / 23.83 MB | ½ step |
| y residual context on x residual | 23.69 → 23.71 MB | no |
| Two-rate probabilities | 23.69 → 23.61 MB | yes |
| Shape library, groups on fits (0.5 px) | 23.6 → 22.2 MB | replaced |
| Shape library, groups on originals (0.5 / 0.25 px) | 22.06 / 22.24 MB | 0.5 px |
| Cubic B-spline runs where they save points | −3.9% points, +0.8 bits each: ≈ 24.7 vs 24.3 MB | no |
| Coding a word against an earlier occurrence of its text | only 48 of 47,434 same-structure repeats have every contour within 1 px | not built |

Why it stops near 22 MB: the refitted points carry about 12 bits each and do not predict well from their neighbours. Occurrences of the same word are hand-tuned per page (page scales agree within ±0.5%, yet contours of the same word differ by 1.3 px at the median), so there is little to share beyond dots and marks. The library's gain is small because the refit already made dots cheap (3–6 points).

## Looser stroke limits and the stroke model (2026-12-18)

`LOOSE` in `src/judge.rs` lets stroke width change by max(15%, 0.5 px) instead of max(10%, 0.25 px); edges, curvature and topology stay strict. Sizes below are order-0 estimates for the whole book from a sample (the real coder does about 10% better on outlines).

| Model, every 40th or 80th page | Passing words | Estimate |
| --- | ---: | ---: |
| Outline refit, strict limits (40th) | all | 24.32 MB |
| Outline refit, loose limits, `share=0.15 min=0.4 max=0.9` (40th) | all | 21.07 MB |
| Stroke model, radius 0.1 px (40th) | 98.6% | 35.65 MB |
| Stroke model, radius 0.2 px (80th) | 96.8% | 27.09 MB |
| Stroke model, radius 0.25 px, centre 0.4, spur 0.6 (80th) | 81.8% | 24.10 MB |
| Cheaper of the two per word (80th) | — | 20.82 MB (strokes win 61 of 900 words) |

The stroke model (`src/stroke.rs`, `strokes`) draws each ink part as centre lines with a radius: one quadratic chain in (x, y, radius) per stroke, rebuilt as the union of discs along it. Centre lines come from the medial axis of a constrained Delaunay triangulation of the outline (each ink triangle's circumcircle), with short spurs pruned. [proof/strokes.png](proof/strokes.png) shows original, difference and knots. It looks right, but it is not smaller: positions alone cost 1.73M bits on the 80th-page sample, about what the whole outline refit costs (1.96M), and radii add 0.70M. Every stroke stores both ends, words average 28 strokes, and pen-cut ends and corners each become a short branch where an outline needs one corner point (9,217 of 24,993 strokes are under 4 px). The radius also needs knots where the centre is straight.

## Shared shapes at an adjustable shift limit (2026-12-18)

All runs are MPA2 archives with random access per page. `verify` judges every token against the original fonts with `LOOSE` stroke limits and the shift limit `shift=T` (all other checks unchanged). Fits: the loose refit (`limits=loose share=0.15 min=0.4 max=0.9`, 12,161,753 points), or the same refit of words cut into letters at their joins (`cut=on`, 12,807,213 points). Runs: `scripts/run.sh`; log in `out/runs/summary.txt`.

| Run | Levels | T | Bytes | Verify |
| --- | --- | ---: | ---: | --- |
| base-loose-t1 | pieces ≤ 24 px ×2 | 1 px | 16,890,513 | all pass |
| small-t2 | pieces ≤ 24 px ×2 | 2 px | 16,020,595 | all pass |
| word-t2 | word masters, then pieces ≤ 24 px ×2 | 2 px | 14,669,173 | all pass |
| piece-t2 | pieces of any size ×4 | 2 px | 11,764,214 | all pass |
| piece-t2b | same, each use judged alone first; anchored right-to-left places | 2 px | 9,277,843 | all pass |
| letter-t2 | as piece-t2b, on fits of words cut into letters | 2 px | 7,641,388 | all pass |
| combo-t2 | word masters, then letters as letter-t2 | 2 px | 7,685,255 | all pass |
| letter-t4 | as letter-t2 | 4 px | 6,185,998 | all pass |
| combo-t4 | as combo-t2 | 4 px | 6,481,032 | all pass |
| letter-t6 | as letter-t2 (groups within 5.5 px) | 6 px | 6,695,925 | 1 fails (pack bug, fixed) |
| letter-t6-n3.5 | as letter-t2, groups within 3.5 px | 6 px | 5,763,447 | all pass |

Findings:

- **Word masters (idea 1) are weak.** Drawing a repeat with its first occurrence's original shape: of 6,000 repeat pairs, 0% stay within 2 px, 3% within 4 px, 17% within 6 px (10% also pass stroke and curve checks). Occurrences are hand-tuned per page. Masters saved ≈ 0.87M points in word-t2.
- **Pieces of any size (idea 2) win.** piece-t2: 11,856 shapes used 482,288 times; 5.49M points stay own. Point positions are 8.0 MB of the 11.76 MB; use places 1.13 MB (≈ 19 bits per use), use ids 0.53 MB.
- **Judging each use alone first** (piece-t2b): one bad use no longer drops the good uses near it. Uses 482k → 575k, own points 5.49M → 3.93M, 11.76 → 9.28 MB. Use places barely moved with anchors (≈ 16 bits per use).
- **Letters (idea 2, cut)** add another 17%: 25,285 shapes used 799,267 times; own points 2.19M. Now use ids (1.00 MB) and places (1.50 MB) are a third of the archive. Ids already cost their order-0 entropy (`stats`); y from the anchor is ≈ 7.8 bits per use, because a letter sits at different heights in different ligatures. Predicting y from the previous use, or x from touching letter ends, measured worse.
- **Combination (idea 3)** loses to letters alone: +0.6% at 2 px, +4.8% at 4 px. Word masters claim words (6,422 at 2 px) whose letters share more cheaply, and the higher the limit, the more they claim.
- **Grouping must not follow the limit up.** Groups admit members within T − 0.5 px. At T = 6 that is too coarse: half the proposals fail stroke width or topology, and letter-t6 is larger than letter-t4.
- A pack bug let one failing token through at T = 6: when no use lay near the failure spots, none was dropped, and settling took that as done. A failing token now always loses a use.
- Grouping is coarse: a group admits members within T − 0.5 px, and the token judge then drops most proposals in the first round, mostly on stroke width. Extra passes recover them.

## The earlier 11.72 MB Ornaments archive under this yardstick

`astra ARCHIVE` decodes a QGR3 archive with `reader/` and judges every word against the original fonts. Ornaments (`mushaf-ornaments.qpc`, 11,719,465 bytes, not in this repo) has identical word bounds and every edge within 0.55 px, but 77,211 of 77,433 words fail:

| Check | Words failing |
| --- | ---: |
| Stroke width | 74,732 |
| Curve turned straight | 75,918 |
| Parts or holes changed | 153 |
| Edge shift over 1 px | 0 |

Its masters stretch through interior anchors, and its checks cover edges, boxes and area only, not stroke width or curvature. [proof/astra-vs-mine.png](proof/astra-vs-mine.png) shows two words: original, Ornaments difference, this archive's difference.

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

Not yet done: a reader in Hifz itself. `archive::unpack` and `Archive::outline` are the decoder it would call.

# Research

How this project got to its current design, what was measured on the way, what did not work and why, and ideas nobody has tried yet. Every number below comes from judging against the original QPC V2 fonts with the yardstick in [README.md](README.md), unless it says "estimate".

## Where it started

[OpenMono](https://github.com/anomalyco/openmono) builds a whole monospace family from a few parameters on top of Iosevka. The question was whether the 604 per-page QPC V2 fonts Hifz ships (97.7 MB) could likewise become one small shared asset.

They cannot be parametrised the same way. Each page font is hand-tuned: occurrences of the same word on different pages differ by 1.3 px at the median, while page scales agree within ±0.5%. Of 789,671 contours, 789,505 are distinct. So the design became: refit every outline with fewer points within a visual tolerance, then share shapes that are close enough, never scaled.

An earlier attempt reached 11.72 MB by stretching word masters through interior anchors. Its checks covered edges, boxes and area only. Under this project's yardstick, 77,211 of 77,433 of its words fail on stroke width or curves turned straight (last section). That is why the yardstick came first here, and why it never compares against an earlier archive.

For scale, [quran-engine](https://github.com/quran-ws/quran-engine) stores KFGQPC v4 SVG artwork losslessly: it states 37.2 MB for its pages compressed one by one and 26 MB as a single brotli bundle, which has no random access. (Stated by that project, not measured here.)

## What held up

- **One yardstick, fixed before any trial**, with synthetic cases of known answers and a self-test over all words (README). Trials that changed the judge are reported against both the old and the new judge.
- **Quarter-pixel refit with implied-midpoint quadratics**: 19.7% of the original points (14.56M), every token passing strict limits.
- **Per-page coding from shared trained priors** (MPA2) gives random access at no cost: 23,551,608 vs 23,577,705 bytes for one stream.
- **Cutting words into letters at their joins and sharing letters across the whole book**, judged in their words: the largest single gain (16.0 MB → 7.5 MB at 2 px).
- **Judging each shared use alone before settling, then adding uses greedily** by saving.
- **Groups centred on their most central member** and split around as many centres as needed (−0.75%).
- **A join check at the cuts.** Per-piece shift limits let two neighbours move in opposite directions; the join check bounds the step between them.
- **Judging at the size readers see.** A phone shows a 1,200 px row at about full size; desktop thumbnails hid 1–2 px flaws that a phone showed.

## What did not work

Each line has its measurement in the trial log below.

| Idea | Why it failed |
| --- | --- |
| Half-pixel or 1/8 px point grid | more points or more bits per point; quarter pixel wins |
| Cubic B-spline runs | fewer points but more bits each; net larger |
| Predictors beyond half the previous step, extra residual contexts | ≤ 0.1% either way |
| Stroke model (medial-axis centre lines plus radius) | looks right, but ≈ 27 MB vs 21 MB: pen-cut ends and corners become extra branches |
| Word masters (draw a repeat as an earlier occurrence) | only 17% of repeats stay within 6 px; occurrences are hand-tuned |
| Word masters before letters | loses to letters alone at every shift limit |
| Grouping wider than T − 0.5 px, or wider gathering | coarser groups fail stroke width and topology more |
| Judging a piece alone before proposing it | cut seams show alone and hide in the word; rejects good uses |
| A separate, larger shift limit for dots and marks | larger archive: marks are already cheap and coarser mark groups fail more |
| Shift above 2 px | 4 px notches joins; 6 px wobbles baselines |
| Order-0 estimates from samples | overstate the real coder by about 10%; use them only to rank |

## Open ideas

None of these are measured.

1. **Shared shapes with corrections.** A use is all or nothing today. Most rejected uses fail stroke width, a straightened curve or topology in a few spots, not the shift limit. Store the shape id plus residuals for the points that differ, coded against the shape.
2. **Limit what the eye sees, not absolute position.** A letter moved 1–2 px as a whole is invisible if its joins and curves hold. With the join check in place and wobble made into a limit (item 3), the body shift limit could rise while relative distortion stays bounded.
3. **Wobble as a limit.** `verify` measures how much rougher a body's edge is than the original's, but it still reads rounded tips of larger marks as ripples. Ignore tips, then enforce it.
4. **Context for use ids.** Ids cost their order-0 entropy (1.00 MB of 7.6 MB at 2 px). The decoder knows each token's text from the page JSON, and the previous use; condition on them.
5. **A y prior per shape.** A use's y from its anchor costs about 7.8 bits, because a letter sits at different heights in different ligatures. Predicting from the previous use or the touching letter end measured worse; a per-shape distribution of offsets is untried.
6. **Kashida-aware masters.** Stretch only the elongation of a word master and translate the rest, so nothing scales. Whether elongation explains most of the 1.3 px spread between repeats is unchecked.
7. **A stroke-width check that stays inside its own stroke.** Some stroke failures report 2.7–3.7 px changes where nothing visibly moved: the width ray likely crosses into a nearby mark. Fixing it may admit many rejected uses (relaxing the check measured 7.46 → 6.64 MB at 2 px, and looked the same).
8. **Decode speed and a reader in Hifz.** Neither is measured or built. `archive::unpack` and `Archive::outline` are the decoder a reader would call.

## Trial log

### Refit and coding (2026-12-17)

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

### Looser stroke limits and the stroke model (2026-12-18)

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

### Shared shapes at an adjustable shift limit (2026-12-18)

All runs are MPA2 or MPA3 archives with random access per page. `verify` judges every token against the original fonts with `LOOSE` stroke limits and the shift limit `shift=T` (all other checks unchanged). Fits: the loose refit (`limits=loose share=0.15 min=0.4 max=0.9`, 12,161,753 points), or the same refit of words cut into letters at their joins (`cut=on`, 12,807,213 points). Runs: `scripts/run.sh`; log in `out/runs/summary.txt`.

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
| letter-t2g | as letter-t2, greedy settling | 2 px | 7,518,382 | all pass |
| letter-t6g-n3.5 | as letter-t6-n3.5, greedy settling | 6 px | 4,790,134 | all pass |
| letter-t3g | as letter-t2g | 3 px | 5,627,502 | all pass |
| letter-t1g | as letter-t2g | 1 px | 13,723,332 | all pass |
| letter-t4g | as letter-t2g | 4 px | 5,377,634 | all pass |
| combo-t6g-n3.5 | word masters, then letters as letter-t6g-n3.5 | 6 px | 5,158,150 | all pass |
| letter-t6g-n3.5-p0.5 | as letter-t6g-n3.5, shapes placed on a 0.5 px grid (MPA3) | 6 px | 4,664,094 | all pass |
| letter-t6g-n3.5-p1 | as letter-t6g-n3.5, shapes placed on a 1 px grid (MPA3) | 6 px | 4,433,104 | all pass |

Letters with greedy settling, by shift limit (groups within min(T − 0.5, 3.5) px):

| Shift limit | 1 px | 2 px | 3 px | 4 px | 6 px | 6 px, 1 px placement |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Bytes | 13,723,332 | 7,518,382 | 5,627,502 | 5,377,634 | 4,790,134 | 4,433,104 |
| vs fonts | 7.1× | 13.0× | 17.4× | 18.2× | 20.4× | 22.0× |

Findings:

- **Word masters (idea 1) are weak.** Drawing a repeat with its first occurrence's original shape: of 6,000 repeat pairs, 0% stay within 2 px, 3% within 4 px, 17% within 6 px (10% also pass stroke and curve checks). Occurrences are hand-tuned per page. Masters saved ≈ 0.87M points in word-t2.
- **Pieces of any size (idea 2) win.** piece-t2: 11,856 shapes used 482,288 times; 5.49M points stay own. Point positions are 8.0 MB of the 11.76 MB; use places 1.13 MB (≈ 19 bits per use), use ids 0.53 MB.
- **Judging each use alone first** (piece-t2b): one bad use no longer drops the good uses near it. Uses 482k → 575k, own points 5.49M → 3.93M, 11.76 → 9.28 MB. Use places barely moved with anchors (≈ 16 bits per use).
- **Letters (idea 2, cut)** add another 17%: 25,285 shapes used 799,267 times; own points 2.19M. Now use ids (1.00 MB) and places (1.50 MB) are a third of the archive. Ids already cost their order-0 entropy (`stats`); y from the anchor is ≈ 7.8 bits per use, because a letter sits at different heights in different ligatures. Predicting y from the previous use, or x from touching letter ends, measured worse.
- **Combination (idea 3)** loses to letters alone: +0.6% at 2 px, +4.8% at 4 px, +7.7% at 6 px (greedy). Word masters claim words (6,422 at 2 px) whose letters share more cheaply, and the higher the limit, the more they claim.
- **Grouping must not follow the limit up.** Groups admit members within T − 0.5 px. At T = 6 that is too coarse: half the proposals fail stroke width or topology, and letter-t6 is larger than letter-t4.
- A pack bug let one failing token through at T = 6: when no use lay near the failure spots, none was dropped, and settling took that as done. A failing token now always loses a use.
- **Greedy settling** (`-g` runs): when each use passes alone but not all together, add them one at a time, largest saving first, keeping each that still passes. Replaces dropping uses near failure spots. −1.6% at 2 px, −17% at 6 px.
- **Where reading changes:** [proof/shift/page-450.png](proof/shift/page-450.png) (also `page-3.png`, `page-226.png`) stacks the top three rows of a page: original, then 2 px (letter-t2g), 4 px (letter-t4), 6 px (letter-t6g-n3.5). At 2 px they look the same at display size. At 6 px baselines wobble and dots and marks drift visibly, though every word still reads. Zoomed 2× ([proof/shift/joins-226.png](proof/shift/joins-226.png): original, 2 px, 4 px), 4 px shows small notches where neighbouring letters meet at slightly different heights. The judge misses them: a notch is shorter than the 3-sample stroke run. A join check (neighbouring pieces keep their original relative offset within a fraction of a pixel) would stop them.
- **Placement grid** (`place=PX`, MPA3): anchors and use places on a coarser grid cost fewer bits per use and move each use up to half a step more. At 6 px: 0.5 px grid −2.7%, 1 px grid −7.5% (use places 1.55 → 1.13 MB). Zoomed 2× ([proof/shift/place-450.png](proof/shift/place-450.png): original, 6 px on 0.25 px, 6 px on 1 px), the coarser grid looks no worse than the 6 px limit already does.

### Better grouping at 2 px (2026-12-19)

`pack audit=ARCHIVE` lists where a finished archive's own points sit. In letter-t2g, 2.14M own points: 0.73M in pieces the first pass proposed and then lost, 1.41M in pieces it never grouped. With groups gathered within 2.5 px, 1.54M (72%) have a similar piece. That suggested ≈ 15% from better grouping. It did not hold:

| Run | Change from letter-t2g | Bytes | Verify |
| --- | --- | ---: | --- |
| centre-t2 | each group stores its most central member (most members within 1.5 px, then smallest worst distance) | 7,469,310 | all pass |
| check-t2 | centre-t2, and each member's piece judged alone before proposing | 7,600,640 | all pass |
| centre-t2-g2.5 | groups gathered within 2.5 px, one centre each, members within 1.5 px of it | 8,395,017 | all pass |
| centres-t2-g2.5 | gathered within 2.5 px, split around as many centres as needed | 7,615,024 | all pass |
| **centres-t2** | **groups within 1.5 px, split around as many centres as needed (kept)** | **7,462,476** | **all pass** |

- Centring and splitting save 0.75% (centres-t2, now the default). Wider gathering (`gather`, removed) lost every time.
- Centring alone saves 0.65%. Most rejected uses fail stroke width, straightened curves or topology in the word, not the shift limit. A more central shape only helps shift.
- Judging a piece alone is stricter than judging it in its word: the cut seams are visible alone and hidden in the word. It rejected good uses.
- Wider gathering shares more small pieces and fewer large ones: own points rose from 2.11M to 2.31M.

### Are the stroke and curve checks stricter than the eye? (2026-12-19)

`pack rejects=DIR` judges every first-pass use alone in its word and draws uses that fail one check only. At 2 px, 111,470 uses fail on stroke width alone and 13,234 on a straightened curve alone. In the sampled sheets ([proof/rejects](proof/rejects)) the original and the candidate look the same at display size and at 3×. Some stroke failures report 2.7–3.7 px width changes where nothing visible moved: the width ray likely crosses into a nearby mark.

Experiments, not the accepted settings (accepted at the time: `LOOSE`, `shift=2`):

| Run | Judge change | Bytes | Verify (at its limits) |
| --- | --- | ---: | --- |
| centres-t2 (accepted then) | — | 7,462,476 | all pass |
| relax-stroke-t2 | stroke fails after 6 samples (was 3) over max(15%, 1 px) (was 0.5 px) | 6,644,471 | all pass |
| relax-both-t2 | and a straight segment may cover a 0.6 px bend (was 0.3 px) | 6,556,547 | all pass |

Against the accepted checks, 60,165 relax-stroke-t2 tokens fail, all on stroke. [proof/relax-stroke/zoom-450.png](proof/relax-stroke/zoom-450.png) shows a row at 2×: original, accepted, relax-stroke-t2. [proof/relax-stroke/page-450.png](proof/relax-stroke/page-450.png) is the same at display size; `words-*.png` show 30 of the 60,165 tokens at 10×.

### Joins and wobble on a phone (2026-12-19)

On a phone at full width (1080 px, held close), the 2 px archive showed uneven joins where letters were cut apart, and wobbly long curves. The shift limit holds each piece alone, so two neighbouring letters could each move 2 px in opposite directions. Proof images shrunk to fit a desktop window had hidden this.

**The join check** reads every connection `cut::letters` cuts, along eight columns within 0.44 px of the cut. A column with no candidate ink where the original has ink is a crack (a hairline gap too thin for the topology check). Otherwise, the top and bottom edges just before and after the cut are matched to the candidate's nearest edge of the same kind within 3 px. The step between them may differ from the original's by `join` px. Edges that are not flatter than 45° for 1.5 px either side are not read: where a connection meets a stem, a sideways move the shift check allows reads as a large vertical step. Columns count each edge on the half-open range `[min x, max x)`, so a column through a fit's grid point counts every crossing once.

Joins and wobble on letter bodies, by archive (all pass their own limits):

| Archive | Bytes | Cracks | Join step p50 / p99 | Wobble p50 / p90 |
| --- | ---: | ---: | --- | --- |
| own fits only (`levels=none`) | 21,763,399 | 0 | 0.21 / 0.60 px | 0.17 / 0.42 px |
| letter-t2g (early 2 px) | 7,518,382 | 5,678 | 0.81 / 1.92 px | 0.61 / 1.21 px |
| centres-t2 (2 px) | 7,462,476 | 4,889 | 0.77 / 1.86 px | 0.59 / 1.12 px |
| join-t2 (2 px, join 0.5) | 8,429,989 | 0 | 0.36 / 0.50 px | 0.49 / 1.07 px |
| join-t2-relax (as join-t2, stroke check loosened) | 7,640,300 | 0 | 0.37 / 0.50 px | 0.54 / 1.09 px |
| join-t1 (1 px, join 0.5) | 13,830,425 | 0 | 0.32 / 0.50 px | 0.25 / 0.74 px |
| **join0.25-t1 (1 px, join 0.25, accepted)** | **15,934,699** | **0** | **0.20 / 0.25 px** | **0.23 / 0.71 px** |
| marks2-t1-j0.25 (as join0.25-t1, marks 2 px) | 16,385,171 | 0 | 0.19 / 0.25 px | 0.24 / 0.72 px |

- Own fits are refitted under the same join limit before packing (`encode ... join=PX`): at 0.25 px, 13.54M points (+5.7%), 59 tokens keep their uncut originals.
- Wobble on letter bodies doubles from 1 px to 2 px whatever the join limit: the shift limit drives it.
- Letting marks move 2 px made the archive larger: marks are already cheap (refit points 13.53M vs 13.54M), and grouping them within 1.5 px made coarser groups that failed more (505k uses vs 542k).
- At 9× ([proof/join/joins-226.png](proof/join/joins-226.png) is 4×: original, 2 px, 2 px with join 0.5), join 0.5 still left visible teeth on the baseline; join 0.25 removed them.
- Worst tokens of the accepted archive ([proof/worst-t1-j0.25](proof/worst-t1-j0.25)): `joins.png` (steps at the 0.25 px limit), `wobble.png` and `bodies.png` (largest ripple). The rings land on marks and pen-cut tips; long curves and joins read like the original.

`scripts/phone.sh OUT WIDTH "PAGES" NAME=ARCHIVE ...` renders whole pages at a device's width to compare on the device itself. `inspect PAGE ROW SLOT ARCHIVE PNG` draws one token with failing joins and ripples ringed.

### The earlier 11.72 MB Ornaments archive under this yardstick

`astra ARCHIVE` decodes a QGR3 archive with `reader/` and judges every word against the original fonts. Ornaments (`mushaf-ornaments.qpc`, 11,719,465 bytes, not in this repo) has identical word bounds and every edge within 0.55 px, but 77,211 of 77,433 words fail:

| Check | Words failing |
| --- | ---: |
| Stroke width | 74,732 |
| Curve turned straight | 75,918 |
| Parts or holes changed | 153 |
| Edge shift over 1 px | 0 |

Its masters stretch through interior anchors, and its checks cover edges, boxes and area only, not stroke width or curvature. [proof/astra-vs-mine.png](proof/astra-vs-mine.png) shows two words: original, Ornaments difference, this archive's difference.

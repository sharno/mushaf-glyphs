# Agent guide

One compact archive that replaces Hifz's 604 per-page QPC V2 WOFF2 fonts (97,748,500 bytes). Goal: as small as possible while every word stays visually faithful. Source fonts and page JSON: `$MUSHAF_BOOK`, else `./book` (`Book::default_root`). Results and commands: `README.md`; trials, dead ends and open ideas: `RESEARCH.md`.

## Never compromise

- **Random access per page.** Any page decodes without decoding the others. Shared data read once up front (shape library, static coding tables, page offset index) is fine. Coder state carried across pages, or a page referring to another page, is not. Per-word access is not needed.
- **Measure against the original fonts only.** Never against an earlier archive or intermediate output.
- **No scaling** to make shapes reusable: it changes stroke thickness.
- **Openings (counters) move with their letter** under any transform.
- **Curves never become straight lines.**
- **Dots, marks and openings stay intact:** same set, paired one to one.
- **Stroke width is kept.** Minute differences are acceptable when the word looks identical.

## Yardstick

`src/judge.rs` judges each token in Hifz display pixels (1,200 px row, 4× supersampling).

| Check | `LIMITS` (strict) | `LOOSE` |
| --- | --- | --- |
| Outline shift, both ways | ≤ 1 px | ≤ 1 px |
| Stroke width, 3 failing samples in a row fail | max(10%, 0.25 px) | max(15%, 0.5 px) |
| Straight segment ≥ 3 px over an original bend | bend ≤ 0.3 px | bend ≤ 0.3 px |
| Dots, marks, openings | same set | same set |
| Letter joins: no crack, edge step within `join` px (off unless set) | — | — |

`LOOSE` follows the user's "minute stroke-width differences are fine".

**Accepted target (user, 2026-12-19):** `preset=faithful`: `LOOSE`, `shift=1`, `join=0.25`, own fits refitted at the same keys (15,934,699 bytes). On a phone at full width the 2 px archive showed cracked and stepped joins and wobbly long curves; the earlier 2 px acceptance (2026-12-18) was judged on shrunk desktop images. What the user reads: letter bodies' long curves, elongations and the joins between letters. Dots, hamzas and small marks may ripple or drift. Loosening any limit on letter bodies or joins needs the user's approval.

## Judge on the device

- Judge visual results at the size readers see them: a phone shows a 1,200 px row at about full size. Images shrunk to fit a desktop window hide 1–2 px flaws.
- Show the worst-scoring tokens in the conversation (`inspect PAGE ROW SLOT ARCHIVE PNG`),, letter bodies first.

## How to report

- A size counts only when it comes from a packed archive that meets every rule above and `verify` passes on all 83,669 tokens. Label estimates (sampled pages, entropy) as estimates.
- Report every trial in RESEARCH.md's trial log, failures included; move a dead end or open idea to its lists there.
- Show visual proof of the worst cases, not only averages.
- Results must be deterministic: two runs give identical bytes.

## Running experiments

- Settings are `key=value` (`src/cli.rs`): judge limits (`limits=strict|loose`, `shift=PX` up to 7, `mark_shift`, `join`, `wobble`, `stroke`, `stroke_abs`, `run`, `bend`), fitter parameters, `cut=on` (letter cutting, `src/cut.rs`), and `preset=NAME` / `fit=NAME` (`PRESETS`). `shift` is the reading-error knob: how far any letter-body edge may move, in display px.
- A join limit needs own fits refitted under it (`encode ... join=PX`); fits made without it fail at seams.
- `verify` prints join-step and wobble quantiles and the worst tokens. Wobble still reads rounded tips of larger marks as ripples, so it is a measure, not a limit.
- `scripts/run.sh NAME FITS "PACK KEYS" "JUDGE KEYS"` packs, verifies and renders review pages into `out/runs/NAME`, and appends one line to `out/runs/summary.txt`. `BIN=out/binN` picks the binaries.
- `pack` keys: `levels`, `size`, `near` (grouping distance; default T − 0.5 px, but keep it at or below 3.5 px: coarser groups fail stroke and topology and the archive grows), `place` (placement grid, px).
- A full pack takes 25–45 min on 16 cores. Runs over 2 hours go through `nohup`, since background shell tasks stop at 2 hours.
- Long runs use binaries copied to a fresh `out/binN`. On macOS, rebuilding or overwriting a binary that is running kills it.
- `stats ARCHIVE` estimates what use ids and places could cost under other predictions.
- `compare ARCHIVE OUT_DIR PAGE ...` renders whole pages: original | archive | difference. Use it to judge where reading starts to suffer.

## Code

- Rust. One-off scripts in Go (`go run`).
- `cargo test --release` (judge cases and range-coder round trip) and `cargo clippy --release` before committing.

//! Builds the archive from the fit cache and the book's layout: shares
//! shapes through the library where every affected token still passes the
//! judge, then reads the archive back and checks it is identical.
//!
//! usage: pack FITS OUT [levels=word,piece|piece|word|none] [size=PX|inf] [near=PX] [place=PX] [audit=ARCHIVE] [judge and fitter keys]
//! `size` is the largest piece shared (longer side). `place` is the grid
//! shapes are placed on, a multiple of 0.25 px (the default).
//! Levels run in order; a token takes uses from the first level that keeps
//! any. `near` defaults to the shift limit less 0.5 px.

use anyhow::{Context, Result, ensure};
use mushaf_parts::archive::{self, Archive, BASE, Entry, Page, Shape, Step, Token, Use};
use mushaf_parts::cache::{self, Fitted, Source as Made};
use mushaf_parts::cut::letters;
use mushaf_parts::cli;
use mushaf_parts::fit::refit;
use mushaf_parts::grid::{Grid, StoredContour};
use mushaf_parts::judge::{Failure, Limits, Reference};
use mushaf_parts::outline::Outline;
use mushaf_parts::share::{self, Input, Level, Settings};
use mushaf_parts::source::{self, Scale, Token as Source};
use rayon::prelude::*;
use std::collections::HashMap;
use std::time::Instant;

/// Tolerance scale for library shapes: stored once, so they can afford the
/// points that leave the reusing pieces more of the judge's budget.
const TIGHT: f32 = 0.5;
/// Rounds of judging and dropping before every remaining use is settled.
const ROUNDS: usize = 4;
/// What placing a library shape costs, in stored points: an id and a move.
const USE_POINTS: usize = 2;

/// Per token: the own contours each use replaces, and the use.
type Uses = Vec<(Vec<usize>, Use)>;

/// The token with some of its own contours replaced by library uses; only
/// coarse tokens have uses.
fn with_uses(t: &Token, uses: &Uses) -> Token {
    let shape = match &t.shape {
        Shape::Coarse { own, .. } => {
            let replaced: Vec<usize> = uses.iter().flat_map(|u| u.0.iter().copied()).collect();
            let mut own: Vec<StoredContour> = own.iter().enumerate().filter(|(i, _)| !replaced.contains(i)).map(|(_, c)| c.clone()).collect();
            own.sort_by_key(|c| c.first().map(|s| (std::cmp::Reverse(s.at.x), s.at.y)));
            // Right to left, as the archive codes them.
            let mut placed: Vec<Use> = uses.iter().map(|u| u.1).collect();
            placed.sort_by_key(|u| (std::cmp::Reverse(u.at.x), u.at.y, u.id));
            Shape::Coarse { own, uses: placed }
        }
        other => other.clone(),
    };
    Token { advance: t.advance, shape }
}

fn outline(lib: &Archive, r: &Reference, t: &Token, us: &Uses) -> Outline {
    lib.outline(&with_uses(t, us), Scale(r.frame().scale))
}

/// A token to judge: its stored form and how to build its yardstick. The
/// yardsticks are built on demand: all of them at once take tens of GB.
type Judged<'a> = (&'a Token, Box<dyn Fn() -> Reference + Sync + 'a>);

/// New uses a token keeps alongside its `fixed` ones: all if it passes;
/// else those that pass alone, when some do not; else, when each passes
/// alone but not all together, the uses added one at a time, largest saving
/// first, each kept while the token still passes. A failing token always
/// loses a use, and the greedy set passes. Also why it failed.
///
/// Judging each use alone first matters: dropping every use near a failure
/// spot dropped most good proposals along with the bad one.
fn survivors(lib: &Archive, r: &Reference, t: &Token, fixed: &Uses, us: &Uses, limits: &Limits) -> (Uses, Vec<Failure>) {
    let passes = |extra: &[(Vec<usize>, Use)]| r.judge(&outline(lib, r, t, &[fixed.as_slice(), extra].concat()), limits).passes(limits);
    let failures = r.judge(&outline(lib, r, t, &[fixed.as_slice(), us].concat()), limits).failures(limits);
    if failures.is_empty() {
        return (us.clone(), failures);
    }
    if us.len() == 1 {
        return (Vec::new(), failures);
    }
    let alone: Uses = us.par_iter().filter(|u| passes(std::slice::from_ref(*u))).cloned().collect();
    if alone.len() < us.len() {
        return (alone, failures);
    }
    let saved = |u: &(Vec<usize>, Use)| u.0.iter().map(|&c| t.shape.own()[c].len()).sum::<usize>();
    let mut order = us.clone();
    order.sort_by_key(|u| std::cmp::Reverse(saved(u)));
    let kept = order.into_iter().fold(Vec::new(), |kept: Uses, u| {
        let more = [kept.as_slice(), std::slice::from_ref(&u)].concat();
        if passes(&more) { more } else { kept }
    });
    (kept, failures)
}

fn counts(library: usize, uses: &[Uses]) -> Vec<usize> {
    uses.iter().flatten().fold(vec![0usize; library], |mut c, u| {
        c[u.1.id as usize] += 1;
        c
    })
}

/// Shapes whose uses save more stored points than the shape and its
/// placements cost.
fn worth(lib: &Archive, tokens: &[Judged], uses: &[Uses]) -> Vec<bool> {
    let saved = tokens.iter().zip(uses).flat_map(|((t, _), us)| us.iter().map(move |(cs, u)| (u.id, cs.iter().map(|&c| t.shape.own()[c].len()).sum::<usize>()))).fold(
        vec![0usize; lib.library.len()],
        |mut s, (id, pts)| {
            s[id as usize] += pts.saturating_sub(USE_POINTS);
            s
        },
    );
    lib.library.iter().zip(saved).map(|(shape, saved)| saved > shape.contours.iter().map(Vec::len).sum()).collect()
}

/// Keeps new uses of shapes still worth storing, then drops the new uses of
/// a failing token near where it fails, until nothing changes. Out of
/// rounds, a token that still fails keeps no new uses. `fixed` uses, from
/// earlier levels, are judged along but never dropped.
fn settle(lib: &Archive, tokens: &[Judged], fixed: &[Uses], active: Vec<Uses>, round: usize, limits: &Limits) -> Vec<Uses> {
    let pass = |t: &Token, r: &dyn Fn() -> Reference, f: &Uses, us: &Uses| {
        let r = r();
        r.judge(&outline(lib, &r, t, &[f.as_slice(), us].concat()), limits).passes(limits)
    };
    if round > ROUNDS {
        let ok: Vec<bool> = tokens.par_iter().zip(fixed).zip(&active).map(|(((t, r), f), us)| us.is_empty() || pass(t, r, f, us)).collect();
        return active.into_iter().zip(ok).map(|(us, p)| if p { us } else { Vec::new() }).collect();
    }
    let keep = worth(lib, tokens, &active);
    let kept: Vec<Uses> = active.iter().map(|us| us.iter().filter(|u| keep[u.1.id as usize]).cloned().collect()).collect();
    let judged: Vec<(Uses, Vec<Failure>)> = tokens
        .par_iter()
        .zip(fixed)
        .zip(&kept)
        .map(|(((t, r), f), us)| if us.is_empty() { (Vec::new(), Vec::new()) } else { survivors(lib, &r(), t, f, us, limits) })
        .collect();
    let why = judged.iter().flat_map(|j| &j.1).fold(HashMap::<String, usize>::new(), |mut m, f| {
        *m.entry(format!("{f:?}")).or_default() += 1;
        m
    });
    let next: Vec<Uses> = judged.into_iter().map(|j| j.0).collect();
    let lost = |a: &[Uses], b: &[Uses]| a.iter().zip(b).map(|(x, y)| x.len() - y.len()).sum::<usize>();
    let (unworthy, failing) = (lost(&active, &kept), lost(&kept, &next));
    let mut why: Vec<_> = why.into_iter().collect();
    why.sort();
    eprintln!("  round {round}: {unworthy} uses of shapes not worth storing dropped, {failing} uses dropped from failing tokens; failing tokens by check {why:?}");
    if unworthy == 0 && failing == 0 { next } else { settle(lib, tokens, fixed, next, round + 1, limits) }
}

/// Drops unused library shapes and renumbers, most used first.
fn compact(library: Vec<Entry>, uses: Vec<Uses>) -> (Vec<Entry>, Vec<Uses>) {
    let used = counts(library.len(), &uses);
    let mut order: Vec<usize> = (0..library.len()).filter(|&i| used[i] > 0).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(used[i]), i));
    let new_id: HashMap<usize, u32> = order.iter().enumerate().map(|(n, &i)| (i, n as u32)).collect();
    let uses = uses.into_iter().map(|us| us.into_iter().map(|(c, u)| (c, Use { id: new_id[&(u.id as usize)], at: u.at })).collect()).collect();
    (order.iter().map(|&i| library[i].clone()).collect(), uses)
}

/// The pack's own keys on top of the judge and fitter settings.
struct Options {
    levels: Vec<Level>,
    share: Settings,
    /// Instead of packing, audit this finished archive's own points.
    audit: Option<String>,
}
fn options(rest: &[(&str, &str)], limits: &Limits) -> Result<Options> {
    let start = Options {
        levels: vec![Level::Piece],
        audit: None,
        share: Settings { max_px: 24., near_px: (limits.shift_px - 0.5).max(0.25), width_rel: limits.stroke_rel, width_abs_px: limits.stroke_abs_px, step: Step::FINEST },
    };
    rest.iter().try_fold(start, |o, &(k, v)| {
        Ok(match k {
            "levels" => Options {
                levels: v
                    .split(',')
                    .filter(|l| *l != "none")
                    .map(|l| match l {
                        "word" => Ok(Level::Word),
                        "piece" => Ok(Level::Piece),
                        _ => anyhow::bail!("level {l} is word or piece"),
                    })
                    .collect::<Result<_>>()?,
                ..o
            },
            "size" => Options { share: Settings { max_px: if v == "inf" { f32::INFINITY } else { v.parse()? }, ..o.share }, ..o },
            "audit" => Options { audit: Some(v.to_string()), ..o },
            "near" => Options { share: Settings { near_px: v.parse()?, ..o.share }, ..o },
            "place" => {
                let px: f32 = v.parse()?;
                let steps = px / BASE;
                ensure!(steps.fract() == 0., "place {px} px is not a whole number of {BASE} px steps");
                let step = Step::new(steps as u32).with_context(|| format!("place {px} px must be positive"))?;
                Options { share: Settings { step, ..o.share }, ..o }
            }
            _ => anyhow::bail!("unknown key {k}; known: levels size near place audit {}", cli::keys().collect::<Vec<_>>().join(" ")),
        })
    })
}

/// What every level works on: the stored tokens, their originals, the
/// outlines their fits were made from, and how to judge them.
struct Book<'a> {
    flat: &'a [&'a Token],
    originals: &'a [(Scale, Source<'a>)],
    made: &'a [Outline],
    judged: &'a [Judged<'a>],
    tight: &'a (dyn Fn(usize, &[usize]) -> Vec<StoredContour> + Sync),
    limits: Limits,
}

/// One level of sharing over tokens that have no uses yet: propose, then
/// settle the new uses against the judge.
/// What grouping sees of each token: coarse tokens may share the contours
/// their `uses` do not cover yet.
fn inputs<'a>(b: &Book<'a>, uses: &[Uses]) -> Vec<Option<Input<'a>>> {
    b.flat
        .iter()
        .zip(b.originals.iter().zip(b.made))
        .zip(uses)
        .map(|((t, ((s, o), m)), us)| match &t.shape {
            Shape::Coarse { .. } => Some(Input {
                original: m,
                covered: us.iter().flat_map(|u| u.0.iter().copied()).collect(),
                scale: s.0,
                key: match o {
                    Source::Word(w) => &w.text,
                    Source::Marker(_) => "marker",
                },
            }),
            _ => None,
        })
        .collect()
}

/// Where a finished archive's own points sit: in pieces the first grouping
/// pass proposed to share (the judge or the later passes dropped them), or
/// in pieces it never grouped. Bounds what better grouping can win.
fn audit(b: &Book, share: &Settings, path: &str) -> Result<()> {
    let proposal = share::propose(&inputs(b, &vec![Vec::new(); b.flat.len()]), Level::Piece, share, b.tight);
    let built = archive::unpack(&std::fs::read(path)?)?;
    let finished: Vec<&Token> = built.pages.iter().flat_map(|p| &p.tokens).collect();
    ensure!(finished.len() == b.flat.len(), "{path} holds {} tokens, the fits {}", finished.len(), b.flat.len());
    // Per own contour still stored: its points and whether pass 1 proposed it.
    let own: Vec<(usize, bool)> = b
        .flat
        .iter()
        .zip(&finished)
        .zip(&proposal.uses)
        .flat_map(|((fit, done), proposed)| {
            fit.shape.own().iter().enumerate().filter(|(_, c)| done.shape.own().contains(c)).map(move |(i, c)| (c.len(), proposed.iter().any(|u| u.0.contains(&i))))
        })
        .collect();
    let sum = |want: bool| own.iter().filter(|o| o.1 == want).fold((0, 0), |(n, pts), o| (n + 1, pts + o.0));
    let ((pn, pp), (nn, np)) = (sum(true), sum(false));
    println!("{path}: own contours {} ({} points)", pn + nn, pp + np);
    println!("  proposed by the first pass, then dropped: {pn} contours, {pp} points");
    println!("  never grouped by the first pass: {nn} contours, {np} points");
    Ok(())
}

fn level((library, uses): (Vec<Entry>, Vec<Uses>), level: Level, b: &Book, share: &Settings) -> (Vec<Entry>, Vec<Uses>) {
    let t0 = Instant::now();
    let proposal = share::propose(&inputs(b, &uses), level, share, b.tight);
    eprintln!(
        "{level:?} {share:?}: {} shapes proposed for {} uses in {:.1?}",
        proposal.library.len(),
        proposal.uses.iter().map(Vec::len).sum::<usize>(),
        t0.elapsed()
    );
    let offset = library.len() as u32;
    let fresh: Vec<Uses> = proposal.uses.into_iter().map(|us| us.into_iter().map(|(c, u)| (c, Use { id: u.id + offset, ..u })).collect()).collect();
    let library = [library, proposal.library].concat();
    let lib = Archive { library, step: share.step, pages: Vec::new() };
    let settled = settle(&lib, b.judged, &uses, fresh, 1, &b.limits);
    let uses = uses.into_iter().zip(settled).map(|(a, b)| [a, b].concat()).collect();
    (lib.library, uses)
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [fits, out, opts @ ..] = a.as_slice() else { anyhow::bail!("usage: pack FITS OUT [levels=word,piece] [size=PX|inf] [near=PX] [place=PX] [judge and fitter keys]") };
    let (cli::Settings { limits, params, cut }, rest) = cli::parse(opts)?;
    let opts = options(&rest, &limits)?;
    eprintln!("{limits:?} levels {:?} {:?}", opts.levels, opts.share);
    let t0 = Instant::now();
    let fitted = cache::read(&std::fs::read(fits)?)?;
    let by_place: HashMap<(u16, u8, u8), &Fitted> = fitted.iter().map(|f| ((f.page, f.row, f.slot), f)).collect();
    let book = source::Book::open(&source::Book::default_root())?.pages()?;
    let pages: Vec<Page> = book
        .iter()
        .map(|p| {
            let tokens = p
                .tokens()
                .into_iter()
                .map(|t| {
                    let (row, slot) = t.place();
                    let f = by_place.get(&(p.number, row, slot)).with_context(|| format!("no fit for p{} r{row} s{slot}", p.number))?;
                    ensure!(t.advance().fract() == 0. && t.advance() >= 0., "advance {} is not a whole unit", t.advance());
                    Ok(Token { advance: t.advance() as u32, shape: Shape::of(f.fit.clone()) })
                })
                .collect::<Result<_>>()?;
            Ok(Page { em: p.em, rows: p.rows.clone(), tokens })
        })
        .collect::<Result<_>>()?;
    let flat: Vec<&Token> = pages.iter().flat_map(|p| &p.tokens).collect();
    let originals: Vec<(Scale, Source)> = book.iter().flat_map(|p| p.tokens().into_iter().map(move |t| (p.scale, t))).collect();
    ensure!(originals.par_iter().all(|(s, t)| Reference::new(t.outline(), *s).is_some()), "a token has no outline");
    let reference = |i: usize| Reference::new(originals[i].1.outline(), originals[i].0).expect("checked above");
    // What each fit was made from: contour i of it is stored contour i.
    let made: Vec<Outline> = book
        .iter()
        .flat_map(|p| p.tokens().into_iter().map(move |t| (p, t)))
        .collect::<Vec<_>>()
        .par_iter()
        .map(|(p, t)| {
            let (row, slot) = t.place();
            match (by_place[&(p.number, row, slot)].source, cut) {
                (Made::Cut, Some(c)) => Ok(letters(t.outline(), p.scale.0, &c)),
                (Made::Cut, None) => anyhow::bail!("the fits were made from cut outlines: pass cut=on"),
                (Made::Original, _) => Ok(t.outline().clone()),
            }
        })
        .collect::<Result<_>>()?;
    ensure!(
        flat.iter().zip(&made).all(|(t, m)| t.shape.own().len() == m.0.len()),
        "a fit's contours do not match the outline it was made from"
    );
    let tight = |token: usize, contours: &[usize]| {
        let piece = Outline(contours.iter().map(|&c| made[token].0[c].clone()).collect());
        refit(&piece, &reference(token), TIGHT, &params, &[], Grid::Coarse).contours
    };
    let judged: Vec<Judged> = flat.iter().enumerate().map(|(i, &t)| (t, Box::new(move || reference(i)) as Box<dyn Fn() -> Reference + Sync>)).collect();
    let b = Book { flat: &flat, originals: &originals, made: &made, judged: &judged, tight: &tight, limits };
    if let Some(path) = &opts.audit {
        return audit(&b, &opts.share, path);
    }
    let (library, uses) = opts.levels.iter().fold((Vec::new(), vec![Vec::new(); flat.len()]), |acc, &l| level(acc, l, &b, &opts.share));
    let (library, uses) = compact(library, uses);
    // `uses` runs over the book's tokens in order; split it back by page.
    let starts = pages.iter().scan(0, |at, p| { let s = *at; *at += p.tokens.len(); Some(s) });
    let pages: Vec<Page> = pages
        .iter()
        .zip(starts)
        .map(|(p, s)| Page { tokens: p.tokens.iter().zip(&uses[s..s + p.tokens.len()]).map(|(t, us)| with_uses(t, us)).collect(), ..p.clone() })
        .collect();
    let built = Archive { library, step: opts.share.step, pages };
    let bytes = archive::pack(&built);
    archive::costs(&built).iter().for_each(|(k, b)| eprintln!("  {k}: {:.0} bytes", b));
    let back = archive::unpack(&bytes)?;
    ensure!(back.library == built.library && back.pages == built.pages, "archive did not read back identically");
    std::fs::write(out, &bytes)?;
    let tokens = || built.pages.iter().flat_map(|p| &p.tokens);
    let own: usize = tokens().map(|t| t.shape.own().iter().map(Vec::len).sum::<usize>()).sum();
    let lib_points: usize = built.library.iter().flat_map(|e| &e.contours).map(Vec::len).sum();
    println!(
        "{} bytes ({:.2} MB): {} tokens, {own} own points, {} library shapes ({lib_points} points) used {} times; read back identical in {:.1?}",
        bytes.len(),
        bytes.len() as f64 / 1e6,
        tokens().count(),
        built.library.len(),
        tokens().map(|t| t.shape.uses().len()).sum::<usize>(),
        t0.elapsed()
    );
    Ok(())
}

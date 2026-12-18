//! Builds the archive from the fit cache and the book's layout: shares
//! shapes through the library where every affected token still passes the
//! judge, then reads the archive back and checks it is identical.
//!
//! usage: pack FITS OUT [levels=word,piece|piece|word|none] [size=PX|inf] [near=PX] [judge and fitter keys]
//! `size` is the largest piece shared (longer side).
//! Levels run in order; a token takes uses from the first level that keeps
//! any. `near` defaults to the shift limit less 0.5 px.

use anyhow::{Context, Result, ensure};
use mushaf_parts::archive::{self, Archive, BASE, Entry, Page, Shape, Token, Use};
use mushaf_parts::cache::{self, Fitted, Source as Made};
use mushaf_parts::cut::letters;
use mushaf_parts::cli;
use mushaf_parts::fit::refit;
use mushaf_parts::grid::{Grid, GridPt, StoredContour};
use mushaf_parts::judge::{Failure, Limits, Reference, Topology};
use mushaf_parts::outline::{Outline, Pt};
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
/// else those that pass alone, when some do not; else, when only the
/// combination fails, those clear of every failure spot. A topology change
/// has no place, so then it drops them all. Also why it failed.
///
/// Judging each use alone first matters: one bad use used to drop every
/// good use near its failure spot, most of the proposals in a word.
fn survivors(lib: &Archive, r: &Reference, t: &Token, fixed: &Uses, us: &Uses, limits: &Limits) -> (Uses, Vec<Failure>) {
    let all = [fixed.as_slice(), us].concat();
    let (report, spots) = r.judge_spots(&outline(lib, r, t, &all), limits);
    let failures = report.failures(limits);
    if failures.is_empty() {
        return (us.clone(), failures);
    }
    if us.len() > 1 {
        let alone: Uses = us
            .par_iter()
            .filter(|u| r.judge(&outline(lib, r, t, &[fixed.as_slice(), std::slice::from_ref(*u)].concat()), limits).passes(limits))
            .cloned()
            .collect();
        if alone.len() < us.len() {
            return (alone, failures);
        }
    }
    if matches!(report.topology, Topology::Changed { .. }) || spots.is_empty() {
        return (Vec::new(), failures);
    }
    // Coarse grid steps to frame pixels.
    let px = |g: GridPt| g.font(BASE) - r.frame().origin;
    let clear = |u: &Use| {
        let pts: Vec<Pt> = lib.library[u.id as usize].contours.iter().flatten().map(|s| px(s.at + u.at)).collect();
        let lo = pts.iter().fold(Pt::new(f32::MAX, f32::MAX), |a, p| Pt::new(a.x.min(p.x), a.y.min(p.y)));
        let hi = pts.iter().fold(Pt::new(f32::MIN, f32::MIN), |a, p| Pt::new(a.x.max(p.x), a.y.max(p.y)));
        spots.iter().all(|s| (Pt::new(s.at.x.clamp(lo.x, hi.x), s.at.y.clamp(lo.y, hi.y)) - s.at).len() > s.radius)
    };
    (us.iter().filter(|u| clear(&u.1)).cloned().collect(), failures)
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
    eprintln!("  round {round}: {unworthy} uses of shapes not worth storing dropped, {failing} uses dropped near failures; failing tokens by check {why:?}");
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
}
fn options(rest: &[(&str, &str)], limits: &Limits) -> Result<Options> {
    let start = Options {
        levels: vec![Level::Piece],
        share: Settings { max_px: 24., near_px: (limits.shift_px - 0.5).max(0.25), width_rel: limits.stroke_rel, width_abs_px: limits.stroke_abs_px },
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
            "near" => Options { share: Settings { near_px: v.parse()?, ..o.share }, ..o },
            _ => anyhow::bail!("unknown key {k}; known: levels size near {}", cli::keys().collect::<Vec<_>>().join(" ")),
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
fn level((library, uses): (Vec<Entry>, Vec<Uses>), level: Level, b: &Book, share: &Settings) -> (Vec<Entry>, Vec<Uses>) {
    let t0 = Instant::now();
    let inputs: Vec<Option<Input>> = b
        .flat
        .iter()
        .zip(b.originals.iter().zip(b.made))
        .zip(&uses)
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
        .collect();
    let proposal = share::propose(&inputs, level, share, b.tight);
    eprintln!(
        "{level:?} {share:?}: {} shapes proposed for {} uses in {:.1?}",
        proposal.library.len(),
        proposal.uses.iter().map(Vec::len).sum::<usize>(),
        t0.elapsed()
    );
    let offset = library.len() as u32;
    let fresh: Vec<Uses> = proposal.uses.into_iter().map(|us| us.into_iter().map(|(c, u)| (c, Use { id: u.id + offset, ..u })).collect()).collect();
    let library = [library, proposal.library].concat();
    let lib = Archive { library, pages: Vec::new() };
    let settled = settle(&lib, b.judged, &uses, fresh, 1, &b.limits);
    let uses = uses.into_iter().zip(settled).map(|(a, b)| [a, b].concat()).collect();
    (lib.library, uses)
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [fits, out, opts @ ..] = a.as_slice() else { anyhow::bail!("usage: pack FITS OUT [levels=word,piece] [size=PX|inf] [near=PX] [judge and fitter keys]") };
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
    let (library, uses) = opts.levels.iter().fold((Vec::new(), vec![Vec::new(); flat.len()]), |acc, &l| level(acc, l, &b, &opts.share));
    let (library, uses) = compact(library, uses);
    // `uses` runs over the book's tokens in order; split it back by page.
    let starts = pages.iter().scan(0, |at, p| { let s = *at; *at += p.tokens.len(); Some(s) });
    let pages: Vec<Page> = pages
        .iter()
        .zip(starts)
        .map(|(p, s)| Page { tokens: p.tokens.iter().zip(&uses[s..s + p.tokens.len()]).map(|(t, us)| with_uses(t, us)).collect(), ..p.clone() })
        .collect();
    let built = Archive { library, pages };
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

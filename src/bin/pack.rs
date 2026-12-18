//! Builds the archive from the fit cache and the book's layout: shares small
//! shapes through the library where every affected token still passes the
//! judge, then reads the archive back and checks it is identical.
//!
//! usage: pack FITS OUT [max=PX] [near=PX] [share=false]

use anyhow::{Context, Result, ensure};
use mushaf_parts::archive::{self, Archive, BASE, Page, Shape, Token, Use};
use mushaf_parts::cache::{self, Fitted};
use mushaf_parts::fit::{PARAMS, refit};
use mushaf_parts::grid::{Grid, GridPt, StoredContour};
use mushaf_parts::judge::{LIMITS, Reference, Topology};
use mushaf_parts::outline::{Outline, Pt};
use mushaf_parts::share::{self, Input, SETTINGS, Settings};
use mushaf_parts::source::{Book, Scale};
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
            let own = own.iter().enumerate().filter(|(i, _)| !replaced.contains(i)).map(|(_, c)| c.clone()).collect();
            Shape::Coarse { own, uses: uses.iter().map(|u| u.1).collect() }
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

/// Uses a token keeps: all if it passes, else those clear of every failure
/// spot. A topology change has no place, so it drops them all.
fn survivors(lib: &Archive, r: &Reference, t: &Token, us: &Uses) -> Uses {
    let (report, spots) = r.judge_spots(&outline(lib, r, t, us), &LIMITS);
    if report.passes(&LIMITS) {
        return us.clone();
    }
    if matches!(report.topology, Topology::Changed { .. }) || spots.is_empty() {
        return Vec::new();
    }
    // Coarse grid steps to frame pixels.
    let px = |g: GridPt| g.font(BASE) - r.frame().origin;
    let clear = |u: &Use| {
        let pts: Vec<Pt> = lib.library[u.id as usize].iter().flatten().map(|s| px(s.at + u.at)).collect();
        let lo = pts.iter().fold(Pt::new(f32::MAX, f32::MAX), |a, p| Pt::new(a.x.min(p.x), a.y.min(p.y)));
        let hi = pts.iter().fold(Pt::new(f32::MIN, f32::MIN), |a, p| Pt::new(a.x.max(p.x), a.y.max(p.y)));
        spots.iter().all(|s| (Pt::new(s.at.x.clamp(lo.x, hi.x), s.at.y.clamp(lo.y, hi.y)) - s.at).len() > s.radius)
    };
    us.iter().filter(|u| clear(&u.1)).cloned().collect()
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
    lib.library.iter().zip(saved).map(|(shape, saved)| saved > shape.iter().map(Vec::len).sum()).collect()
}

/// Keeps uses of shapes still worth storing, then drops the uses of a
/// failing token near where it fails, until nothing changes. Out of rounds,
/// a token that still fails keeps no uses.
fn settle(lib: &Archive, tokens: &[Judged], active: Vec<Uses>, round: usize) -> Vec<Uses> {
    if round > ROUNDS {
        let pass: Vec<bool> = tokens.par_iter().zip(&active).map(|((t, r), us)| us.is_empty() || { let r = r(); r.judge(&outline(lib, &r, t, us), &LIMITS).passes(&LIMITS) }).collect();
        return active.into_iter().zip(pass).map(|(us, p)| if p { us } else { Vec::new() }).collect();
    }
    let keep = worth(lib, tokens, &active);
    let kept: Vec<Uses> = active.iter().map(|us| us.iter().filter(|u| keep[u.1.id as usize]).cloned().collect()).collect();
    let next: Vec<Uses> = tokens.par_iter().zip(&kept).map(|((t, r), us)| if us.is_empty() { Vec::new() } else { survivors(lib, &r(), t, us) }).collect();
    let lost = |a: &[Uses], b: &[Uses]| a.iter().zip(b).map(|(x, y)| x.len() - y.len()).sum::<usize>();
    let (unworthy, failing) = (lost(&active, &kept), lost(&kept, &next));
    eprintln!("  round {round}: {unworthy} uses of shapes not worth storing dropped, {failing} uses dropped near failures");
    if unworthy == 0 && failing == 0 { next } else { settle(lib, tokens, next, round + 1) }
}

/// Drops unused library shapes and renumbers, most used first.
fn compact(library: Vec<Vec<StoredContour>>, uses: Vec<Uses>) -> (Vec<Vec<StoredContour>>, Vec<Uses>) {
    let used = counts(library.len(), &uses);
    let mut order: Vec<usize> = (0..library.len()).filter(|&i| used[i] > 0).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(used[i]), i));
    let new_id: HashMap<usize, u32> = order.iter().enumerate().map(|(n, &i)| (i, n as u32)).collect();
    let uses = uses.into_iter().map(|us| us.into_iter().map(|(c, u)| (c, Use { id: new_id[&(u.id as usize)], at: u.at })).collect()).collect();
    (order.iter().map(|&i| library[i].clone()).collect(), uses)
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [fits, out, opts @ ..] = a.as_slice() else { anyhow::bail!("usage: pack FITS OUT [max=PX] [near=PX] [share=false]") };
    let (settings, sharing) = opts.iter().try_fold((SETTINGS, true), |(s, on), kv| {
        let (k, v) = kv.split_once('=').context("key=value")?;
        Ok::<_, anyhow::Error>(match k {
            "max" => (Settings { max_px: v.parse()?, ..s }, on),
            "near" => (Settings { near_px: v.parse()?, ..s }, on),
            "share" => (s, v.parse()?),
            _ => anyhow::bail!("unknown key {k}"),
        })
    })?;
    let t0 = Instant::now();
    let fitted = cache::read(&std::fs::read(fits)?)?;
    let by_place: HashMap<(u16, u8, u8), &Fitted> = fitted.iter().map(|f| ((f.page, f.row, f.slot), f)).collect();
    let book = Book::open(&Book::default_root())?.pages()?;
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
    let (library, uses) = if sharing {
        let originals: Vec<_> = book.iter().flat_map(|p| p.tokens().into_iter().map(move |t| (p.scale, t))).collect();
        ensure!(originals.iter().all(|(s, t)| Reference::new(t.outline(), *s).is_some()), "a token has no outline");
        let reference = |i: usize| Reference::new(originals[i].1.outline(), originals[i].0).expect("checked above");
        // Coarse tokens whose stored contours match their original ones.
        let inputs: Vec<Option<Input>> = flat
            .iter()
            .zip(&originals)
            .map(|(t, (s, o))| match &t.shape {
                Shape::Coarse { own, .. } if own.len() == o.outline().0.len() => Some(Input { original: o.outline(), scale: s.0 }),
                _ => None,
            })
            .collect();
        let tight = |token: usize, contours: &[usize]| {
            let piece = Outline(contours.iter().map(|&c| originals[token].1.outline().0[c].clone()).collect());
            refit(&piece, &reference(token), TIGHT, &PARAMS, &[], Grid::Coarse).contours
        };
        let proposal = share::propose(&inputs, &settings, tight);
        eprintln!(
            "{settings:?}: {} shapes proposed for {} uses in {:.1?}",
            proposal.library.len(),
            proposal.uses.iter().map(Vec::len).sum::<usize>(),
            t0.elapsed()
        );
        let lib = Archive { library: proposal.library, pages: Vec::new() };
        let judged: Vec<Judged> = flat.iter().enumerate().map(|(i, &t)| (t, Box::new(move || reference(i)) as Box<dyn Fn() -> Reference + Sync>)).collect();
        compact(lib.library.clone(), settle(&lib, &judged, proposal.uses, 1))
    } else {
        (Vec::new(), vec![Vec::new(); flat.len()])
    };
    // `uses` runs over the book's tokens in order; split it back by page.
    let starts = pages.iter().scan(0, |at, p| { let s = *at; *at += p.tokens.len(); Some(s) });
    let pages: Vec<Page> = pages
        .iter()
        .zip(starts)
        .map(|(p, s)| Page { tokens: p.tokens.iter().zip(&uses[s..s + p.tokens.len()]).map(|(t, us)| with_uses(t, us)).collect(), ..p.clone() })
        .collect();
    let built = Archive { library, pages };
    let bytes = archive::pack(&built);
    let back = archive::unpack(&bytes)?;
    ensure!(back.library == built.library && back.pages == built.pages, "archive did not read back identically");
    std::fs::write(out, &bytes)?;
    let tokens = || built.pages.iter().flat_map(|p| &p.tokens);
    let own: usize = tokens().map(|t| t.shape.own().iter().map(Vec::len).sum::<usize>()).sum();
    let lib_points: usize = built.library.iter().flatten().map(Vec::len).sum();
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

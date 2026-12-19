//! The yardstick on shapes with known answers, at 1 font unit = 1 px.

use mushaf_glyphs::judge::{Failure, LIMITS, Reference, Report, Topology};
use mushaf_glyphs::outline::{Contour, Kind, Outline, Pt, Seg};
use mushaf_glyphs::source::Scale;

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Contour {
    Contour {
        start: Pt::new(x0, y0),
        segs: [(x1, y0), (x1, y1), (x0, y1), (x0, y0)]
            .map(|(x, y)| Seg::Line(Pt::new(x, y)))
            .to_vec(),
    }
}
fn reversed(c: Contour) -> Contour {
    let mut pts: Vec<Pt> = std::iter::once(c.start).chain(c.segs.iter().map(|s| s.end())).collect();
    pts.reverse();
    Contour {
        start: pts[0],
        segs: pts[1..].iter().map(|&p| Seg::Line(p)).collect(),
    }
}

/// A 3 px bar, a 3 px dot above it and a ring with a 10 px opening.
fn word(bar_height: f32) -> Outline {
    Outline(vec![
        rect(0., 0., 40., bar_height),
        rect(18., 8., 21., 11.),
        rect(50., 0., 70., 20.),
        reversed(rect(55., 5., 65., 15.)),
    ])
}
fn judge(original: &Outline, candidate: &Outline) -> Report {
    Reference::new(original, Scale(1.))
        .unwrap()
        .judge(candidate, &LIMITS)
}

#[test]
fn identity_passes_with_zero_error() {
    let r = judge(&word(3.), &word(3.));
    assert_eq!(r.shift_px, 0.);
    assert_eq!(r.stroke.run, 0);
    assert!(r.stroke.samples > 40, "{r:?}");
    assert_eq!(r.topology, Topology::Same { parts: 3, holes: 1 });
    assert!(r.passes(&LIMITS));
}

#[test]
fn half_pixel_move_passes() {
    let r = judge(&word(3.), &word(3.).translate(Pt::new(0.5, 0.5)));
    assert!((r.shift_px - 0.5f32.hypot(0.5)).abs() < 0.05, "{r:?}");
    assert!(r.passes(&LIMITS), "{r:?}");
}

#[test]
fn pixel_and_a_half_move_fails_on_shift() {
    // The stroke check also fails: no candidate stroke lies within 1 px.
    let r = judge(&word(3.), &word(3.).translate(Pt::new(1.5, 0.)));
    let f = r.failures(&LIMITS);
    assert!(f.contains(&Failure::Shift), "{r:?}");
    assert!(!f.contains(&Failure::Topology) && !f.contains(&Failure::Straightened), "{r:?}");
}

#[test]
fn tiny_dot_moved_almost_a_pixel_keeps_topology() {
    let tiny = |dx: f32| Outline(vec![rect(0., 0., 30., 3.), rect(10. + dx, 6., 11. + dx, 7.)]);
    let r = judge(&tiny(0.), &tiny(0.9));
    assert!(r.passes(&LIMITS), "{r:?}");
}

#[test]
fn moved_thin_stroke_is_not_read_as_straightened() {
    // A 1.2 px stroke moved across itself: its far side lies within reach.
    let thin = Outline(vec![rect(0., 0., 30., 1.2)]);
    let r = judge(&thin, &thin.translate(Pt::new(0.3, 0.9)));
    assert_eq!(r.straightened, 0, "{r:?}");
}

#[test]
fn closing_a_sub_half_pixel_gap_is_not_topology() {
    let gap = |g: f32| Outline(vec![rect(0., 0., 10., 3.), rect(10. + g, 0., 20., 3.)]);
    let r = judge(&gap(0.3), &gap(0.));
    assert!(!r.failures(&LIMITS).contains(&Failure::Topology), "{r:?}");
}

#[test]
fn closing_a_visible_gap_is_topology() {
    let gap = |g: f32| Outline(vec![rect(0., 0., 10., 3.), rect(10. + g, 0., 20., 3.)]);
    let r = judge(&gap(0.8), &gap(0.));
    assert!(r.failures(&LIMITS).contains(&Failure::Topology), "{r:?}");
}

#[test]
fn thicker_stroke_fails_on_width() {
    // 3 px → 3.5 px: within the 1 px shift limit, but 17% wider.
    let r = judge(&word(3.), &word(3.5));
    assert_eq!(r.failures(&LIMITS), vec![Failure::Stroke], "{r:?}");
    assert!((r.stroke.change_px - 0.5).abs() < 0.05, "{r:?}");
}

#[test]
fn small_width_change_passes() {
    // 3 px → 3.2 px stays inside max(10%, 0.25 px).
    assert!(judge(&word(3.), &word(3.2)).passes(&LIMITS));
}

#[test]
fn missing_dot_fails_topology() {
    let mut w = word(3.);
    w.0.remove(1);
    let r = judge(&word(3.), &w);
    assert!(r.failures(&LIMITS).contains(&Failure::Topology), "{r:?}");
}

#[test]
fn filled_opening_fails_topology() {
    let mut w = word(3.);
    w.0.pop();
    let r = judge(&word(3.), &w);
    assert!(r.failures(&LIMITS).contains(&Failure::Topology), "{r:?}");
}

#[test]
fn moved_dot_fails_even_near_other_ink() {
    // The dot drops 2 px toward the bar. Every dot edge is still within
    // 6 px of some bar edge, so only per-part matching catches it.
    let mut w = word(3.);
    w.0[1] = rect(18., 6., 21., 9.);
    let r = judge(&word(3.), &w);
    assert!(r.failures(&LIMITS).contains(&Failure::Shift), "{r:?}");
}

fn bump(bulge: f32) -> Outline {
    // A 20 px square whose top bulges up through a quadratic. Tall enough
    // that flattening the bulge stays inside the stroke-width limit.
    Outline(vec![Contour {
        start: Pt::new(0., 0.),
        segs: vec![
            Seg::Line(Pt::new(20., 0.)),
            Seg::Line(Pt::new(20., 20.)),
            Seg::Quad(Pt::new(10., 20. + 2. * bulge), Pt::new(0., 20.)),
            Seg::Line(Pt::new(0., 0.)),
        ],
    }])
}

#[test]
fn flattened_curve_fails_even_within_shift() {
    // The curve rises 0.8 px; a straight top stays within 1 px of it.
    let r = judge(&bump(0.8), &bump(0.));
    assert_eq!(r.failures(&LIMITS), vec![Failure::Straightened], "{r:?}");
}

#[test]
fn original_straight_lines_are_not_flagged() {
    assert_eq!(judge(&bump(0.), &bump(0.)).straightened, 0);
}

#[test]
fn stored_points_rebuild_implied_midpoints() {
    // on, off, off, on → line-free chain with one implied join.
    let pts = [
        (Pt::new(0., 0.), Kind::On),
        (Pt::new(10., 0.), Kind::Quad),
        (Pt::new(10., 10.), Kind::Quad),
        (Pt::new(0., 10.), Kind::On),
    ];
    let c = Contour::from_points(&pts).unwrap();
    assert_eq!(c.start, Pt::new(0., 0.));
    assert_eq!(
        c.segs,
        vec![
            Seg::Quad(Pt::new(10., 0.), Pt::new(10., 5.)),
            Seg::Quad(Pt::new(10., 10.), Pt::new(0., 10.)),
            Seg::Line(Pt::new(0., 0.)),
        ]
    );
    // All off-curve: starts at the join of the last and first.
    let ring = Contour::from_points(&[(Pt::new(0., 0.), Kind::Quad), (Pt::new(4., 0.), Kind::Quad), (Pt::new(2., 4.), Kind::Quad)]).unwrap();
    assert_eq!(ring.start, Pt::new(1., 2.));
    assert_eq!(ring.segs.len(), 3);
    assert_eq!(ring.segs.last().unwrap().end(), ring.start);
}

/// Two 10 × 20 px letters joined on the baseline by a 3 px long, 2 px tall
/// connection, which `cut::letters` cuts in its middle.
fn joined() -> Outline {
    let pts = [(23., 0.), (23., 20.), (13., 20.), (13., 2.), (10., 2.), (10., 20.), (0., 20.), (0., 0.)];
    Outline(vec![Contour { start: Pt::new(0., 0.), segs: pts.map(|(x, y)| Seg::Line(Pt::new(x, y))).to_vec() }])
}

/// The cut word with the letter right of the cut moved by `d`.
fn moved_right_letter(d: Pt) -> Outline {
    let cut = mushaf_glyphs::cut::letters(&joined(), 1., &mushaf_glyphs::cut::SETTINGS);
    assert_eq!(cut.0.len(), 2, "one cut expected");
    Outline(
        cut.0
            .into_iter()
            .map(|c| {
                let o = Outline(vec![c]);
                if o.bounds().unwrap().min.x > 5. { o.translate(d).0 } else { o.0 }.remove(0)
            })
            .collect(),
    )
}

const JOINS: mushaf_glyphs::judge::Limits = mushaf_glyphs::judge::Limits { shift_px: 2., join_px: Some(0.5), ..LIMITS };

#[test]
fn whole_word_moved_keeps_its_joins() {
    let r = Reference::new(&joined(), Scale(1.)).unwrap().judge(&moved_right_letter(Pt::new(0., 0.)).translate(Pt::new(0., 1.5)), &JOINS);
    assert!(r.join_px < 0.1, "{r:?}");
    assert!(r.passes(&JOINS), "{r:?}");
}

#[test]
fn letter_moved_against_its_neighbour_fails_on_join() {
    let r = Reference::new(&joined(), Scale(1.)).unwrap().judge(&moved_right_letter(Pt::new(0., 1.)), &JOINS);
    assert!((r.join_px - 1.).abs() < 0.1, "{r:?}");
    assert_eq!(r.failures(&JOINS), vec![Failure::Join], "{r:?}");
    assert!(r.passes(&LIMITS), "joins are unchecked without a join limit: {r:?}");
}

#[test]
fn letter_moved_apart_from_its_neighbour_fails_as_a_crack() {
    // The pieces overlap 0.25 px each way, so 0.75 px leaves a 0.25 px gap:
    // too thin for topology, but a light line through the stroke.
    let r = Reference::new(&joined(), Scale(1.)).unwrap().judge(&moved_right_letter(Pt::new(0.75, 0.)), &JOINS);
    assert_eq!(r.join_px, mushaf_glyphs::judge::FAR, "{r:?}");
    assert_eq!(r.failures(&JOINS), vec![Failure::Join], "{r:?}");
}

/// A 40 × 3 px bar whose top edge rises `bump` px over 3 px in its middle.
fn bumped(bump: f32) -> Outline {
    let pts = [(40., 0.), (40., 3.), (21.5, 3.), (20., 3. + bump), (18.5, 3.), (0., 3.), (0., 0.)];
    Outline(vec![Contour { start: Pt::new(0., 0.), segs: pts.map(|(x, y)| Seg::Line(Pt::new(x, y))).to_vec() }])
}

const RIPPLES: mushaf_glyphs::judge::Limits = mushaf_glyphs::judge::Limits { wobble_px: Some(0.25), ..LIMITS };

#[test]
fn moved_bar_has_no_ripple() {
    let r = Reference::new(&bumped(0.), Scale(1.)).unwrap().judge(&bumped(0.).translate(Pt::new(0.4, 0.7)), &RIPPLES);
    assert!(r.wobble_px < 0.05, "{r:?}");
    assert!(r.passes(&RIPPLES), "{r:?}");
}

#[test]
fn bump_in_a_straight_edge_fails_on_wobble() {
    let r = Reference::new(&bumped(0.), Scale(1.)).unwrap().judge(&bumped(0.8), &RIPPLES);
    assert!(r.wobble_px > 0.4, "{r:?}");
    assert!(r.failures(&RIPPLES).contains(&Failure::Wobble), "{r:?}");
    assert!(r.passes(&LIMITS), "ripples are unchecked without a wobble limit: {r:?}");
}

#[test]
fn dot_may_move_up_to_its_own_limit() {
    // The 3 px dot moved 1.5 px: past the 1 px body limit, within 2 px for marks.
    let moved = Outline(vec![rect(0., 0., 40., 3.), rect(19.5, 8., 22.5, 11.), rect(50., 0., 70., 20.), reversed(rect(55., 5., 65., 15.))]);
    let marks = mushaf_glyphs::judge::Limits { mark_shift_px: Some(2.), ..LIMITS };
    let r = judge(&word(3.), &moved);
    assert!(r.shift_px < 0.01 && (r.mark_shift_px - 1.5).abs() < 0.05, "{r:?}");
    assert!(r.failures(&LIMITS).contains(&Failure::Shift), "{r:?}");
    assert!(r.passes(&marks), "{r:?}");
}

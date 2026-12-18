//! The fixed review set: 40 words picked from the original by rules, so every
//! trial is looked at on the same words.

use crate::judge::Reference;
use crate::piece::pieces;
use crate::source::{Page, Word};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id {
    pub page: u16,
    pub row: u8,
    pub slot: u8,
}
impl Id {
    pub fn of(w: &Word) -> Self {
        Self { page: w.page, row: w.row, slot: w.slot }
    }
}

pub fn select(pages: &[Page]) -> Vec<(Id, &'static str)> {
    let all: Vec<(&Page, &Word)> = pages.iter().flat_map(|p| p.words.iter().map(move |w| (p, w))).collect();
    let mut chosen: Vec<(Id, &'static str)> = Vec::new();
    let mut seen = HashSet::new();
    let mut take = |ids: Vec<Id>, n: usize, why: &'static str, chosen: &mut Vec<(Id, &'static str)>| {
        for id in ids.into_iter().filter(|id| seen.insert(*id)).take(n) {
            chosen.push((id, why));
        }
    };
    // Most frequent texts, first occurrence each.
    let mut freq: HashMap<&str, (usize, Id)> = HashMap::new();
    for (_, w) in &all {
        freq.entry(&w.text).or_insert((0, Id::of(w))).0 += 1;
    }
    let mut top: Vec<_> = freq.values().copied().collect();
    top.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    take(top.iter().map(|t| t.1).collect(), 8, "frequent", &mut chosen);

    let by = |key: &dyn Fn(&Page, &Word) -> f32| -> Vec<Id> {
        let mut v: Vec<(f32, Id)> = all.iter().map(|(p, w)| (key(p, w), Id::of(w))).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        v.into_iter().map(|x| x.1).collect()
    };
    take(by(&|_, w| w.outline.0.len() as f32), 6, "most marks", &mut chosen);
    // Kashida: display advance per base letter.
    let letters = |w: &Word| w.text.chars().filter(|c| ('\u{621}'..='\u{64a}').contains(c) || *c == '\u{671}').count().max(1) as f32;
    take(by(&|p, w| w.advance * p.scale.0 / letters(w)), 6, "long kashida", &mut chosen);
    take(by(&|_, w| w.glyphs as f32), 4, "several glyphs", &mut chosen);
    let thin: Vec<(f32, Id)> = all
        .par_iter()
        .filter_map(|(p, w)| Some((Reference::new(&w.outline, p.scale)?.thinnest()?, Id::of(w))))
        .collect();
    let mut thin = thin;
    thin.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    take(thin.into_iter().map(|x| x.1).collect(), 6, "thinnest stroke", &mut chosen);
    take(
        by(&|p, w| {
            -pieces(&w.outline)
                .iter()
                .filter_map(|pc| pc.outline(&w.outline).bounds())
                .map(|b| b.width().max(b.height()) * p.scale.0)
                .fold(f32::INFINITY, f32::min)
        }),
        6,
        "smallest dot",
        &mut chosen,
    );
    let step = all.len() / 4;
    take((0..4).map(|k| Id::of(all[k * step + step / 2].1)).collect(), 4, "evenly spaced", &mut chosen);
    chosen
}

//! Reads the original Hifz book: 604 page fonts (QPC V2) and their layouts.
//! Every comparison in this crate is made against what this module loads.

use crate::outline::{Collector, Outline};
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const PAGES: u16 = 604;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
pub struct Location {
    pub surah: u8,
    pub ayah: u16,
    pub word: u16,
}

// Headings and basmalas use fonts shared by all pages, so only Text rows matter here.
#[derive(Deserialize)]
#[allow(dead_code)]
enum Line {
    Heading(u8),
    Basmala(String),
    Text(Vec<Json>),
}
#[derive(Deserialize)]
enum Json {
    Marker(String),
    Word {
        glyphs: String,
        at: Location,
        text: String,
    },
}

/// Pixels per font unit on the 1,200 px row Hifz draws, per page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale(pub f32);

#[derive(Clone, Debug)]
pub struct Word {
    pub page: u16,
    pub row: u8,
    /// Index among the row's tokens, markers included.
    pub slot: u8,
    pub at: Location,
    pub text: String,
    /// Number of font glyphs the word is drawn with.
    pub glyphs: u8,
    pub advance: f32,
    pub outline: Outline,
}

/// A verse-end marker drawn from the page font.
#[derive(Clone, Debug)]
pub struct Marker {
    pub row: u8,
    pub slot: u8,
    pub advance: f32,
    pub outline: Outline,
}

/// What the page font draws at one place of a text row.
#[derive(Clone, Copy)]
pub enum Token<'a> {
    Word(&'a Word),
    Marker(&'a Marker),
}
impl<'a> Token<'a> {
    pub fn place(self) -> (u8, u8) {
        match self {
            Token::Word(w) => (w.row, w.slot),
            Token::Marker(m) => (m.row, m.slot),
        }
    }
    pub fn advance(self) -> f32 {
        match self {
            Token::Word(w) => w.advance,
            Token::Marker(m) => m.advance,
        }
    }
    pub fn outline(self) -> &'a Outline {
        match self {
            Token::Word(w) => &w.outline,
            Token::Marker(m) => &m.outline,
        }
    }
}

pub struct Page {
    pub number: u16,
    pub scale: Scale,
    pub em: u16,
    /// Token count of each text row, in order; other rows use shared fonts.
    pub rows: Vec<u8>,
    pub words: Vec<Word>,
    pub markers: Vec<Marker>,
}
impl Page {
    /// Every token the page font draws, in row and slot order.
    pub fn tokens(&self) -> Vec<Token<'_>> {
        let mut all: Vec<Token> = self.words.iter().map(Token::Word).chain(self.markers.iter().map(Token::Marker)).collect();
        all.sort_by_key(|t| t.place());
        all
    }
}

/// Hifz's scale for a page: rows fill 1,120 px of the 1,200 px texture,
/// capped so glyphs fit a 124 px (178 on pages 1-2) step. Mirrors Hifz
/// src/page.rs.
pub fn page_scale(number: u16, widest_row: f32, em: u16) -> Scale {
    let step: f32 = if number <= 2 { 178. } else { 124. };
    Scale((1120. / widest_row).min(step * 0.76 / f32::from(em)))
}

pub struct Book(PathBuf);

impl Book {
    pub fn open(root: &Path) -> Result<Self> {
        ensure!(root.join("pages/1.json").exists(), "no Hifz book at {root:?}");
        Ok(Self(root.to_owned()))
    }
    /// `$MUSHAF_BOOK`, else Hifz's generated book next to this repo's
    /// author's checkout.
    pub fn default_root() -> PathBuf {
        std::env::var_os("MUSHAF_BOOK")
            .map_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("hifz/build/generated/book"), PathBuf::from)
    }

    pub fn page(&self, number: u16) -> Result<Page> {
        let base = self.0.join("pages").join(number.to_string());
        let lines: Vec<Line> = serde_json::from_slice(&fs::read(base.with_extension("json"))?)?;
        let font = rune_text_fonts::woff2::decode_woff2(&fs::read(base.with_extension("woff2"))?)
            .map_err(|e| anyhow!("page {number}: {e:?}"))?;
        let face = ttf_parser::Face::parse(&font, 0)?;
        // Hifz draws a run's glyphs right to left: the last code is leftmost.
        let run = |codes: &str| -> Result<(f32, Outline)> {
            let mut pen = Collector::new();
            for ch in codes.chars().rev() {
                let id = face.glyph_index(ch).context("missing glyph")?;
                face.outline_glyph(id, &mut pen);
                pen.dx += f32::from(face.glyph_hor_advance(id).context("missing advance")?);
            }
            ensure!(!pen.cubic, "cubic outline on page {number}");
            Ok((pen.dx, Outline(pen.contours)))
        };
        let mut widest = 0f32;
        let mut rows = Vec::new();
        let mut words = Vec::new();
        let mut markers = Vec::new();
        for (row, line) in lines.into_iter().enumerate() {
            let Line::Text(tokens) = line else { continue };
            let row: u8 = row.try_into()?;
            rows.push(tokens.len().try_into()?);
            let mut width = 0.;
            for (slot, token) in tokens.into_iter().enumerate() {
                let slot: u8 = slot.try_into()?;
                match token {
                    Json::Marker(codes) => {
                        let (advance, outline) = run(&codes)?;
                        width += advance;
                        markers.push(Marker { row, slot, advance, outline });
                    }
                    Json::Word { glyphs, at, text } => {
                        let (advance, outline) = run(&glyphs)?;
                        width += advance;
                        words.push(Word {
                            page: number,
                            row,
                            slot,
                            at,
                            text,
                            glyphs: glyphs.chars().count().try_into()?,
                            advance,
                            outline,
                        });
                    }
                }
            }
            widest = widest.max(width);
        }
        let em = face.units_per_em();
        Ok(Page {
            number,
            scale: page_scale(number, widest, em),
            em,
            rows,
            words,
            markers,
        })
    }

    pub fn pages(&self) -> Result<Vec<Page>> {
        (1..=PAGES).into_par_iter().map(|n| self.page(n)).collect()
    }
}

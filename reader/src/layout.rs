use crate::decompress;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
pub const PAGES: u16 = 604;
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Location {
    pub surah: u8,
    pub ayah: u16,
    pub word: u16,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub enum Piece {
    Word(Location, String),
    Marker,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Entry {
    pub advance: u16,
    pub piece: Piece,
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub enum Row {
    Heading(u8),
    Basmala,
    Text(Vec<Entry>),
}
impl Row {
    pub fn count(&self) -> usize {
        match self {
            Self::Heading(_) | Self::Basmala => 1,
            Self::Text(es) => es.len(),
        }
    }
}
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct Layout {
    pub em: u16,
    pub rows: Vec<Row>,
}
#[derive(PartialEq)]
pub struct Page {
    pub layout: Layout,
    pub paths: Vec<tiny_skia::Path>,
}

#[derive(Deserialize)]
enum Line {
    Title(u8),
    Basmala,
    Text(u16),
}
#[derive(Deserialize)]
struct Columns {
    rows: Vec<(u16, Vec<Line>)>,
    advances: Vec<[u8; 2]>,
    locations: Vec<ReferenceCode>,
    words: Vec<String>,
}
#[derive(Deserialize)]
enum ReferenceCode {
    Marker,
    Next,
    Start(Location),
}
fn successor(at: &Location) -> Option<Location> {
    Some(Location {
        word: at.word.checked_add(1)?,
        ..*at
    })
}

pub(super) fn read(data: &[u8]) -> Result<Vec<Layout>> {
    let columns = decompress::<Columns>(data)?;
    let mut advances = columns.advances.into_iter();
    let mut locations = columns.locations.into_iter();
    let mut words = columns.words.into_iter();
    let mut expected = None;
    let mut entry = || -> Result<Entry> {
        let advance = u16::from_le_bytes(advances.next().context("missing advance")?);
        let at = match locations.next().context("missing reference")? {
            ReferenceCode::Next => expected.take().context("unexpected continuation")?,
            ReferenceCode::Start(at) => at,
            ReferenceCode::Marker => {
                return Ok(Entry {
                    advance,
                    piece: Piece::Marker,
                });
            }
        };
        expected = successor(&at);
        let piece = Piece::Word(at, words.next().context("missing text")?);
        Ok(Entry { advance, piece })
    };
    let pages = columns
        .rows
        .into_iter()
        .map(|(em, lines)| {
            let rows = lines
                .into_iter()
                .map(|line| {
                    Ok(match line {
                        Line::Title(n) => Row::Heading(n),
                        Line::Basmala => Row::Basmala,
                        Line::Text(n) => Row::Text((0..n).map(|_| entry()).collect::<Result<_>>()?),
                    })
                })
                .collect::<Result<_>>()?;
            Ok(Layout { em, rows })
        })
        .collect::<Result<_>>()?;
    ensure!(
        advances.len() + locations.len() + words.len() == 0,
        "trailing layout entries"
    );
    Ok(pages)
}

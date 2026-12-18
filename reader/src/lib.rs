//! Random-access reader for the 604-page QGR3 Ornaments edition.
//! Open once, then request pages by their printed number (1 through 604).
mod codec;
mod drawing;
mod layout;
pub mod render;

use anyhow::{Context, Result, ensure};
use codec::Tables;
use drawing::{Artwork, Exact};
pub use layout::{Entry, Layout, Location, PAGES, Page, Piece, Row};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};

const LIMIT: usize = 16 << 20;
const HEADER: usize = 4 + 8 * (3 + PAGES as usize);

fn decompress<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let mut raw = Vec::new();
    brotli_decompressor::Decompressor::new(bytes, 65536)
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= LIMIT, "oversized shared block");
    let (value, rest) = postcard::take_from_bytes(&raw)?;
    ensure!(rest.is_empty(), "trailing shared data");
    Ok(value)
}

#[derive(Clone, Copy)]
struct Block {
    offset: u64,
    len: usize,
    crc: u32,
}
impl Block {
    fn read(&self, file: &mut (impl Read + Seek)) -> Result<Vec<u8>> {
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; self.len];
        file.read_exact(&mut bytes)?;
        ensure!(
            crc32fast::hash(&bytes) == self.crc,
            "archive checksum mismatch"
        );
        Ok(bytes)
    }
}

/// Shared layout, artwork and decoding tables. Page data stays on disk.
pub struct Book {
    file: Mutex<File>,
    pages: Vec<(Layout, Block)>,
    art: Artwork,
    tables: Tables,
    basmala: tiny_skia::Path,
}

impl Book {
    /// Open a trusted Ornaments archive. Other experimental formats are rejected.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut file = File::open(path)?;
        let mut header = [0; HEADER];
        file.read_exact(&mut header)?;
        let (magic, directory) = header.split_at(4);
        ensure!(magic == b"QGR3", "expected a QGR3 Ornaments archive");
        let mut offset = HEADER as u64;
        let entries = directory
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&[a, b, c, d, e, f, g, h]| {
                let len = u32::from_le_bytes([a, b, c, d]);
                ensure!(len as usize <= LIMIT, "oversized archive block");
                let block = Block {
                    offset,
                    len: len as usize,
                    crc: u32::from_le_bytes([e, f, g, h]),
                };
                offset += u64::from(len);
                Ok(block)
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(offset == file.metadata()?.len(), "incorrect archive length");
        let [layout, model, shared, pages @ ..] = entries.as_slice() else {
            anyhow::bail!("missing shared blocks")
        };
        let layouts = layout::read(&layout.read(&mut file)?)?;
        ensure!(layouts.len() == pages.len(), "incorrect page count");
        let (art, counts) = decompress::<(Artwork, Vec<Vec<u32>>)>(&model.read(&mut file)?)?;
        let basmala = decompress::<Exact>(&shared.read(&mut file)?)?.path()?;
        art.check()?;
        Ok(Self {
            file: Mutex::new(file),
            pages: layouts.into_iter().zip(pages.iter().copied()).collect(),
            art,
            tables: codec::tables(&counts)?,
            basmala,
        })
    }

    /// Read a page's text, verse references, advances and vector paths.
    pub fn page(&self, number: u16) -> Result<Page> {
        let index = number.checked_sub(1).context("pages start at 1")?;
        let (layout, block) = self
            .pages
            .get(usize::from(index))
            .context("page exceeds 604")?;
        let bytes = block.read(
            &mut *self
                .file
                .lock()
                .map_err(|_| anyhow::anyhow!("archive lock poisoned"))?,
        )?;
        let (prefix, stream) = bytes
            .split_first_chunk::<2>()
            .context("missing ornament index")?;
        let mut ornament = usize::from(u16::from_le_bytes(*prefix));
        let mut decoder = codec::Decoder::new(stream, &self.tables)?;
        let mut paths = Vec::new();
        for row in &layout.rows {
            match row {
                Row::Basmala => paths.push(self.basmala.clone()),
                Row::Heading(_) => paths.push(self.art.extra(&mut decoder, &mut ornament)?),
                Row::Text(entries) => {
                    for entry in entries {
                        paths.push(match entry.piece {
                            Piece::Marker => self.art.extra(&mut decoder, &mut ornament)?,
                            Piece::Word(..) => self.art.word(&mut decoder)?,
                        });
                    }
                }
            }
        }
        Ok(Page {
            layout: layout.clone(),
            paths,
        })
    }

    /// Render a complete page at the edition's 1200-pixel row width.
    pub fn render(&self, number: u16) -> Result<tiny_skia::Pixmap> {
        render::sheet(&render::rows(&self.page(number)?, number)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn page_block_rejects_corruption_and_truncation() -> Result<()> {
        let block = Block {
            offset: 1,
            len: 3,
            crc: crc32fast::hash(b"abc"),
        };
        assert_eq!(block.read(&mut Cursor::new(b"_abc"))?, b"abc");
        assert!(block.read(&mut Cursor::new(b"_abd")).is_err());
        assert!(block.read(&mut Cursor::new(b"_ab")).is_err());
        Ok(())
    }
}

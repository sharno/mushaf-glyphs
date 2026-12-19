use anyhow::{Context, Result};
use mushaf_glyphs_reader::Book;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let book = Book::open(args.next().context("archive path")?)?;
    let page = args.next().context("page number")?.parse()?;
    book.render(page)?
        .save_png(args.next().context("output PNG")?)?;
    Ok(())
}

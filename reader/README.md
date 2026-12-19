# mushaf-glyphs-reader

A standalone Rust reader for the 604-page Ornaments archive (QGR3, Boxes mode). Ship this crate and the trusted archive. No source fonts, encoder or learned models are needed.

```rust
use mushaf_glyphs_reader::Book;

let book = Book::open("mushaf-ornaments.qpc")?;
let image = book.render(226)?;
```

Open the book once. Shared artwork and layout stay in memory. Each request reads and checks only its own page block.

- `book.render(n)` returns a 1,200-pixel-wide `tiny_skia::Pixmap`.
- `book.page(n)` returns the text, locations, advances and vector paths for a custom renderer. Paths follow row order, one per text entry, heading or standalone basmala.

Page numbers run from 1 through 604. The decoded artwork preserves the saved edition's existing simplifications relative to the original fonts.

To write a PNG from this directory, run `cargo run --release --locked --example render -- ../mushaf-ornaments.qpc 226 page.png`. PNG support is enabled for the example only.

//! Registers arbitrary bytes as a font and prints text in it across several PDF pages twice,
//! which must give the same bytes, as the subsetter and the stream deflate run on each page.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::register_font;
use takumi_pdf::{PageMargins, PageOptions, PdfOptions};

fuzz_target!(|data: &[u8]| {
  let Some((fonts, style)) = register_font(data) else {
    return;
  };
  let lines: Vec<_> = (0..24)
    .map(|line| Node::text(format!("{line} Fuzz 字 é ﬁ ‍👍🏽")).with_style(style.clone()))
    .collect();
  let render = || {
    takumi_pdf::render(
      PdfOptions::builder()
        .node(Node::container(lines.clone()))
        .page(PageOptions {
          width: 200.0,
          height: 120.0,
          margin: PageMargins::uniform(8.0),
        })
        .fonts(&fonts)
        .build(),
    )
  };

  if let (Ok(first), Ok(second)) = (render(), render()) {
    assert_eq!(first, second, "a font printed twice gave two documents");
  }
});

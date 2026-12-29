//! Registers arbitrary bytes as a font and prints text in it across several PDF pages twice,
//! which must give the same bytes, as the subsetter and the stream deflate run on each page.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_pdf::{PageMargins, PageOptions, PdfOptions};

fuzz_target!(|data: &[u8]| {
  let mut fonts = Fonts::default();
  let Ok(families) = fonts.register(FontResource::new(data.to_vec())) else {
    return;
  };
  let Some(family) = families.first() else {
    return;
  };
  let family = family.name.to_string();
  let document = || {
    Node::container((0..24).map(|line| {
      Node::text(format!("{line} Fuzz 字 é ﬁ ‍👍🏽 {family}")).with_style(
        Style::default().with(StyleDeclaration::font_family(FontFamily::from_names([
          family.clone(),
        ]))),
      )
    }).collect::<Vec<_>>())
  };
  let render = || {
    takumi_pdf::render(
      PdfOptions::builder()
        .node(document())
        .page(PageOptions {
          width: 200.0,
          height: 120.0,
          margin: PageMargins::uniform(8.0),
        })
        .fonts(&fonts)
        .build(), &takumi_core::diagnostics::Warnings::empty())
  };

  if let (Ok(first), Ok(second)) = (render(), render()) {
    assert_eq!(first, second, "a font printed twice gave two documents");
  }
});

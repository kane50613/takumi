//! Parses arbitrary text as HTML and prints it to a PDF, with the CSS it holds.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::{FONTS, parse_document};
use takumi_pdf::PdfOptions;

fuzz_target!(|html: &str| {
  let Some((node, stylesheet)) = parse_document(html) else {
    return;
  };
  let options = PdfOptions::builder()
    .viewport(Viewport::new((96, 64)))
    .node(node)
    .fonts(&FONTS)
    .stylesheet(stylesheet.into())
    .build();

  let _ = takumi_pdf::render(options);
});

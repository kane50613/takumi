//! Parses arbitrary text as HTML and renders it, with the CSS it holds.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::{FONTS, parse_document};

fuzz_target!(|html: &str| {
  let Some((node, stylesheet)) = parse_document(html) else {
    return;
  };
  let options = RenderOptions::builder()
    .viewport(Viewport::new((96, 64)))
    .node(node)
    .fonts(&FONTS)
    .stylesheet(stylesheet.into())
    .build();

  let _ = takumi::render(options);
});

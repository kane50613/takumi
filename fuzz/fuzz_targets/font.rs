//! Registers arbitrary bytes as a font and draws the same text twice, the second time from the
//! glyph masks the first cached, which must give the same pixels.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::register_font;

fuzz_target!(|data: &[u8]| {
  let Some((fonts, style)) = register_font(data) else {
    return;
  };
  let node = Node::text("Fuzz 字 é ﬁ ‍👍🏽😀🎉").with_style(style);
  let render = || {
    takumi::render(
      RenderOptions::builder()
        .viewport(Viewport::new((96, 64)))
        .node(node.clone())
        .fonts(&fonts)
        .build(),
    )
    .map(|bitmap| bitmap.as_raw().to_vec())
  };

  if let (Ok(first), Ok(second)) = (render(), render()) {
    assert_eq!(first, second, "a cached glyph drew other pixels");
  }
});

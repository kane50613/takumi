//! Registers arbitrary bytes as a font and draws the same text twice, the second time from the
//! glyph mask cache, which must give the same pixels, so no two masks share a cache key.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;

fuzz_target!(|data: &[u8]| {
  let mut fonts = Fonts::default();
  let Ok(families) = fonts.register(FontResource::new(data.to_vec())) else {
    return;
  };
  let Some(family) = families.first() else {
    return;
  };
  let node = Node::text(format!("Fuzz 字 é ﬁ ‍👍🏽😀🎉 {}", family.name)).with_style(
    Style::default().with(StyleDeclaration::font_family(FontFamily::from_names([
      family.name.to_string(),
    ]))),
  );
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

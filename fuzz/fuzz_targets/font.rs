//! Registers arbitrary bytes as a font and draws text with it twice. The second time reads the
//! glyphs the first cached, and must give the same pixels and the same PDF.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::render;

fuzz_target!(|data: &[u8]| {
  let mut fonts = Fonts::default();
  let Ok(families) = fonts.register(FontResource::new(data.to_vec())) else {
    return;
  };
  let Some(family) = families.first() else {
    return;
  };
  let node = Node::text("Fuzz 字 é ﬁ ‍👍🏽😀🎉").with_style(Style::default().with(
    StyleDeclaration::font_family(FontFamily::from_names([family.name.to_string()])),
  ));
  let draw = || render(node.clone(), StyleSheet::default(), &fonts, 0);

  assert!(draw() == draw(), "the same text drew differently twice");
});

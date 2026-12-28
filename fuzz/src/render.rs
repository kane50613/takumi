//! What the targets that render documents share.

use std::sync::LazyLock;

use takumi::prelude::*;

/// The one font documents are drawn with.
pub static FONTS: LazyLock<Fonts> = LazyLock::new(|| {
  let mut fonts = Fonts::default();
  let _ = fonts.register(FontResource::new(
    &include_bytes!("../../assets/fonts/geist/geist-latin-wght-300-800.ttf")[..],
  ));
  fonts
});

/// Parses `html` into its tree and the CSS it holds.
pub fn parse_document(html: &str) -> Option<(Node, StyleSheet)> {
  let parsed = takumi::parse_html(html, FromHtmlOptions::default()).ok()?;
  let stylesheet = StyleSheet::parse_loosy(&parsed.css.join("\n"));

  Some((parsed.node, stylesheet))
}

/// Registers `data` as a font, with a style that selects its first family.
pub fn register_font(data: &[u8]) -> Option<(Fonts, Style)> {
  let mut fonts = Fonts::default();
  let families = fonts.register(FontResource::new(data.to_vec())).ok()?;
  let family = families.first()?.name.to_string();
  let style = Style::default().with(StyleDeclaration::font_family(FontFamily::from_names([
    family,
  ])));

  Some((fonts, style))
}

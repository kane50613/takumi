//! Parses arbitrary text as HTML with the CSS it holds, and draws it.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use takumi::prelude::*;
use takumi_fuzz::render::render;

static FONTS: LazyLock<Fonts> = LazyLock::new(|| {
  let mut fonts = Fonts::default();
  let _ = fonts.register(FontResource::new(
    &include_bytes!("../../assets/fonts/geist/geist-latin-wght-300-800.ttf")[..],
  ));
  fonts
});

fuzz_target!(|html: &str| {
  let Ok(parsed) = takumi::parse_html(html, FromHtmlOptions::default()) else {
    return;
  };
  let stylesheet = StyleSheet::parse_loosy(&parsed.css.join("\n"));

  render(parsed.node, stylesheet, &FONTS, 0);
});

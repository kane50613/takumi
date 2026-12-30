//! Blink's [`TextFitScale`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/text_fit_scale.h).

use std::{
  fmt::{self, Debug, Formatter},
  rc::Rc,
};

use crate::fonts::font::Font;

/// Blink's `TextFitScale`: how `text-fit` scales a text item, or by its first text the block metrics
/// of a box, Blink's `TextFitBlockScale`.
#[derive(Clone)]
pub(crate) struct TextFitScale {
  pub(crate) scale: f32,
  /// The font the item reshaped with, for a `letter-spacing` or `word-spacing` the scale must not
  /// grow.
  pub(crate) font: Option<Rc<Font>>,
}

impl Debug for TextFitScale {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.debug_struct("TextFitScale")
      .field("scale", &self.scale)
      .field(
        "font_size",
        &self
          .font
          .as_ref()
          .map(|font| font.description.fallback.computed_size),
      )
      .finish()
  }
}

impl Default for TextFitScale {
  fn default() -> Self {
    Self {
      scale: 1.0,
      font: None,
    }
  }
}

impl TextFitScale {
  /// Blink's `TotalScale`: the paint scale, times the scaled font's size against `original_font`'s.
  pub(crate) fn total_scale(&self, original_font: &Font) -> f32 {
    let size = |font: &Font| font.description.fallback.computed_size;

    match &self.font {
      Some(font) if size(original_font) > 0.0 => size(font) / size(original_font) * self.scale,
      _ => self.scale,
    }
  }
}

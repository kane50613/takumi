//! Blink's [`FontFallbackPriority`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/font_fallback_priority.h).

/// Which fonts a run of text falls back through: text fonts, or emoji fonts first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum FontFallbackPriority {
  /// Text that is not a symbol.
  #[default]
  Text,
  /// Emoji in text presentation by variation selector 15.
  TextBySelector,
  /// Emoji in emoji presentation.
  Emoji,
  /// Emoji in emoji presentation by variation selector 16.
  EmojiBySelector,
}

impl FontFallbackPriority {
  /// Blink's `IsNonTextFallbackPriority`.
  pub(crate) fn is_non_text(self) -> bool {
    self != Self::Text
  }

  /// Whether the run is in emoji presentation.
  pub(crate) fn is_emoji(self) -> bool {
    matches!(self, Self::Emoji | Self::EmojiBySelector)
  }
}

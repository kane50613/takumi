use serde::Deserialize;

use crate::style::impl_css_enum;

/// Defines the direction of layout.
#[derive(Default, Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
  /// The layout direction is left-to-right.
  #[default]
  Ltr,
  /// The layout direction is right-to-left.
  Rtl,
}

impl Direction {
  /// The keyword, as the `dir` attribute spells it.
  pub(crate) fn as_str(self) -> &'static str {
    match self {
      Self::Ltr => "ltr",
      Self::Rtl => "rtl",
    }
  }

  /// The physical `(start, end)` inline sides, given as `left` and `right`.
  pub(crate) fn inline_sides<T>(self, left: T, right: T) -> (T, T) {
    match self {
      Self::Ltr => (left, right),
      Self::Rtl => (right, left),
    }
  }

  /// The paragraph embedding level of this base direction, as UAX #9 numbers it.
  pub(crate) fn bidi_level(self) -> u8 {
    match self {
      Self::Ltr => 0,
      Self::Rtl => 1,
    }
  }
}

impl_css_enum!(
  Direction,
  "ltr" => Direction::Ltr,
  "rtl" => Direction::Rtl
);

use crate::style::{Direction, impl_css_enum, tw::TailwindPropertyParser};

impl TailwindPropertyParser for TextAlign {}

/// The `text-align` property.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum TextAlign {
  /// Aligns inline content to the left edge of the line box
  Left,
  /// Aligns inline content to the right edge of the line box
  Right,
  /// Centers inline content within the line box
  Center,
  /// Expands inline content to fill the entire line box
  Justify,
  /// Aligns inline content to the start edge of the line box (language-dependent)
  #[default]
  Start,
  /// Aligns inline content to the end edge of the line box (language-dependent)
  End,
  /// Blink's `-internal-center` for `th`: centers unless the parent's `text-align` is not the
  /// initial value, which it takes instead, so no computed style holds it. Approximate: Blink
  /// parses it only in the user-agent stylesheet, and an author may write it here too.
  InternalCenter,
  /// `left`, which also places block children whose margins are not `auto`.
  WebkitLeft,
  /// `right`, which also places block children whose margins are not `auto`.
  WebkitRight,
  /// `center`, which also places block children whose margins are not `auto`.
  WebkitCenter,
}

impl_css_enum!(
  TextAlign,
  "left" => TextAlign::Left,
  "right" => TextAlign::Right,
  "center" => TextAlign::Center,
  "justify" => TextAlign::Justify,
  "start" => TextAlign::Start,
  "end" => TextAlign::End,
  "-internal-center" => TextAlign::InternalCenter,
  "-webkit-left" => TextAlign::WebkitLeft,
  "-webkit-right" => TextAlign::WebkitRight,
  "-webkit-center" => TextAlign::WebkitCenter
);

impl TextAlign {
  /// The alignment of a line: the physical side `start` and `end` name under `direction`, and
  /// the plain keyword of a `-webkit-` one.
  pub(crate) fn resolve(self, direction: Direction) -> Self {
    match (self, direction) {
      (Self::Start, Direction::Ltr) | (Self::End, Direction::Rtl) => Self::Left,
      (Self::Start, Direction::Rtl) | (Self::End, Direction::Ltr) => Self::Right,
      (Self::WebkitLeft, _) => Self::Left,
      (Self::WebkitRight, _) => Self::Right,
      (Self::WebkitCenter, _) => Self::Center,
      (align, _) => align,
    }
  }
}

use cssparser::match_ignore_ascii_case;

use crate::style::{impl_css_enum, tw::TailwindPropertyParser};

/// Defines how the background is clipped.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum BackgroundClip {
  /// The background extends to the outside edge of the border
  #[default]
  BorderBox,
  /// The background extends to the outside edge of the padding
  PaddingBox,
  /// The background extends to the inside edge of the content box
  ContentBox,
  /// The background extends to the outside edge of the text
  Text,
  /// The background extends to the outside edge of the border area
  BorderArea,
}

impl_css_enum!(
  BackgroundClip,
  "border-box" => BackgroundClip::BorderBox,
  "padding-box" => BackgroundClip::PaddingBox,
  "content-box" => BackgroundClip::ContentBox,
  "text" => BackgroundClip::Text,
  "border-area" => BackgroundClip::BorderArea
);

impl TailwindPropertyParser for BackgroundClip {
  fn parse_tw(token: &str) -> Option<Self> {
    match_ignore_ascii_case! {token,
      "border" => Some(BackgroundClip::BorderBox),
      "padding" => Some(BackgroundClip::PaddingBox),
      "content" => Some(BackgroundClip::ContentBox),
      "text" => Some(BackgroundClip::Text),
      _ => None,
    }
  }
}

/// Defines the positioning area that `background-position` and `background-size`
/// resolve against.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum BackgroundOrigin {
  /// Position against the border box.
  BorderBox,
  /// Position against the padding box.
  #[default]
  PaddingBox,
  /// Position against the content box.
  ContentBox,
}

impl_css_enum!(
  BackgroundOrigin,
  "border-box" => BackgroundOrigin::BorderBox,
  "padding-box" => BackgroundOrigin::PaddingBox,
  "content-box" => BackgroundOrigin::ContentBox
);

impl TailwindPropertyParser for BackgroundOrigin {
  fn parse_tw(token: &str) -> Option<Self> {
    match_ignore_ascii_case! {token,
      "border" => Some(BackgroundOrigin::BorderBox),
      "padding" => Some(BackgroundOrigin::PaddingBox),
      "content" => Some(BackgroundOrigin::ContentBox),
      _ => None,
    }
  }
}

impl From<BackgroundClip> for Option<BackgroundOrigin> {
  fn from(clip: BackgroundClip) -> Self {
    match clip {
      BackgroundClip::BorderBox => Some(BackgroundOrigin::BorderBox),
      BackgroundClip::PaddingBox => Some(BackgroundOrigin::PaddingBox),
      BackgroundClip::ContentBox => Some(BackgroundOrigin::ContentBox),
      BackgroundClip::Text | BackgroundClip::BorderArea => None,
    }
  }
}

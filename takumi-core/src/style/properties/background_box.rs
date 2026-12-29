use crate::style::impl_css_enum;

impl_css_enum! {
  /// Defines how the background is clipped.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum BackgroundClip {
    /// The background extends to the outside edge of the border
    #[default]
    BorderBox => "border-box",
    /// The background extends to the outside edge of the padding
    PaddingBox => "padding-box",
    /// The background extends to the inside edge of the content box
    ContentBox => "content-box",
    /// The background extends to the outside edge of the text
    Text => "text",
    /// The background extends to the outside edge of the border area
    BorderArea => "border-area",
  }
}

impl_css_enum! {
  /// Defines the positioning area that `background-position` and `background-size`
  /// resolve against.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum BackgroundOrigin {
    /// Position against the border box.
    BorderBox => "border-box",
    /// Position against the padding box.
    #[default]
    PaddingBox => "padding-box",
    /// Position against the content box.
    ContentBox => "content-box",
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

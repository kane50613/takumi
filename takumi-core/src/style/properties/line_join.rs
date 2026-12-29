use crate::style::{impl_css_enum, tw::TailwindPropertyParser};

impl TailwindPropertyParser for LineJoin {}

impl_css_enum! {
  /// Defines how the corners of text strokes are rendered.
  #[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
  pub enum LineJoin {
    /// The corners are sharp and pointed.
    #[default]
    Miter => "miter",
    /// The corners are rounded.
    Round => "round",
    /// The corners are cut off at a 45-degree angle.
    Bevel => "bevel",
  }
}

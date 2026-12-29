use crate::style::{impl_css_enum, tw::TailwindPropertyParser};

// These parse Tailwind tokens straight through their `FromCss` value parser.
impl TailwindPropertyParser for ObjectFit {}

impl_css_enum! {
  /// The `object-fit` property.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  pub enum ObjectFit {
    /// The replaced content is sized to fill the element's content box exactly, without maintaining aspect ratio
    #[default]
    Fill => "fill",
    /// The replaced content is scaled to maintain its aspect ratio while fitting within the element's content box
    Contain => "contain",
    /// The replaced content is sized to maintain its aspect ratio while filling the element's entire content box
    Cover => "cover",
    /// The content is sized as if none or contain were specified, whichever would result in a smaller concrete object size
    ScaleDown => "scale-down",
    /// The replaced content is not resized and maintains its intrinsic dimensions
    None => "none",
  }
}

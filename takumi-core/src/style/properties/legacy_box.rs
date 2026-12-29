use crate::style::{AlignItems, FlexDirection, JustifyContent, impl_css_enum};

/// Legacy `-webkit-box-orient`: the axis of a `display: -webkit-box`, which ignores `flex-direction`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum BoxOrient {
  /// `horizontal` or `inline-axis`: children flow as a row.
  #[default]
  Horizontal,
  /// `vertical` or `block-axis`: children flow as a column.
  Vertical,
}

impl_css_enum!(
  BoxOrient,
  "horizontal" | "inline-axis" => BoxOrient::Horizontal,
  "vertical" | "block-axis" => BoxOrient::Vertical
);

/// Legacy `-webkit-box-pack` main-axis alignment, lowered to `justify-content`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum BoxPack {
  /// `start`: pack children at the main-axis start.
  Start,
  /// `end`: pack children at the main-axis end.
  End,
  /// `center`: pack children at the main-axis center.
  Center,
  /// `justify`: distribute children with space between them.
  Justify,
}

impl_css_enum!(
  BoxPack,
  "start" => BoxPack::Start,
  "end" => BoxPack::End,
  "center" => BoxPack::Center,
  "justify" => BoxPack::Justify
);

/// Legacy `-webkit-box-align` cross-axis alignment, lowered to `align-items`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum BoxAlign {
  /// `start`: align children at the cross-axis start.
  Start,
  /// `end`: align children at the cross-axis end.
  End,
  /// `center`: align children at the cross-axis center.
  Center,
  /// `baseline`: align children on their text baseline.
  Baseline,
  /// `stretch`: stretch children across the cross axis.
  Stretch,
}

impl_css_enum!(
  BoxAlign,
  "start" => BoxAlign::Start,
  "end" => BoxAlign::End,
  "center" => BoxAlign::Center,
  "baseline" => BoxAlign::Baseline,
  "stretch" => BoxAlign::Stretch
);

impl From<BoxOrient> for FlexDirection {
  fn from(orient: BoxOrient) -> Self {
    match orient {
      BoxOrient::Horizontal => FlexDirection::Row,
      BoxOrient::Vertical => FlexDirection::Column,
    }
  }
}

impl From<BoxPack> for JustifyContent {
  fn from(pack: BoxPack) -> Self {
    match pack {
      BoxPack::Start => JustifyContent::FlexStart,
      BoxPack::End => JustifyContent::FlexEnd,
      BoxPack::Center => JustifyContent::Center,
      BoxPack::Justify => JustifyContent::SpaceBetween,
    }
  }
}

impl From<BoxAlign> for AlignItems {
  fn from(align: BoxAlign) -> Self {
    match align {
      BoxAlign::Start => AlignItems::FlexStart,
      BoxAlign::End => AlignItems::FlexEnd,
      BoxAlign::Center => AlignItems::Center,
      BoxAlign::Baseline => AlignItems::Baseline,
      BoxAlign::Stretch => AlignItems::Stretch,
    }
  }
}

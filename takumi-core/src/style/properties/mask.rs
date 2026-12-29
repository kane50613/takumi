use cssparser::Parser;

use crate::{
  layout::background_image_geometry::FillLayerType,
  style::{
    FromCss, ParseMode, ParseResult, impl_comma_list_from_css, impl_css_enum,
    properties::{background::parse_layer, *},
  },
};

impl_css_enum! {
  /// Blink's `CompositingOperator`: how a mask layer meets the layers below it.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  #[non_exhaustive]
  pub enum CompositeOperator {
    /// `add`, `source-over`.
    #[default]
    SourceOver => "add" | "source-over",
    /// `subtract`, `source-out`.
    SourceOut => "subtract" | "source-out",
    /// `intersect`, `source-in`.
    SourceIn => "intersect" | "source-in",
    /// `exclude`, `xor`.
    Xor => "exclude" | "xor",
    /// `clear`.
    Clear => "clear",
    /// `copy`.
    Copy => "copy",
    /// `source-atop`.
    SourceAtop => "source-atop",
    /// `destination-over`.
    DestinationOver => "destination-over",
    /// `destination-in`.
    DestinationIn => "destination-in",
    /// `destination-out`.
    DestinationOut => "destination-out",
    /// `destination-atop`.
    DestinationAtop => "destination-atop",
    /// `plus-lighter`.
    PlusLighter => "plus-lighter",
  }
}

// Approximate: Blink takes the first four names in `mask-composite` alone and the others in
// `-webkit-mask-composite` alone. Both properties take both here.
impl_css_enum!(
  CompositeOperator,
  "add" | "source-over" => CompositeOperator::SourceOver,
  "subtract" | "source-out" => CompositeOperator::SourceOut,
  "intersect" | "source-in" => CompositeOperator::SourceIn,
  "exclude" | "xor" => CompositeOperator::Xor,
  "clear" => CompositeOperator::Clear,
  "copy" => CompositeOperator::Copy,
  "source-atop" => CompositeOperator::SourceAtop,
  "destination-over" => CompositeOperator::DestinationOver,
  "destination-in" => CompositeOperator::DestinationIn,
  "destination-out" => CompositeOperator::DestinationOut,
  "destination-atop" => CompositeOperator::DestinationAtop,
  "plus-lighter" => CompositeOperator::PlusLighter
);

impl CompositeOperator {
  /// The alpha of `source` composited with this operator over `destination`.
  pub fn alpha(self, source: u8, destination: u8) -> u8 {
    let (s, d) = (u32::from(source), u32::from(destination));
    let (of_source, of_destination) = match self {
      Self::Clear => (0, 0),
      Self::Copy => (255, 0),
      Self::SourceOver => (255, 255 - s),
      Self::SourceOut => (255 - d, 0),
      Self::SourceIn => (d, 0),
      Self::Xor => (255 - d, 255 - s),
      Self::SourceAtop => (d, 255 - s),
      Self::DestinationOver => (255 - d, 255),
      Self::DestinationIn => (0, s),
      Self::DestinationOut => (0, 255 - s),
      Self::DestinationAtop => (255 - d, s),
      Self::PlusLighter => (255, 255),
    };

    ((s * of_source + d * of_destination + 127) / 255).min(255) as u8
  }
}

/// A list of `mask-composite` operators, one per layer.
pub type CompositeOperators = Box<[CompositeOperator]>;

impl_comma_list_from_css!(CompositeOperators, CompositeOperator);

impl_css_enum! {
  /// A `mask-clip` or `mask-origin` box. The SVG names take the CSS box Blink gives them.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  #[non_exhaustive]
  pub enum MaskBox {
    /// `border-box`, `stroke-box`, `view-box`.
    #[default]
    BorderBox => "border-box" | "stroke-box" | "view-box",
    /// `padding-box`.
    PaddingBox => "padding-box",
    /// `content-box`, `fill-box`.
    ContentBox => "content-box" | "fill-box",
  }
}

impl From<MaskBox> for BackgroundClip {
  fn from(value: MaskBox) -> Self {
    match value {
      MaskBox::BorderBox => Self::BorderBox,
      MaskBox::PaddingBox => Self::PaddingBox,
      MaskBox::ContentBox => Self::ContentBox,
    }
  }
}

impl From<MaskBox> for BackgroundOrigin {
  fn from(value: MaskBox) -> Self {
    match value {
      MaskBox::BorderBox => Self::BorderBox,
      MaskBox::PaddingBox => Self::PaddingBox,
      MaskBox::ContentBox => Self::ContentBox,
    }
  }
}

/// A list of `mask-clip` or `mask-origin` boxes, one per layer.
pub type MaskBoxes = Box<[MaskBox]>;

impl_comma_list_from_css!(MaskBoxes, MaskBox);

/// One layer of the `mask` shorthand.
#[derive(Debug, Clone, PartialEq)]
pub struct MaskLayer {
  /// `mask-image`.
  pub image: BackgroundImage,
  /// `mask-position`.
  pub position: PositionValue,
  /// `mask-size`.
  pub size: BackgroundSize,
  /// `mask-repeat`.
  pub repeat: BackgroundRepeat,
  /// `mask-clip`.
  pub clip: MaskBox,
  /// `mask-origin`.
  pub origin: MaskBox,
  /// `mask-composite`.
  pub composite: CompositeOperator,
}

impl<'i> FromCss<'i> for MaskLayer {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let values = parse_layer(input, mode, FillLayerType::Mask)?;
    let mask_box = |value: Option<BackgroundOrigin>| match value {
      Some(BackgroundOrigin::PaddingBox) => MaskBox::PaddingBox,
      Some(BackgroundOrigin::ContentBox) => MaskBox::ContentBox,
      _ => MaskBox::BorderBox,
    };

    Ok(Self {
      image: values.image.unwrap_or_default(),
      position: values.position.unwrap_or_default(),
      size: values.size.unwrap_or_default(),
      repeat: values.repeat.unwrap_or_default(),
      clip: mask_box(values.clip.and_then(Option::<BackgroundOrigin>::from)),
      origin: mask_box(values.origin),
      composite: values.composite.unwrap_or_default(),
    })
  }

  const VALID_TOKENS: &'static [&'static str] =
    &["<image>", "<position>", "<repeat>", "<box>", "<composite>"];
}

/// The layers of the `mask` shorthand.
pub type MaskLayers = Box<[MaskLayer]>;

impl_comma_list_from_css!(MaskLayers, MaskLayer);

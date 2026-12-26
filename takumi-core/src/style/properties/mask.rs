use cssparser::Parser;

use crate::style::{
  FromCss, ParseMode, ParseResult, impl_comma_list_from_css, impl_css_enum, properties::*,
  unexpected_token,
};

/// Blink's `CompositingOperator`: how a mask layer meets the layers below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum CompositeOperator {
  /// `add`, `source-over`.
  #[default]
  SourceOver,
  /// `subtract`, `source-out`.
  SourceOut,
  /// `intersect`, `source-in`.
  SourceIn,
  /// `exclude`, `xor`.
  Xor,
  /// `clear`.
  Clear,
  /// `copy`.
  Copy,
  /// `source-atop`.
  SourceAtop,
  /// `destination-over`.
  DestinationOver,
  /// `destination-in`.
  DestinationIn,
  /// `destination-out`.
  DestinationOut,
  /// `destination-atop`.
  DestinationAtop,
  /// `plus-lighter`.
  PlusLighter,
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

/// A list of `mask-clip` or `mask-origin` boxes, one per layer.
pub type BackgroundOrigins = Box<[BackgroundOrigin]>;

impl_comma_list_from_css!(BackgroundOrigins, BackgroundOrigin);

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
  pub clip: BackgroundOrigin,
  /// `mask-origin`.
  pub origin: BackgroundOrigin,
  /// `mask-composite`.
  pub composite: CompositeOperator,
}

impl<'i> FromCss<'i> for MaskLayer {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let mut image = None;
    let mut position = None;
    let mut size = None;
    let mut repeat = None;
    let mut origin = None;
    let mut clip = None;
    let mut box_count = 0u8;
    let mut composite = None;

    while !input.is_exhausted() && !next_is_comma(input) {
      if position.is_none()
        && let Ok(value) =
          input.try_parse(|input| PositionValue::parse(input, PositionSyntax::Background, mode))
      {
        position = Some(value);
        size = input
          .try_parse(|input| {
            input.expect_delim('/')?;
            BackgroundSize::from_css_in(input, mode)
          })
          .ok();
        continue;
      }

      if image.is_none()
        && let Ok(value) = input.try_parse(|input| BackgroundImage::from_css_in(input, mode))
      {
        image = Some(value);
        continue;
      }

      if repeat.is_none()
        && let Ok(value) = input.try_parse(BackgroundRepeat::from_css)
      {
        repeat = Some(value);
        continue;
      }

      // The first `<box>` sets `mask-origin` and `mask-clip`, a second `mask-clip` alone.
      if box_count < 2
        && let Ok(value) = input.try_parse(BackgroundOrigin::from_css)
      {
        if box_count == 0 {
          origin = Some(value);
        }
        clip = Some(value);
        box_count += 1;
        continue;
      }

      if composite.is_none()
        && let Ok(value) = input.try_parse(CompositeOperator::from_css)
      {
        composite = Some(value);
        continue;
      }

      return Err(unexpected_token!(input.next()?,));
    }

    Ok(Self {
      image: image.unwrap_or_default(),
      position: position.unwrap_or_default(),
      size: size.unwrap_or_default(),
      repeat: repeat.unwrap_or_default(),
      clip: clip.unwrap_or(BackgroundOrigin::BorderBox),
      origin: origin.unwrap_or(BackgroundOrigin::BorderBox),
      composite: composite.unwrap_or_default(),
    })
  }

  const VALID_TOKENS: &'static [&'static str] =
    &["<image>", "<position>", "<repeat>", "<box>", "<composite>"];
}

/// The layers of the `mask` shorthand.
pub type MaskLayers = Box<[MaskLayer]>;

impl_comma_list_from_css!(MaskLayers, MaskLayer);

use std::{array, fmt};

use cssparser::Parser;

use crate::style::{
  AbsoluteColor, Animatable, ColorInput, CssExpectedMessage, FromCss, Length, MakeComputed,
  ParseMode, ParseResult, Sides, SizingContext, SpacePair, ToCss, impl_css_enum,
  impl_length_variant, tw::TailwindPropertyParser, unexpected_token,
};

/// CSSWG `<line-width>` keyword (`thin | medium | thick`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LineWidthKeyword {
  /// `thin`, resolves to 1px.
  Thin,
  /// `medium`, resolves to 3px (initial value of `border-width`/`outline-width`).
  #[default]
  Medium,
  /// `thick`, resolves to 5px.
  Thick,
}

impl_css_enum!(
  LineWidthKeyword,
  "thin" => LineWidthKeyword::Thin,
  "medium" => LineWidthKeyword::Medium,
  "thick" => LineWidthKeyword::Thick,
);

/// A `<line-width>` kept as the length it computes to, as Blink's `ConsumeLineWidth` reads
/// `-webkit-text-stroke-width`.
pub(crate) fn parse_line_width_length<'i>(
  input: &mut Parser<'i>,
  mode: ParseMode,
) -> ParseResult<'i, Option<Length>> {
  if let Ok(keyword) = input.try_parse(LineWidthKeyword::from_css) {
    return Ok(Some(keyword.into()));
  }
  Option::<Length>::from_css_in(input, mode)
}

impl From<LineWidthKeyword> for Length {
  fn from(keyword: LineWidthKeyword) -> Self {
    Length::Px(match keyword {
      LineWidthKeyword::Thin => 1.0,
      LineWidthKeyword::Medium => 3.0,
      LineWidthKeyword::Thick => 5.0,
    })
  }
}

/// A `<line-width>`: `thin`, `medium`, `thick`, or a `<length>`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum LineWidth {
  /// A `thin | medium | thick` keyword.
  Keyword(LineWidthKeyword),
  /// An explicit length.
  Length(Length),
}

impl Default for LineWidth {
  fn default() -> Self {
    Self::Keyword(LineWidthKeyword::Medium)
  }
}

impl From<Length> for LineWidth {
  fn from(length: Length) -> Self {
    Self::Length(length)
  }
}

impl From<LineWidth> for Length {
  fn from(width: LineWidth) -> Self {
    match width {
      LineWidth::Keyword(keyword) => keyword.into(),
      LineWidth::Length(length) => length,
    }
  }
}

impl<'i> FromCss<'i> for LineWidth {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(keyword) = input.try_parse(LineWidthKeyword::from_css) {
      return Ok(Self::Keyword(keyword));
    }

    Ok(Self::Length(Length::from_css_in(input, mode)?))
  }

  const VALID_TOKENS: &'static [&'static str] = &["thin", "medium", "thick", "<length>"];
}

impl LineWidth {
  /// The used width in device pixels, snapped as a border width.
  pub(crate) fn to_used_px(&self, sizing: &SizingContext) -> f32 {
    match self {
      Self::Keyword(keyword) => Length::from(*keyword).to_border_px(sizing, 0.0),
      Self::Length(length) => length.to_border_px(sizing, 0.0),
    }
  }
}

impl_length_variant!(NonNegative for LineWidth);
impl_length_variant!(MakeComputed for LineWidth);

impl Animatable for LineWidth {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    *self = Self::Length(Length::interpolated(
      &Length::from(from.clone()),
      &Length::from(to.clone()),
      progress,
      sizing,
      current_color,
    ));
  }
}

impl TailwindPropertyParser for LineWidth {
  fn parse_tw(token: &str) -> Option<Self> {
    token
      .parse::<f32>()
      .ok()
      .map(|value| Self::Length(Length::Px(value)))
  }
}

impl ToCss for LineWidth {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Keyword(keyword) => keyword.to_css(dest),
      Self::Length(length) => length.to_css(dest),
    }
  }
}

/// Parsed `border` value.
#[derive(Debug, Default, Clone, PartialEq)]
#[non_exhaustive]
pub struct Border {
  /// Border width.
  pub width: LineWidth,
  /// Border style.
  pub style: BorderStyle,
  /// Border color.
  pub color: ColorInput,
}

impl<'i> FromCss<'i> for Border {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let mut width = None;
    let mut style = None;
    let mut color = None;

    while !input.is_exhausted() {
      if let Ok(value) = input.try_parse(|input| LineWidth::from_css_in(input, mode)) {
        width = Some(value);
        continue;
      }

      if let Ok(value) = input.try_parse(BorderStyle::from_css) {
        style = Some(value);
        continue;
      }

      if let Ok(value) = input.try_parse(ColorInput::from_css) {
        color = Some(value);
        continue;
      }

      return Err(unexpected_token!(input.next()?,));
    }

    Ok(Border {
      width: width.unwrap_or_default(),
      style: style.unwrap_or_default(),
      color: color.unwrap_or_default(),
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<length>", "<border-style>", "<color>"];
}

impl MakeComputed for Border {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.width.make_computed(sizing);
  }
}

impl TailwindPropertyParser for BorderStyle {}

/// The `border-radius` property, each corner with its own horizontal and vertical radius.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BorderRadius(pub Sides<SpacePair<Length>>);

impl From<f32> for BorderRadius {
  fn from(value: f32) -> Self {
    Self(Sides(array::from_fn(|_| {
      SpacePair::from_single(Length::Px(value))
    })))
  }
}

impl MakeComputed for BorderRadius {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.0.make_computed(sizing);
  }
}

impl Animatable for BorderRadius {
  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    self
      .0
      .interpolate(&from.0, &to.0, progress, sizing, current_color);
  }
}

impl<'i> FromCss<'i> for BorderRadius {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let widths: Sides<Length> = Sides::from_css_in(input, mode)?;

    let heights = if input.try_parse(|input| input.expect_delim('/')).is_ok() {
      Sides::from_css_in(input, mode)?
    } else {
      widths.clone()
    };
    let [top_left, top_right, bottom_right, bottom_left] = heights.0;
    let [
      width_top_left,
      width_top_right,
      width_bottom_right,
      width_bottom_left,
    ] = widths.0;

    Ok(BorderRadius(Sides([
      SpacePair::from_pair(width_top_left, top_left),
      SpacePair::from_pair(width_top_right, top_right),
      SpacePair::from_pair(width_bottom_right, bottom_right),
      SpacePair::from_pair(width_bottom_left, bottom_left),
    ])))
  }

  const EXPECT_MESSAGE: CssExpectedMessage = CssExpectedMessage::BorderRadius;

  const VALID_TOKENS: &'static [&'static str] = &["<length>"];
}

/// Represents border style options.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum BorderStyle {
  /// No border will be rendered.
  #[default]
  None,
  /// Forces the border to be hidden.
  Hidden,
  /// Dotted border style.
  Dotted,
  /// Dashed border style.
  Dashed,
  /// Solid border style.
  Solid,
  /// Double border style.
  Double,
  /// Groove border style.
  Groove,
  /// Ridge border style.
  Ridge,
  /// Inset border style.
  Inset,
  /// Outset border style.
  Outset,
}

impl BorderStyle {
  /// Returns whether this border style should paint and reserve border width.
  pub const fn is_rendered(self) -> bool {
    !matches!(self, Self::None | Self::Hidden)
  }
}

impl_css_enum!(
  BorderStyle,
  "none" => BorderStyle::None,
  "hidden" => BorderStyle::Hidden,
  "dotted" => BorderStyle::Dotted,
  "dashed" => BorderStyle::Dashed,
  "solid" => BorderStyle::Solid,
  "double" => BorderStyle::Double,
  "groove" => BorderStyle::Groove,
  "ridge" => BorderStyle::Ridge,
  "inset" => BorderStyle::Inset,
  "outset" => BorderStyle::Outset,
);

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    style::{Color, FromCssStr},
    viewport::Viewport,
  };

  fn used_px(css: &str, dpr: f32) -> f32 {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, Some(100))).with_device_pixel_ratio(dpr))
      .build();

    LineWidth::from_css_str(css).unwrap().to_used_px(&sizing)
  }

  #[test]
  fn test_used_line_width_snaps_to_device_pixels() {
    // A width that already lands on whole device pixels stays put, so the
    // half-pixel hairline stays a hairline once the scale makes it whole.
    assert_eq!(used_px("0.5px", 2.0), 1.0);
    assert_eq!(used_px("0.25px", 4.0), 1.0);
    // Thinner than one device pixel still rounds up to one.
    assert_eq!(used_px("0.2px", 2.0), 1.0);
    // Thicker rounds toward zero in device pixels, not CSS pixels.
    assert_eq!(used_px("1.75px", 2.0), 3.0);
    assert_eq!(used_px("2.5px", 0.5), 1.0);
  }

  #[test]
  fn test_used_line_width_rounds_down_and_keeps_hairlines() {
    let used = |css: &str| used_px(css, 1.0);

    assert_eq!(used("0"), 0.0);
    assert_eq!(used("0.3px"), 1.0);
    assert_eq!(used("0.75px"), 1.0);
    assert_eq!(used("1px"), 1.0);
    assert_eq!(used("1.5px"), 1.0);
    assert_eq!(used("2.5px"), 2.0);
    assert_eq!(used("thin"), 1.0);
    assert_eq!(used("medium"), 3.0);
    assert_eq!(used("thick"), 5.0);
  }

  #[test]
  fn test_parse_border_width_only() {
    assert_eq!(
      Border::from_css_str("10px"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(10.0)),
        style: BorderStyle::None,
        color: ColorInput::CurrentColor,
      })
    );
  }

  #[test]
  fn test_parse_border_style_only() {
    assert_eq!(
      Border::from_css_str("solid"),
      Ok(Border {
        width: LineWidth::default(),
        style: BorderStyle::Solid,
        color: ColorInput::CurrentColor,
      })
    );
  }

  #[test]
  fn test_parse_border_color_only() {
    assert_eq!(
      Border::from_css_str("red"),
      Ok(Border {
        width: LineWidth::default(),
        style: BorderStyle::None,
        color: ColorInput::named("red"),
      })
    );
  }

  #[test]
  fn test_parse_border_width_and_style() {
    assert_eq!(
      Border::from_css_str("2px solid"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(2.0)),
        style: BorderStyle::Solid,
        color: ColorInput::CurrentColor,
      })
    );
  }

  #[test]
  fn test_parse_border_width_style_color() {
    assert_eq!(
      Border::from_css_str("2px solid red"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(2.0)),
        style: BorderStyle::Solid,
        color: ColorInput::named("red"),
      })
    );
  }

  #[test]
  fn test_parse_border_style_width_color() {
    assert_eq!(
      Border::from_css_str("solid 2px red"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(2.0)),
        style: BorderStyle::Solid,
        color: ColorInput::named("red"),
      })
    );
  }

  #[test]
  fn test_parse_border_color_style_width() {
    assert_eq!(
      Border::from_css_str("red solid 2px"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(2.0)),
        style: BorderStyle::Solid,
        color: ColorInput::named("red"),
      })
    );
  }

  #[test]
  fn test_parse_border_rem_units() {
    assert_eq!(
      Border::from_css_str("1.5rem solid blue"),
      Ok(Border {
        width: LineWidth::Length(Length::Rem(1.5)),
        style: BorderStyle::Solid,
        color: ColorInput::named("blue"),
      })
    );
  }

  #[test]
  fn test_parse_border_hex_color() {
    assert_eq!(
      Border::from_css_str("3px solid #ff0000"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(3.0)),
        style: BorderStyle::Solid,
        color: ColorInput::from(Color([255, 0, 0, 255])),
      })
    );
  }

  #[test]
  fn test_parse_border_rgb_color() {
    assert_eq!(
      Border::from_css_str("4px solid rgb(0, 255, 0)"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(4.0)),
        style: BorderStyle::Solid,
        color: ColorInput::from(Color([0, 255, 0, 255])),
      })
    );
  }

  #[test]
  fn test_parse_border_dashed() {
    assert_eq!(
      Border::from_css_str("2px dashed red"),
      Ok(Border {
        width: LineWidth::Length(Length::Px(2.0)),
        style: BorderStyle::Dashed,
        color: ColorInput::named("red"),
      })
    );
  }

  #[test]
  fn test_parse_border_invalid_color() {
    assert!(Border::from_css_str("2px solid invalid-color").is_err());
  }

  #[test]
  fn test_parse_border_empty() {
    assert_eq!(Border::from_css_str(""), Ok(Border::default()));
  }

  #[test]
  fn test_border_keyword_width() {
    assert_eq!(
      Border::from_css_str("thick solid"),
      Ok(Border {
        width: LineWidth::Keyword(LineWidthKeyword::Thick),
        style: BorderStyle::Solid,
        color: ColorInput::CurrentColor,
      })
    );
  }
}

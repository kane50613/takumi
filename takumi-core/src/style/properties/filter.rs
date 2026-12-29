use std::fmt;

use cssparser::{ParseError as CssParseError, Parser, Token, match_ignore_ascii_case};

#[cfg(feature = "svg")]
use std::sync::Arc;

#[cfg(feature = "svg")]
use crate::style::{ValueError, properties::filter_reference::FilterReference};
use crate::{
  blur,
  context::RenderContext,
  filter::TransferFunction,
  geometry::Point,
  scene::SceneBounds,
  style::{
    AbsoluteColor, Affine, Angle, ComputedValue, CssExpectedMessage, FromCss, Length,
    ListInterpolationStrategy, ParseMode, ParseResult, PercentageNumber, SizingContext,
    SvgResource, TextShadow, ToCss, discrete, parse_nested_block, tw::TailwindPropertyParser,
    unexpected_token,
  },
};

/// Lookup table for a single 8-bit channel transition.
pub type TransferTable = [u8; 256];

/// Represents a single CSS filter operation
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Filter {
  /// Brightness multiplier (1 = unchanged). Accepts number or percentage
  Brightness(PercentageNumber),
  /// Contrast multiplier (1 = unchanged). Accepts number or percentage
  Contrast(PercentageNumber),
  /// Grayscale amount (0..1). Accepts number or percentage
  Grayscale(PercentageNumber),
  /// Saturate multiplier (1 = unchanged). Accepts number or percentage
  Saturate(PercentageNumber),
  /// Hue rotation in degrees
  HueRotate(Angle),
  /// Invert amount (0..1). Accepts number or percentage
  Invert(PercentageNumber),
  /// Sepia amount (0..1). Accepts number or percentage
  Sepia(PercentageNumber),
  /// Opacity amount (0..1). Accepts number or percentage
  Opacity(PercentageNumber),
  /// Blur radius in pixels
  Blur(Length),
  /// Drop shadow effect with offset, blur, and color (reuses TextShadow parsing)
  DropShadow(TextShadow),
  /// An SVG filter referenced with `url(data:image/svg+xml,...)`
  #[cfg(feature = "svg")]
  Reference(Arc<FilterReference>),
  /// A `url()` naming a filter element of the document, which only SVG content has, so it has no
  /// effect on HTML.
  Url(SvgResource),
}

/// Rec. 709 luma weights for the red, green, and blue channels. The CSS
/// `grayscale()` and `saturate()` filters project color onto this luma.
pub const LUMA_WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Per-output-channel weights for the CSS `sepia()` filter, row-major: each row
/// is the `[r, g, b]` contribution to one output channel (R, G, B).
pub const SEPIA_WEIGHTS: [[f32; 3]; 3] = [
  [0.393, 0.769, 0.189],
  [0.349, 0.686, 0.168],
  [0.272, 0.534, 0.131],
];

/// How a CSS blur radius maps to a Gaussian σ, which sets how far the blur
/// spreads past its box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BlurType {
  /// CSS `filter: blur()` — radius equals σ (standard deviation).
  Filter,
  /// CSS `box-shadow` / `text-shadow` blur — radius equals 2σ.
  Shadow,
}

impl BlurType {
  /// Maps a CSS blur radius, in the pixels it blurs, to the Gaussian σ the blur applies, a
  /// filter's capped as Skia's `SkBlurImageFilter::mapSigma` caps it.
  #[inline]
  pub fn to_sigma(self, css_radius: f32) -> f32 {
    match self {
      BlurType::Filter => blur::image_filter_sigma(css_radius),
      BlurType::Shadow => css_radius * 0.5,
    }
  }

  /// How far a blur of `radius`, in the pixels it blurs, carries ink, as Skia's
  /// `SkBlurImageFilter::kernelBounds` maps a filter's.
  #[inline]
  pub fn extent(self, radius: f32) -> f32 {
    blur::reach(self.to_sigma(radius))
  }
}

impl Filter {
  /// Whether the filter can move pixels outside their source bounds.
  pub(crate) fn moves_pixels(&self) -> bool {
    match self {
      Self::Blur(_) | Self::DropShadow(_) | Self::Url(_) => true,
      #[cfg(feature = "svg")]
      Self::Reference(_) => true,
      _ => false,
    }
  }

  /// Whether this is `drop-shadow()`, which `backdrop-filter` ignores.
  pub fn is_drop_shadow(&self) -> bool {
    matches!(self, Filter::DropShadow(_))
  }

  /// How far the filter spreads its layer's ink, in local px, none for a reference filter, whose
  /// region resolves against the box it filters.
  pub fn reach(&self, sizing: &SizingContext) -> Option<f32> {
    let blur = |radius: f32| BlurType::Filter.extent(radius);
    let reach = match self {
      Filter::Blur(radius) => blur(radius.to_px(sizing, 1.0)),
      Filter::DropShadow(shadow) => {
        let x = shadow.offset_x.to_px(sizing, 1.0);
        let y = shadow.offset_y.to_px(sizing, 1.0);

        x.abs().max(y.abs()) + blur(shadow.blur_radius.to_px(sizing, 1.0))
      }
      #[cfg(feature = "svg")]
      Filter::Reference(_) => return None,
      _ => 0.0,
    };

    // A length past `f32` leaves nothing a reach can bound.
    Some(if reach.is_finite() {
      reach.max(0.0)
    } else {
      0.0
    })
  }
}

/// Which way [`Filter::map_bounds`] maps, Skia's `SkImageFilter::MapDirection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapDirection {
  /// From the pixels a filter reads to the ones it writes.
  Forward,
  /// From the pixels a filter writes to the ones it reads.
  Reverse,
}

impl Filter {
  /// cc's `FilterOperation::MapRect` and `MapRectReverse`: the pixels this filter writes from
  /// `bounds`, or reads to fill them, in the space of a layer drawn at `scale`, whose filtered
  /// content's reference box is at `reference_box`. A blur spreads as far as takumi's reaches,
  /// past cc's three deviations.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:cc/paint/filter_operation.cc>
  pub fn map_bounds(
    &self,
    bounds: SceneBounds,
    context: &RenderContext,
    scale: Point<f32>,
    reference_box: SceneBounds,
    direction: MapDirection,
  ) -> SceneBounds {
    let sizing = &context.sizing;
    // The decimated blur's reach at each scaled deviation, capped as Skia's `SkBlurImageFilter`
    // caps it, where cc's `MapStdDeviation` takes three of them.
    let spread = |sigma: f32| {
      (
        BlurType::Filter.extent((sigma * scale.x).abs()),
        BlurType::Filter.extent((sigma * scale.y).abs()),
      )
    };
    let outset = |(x, y): (f32, f32), (dx, dy): (f32, f32)| {
      SceneBounds::enclosing(
        bounds.left as f32 - x + dx,
        bounds.top as f32 - y + dy,
        bounds.right as f32 + x + dx,
        bounds.bottom as f32 + y + dy,
      )
    };

    match self {
      Filter::Blur(radius) => outset(spread(radius.to_px(sizing, 1.0)), (0.0, 0.0)),
      Filter::DropShadow(shadow) => {
        let dx = shadow.offset_x.to_px(sizing, 1.0) * scale.x;
        let dy = shadow.offset_y.to_px(sizing, 1.0) * scale.y;
        let offset = match direction {
          MapDirection::Forward => (dx, dy),
          MapDirection::Reverse => (-dx, -dy),
        };

        outset(spread(shadow.blur_radius.to_px(sizing, 1.0)), offset).union(bounds)
      }
      #[cfg(feature = "svg-raster")]
      Filter::Reference(reference) => {
        reference.map_bounds(bounds, context.cache(), reference_box, direction)
      }
      _ => {
        let _ = reference_box;

        bounds
      }
    }
  }
}

/// cc's `FilterOperations::ExpandRect`, run in the render surface a filtered layer draws into:
/// the pixels `filters` write from `bounds` and those they read to fill them, each list mapped
/// in order forward and in reverse order back, with `bounds`, which is also the content's
/// reference box, and the result in the space `transform` maps the element's local px to.
/// <https://source.chromium.org/chromium/chromium/src/+/main:cc/paint/filter_operations.cc>
pub fn expand_filter_bounds(
  filters: &[Filter],
  bounds: SceneBounds,
  context: &RenderContext,
  transform: Affine,
) -> SceneBounds {
  in_filter_layer(
    filters,
    bounds,
    bounds,
    transform,
    |layer, reference_box, scale| {
      let map = |direction| {
        map_filter_bounds_in_layer(filters, layer, context, scale, reference_box, direction)
      };

      map(MapDirection::Forward).union(map(MapDirection::Reverse))
    },
  )
}

/// cc's `FilterOperations::MapRect` or `MapRectReverse`: the pixels `filters` write from
/// `bounds`, or those they read to fill them, for content whose reference box is
/// `reference_box`, both in the space `transform` maps local px to.
/// <https://source.chromium.org/chromium/chromium/src/+/main:cc/paint/filter_operations.cc>
pub fn map_filter_bounds(
  filters: &[Filter],
  bounds: SceneBounds,
  reference_box: SceneBounds,
  context: &RenderContext,
  transform: Affine,
  direction: MapDirection,
) -> SceneBounds {
  in_filter_layer(
    filters,
    bounds,
    reference_box,
    transform,
    |layer, reference_box, scale| {
      map_filter_bounds_in_layer(filters, layer, context, scale, reference_box, direction)
    },
  )
}

/// `map` run on `bounds` and `reference_box` in the render surface `transform` draws a filtered
/// layer into, at its scale, and mapped back. Bounds come back unchanged when no filter moves a
/// pixel, since mapping through the layer and back would grow turned bounds to an enclosing
/// rectangle twice.
fn in_filter_layer(
  filters: &[Filter],
  bounds: SceneBounds,
  reference_box: SceneBounds,
  transform: Affine,
  map: impl FnOnce(SceneBounds, SceneBounds, Point<f32>) -> SceneBounds,
) -> SceneBounds {
  if !filters.iter().any(Filter::moves_pixels) {
    return bounds;
  }

  let (scale, residual) = transform.decompose_layer();
  let Some((layer, reference_box)) = transform
    .invert_layer_residual()
    .and_then(|to_layer| bounds.mapped(to_layer).zip(reference_box.mapped(to_layer)))
  else {
    return bounds;
  };

  map(layer, reference_box, scale)
    .mapped(residual)
    .unwrap_or(bounds)
}

/// `filters` mapped over `bounds` in a layer drawn at `scale`, its content's reference box at
/// `reference_box`, in order forward or in reverse order back: cc's `FilterOperations::MapRect`
/// or `MapRectReverse` in the render surface's own space.
pub fn map_filter_bounds_in_layer(
  filters: &[Filter],
  bounds: SceneBounds,
  context: &RenderContext,
  scale: Point<f32>,
  reference_box: SceneBounds,
  direction: MapDirection,
) -> SceneBounds {
  let map =
    |bounds, filter: &Filter| filter.map_bounds(bounds, context, scale, reference_box, direction);

  match direction {
    MapDirection::Forward => filters.iter().fold(bounds, map),
    MapDirection::Reverse => filters.iter().rev().fold(bounds, map),
  }
}

/// An ordered list of [`Filter`] values.
pub type Filters = Vec<Filter>;

impl ComputedValue for Filter {
  fn make_computed(&mut self, sizing: &SizingContext) {
    match self {
      Filter::Blur(length) => length.make_computed(sizing),
      Filter::DropShadow(shadow) => shadow.make_computed(sizing),
      _ => {}
    }
  }

  fn list_interpolation_strategy() -> ListInterpolationStrategy {
    ListInterpolationStrategy::PadToLongestWithNeutral
  }

  fn neutral_value_like(other: &Self) -> Option<Self> {
    Some(match other {
      Filter::Brightness(_) => Filter::Brightness(PercentageNumber(1.0)),
      Filter::Contrast(_) => Filter::Contrast(PercentageNumber(1.0)),
      Filter::Grayscale(_) => Filter::Grayscale(PercentageNumber(0.0)),
      Filter::Saturate(_) => Filter::Saturate(PercentageNumber(1.0)),
      Filter::HueRotate(_) => Filter::HueRotate(Angle::zero()),
      Filter::Invert(_) => Filter::Invert(PercentageNumber(0.0)),
      Filter::Sepia(_) => Filter::Sepia(PercentageNumber(0.0)),
      Filter::Opacity(_) => Filter::Opacity(PercentageNumber(1.0)),
      Filter::Blur(_) => Filter::Blur(Length::zero()),
      Filter::DropShadow(shadow) => Filter::DropShadow(TextShadow::neutral_value_like(shadow)?),
      #[cfg(feature = "svg")]
      Filter::Reference(_) => return None,
      Filter::Url(_) => return None,
    })
  }

  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) {
    *self =
      match (from, to) {
        (Filter::Brightness(from), Filter::Brightness(to)) => Filter::Brightness(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        (Filter::Contrast(from), Filter::Contrast(to)) => Filter::Contrast(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        (Filter::Grayscale(from), Filter::Grayscale(to)) => Filter::Grayscale(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        (Filter::Saturate(from), Filter::Saturate(to)) => Filter::Saturate(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        (Filter::HueRotate(from), Filter::HueRotate(to)) => Filter::HueRotate(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        (Filter::Invert(from), Filter::Invert(to)) => Filter::Invert(ComputedValue::interpolated(
          from,
          to,
          progress,
          sizing,
          current_color,
        )),
        (Filter::Sepia(from), Filter::Sepia(to)) => Filter::Sepia(ComputedValue::interpolated(
          from,
          to,
          progress,
          sizing,
          current_color,
        )),
        (Filter::Opacity(from), Filter::Opacity(to)) => Filter::Opacity(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        (Filter::Blur(from), Filter::Blur(to)) => Filter::Blur(ComputedValue::interpolated(
          from,
          to,
          progress,
          sizing,
          current_color,
        )),
        (Filter::DropShadow(from), Filter::DropShadow(to)) => Filter::DropShadow(
          ComputedValue::interpolated(from, to, progress, sizing, current_color),
        ),
        _ => discrete(from, to, progress),
      };
  }
}

impl TailwindPropertyParser for Filters {
  fn parse_tw(token: &str) -> Option<Self> {
    if token.eq_ignore_ascii_case("none") {
      return Some(Filters::default());
    }
    None
  }
}

impl Filter {
  /// The `feComponentTransfer` tables of red, green, blue, and alpha that Blink's
  /// `FilterEffectBuilder` builds brightness, contrast, invert, and opacity as, none for another
  /// function.
  pub fn transfer_tables(&self) -> Option<[Option<TransferTable>; 4]> {
    let rgb = |function: TransferFunction| {
      let table = function.table();

      [table, table, table, None]
    };

    match *self {
      Filter::Brightness(PercentageNumber(v)) => Some(rgb(TransferFunction::Linear {
        slope: v,
        intercept: 0.0,
      })),
      Filter::Contrast(PercentageNumber(v)) => Some(rgb(TransferFunction::Linear {
        slope: v,
        intercept: 0.5 - 0.5 * v,
      })),
      Filter::Invert(PercentageNumber(v)) => {
        let v = v.clamp(0.0, 1.0);

        Some(rgb(TransferFunction::Table(vec![v, 1.0 - v])))
      }
      Filter::Opacity(PercentageNumber(v)) => Some([
        None,
        None,
        None,
        TransferFunction::Table(vec![0.0, v.clamp(0.0, 1.0)]).table(),
      ]),
      _ => None,
    }
  }
}

impl<'i> FromCss<'i> for Filters {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
      return Ok(Filters::default());
    }

    let mut filters = Vec::new();
    while !input.is_exhausted() {
      filters.push(Filter::from_css_in(input, mode)?);
    }

    Ok(filters)
  }

  const VALID_TOKENS: &'static [&'static str] = Filter::VALID_TOKENS;
  const EXPECT_MESSAGE: CssExpectedMessage = CssExpectedMessage::ValueOrNone;
}

/// The filter a `url()` names: a document inline in a `data:` URI, or an element by its fragment.
fn parse_filter_url<'i>(url: &str) -> ParseResult<'i, Filter> {
  #[cfg(feature = "svg")]
  if url.starts_with("data:") {
    return FilterReference::from_url(url)
      .map(|reference| Filter::Reference(Arc::new(reference)))
      .map_err(|error| ValueError::invalid(error.to_string()));
  }

  Ok(Filter::Url(SvgResource::new(url)))
}

/// The amount of a filter function: a number or a percentage that is not negative, `1` when it is
/// left out.
fn parse_amount<'i>(input: &mut Parser<'i>) -> ParseResult<'i, PercentageNumber> {
  if input.is_exhausted() {
    return Ok(PercentageNumber(1.0));
  }

  let start = input.state();
  let token = input.next()?.clone();

  input.reset(&start);

  let amount = PercentageNumber::from_css(input)?;

  if amount.0 < 0.0 {
    return Err(unexpected_token!(PercentageNumber, &token));
  }

  Ok(amount)
}

impl<'i> FromCss<'i> for Filter {
  fn from_css_in(parser: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, Self> {
    let token = parser.next()?;

    if let Token::UnquotedUrl(url) = token {
      return parse_filter_url(url);
    }

    let Token::Function(function) = token else {
      return Err(CssParseError::unexpected_token());
    };

    if function.eq_ignore_ascii_case("url") {
      return parse_nested_block(parser, |input| {
        let url = input.expect_string()?.clone();

        parse_filter_url(&url)
      });
    }

    match_ignore_ascii_case! {function,
      "brightness" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Brightness)),
      "opacity" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Opacity)),
      "contrast" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Contrast)),
      "grayscale" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Grayscale)),
      "hue-rotate" => parse_nested_block(parser, |input| {
        // hue-rotate() takes an angle, which only zero may write without a unit.
        if input.is_exhausted() {
          return Ok(Filter::HueRotate(Angle::zero()));
        }

        let start = input.state();
        let token = input.next()?.clone();

        match token {
          Token::Number { value: 0.0, .. } => Ok(Filter::HueRotate(Angle::zero())),
          Token::Number { .. } => Err(unexpected_token!(&token)),
          _ => {
            input.reset(&start);
            Angle::from_css(input).map(Filter::HueRotate)
          }
        }
      }),
      "invert" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Invert)),
      "saturate" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Saturate)),
      "sepia" => parse_nested_block(parser, |input| parse_amount(input).map(Filter::Sepia)),
      "blur" => parse_nested_block(parser, |input| {
        // blur() radius is optional and defaults to 0; a present argument must be a valid length,
        // which takes no percentage.
        if input.is_exhausted() {
          return Ok(Filter::Blur(Length::zero()));
        }

        let start = input.state();
        let token = input.next()?.clone();

        if matches!(token, Token::Percentage { .. }) {
          return Err(unexpected_token!(&token));
        }

        input.reset(&start);
        // Blink's `ConsumeFilterFunction` parses the radius in `kHTMLStandardMode` in any mode.
        Length::from_css_non_negative(input, ParseMode::Css).map(Filter::Blur)
      }),
      "drop-shadow" => parse_nested_block(parser, |input| TextShadow::from_css_in(input, mode).map(Filter::DropShadow)),
      _ => Err(unexpected_token!(token)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "<brightness()>",
    "<opacity()>",
    "<contrast()>",
    "<grayscale()>",
    "<hue-rotate()>",
    "<invert()>",
    "<saturate()>",
    "<sepia()>",
    "<blur()>",
    "<drop-shadow()>",
    "<url()>",
  ];
}

impl ToCss for Filter {
  const LIST_SEPARATOR: &'static str = " ";
  const EMPTY_LIST_KEYWORD: Option<&'static str> = Some("none");

  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    macro_rules! write_fn {
      ($name:expr, $v:expr) => {{
        dest.write_str($name)?;
        dest.write_char('(')?;
        $v.to_css(dest)?;
        dest.write_char(')')
      }};
    }
    match self {
      Self::Brightness(v) => write_fn!("brightness", v),
      Self::Contrast(v) => write_fn!("contrast", v),
      Self::Grayscale(v) => write_fn!("grayscale", v),
      Self::Saturate(v) => write_fn!("saturate", v),
      Self::HueRotate(v) => write_fn!("hue-rotate", v),
      Self::Invert(v) => write_fn!("invert", v),
      Self::Sepia(v) => write_fn!("sepia", v),
      Self::Opacity(v) => write_fn!("opacity", v),
      Self::Blur(v) => write_fn!("blur", v),
      Self::DropShadow(v) => write_fn!("drop-shadow", v),
      Self::Url(resource) => resource.to_css(dest),
      #[cfg(feature = "svg")]
      // A minimal data URI, percent-encoding only what would break it.
      Self::Reference(reference) => {
        dest.write_str("url(\"data:image/svg+xml,")?;
        for c in reference.markup.chars() {
          match c {
            '%' => dest.write_str("%25"),
            '"' => dest.write_str("%22"),
            '\n' => dest.write_str("%0A"),
            '\r' => dest.write_str("%0D"),
            _ => dest.write_char(c),
          }?;
        }
        dest.write_str("\")")
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use std::f32::consts::FRAC_1_SQRT_2;

  use super::*;
  use crate::{
    resources::font::Fonts,
    style::{ColorInput, FromCssStr, Length::Px},
    viewport::Viewport,
  };

  fn context() -> RenderContext {
    RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((200, 100)))
          .font_size(16.0)
          .line_height(0.0)
          .ch(16.0 / 2.0)
          .ex(16.0 / 2.0)
          .build(),
      )
      .build()
  }

  fn rect(left: i32, top: i32, right: i32, bottom: i32) -> SceneBounds {
    SceneBounds {
      left,
      top,
      right,
      bottom,
    }
  }

  const UNSCALED: Point<f32> = Point { x: 1.0, y: 1.0 };

  fn map(css: &str, scale: Point<f32>, direction: MapDirection) -> SceneBounds {
    Filter::from_css_str(css).unwrap().map_bounds(
      rect(0, 0, 100, 50),
      &context(),
      scale,
      rect(0, 0, 100, 50),
      direction,
    )
  }

  /// A reference filter maps forward to its filter region, -10% to 120% of the reference box by
  /// default, and in reverse to the source its primitives read: a blur reads past what it paints,
  /// and a flood reads nothing.
  #[cfg(feature = "svg-raster")]
  #[test]
  fn a_reference_filter_maps_through_its_region_and_primitives() {
    let reference = |primitives: &str| {
      format!("url(\"data:image/svg+xml,<filter id='f'>{primitives}</filter>\")")
    };
    let blur = reference("<feGaussianBlur stdDeviation='4'/>");
    let flood = reference("<feFlood flood-color='red'/>");

    let region = map(&blur, UNSCALED, MapDirection::Forward);

    // The region's edges, `-10%` and `120%` in `f32`, enclose to within a pixel of them.
    assert!((-11..=-10).contains(&region.left) && (110..=111).contains(&region.right));
    assert!((-6..=-5).contains(&region.top) && (55..=56).contains(&region.bottom));

    let read = map(&blur, UNSCALED, MapDirection::Reverse);

    assert!(read.left < -10 && read.right > 110 && read.top < -5 && read.bottom > 55);
    assert!(map(&flood, UNSCALED, MapDirection::Reverse).is_empty());
  }

  #[test]
  fn a_blur_reaches_as_far_as_its_scaled_deviation_carries_both_ways() {
    for direction in [MapDirection::Forward, MapDirection::Reverse] {
      assert_eq!(
        map("blur(10px)", UNSCALED, direction),
        rect(-51, -51, 151, 101)
      );
      assert_eq!(
        map("blur(10px)", Point { x: 2.0, y: 2.0 }, direction),
        rect(-101, -101, 201, 151)
      );
    }
  }

  /// The filter runs in the layer upright at the element's scale, so a turn moves its bounds
  /// without stretching the blur.
  #[test]
  fn a_rotated_blur_keeps_its_deviation_on_both_axes() {
    let quarter_turn = Affine {
      a: 0.0,
      b: 1.0,
      c: -1.0,
      d: 0.0,
      x: 0.0,
      y: 0.0,
    };

    let blur = Filters::from_css_str("blur(10px)").unwrap();

    assert_eq!(
      expand_filter_bounds(&blur, rect(0, 0, 100, 50), &context(), quarter_turn),
      rect(-51, -51, 151, 101)
    );
  }

  #[test]
  fn a_drop_shadow_moves_its_blur_along_the_offset_and_keeps_the_source() {
    let shadow = "drop-shadow(10px 5px 2px red)";

    assert_eq!(
      map(shadow, UNSCALED, MapDirection::Forward),
      rect(-1, -6, 121, 66)
    );
    assert_eq!(
      map(shadow, UNSCALED, MapDirection::Reverse),
      rect(-21, -16, 101, 56)
    );
  }

  #[test]
  fn expanding_unites_what_filters_write_and_read() {
    let filters = Filters::from_css_str("drop-shadow(10px 5px 2px red) grayscale(1)").unwrap();

    assert_eq!(
      expand_filter_bounds(&filters, rect(0, 0, 100, 50), &context(), Affine::IDENTITY),
      rect(-21, -16, 121, 66)
    );
  }

  /// Turned bounds come back as they went in when no filter moves a pixel, rather than grown to
  /// an enclosing rectangle of an enclosing rectangle.
  #[test]
  fn turned_bounds_without_a_moving_filter_stay_put() {
    let filters = Filters::from_css_str("grayscale(1) opacity(0.5)").unwrap();
    let turned = Affine {
      a: FRAC_1_SQRT_2,
      b: FRAC_1_SQRT_2,
      c: -FRAC_1_SQRT_2,
      d: FRAC_1_SQRT_2,
      x: 0.0,
      y: 0.0,
    };

    assert_eq!(
      expand_filter_bounds(&filters, rect(0, 0, 100, 100), &context(), turned),
      rect(0, 0, 100, 100)
    );
  }

  #[test]
  fn a_filter_that_moves_no_pixels_keeps_the_bounds() {
    assert_eq!(
      map("grayscale(1)", UNSCALED, MapDirection::Reverse),
      rect(0, 0, 100, 50)
    );
  }

  #[test]
  fn test_parse_blur_filter() {
    assert_eq!(Filter::from_css_str("blur(5px)"), Ok(Filter::Blur(Px(5.0))));
  }

  #[test]
  fn blur_takes_a_unit_even_in_an_svg_attribute() {
    let parse = |css| Filter::from_css_in(&mut Parser::new(css), ParseMode::SvgAttribute);

    assert!(parse("blur(5)").is_err());
    assert_eq!(parse("blur(0)"), Ok(Filter::Blur(Length::zero())));
    assert_eq!(parse("blur(5px)"), Ok(Filter::Blur(Px(5.0))));
  }

  #[test]
  fn test_parse_none_clears_filters() {
    assert_eq!(Filters::from_css_str("none").unwrap(), Filters::default());
  }

  #[test]
  fn filters_serialize_space_separated() {
    let filters = Filters::from_css_str("blur(3px) grayscale(0.5)").unwrap();
    assert_eq!(filters.to_css_string(), "blur(3px) grayscale(0.5)");
  }

  #[test]
  fn reference_serializes_minimal_data_uri() {
    let filters = Filters::from_css_str(
      "url(\"data:image/svg+xml,%3Cfilter%3E%3CfeFlood flood-color='%23f00'/%3E%3C/filter%3E\")",
    )
    .unwrap();
    let css = filters.to_css_string();

    assert_eq!(
      css,
      r##"url("data:image/svg+xml,<filter id=%22takumi-filter%22><feFlood flood-color=%22#f00%22/></filter>")"##
    );
    assert_eq!(Filters::from_css_str(&css).unwrap(), filters);
  }

  #[test]
  fn empty_filters_serialize_as_none() {
    assert_eq!(Filters::default().to_css_string(), "none");
    assert_eq!(
      Filters::from_css_str("none").unwrap().to_css_string(),
      "none"
    );
  }

  #[test]
  fn test_parse_blur_rejects_invalid_argument() {
    assert_eq!(
      Filter::from_css_str("blur()"),
      Ok(Filter::Blur(Length::zero()))
    );
    assert!(Filter::from_css_str("blur(red)").is_err());
  }

  #[test]
  fn test_parse_drop_shadow_filter() {
    assert_eq!(
      Filter::from_css_str("drop-shadow(2px 4px 6px red)"),
      Ok(Filter::DropShadow(TextShadow {
        offset_x: Px(2.0),
        offset_y: Px(4.0),
        blur_radius: Px(6.0),
        color: ColorInput::named("red"),
      }))
    );
  }

  #[test]
  fn test_parse_drop_shadow_color_first() {
    assert_eq!(
      Filter::from_css_str("drop-shadow(red 2px 4px)"),
      Ok(Filter::DropShadow(TextShadow {
        offset_x: Px(2.0),
        offset_y: Px(4.0),
        blur_radius: Length::zero(),
        color: ColorInput::named("red"),
      }))
    );
  }

  #[test]
  fn test_parse_drop_shadow_no_blur() {
    assert_eq!(
      Filter::from_css_str("drop-shadow(2px 4px)"),
      Ok(Filter::DropShadow(TextShadow {
        offset_x: Px(2.0),
        offset_y: Px(4.0),
        blur_radius: Length::zero(),
        color: ColorInput::CurrentColor,
      }))
    );
  }

  #[test]
  fn a_function_without_an_amount_takes_its_default() {
    assert_eq!(
      Filter::from_css_str("grayscale()"),
      Ok(Filter::Grayscale(PercentageNumber(1.0)))
    );
    assert_eq!(
      Filter::from_css_str("brightness()"),
      Ok(Filter::Brightness(PercentageNumber(1.0)))
    );
    assert_eq!(
      Filter::from_css_str("hue-rotate()"),
      Ok(Filter::HueRotate(Angle::zero()))
    );
    assert_eq!(Filter::from_css_str("blur()"), Ok(Filter::Blur(Px(0.0))));
  }

  #[test]
  fn an_amount_that_is_negative_or_an_angle_without_a_unit_is_invalid() {
    assert!(Filter::from_css_str("brightness(-1)").is_err());
    assert!(Filter::from_css_str("hue-rotate(45)").is_err());
    assert!(Filter::from_css_str("blur(50%)").is_err());
    assert_eq!(
      Filter::from_css_str("hue-rotate(0)"),
      Ok(Filter::HueRotate(Angle::zero()))
    );
  }

  #[test]
  fn a_fragment_url_names_a_filter_of_the_document() {
    let filter = Filter::from_css_str("url(#blur)");

    assert_eq!(filter, Ok(Filter::Url(SvgResource::new("#blur"))));
    assert_eq!(
      filter.map(|filter| filter.to_css_string()),
      Ok("url(\"#blur\")".to_owned())
    );
  }
}

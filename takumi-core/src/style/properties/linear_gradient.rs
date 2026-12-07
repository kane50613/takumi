use std::{
  f64::consts::SQRT_2,
  fmt,
  mem::swap,
  ops::{Deref, Neg},
};

use cssparser::{Parser, Token};
use smallvec::SmallVec;
use typed_builder::TypedBuilder;

use super::gradient_utils::{
  ColorLut, GradientOverlayTile, LutAxis, gradient_tile_accessors, half_pixel_samples,
  parse_gradient_function, parse_gradient_stops, write_gradient_css,
};
use crate::{
  geometry::Size,
  style::{
    AbsoluteColor, Animatable, Color, ColorInput, ColorInterpolationMethod, FromCss, Length,
    MakeComputed, ParseMode, ParseResult, SizingContext, ToCss, impl_css_enum, is_math_function,
    lerp, parse_angle, parse_nested_block, tw::TailwindPropertyParser, unexpected_token,
  },
};

/// Represents a linear gradient.
#[derive(Debug, Clone, PartialEq, TypedBuilder)]
#[non_exhaustive]
pub struct LinearGradient {
  /// Whether the gradient repeats beyond the last stop.
  #[builder(default)]
  pub repeating: bool,
  /// The gradient direction.
  #[builder(default)]
  pub direction: LinearGradientDirection,
  /// The color interpolation method used between stops.
  #[builder(default = ColorInterpolationMethod::LEGACY)]
  pub interpolation: ColorInterpolationMethod,
  /// The steps of the gradient.
  #[builder(setter(into))]
  pub stops: Box<[GradientStop]>,
}

impl MakeComputed for LinearGradient {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.stops.make_computed(sizing);
  }
}

/// Resolved geometry and stops shared by gradient renderers.
pub struct LinearGradientGeometry {
  /// Direction vector X component.
  pub dir_x: f32,
  /// Direction vector Y component.
  pub dir_y: f32,
  /// Full axis length in pixels.
  pub axis_length: f32,
  /// Projection offset for the gradient axis.
  projection_bias: f32,
  stops: SmallVec<[ResolvedGradientStop; 4]>,
}

impl LinearGradient {
  fn direction_components(&self, width: f32, height: f32) -> (f32, f32) {
    let angle = match self.direction {
      LinearGradientDirection::Angle(angle) => angle,
      LinearGradientDirection::Keyword(keyword_direction) => {
        if let (Some(horizontal), Some(vertical)) =
          (keyword_direction.horizontal, keyword_direction.vertical)
        {
          let dir_x = match horizontal {
            HorizontalKeyword::Left => -height,
            HorizontalKeyword::Right => height,
          };
          let dir_y = match vertical {
            VerticalKeyword::Top => -width,
            VerticalKeyword::Bottom => width,
          };
          let magnitude = dir_x.hypot(dir_y);

          if magnitude > f32::EPSILON {
            return (dir_x / magnitude, dir_y / magnitude);
          }
        }

        keyword_direction.to_angle()
      }
    };
    let degrees = angle.normalized();

    // Blink's `EndPointsFromAngle` takes the four axis angles exactly.
    if degrees == 0.0 {
      (0.0, -1.0)
    } else if degrees == 90.0 {
      (1.0, 0.0)
    } else if degrees == 180.0 {
      (0.0, 1.0)
    } else if degrees == 270.0 {
      (-1.0, 0.0)
    } else {
      let rad = degrees.to_radians();

      (rad.sin(), -rad.cos())
    }
  }

  /// Resolves the geometry and stops for a target viewport.
  pub fn resolve_geometry(
    &self,
    width: f32,
    height: f32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> LinearGradientGeometry {
    let (dir_x, dir_y) = self.direction_components(width, height);
    let cx = width / 2.0;
    let cy = height / 2.0;
    let max_extent = ((width * dir_x.abs()) + (height * dir_y.abs())) / 2.0;
    let axis_length = 2.0 * max_extent;

    LinearGradientGeometry {
      dir_x,
      dir_y,
      axis_length,
      projection_bias: max_extent - cx * dir_x - cy * dir_y,
      stops: ResolvedGradientStop::resolve(
        &self.stops,
        axis_length.max(1e-6),
        sizing,
        current_color,
      ),
    }
  }
}

impl LinearGradientGeometry {
  /// Resolved stops in axis pixels.
  pub fn stops(&self) -> &[ResolvedGradientStop] {
    &self.stops
  }

  /// Mutable resolved stops for backend color filtering.
  pub fn stops_mut(&mut self) -> &mut [ResolvedGradientStop] {
    &mut self.stops
  }
}

/// Precomputed drawing context for repeated sampling of a `LinearGradient`.
#[derive(Debug, Clone)]
pub struct LinearGradientTile {
  /// Target width in pixels.
  pub width: u32,
  /// Target height in pixels.
  pub height: u32,
  /// Direction vector X component derived from angle.
  pub dir_x: f32,
  /// Direction vector Y component derived from angle.
  pub dir_y: f32,
  /// Full axis length along gradient direction in pixels.
  pub axis_length: f32,
  /// Whether this gradient repeats.
  pub repeating: bool,
  /// First resolved stop position in pixels, used as repeating origin.
  pub repeat_start: f32,
  /// Repeat period in pixels.
  pub repeat_period: f32,
  /// Projection bias for `x * dir_x + y * dir_y + projection_bias`.
  pub projection_bias: f32,
  /// Scale converting axis-space position in pixels into LUT index space.
  pub position_to_lut_scale: f32,
  /// Whether every sampled pixel in this gradient is fully opaque.
  pub fully_opaque: bool,
  /// Pre-computed colour samples along the axis.
  pub lut: ColorLut,
  /// Precomputed axis samples for fast horizontal/vertical fills.
  pub axis_aligned_fast_path: Option<LinearGradientFastPathData>,
}

/// Per-row sampling state for incremental projection stepping.
#[derive(Debug, Clone, Copy)]
pub struct LinearGradientRowState {
  projection: f32,
  projection_step: f32,
  max_lut_index: usize,
}

/// Axis-aligned fast-path orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearGradientFastPathKind {
  /// Left-to-right gradient.
  Horizontal,
  /// Top-to-bottom gradient.
  Vertical,
}

/// Owned axis samples for an axis-aligned gradient.
#[derive(Debug, Clone)]
pub struct LinearGradientFastPathData {
  /// Fast-path orientation.
  pub kind: LinearGradientFastPathKind,
  /// Axis samples, laid out as documented on the struct.
  pub axis_samples: Box<[[u8; 4]]>,
  /// Whether the samples carry dither noise (and use the dithered layout).
  pub dithered: bool,
}

/// Borrowed view of axis samples for an axis-aligned gradient.
#[derive(Debug, Clone, Copy)]
pub struct LinearGradientFastPath<'a> {
  /// Fast-path orientation.
  pub kind: LinearGradientFastPathKind,
  /// Axis samples, laid out as documented on [`LinearGradientFastPathData`].
  pub axis_samples: &'a [[u8; 4]],
  /// Whether the samples carry dither noise (and use the dithered layout).
  pub dithered: bool,
  /// Whether every sample is fully opaque.
  pub fully_opaque: bool,
}

impl LinearGradientTile {
  const AXIS_ALIGNMENT_EPSILON: f32 = 1e-4;

  /// Projects a pixel onto the gradient axis, in pixels.
  #[inline(always)]
  pub(crate) fn projection_at(&self, x: f32, y: f32) -> f32 {
    x * self.dir_x + y * self.dir_y + self.projection_bias
  }

  #[inline(always)]
  fn pixel_lut_index(&self, x: u32, y: u32) -> usize {
    self.point_index(x as f32 + 0.5, y as f32 + 0.5)
  }

  #[inline(always)]
  fn point_index(&self, x: f32, y: f32) -> usize {
    let projection = self.projection_at(x, y);
    if self.repeating && self.repeat_period > 1e-6 {
      let wrapped = (projection - self.repeat_start).rem_euclid(self.repeat_period);
      ((wrapped * self.position_to_lut_scale).round() as usize).min(self.lut.len() - 1)
    } else {
      self.lut_index_for_projection_with_len(projection, self.lut.len())
    }
  }

  /// Maps an axis projection to a LUT index for a LUT of `lut_len`.
  #[inline(always)]
  pub(crate) fn lut_index_for_projection_with_len(&self, projection: f32, lut_len: usize) -> usize {
    if lut_len <= 1 {
      return 0;
    }

    let position_px = projection.clamp(0.0, self.axis_length);
    ((position_px * self.position_to_lut_scale).round() as usize).min(lut_len - 1)
  }

  fn classify_axis_aligned(dir_x: f32, dir_y: f32) -> Option<LinearGradientFastPathKind> {
    if dir_y.abs() <= Self::AXIS_ALIGNMENT_EPSILON
      && (dir_x.abs() - 1.0).abs() <= Self::AXIS_ALIGNMENT_EPSILON
    {
      return Some(LinearGradientFastPathKind::Horizontal);
    }

    if dir_x.abs() <= Self::AXIS_ALIGNMENT_EPSILON
      && (dir_y.abs() - 1.0).abs() <= Self::AXIS_ALIGNMENT_EPSILON
    {
      return Some(LinearGradientFastPathKind::Vertical);
    }

    None
  }

  fn build_axis_samples(&self, kind: LinearGradientFastPathKind) -> Box<[[u8; 4]]> {
    // An axis-aligned projection ignores the cross axis, so sampling the
    // dithered variants at small cross coordinates hits every noise phase.
    match (kind, self.lut.dither_active()) {
      (LinearGradientFastPathKind::Horizontal, false) => {
        (0..self.width).map(|x| self.sample_pixel(x, 0)).collect()
      }
      (LinearGradientFastPathKind::Vertical, false) => {
        (0..self.height).map(|y| self.sample_pixel(0, y)).collect()
      }
      (LinearGradientFastPathKind::Horizontal, true) => (0..8u32)
        .flat_map(|y| (0..self.width).map(move |x| (x, y)))
        .map(|(x, y)| self.sample_pixel_dithered(x, y))
        .collect(),
      (LinearGradientFastPathKind::Vertical, true) => (0..self.height)
        .flat_map(|y| (0..8u32).map(move |x| (x, y)))
        .map(|(x, y)| self.sample_pixel_dithered(x, y))
        .collect(),
    }
  }

  /// Borrowed axis-aligned fast path, if this gradient has one.
  pub fn fast_path(&self) -> Option<LinearGradientFastPath<'_>> {
    let fast_path = self.axis_aligned_fast_path.as_ref()?;
    Some(LinearGradientFastPath {
      kind: fast_path.kind,
      axis_samples: &fast_path.axis_samples,
      dithered: fast_path.dithered,
      fully_opaque: self.fully_opaque,
    })
  }

  /// Builds a drawing context from a gradient and a target viewport.
  pub fn new(
    gradient: &LinearGradient,
    width: u32,
    height: u32,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
    dither: bool,
  ) -> Self {
    Self::sized(
      gradient,
      Size {
        width: width as f32,
        height: height as f32,
      },
      sizing,
      current_color,
      dither,
    )
  }

  /// Builds a drawing context from a gradient over a tile of `size`, its pixel grid covering it.
  pub fn sized(
    gradient: &LinearGradient,
    size: Size<f32>,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
    dither: bool,
  ) -> Self {
    let (width, height) = (size.width.ceil() as u32, size.height.ceil() as u32);
    let geometry = gradient.resolve_geometry(size.width, size.height, sizing, current_color);
    let (dir_x, dir_y) = (geometry.dir_x, geometry.dir_y);
    let axis_aligned_kind = Self::classify_axis_aligned(dir_x, dir_y);
    let axis = LutAxis::new(gradient.repeating, geometry.stops, geometry.axis_length);
    let lut_size = match axis_aligned_kind {
      Some(LinearGradientFastPathKind::Horizontal) => {
        axis.lut_size_covering(half_pixel_samples(width as usize))
      }
      Some(LinearGradientFastPathKind::Vertical) => {
        axis.lut_size_covering(half_pixel_samples(height as usize))
      }
      None => axis.lut_size(),
    };
    let lut = axis.lut(lut_size, gradient.interpolation, dither);
    let lut_len = lut.len();
    let position_to_lut_scale = axis.position_to_lut_scale(lut_len);
    let fully_opaque = axis.stops.iter().all(|stop| stop.color.0[3] == u8::MAX);

    let mut tile = LinearGradientTile {
      width,
      height,
      dir_x,
      dir_y,
      axis_length: geometry.axis_length,
      repeating: axis.repeating,
      repeat_start: axis.repeat_start,
      repeat_period: axis.repeat_period,
      projection_bias: geometry.projection_bias,
      position_to_lut_scale,
      fully_opaque,
      lut,
      axis_aligned_fast_path: None,
    };

    if !tile.repeating
      && let Some(kind) = axis_aligned_kind
    {
      tile.axis_aligned_fast_path = Some(LinearGradientFastPathData {
        kind,
        axis_samples: tile.build_axis_samples(kind),
        dithered: tile.lut.dither_active(),
      });
    }

    tile
  }
}

impl GradientOverlayTile for LinearGradientTile {
  type RowState = LinearGradientRowState;

  gradient_tile_accessors!();

  #[inline(always)]
  fn point_lut_index(&self, x: f32, y: f32) -> usize {
    self.point_index(x, y)
  }

  #[inline(always)]
  fn sample_pixel(&self, x: u32, y: u32) -> [u8; 4] {
    match self.lut.len() {
      0 => [0; 4],
      1 => self.lut.sample(0),
      _ => self.lut.sample(self.pixel_lut_index(x, y)),
    }
  }

  #[inline(always)]
  fn sample_pixel_dithered(&self, x: u32, y: u32) -> [u8; 4] {
    if !self.lut.dither_active() {
      return self.sample_pixel(x, y);
    }

    self.lut.sample_dithered(self.pixel_lut_index(x, y), x, y)
  }

  #[inline(always)]
  fn begin_row(&self, src_x_start: u32, src_y: u32, lut_len: usize) -> Self::RowState {
    let projection = self.projection_at(src_x_start as f32 + 0.5, src_y as f32 + 0.5);
    LinearGradientRowState {
      projection,
      projection_step: self.dir_x,
      max_lut_index: lut_len.saturating_sub(1),
    }
  }

  #[inline(always)]
  fn next_lut_index(&self, row_state: &mut Self::RowState) -> usize {
    let lut_idx = if self.repeating && self.repeat_period > 1e-6 {
      let wrapped = (row_state.projection - self.repeat_start).rem_euclid(self.repeat_period);
      ((wrapped * self.position_to_lut_scale).round() as usize).min(row_state.max_lut_index)
    } else {
      let position_px = row_state.projection.clamp(0.0, self.axis_length);
      ((position_px * self.position_to_lut_scale).round() as usize).min(row_state.max_lut_index)
    };

    row_state.projection += row_state.projection_step;
    lut_idx
  }
}

/// Represents a gradient stop position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StopPosition(pub Length);

impl MakeComputed for StopPosition {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.0.make_computed(sizing);
  }
}

/// Represents a gradient stop.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum GradientStop {
  /// A color gradient stop.
  ColorHint {
    /// The color of the gradient stop.
    color: ColorInput,
    /// The position of the gradient stop.
    hint: Option<StopPosition>,
  },
  /// A numeric gradient stop.
  Hint(StopPosition),
}

impl MakeComputed for GradientStop {
  fn make_computed(&mut self, sizing: &SizingContext) {
    match self {
      GradientStop::ColorHint { color, hint } => {
        color.make_computed(sizing);
        hint.make_computed(sizing);
      }
      GradientStop::Hint(hint) => hint.make_computed(sizing),
    }
  }
}

/// Represents a resolved gradient stop with a position.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ResolvedGradientStop {
  /// The color of the gradient stop.
  pub color: Color,
  /// The position of the gradient stop in pixels from the start of the axis.
  pub position: f32,
}

impl<'i> FromCss<'i> for StopPosition {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, StopPosition> {
    if let Ok(unit_value) = input.try_parse(Parser::expect_percentage) {
      return Ok(StopPosition(Length::Percentage(unit_value * 100.0)));
    }

    let Ok(length) = input.try_parse(|input| Length::from_css_in(input, mode)) else {
      return Err(unexpected_token!(input.next()?,));
    };

    Ok(StopPosition(length))
  }

  const VALID_TOKENS: &'static [&'static str] = Length::VALID_TOKENS;
}

impl<'i> FromCss<'i> for GradientStop {
  /// Parses a gradient hint from the input.
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, GradientStop> {
    if let Ok(hint) = input.try_parse(StopPosition::from_css) {
      return Ok(GradientStop::Hint(hint));
    };

    let color = ColorInput::from_css(input)?;
    let hint = input.try_parse(StopPosition::from_css).ok();

    Ok(GradientStop::ColorHint { color, hint })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<color>", "<length>"];
}

/// Represents an angle value in degrees.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Angle(f32);

impl MakeComputed for Angle {}

impl ToCss for Angle {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{degrees}deg", degrees = self.0)
  }
}

impl Animatable for Angle {
  fn missing_value() -> Option<Self> {
    Some(Angle::zero())
  }

  fn interpolate(
    &mut self,
    from: &Self,
    to: &Self,
    progress: f32,
    _sizing: &SizingContext,
    _current_color: AbsoluteColor,
  ) {
    *self = Angle::new(lerp(**from, **to, progress));
  }
}

impl TailwindPropertyParser for Angle {
  fn parse_tw(token: &str) -> Option<Self> {
    match token.to_ascii_lowercase().as_str() {
      "none" => return Some(Angle::zero()),
      "to-t" => return Some(Angle::new(0.0)),
      "to-tr" => return Some(Angle::new(45.0)),
      "to-r" => return Some(Angle::new(90.0)),
      "to-br" => return Some(Angle::new(135.0)),
      "to-b" => return Some(Angle::new(180.0)),
      "to-bl" => return Some(Angle::new(225.0)),
      "to-l" => return Some(Angle::new(270.0)),
      "to-tl" => return Some(Angle::new(315.0)),
      _ => {}
    }

    let angle = token.parse::<f32>().ok()?;

    Some(Angle::new(angle))
  }
}

impl Neg for Angle {
  type Output = Self;

  fn neg(self) -> Self::Output {
    Angle::new(-self.0)
  }
}

impl Deref for Angle {
  type Target = f32;
  fn deref(&self) -> &Self::Target {
    &self.0
  }
}

impl Angle {
  /// Returns a zero angle.
  pub const fn zero() -> Self {
    Angle(0.0)
  }

  /// Creates a new angle value, keeping the degrees as specified.
  pub const fn new(value: f32) -> Self {
    Angle(value)
  }

  /// The direction the angle points in, as degrees in [0, 360).
  pub fn normalized(self) -> f32 {
    self.0.rem_euclid(360.0)
  }

  /// The sine and cosine of the specified degrees, exact at multiples of 45deg, as gfx's
  /// [`SinCosDegrees`](https://source.chromium.org/chromium/chromium/src/+/main:ui/gfx/geometry/sin_cos_degrees.h)
  /// range-reduces them to the first octant in double precision.
  pub(crate) fn sin_cos_degrees(self) -> (f32, f32) {
    let mut degrees = f64::from(self.0);

    if !(degrees > -90_000_000.0 && degrees < 90_000_000.0) {
      let (sin, cos) = (degrees % 360.0).to_radians().sin_cos();

      return (sin as f32, cos as f32);
    }

    let octants = degrees / 45.0;
    let mut octant = octants as i32;

    if f64::from(octant) == octants {
      const HALF_SQRT_2: f64 = SQRT_2 / 2.0;
      const OCTANTS: [(f64, f64); 8] = [
        (0.0, 1.0),
        (HALF_SQRT_2, HALF_SQRT_2),
        (1.0, 0.0),
        (HALF_SQRT_2, -HALF_SQRT_2),
        (0.0, -1.0),
        (-HALF_SQRT_2, -HALF_SQRT_2),
        (-1.0, 0.0),
        (-HALF_SQRT_2, HALF_SQRT_2),
      ];
      let (sin, cos) = OCTANTS[(octant & 7) as usize];

      return (sin as f32, cos as f32);
    }

    if degrees < 0.0 {
      octant -= 1;
    }
    degrees -= f64::from(octant) * 45.0;
    if octant & 1 != 0 {
      degrees = 45.0 - degrees;
    }

    let (mut sin, mut cos) = degrees.to_radians().sin_cos();

    if (octant + 1) & 2 != 0 {
      swap(&mut sin, &mut cos);
    }
    if octant & 4 != 0 {
      sin = -sin;
    }
    if (octant + 2) & 4 != 0 {
      cos = -cos;
    }
    (sin as f32, cos as f32)
  }
}

/// Represents a horizontal keyword.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum HorizontalKeyword {
  /// The left keyword.
  Left,
  /// The right keyword.
  Right,
}

/// Represents a vertical keyword.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum VerticalKeyword {
  /// The top keyword.
  Top,
  /// The bottom keyword.
  Bottom,
}

impl_css_enum!(
  HorizontalKeyword,
  "left" => HorizontalKeyword::Left,
  "right" => HorizontalKeyword::Right,
);

impl_css_enum!(
  VerticalKeyword,
  "top" => VerticalKeyword::Top,
  "bottom" => VerticalKeyword::Bottom,
);

/// The original `to <side-or-corner>` direction parsed from CSS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientKeywordDirection {
  /// Horizontal keyword, if one was provided.
  pub horizontal: Option<HorizontalKeyword>,
  /// Vertical keyword, if one was provided.
  pub vertical: Option<VerticalKeyword>,
}

/// The direction of a linear gradient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinearGradientDirection {
  /// An explicit numeric angle.
  Angle(Angle),
  /// A box-relative side-or-corner direction.
  Keyword(GradientKeywordDirection),
}

impl Default for LinearGradientDirection {
  fn default() -> Self {
    Self::Angle(Angle::new(180.0))
  }
}

impl HorizontalKeyword {
  /// Returns the angle in degrees.
  pub(crate) fn degrees(&self) -> f32 {
    match self {
      HorizontalKeyword::Left => 270.0,
      HorizontalKeyword::Right => 90.0,
    }
  }

  /// Returns the mixed angle in degrees.
  pub(crate) fn vertical_mixed_degrees(&self) -> f32 {
    match self {
      HorizontalKeyword::Left => -45.0,
      HorizontalKeyword::Right => 45.0,
    }
  }
}

impl VerticalKeyword {
  /// Returns the angle in degrees.
  pub(crate) fn degrees(&self) -> f32 {
    match self {
      VerticalKeyword::Top => 0.0,
      VerticalKeyword::Bottom => 180.0,
    }
  }
}

impl GradientKeywordDirection {
  /// Converts a side-or-corner direction into the matching CSS angle.
  pub(crate) fn to_angle(self) -> Angle {
    match (self.horizontal, self.vertical) {
      (None, None) => Angle::new(180.0),
      (Some(horizontal), None) => Angle::new(horizontal.degrees()),
      (None, Some(vertical)) => Angle::new(vertical.degrees()),
      (Some(horizontal), Some(VerticalKeyword::Top)) => {
        Angle::new(horizontal.vertical_mixed_degrees())
      }
      (Some(horizontal), Some(VerticalKeyword::Bottom)) => {
        Angle::new(180.0 - horizontal.vertical_mixed_degrees())
      }
    }
  }
}

impl<'i> FromCss<'i> for GradientKeywordDirection {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    input.expect_ident_matching("to")?;

    if let Ok(vertical) = input.try_parse(VerticalKeyword::from_css) {
      if let Ok(horizontal) = input.try_parse(HorizontalKeyword::from_css) {
        return Ok(Self {
          horizontal: Some(horizontal),
          vertical: Some(vertical),
        });
      }

      return Ok(Self {
        horizontal: None,
        vertical: Some(vertical),
      });
    }

    if let Ok(horizontal) = input.try_parse(HorizontalKeyword::from_css) {
      return Ok(Self {
        horizontal: Some(horizontal),
        vertical: None,
      });
    }

    Err(input.new_error_for_next_token())
  }

  const VALID_TOKENS: &'static [&'static str] = &["to", "top", "bottom", "left", "right"];
}

impl<'i> FromCss<'i> for LinearGradientDirection {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    if let Ok(direction) = input.try_parse(GradientKeywordDirection::from_css) {
      return Ok(Self::Keyword(direction));
    }

    Angle::from_css(input).map(Self::Angle)
  }

  const VALID_TOKENS: &'static [&'static str] = Angle::VALID_TOKENS;
}

impl LinearGradient {
  const FUNCTION_NAMES: [&'static str; 2] = ["linear-gradient", "repeating-linear-gradient"];
}

impl<'i> FromCss<'i> for LinearGradient {
  fn from_css_in(input: &mut Parser<'i>, mode: ParseMode) -> ParseResult<'i, LinearGradient> {
    let repeating = parse_gradient_function::<Self>(input, Self::FUNCTION_NAMES)?;

    parse_nested_block(input, |input| {
      let mut direction = LinearGradientDirection::default();
      let mut interpolation = None;
      let mut saw_direction = false;

      loop {
        if let Ok(parsed_direction) = input.try_parse(LinearGradientDirection::from_css) {
          if saw_direction {
            return Err(input.new_error_for_next_token());
          }

          direction = parsed_direction;
          saw_direction = true;
          continue;
        }

        if let Ok(parsed_interpolation) = input.try_parse(ColorInterpolationMethod::from_css) {
          interpolation = Some(parsed_interpolation);
          continue;
        }

        break;
      }

      input.try_parse(Parser::expect_comma).ok();

      let (stops, modern) =
        parse_gradient_stops(input, |input| StopPosition::from_css_in(input, mode))?;

      Ok(LinearGradient {
        repeating,
        direction,
        interpolation: interpolation.unwrap_or(ColorInterpolationMethod::gradient_default(modern)),
        stops: stops.into_boxed_slice(),
      })
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &["<linear-gradient()>"];
}

impl<'i> FromCss<'i> for Angle {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Angle> {
    if input
      .try_parse(|input| input.expect_ident_matching("none"))
      .is_ok()
    {
      return Ok(Angle::zero());
    }

    let token = input.next()?;

    match token {
      Token::Function(function) if is_math_function(function) => {
        let function = function.clone();

        parse_angle(&function, input).map(Angle::new)
      }
      Token::Number { value, .. } => Ok(Angle::new(*value)),
      Token::Dimension { value, unit, .. } => match unit.as_ref() {
        "deg" => Ok(Angle::new(*value)),
        "grad" => Ok(Angle::new(*value / 400.0 * 360.0)),
        "turn" => Ok(Angle::new(*value * 360.0)),
        "rad" => Ok(Angle::new(value.to_degrees())),
        _ => Err(unexpected_token!(token)),
      },
      _ => Err(unexpected_token!(token)),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &["<angle>", "none"];
}

impl ToCss for StopPosition {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.0.to_css(dest)
  }
}

impl ToCss for GradientStop {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::ColorHint { color, hint } => {
        color.to_css(dest)?;
        if let Some(h) = hint {
          dest.write_char(' ')?;
          h.to_css(dest)?;
        }
        Ok(())
      }
      Self::Hint(h) => h.to_css(dest),
    }
  }
}

impl ToCss for GradientKeywordDirection {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    dest.write_str("to")?;
    if let Some(v) = self.vertical {
      dest.write_char(' ')?;
      v.to_css(dest)?;
    }
    if let Some(h) = self.horizontal {
      dest.write_char(' ')?;
      h.to_css(dest)?;
    }
    Ok(())
  }
}

impl ToCss for LinearGradientDirection {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Angle(a) => a.to_css(dest),
      Self::Keyword(kw) => kw.to_css(dest),
    }
  }
}

impl ToCss for LinearGradient {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let name = Self::FUNCTION_NAMES[usize::from(self.repeating)];

    let mut dir_buf = String::new();
    self.direction.to_css(&mut dir_buf)?;
    if dir_buf == "180deg" || dir_buf == "to bottom" {
      dir_buf.clear();
    }

    write_gradient_css(dest, name, &dir_buf, &self.interpolation, &self.stops)
  }
}

#[cfg(test)]
mod tests {
  use color::HueDirection;

  use super::*;
  use crate::style::ColorSpace;
  use crate::{
    resources::image_buffer::demultiplied,
    style::{FromCssStr, properties::gradient_utils::red_blue_stops},
    viewport::Viewport,
  };
  fn sizing() -> SizingContext {
    SizingContext::builder()
      .viewport(Viewport::new((200, 100)))
      .font_size(16.0)
      .line_height(0.0)
      .ch(16.0 / 2.0)
      .ex(16.0 / 2.0)
      .build()
  }

  #[test]
  fn test_parse_linear_gradient() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(to top right, #ff0000, #0000ff)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: Some(HorizontalKeyword::Right),
          vertical: Some(VerticalKeyword::Top),
        }),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: red_blue_stops(None, None).into(),
      })
    )
  }

  #[test]
  fn test_parse_angle() {
    for (input, expected) in [
      ("45deg", Angle::new(45.0)),
      ("200grad", Angle::new(180.0)),
      ("0.5turn", Angle::new(180.0)),
      ("90", Angle::new(90.0)),
    ] {
      assert_eq!(Angle::from_css_str(input), Ok(expected), "input: {input}");
    }
    // rad requires approximate comparison
    assert!(Angle::from_css_str("3.14159rad").is_ok_and(|a| (a.0 - 180.0).abs() < 0.001));
  }

  #[test]
  fn test_parse_direction_keywords() {
    use HorizontalKeyword::{Left, Right};
    use VerticalKeyword::{Bottom, Top};
    for (input, expected) in [
      (
        "to top",
        GradientKeywordDirection {
          horizontal: None,
          vertical: Some(Top),
        },
      ),
      (
        "to right",
        GradientKeywordDirection {
          horizontal: Some(Right),
          vertical: None,
        },
      ),
      (
        "to bottom",
        GradientKeywordDirection {
          horizontal: None,
          vertical: Some(Bottom),
        },
      ),
      (
        "to left",
        GradientKeywordDirection {
          horizontal: Some(Left),
          vertical: None,
        },
      ),
      (
        "to top right",
        GradientKeywordDirection {
          horizontal: Some(Right),
          vertical: Some(Top),
        },
      ),
      (
        "to bottom left",
        GradientKeywordDirection {
          horizontal: Some(Left),
          vertical: Some(Bottom),
        },
      ),
      (
        "to top left",
        GradientKeywordDirection {
          horizontal: Some(Left),
          vertical: Some(Top),
        },
      ),
      (
        "to bottom right",
        GradientKeywordDirection {
          horizontal: Some(Right),
          vertical: Some(Bottom),
        },
      ),
    ] {
      assert_eq!(
        GradientKeywordDirection::from_css_str(input),
        Ok(expected),
        "input: {input}"
      );
    }
  }

  /// Blink's `CSSAngleInterpolationType` blends the specified degrees as a number.
  #[test]
  fn an_angle_interpolates_its_specified_degrees() {
    for (from, to, progress, expected) in [
      (0.0, 360.0, 0.25, 90.0),
      (0.0, 720.0, 0.5, 360.0),
      (0.0, -3.0, 0.5, -1.5),
      (-3.0, 0.0, 0.5, -1.5),
    ] {
      let interpolated = Angle::interpolated(
        &Angle::new(from),
        &Angle::new(to),
        progress,
        &sizing(),
        Color::transparent().into(),
      );

      assert_eq!(
        *interpolated, expected,
        "{from}deg to {to}deg at {progress}"
      );
    }
  }

  #[test]
  fn an_angle_keeps_its_specified_degrees() {
    assert_eq!(Angle::from_css_str("720deg").map(|angle| *angle), Ok(720.0));
    assert_eq!(
      Angle::from_css_str("-1turn").map(|angle| *angle),
      Ok(-360.0)
    );
    assert_eq!(Angle::new(-90.0).to_css_string(), "-90deg");
  }

  /// Blink's `Gradient::EndPointsFromAngle` wraps the angle into [0, 360).
  #[test]
  fn a_gradient_angle_past_a_turn_points_as_its_normalized_angle() {
    for (angle, normalized) in [(450.0, 90.0), (-90.0, 270.0), (720.0, 0.0), (405.0, 45.0)] {
      let gradient = |degrees| {
        LinearGradient::builder()
          .direction(LinearGradientDirection::Angle(Angle::new(degrees)))
          .stops([])
          .build()
      };

      assert_eq!(
        gradient(angle).direction_components(40.0, 30.0),
        gradient(normalized).direction_components(40.0, 30.0),
        "{angle}deg"
      );
    }
  }

  #[test]
  fn test_parse_linear_gradient_with_angle() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(45deg, #ff0000, #0000ff)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Angle(Angle::new(45.0)),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: red_blue_stops(None, None).into(),
      })
    )
  }

  #[test]
  fn test_parse_linear_gradient_with_interpolation_color_space() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(in oklab, #ff0000, #0000ff)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::default(),
        interpolation: ColorInterpolationMethod {
          color_space: ColorSpace::Oklab,
          hue_direction: HueDirection::Shorter,
        },
        stops: red_blue_stops(None, None).into(),
      })
    );
  }

  #[test]
  fn relative_color_stops_interpolate_in_oklab() {
    let gradient =
      LinearGradient::from_css_str("linear-gradient(rgb(from red r g b), #0000ff)").unwrap();

    assert_eq!(gradient.interpolation.color_space, ColorSpace::Oklab);
  }

  #[test]
  fn interpolation_color_space_round_trips() {
    // The serialized form must stay valid CSS (direction and color space in one
    // clause), so re-parsing keeps the interpolation instead of dropping it.
    let gradient =
      LinearGradient::from_css_str("linear-gradient(to right in oklab, #ff0000, #0000ff)").unwrap();
    let reparsed = LinearGradient::from_css_str(&gradient.to_css_string()).unwrap();
    assert_eq!(gradient, reparsed);
    assert_eq!(reparsed.interpolation.color_space, ColorSpace::Oklab);
  }

  // Headless Chrome serializes the computed gradient as
  // `linear-gradient(in display-p3-linear, rgb(255, 0, 0), rgb(0, 0, 255))`.
  #[test]
  fn display_p3_linear_interpolation_round_trips() {
    let gradient =
      LinearGradient::from_css_str("linear-gradient(in display-p3-linear, red, blue)").unwrap();

    assert_eq!(
      gradient.interpolation.color_space,
      ColorSpace::DisplayP3Linear
    );
    assert_eq!(
      gradient.to_css_string(),
      "linear-gradient(in display-p3-linear, rgb(255, 0, 0), rgb(0, 0, 255))"
    );
  }

  #[test]
  fn test_parse_linear_gradient_with_interpolation_hue_direction() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(to right in oklch longer hue, red, blue)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: Some(HorizontalKeyword::Right),
          vertical: None,
        }),
        interpolation: ColorInterpolationMethod {
          color_space: ColorSpace::Oklch,
          hue_direction: HueDirection::Longer,
        },
        stops: [
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0xff0000)),
            hint: None,
          },
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0x0000ff)),
            hint: None,
          },
        ]
        .into(),
      })
    );
  }

  #[test]
  fn test_parse_linear_gradient_rejects_multiple_directions() {
    assert!(LinearGradient::from_css_str("linear-gradient(to right 45deg, red, blue)").is_err());
    assert!(LinearGradient::from_css_str("linear-gradient(45deg to right, red, blue)").is_err());
  }

  #[test]
  fn test_parse_linear_gradient_with_stops() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(to right, #ff0000 0%, #0000ff 100%)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: Some(HorizontalKeyword::Right),
          vertical: None,
        }),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: red_blue_stops(
          Some(StopPosition(Length::Percentage(0.0))),
          Some(StopPosition(Length::Percentage(100.0))),
        )
        .into(),
      })
    );
  }

  #[test]
  fn test_parse_linear_gradient_with_double_position_color_stop() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(to right, red 10% 20%, blue)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: Some(HorizontalKeyword::Right),
          vertical: None,
        }),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: [
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0xff0000)),
            hint: Some(StopPosition(Length::Percentage(10.0))),
          },
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0xff0000)),
            hint: Some(StopPosition(Length::Percentage(20.0))),
          },
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0x0000ff)),
            hint: None,
          },
        ]
        .into(),
      })
    );
  }

  #[test]
  fn test_parse_linear_gradient_with_hint() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(to right, #ff0000, 50%, #0000ff)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: Some(HorizontalKeyword::Right),
          vertical: None,
        }),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: [
          GradientStop::ColorHint {
            color: ColorInput::from(Color([255, 0, 0, 255])),
            hint: None,
          },
          GradientStop::Hint(StopPosition(Length::Percentage(50.0))),
          GradientStop::ColorHint {
            color: ColorInput::from(Color([0, 0, 255, 255])),
            hint: None,
          },
        ]
        .into(),
      })
    );
  }

  #[test]
  fn test_parse_linear_gradient_single_color() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(to bottom, #ff0000)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
          horizontal: None,
          vertical: Some(VerticalKeyword::Bottom),
        }),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: [GradientStop::ColorHint {
          color: ColorInput::from(Color([255, 0, 0, 255])),
          hint: None,
        }]
        .into(),
      })
    );
  }

  #[test]
  fn test_parse_linear_gradient_default_angle() {
    // Default angle is 180 degrees (to bottom)
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(#ff0000, #0000ff)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::default(),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: [
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0xff0000)),
            hint: None,
          },
          GradientStop::ColorHint {
            color: ColorInput::from(Color::from_rgb(0x0000ff)),
            hint: None,
          },
        ]
        .into(),
      })
    );
  }

  #[test]
  fn test_keyword_direction_to_angle() {
    assert_eq!(
      GradientKeywordDirection {
        horizontal: None,
        vertical: None
      }
      .to_angle(),
      Angle::new(180.0)
    );

    assert_eq!(
      GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Left),
        vertical: None
      }
      .to_angle(),
      Angle::new(270.0) // "to left" = 270deg
    );
    assert_eq!(
      GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Right),
        vertical: None
      }
      .to_angle(),
      Angle::new(90.0) // "to right" = 90deg
    );

    assert_eq!(
      GradientKeywordDirection {
        horizontal: None,
        vertical: Some(VerticalKeyword::Top)
      }
      .to_angle(),
      Angle::new(0.0)
    );
    assert_eq!(
      GradientKeywordDirection {
        horizontal: None,
        vertical: Some(VerticalKeyword::Bottom)
      }
      .to_angle(),
      Angle::new(180.0)
    );

    assert_eq!(
      GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Left),
        vertical: Some(VerticalKeyword::Top)
      }
      .to_angle(),
      Angle::new(-45.0)
    );
    assert_eq!(
      GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Right),
        vertical: Some(VerticalKeyword::Top)
      }
      .to_angle(),
      Angle::new(45.0)
    );
    assert_eq!(
      GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Left),
        vertical: Some(VerticalKeyword::Bottom)
      }
      .to_angle(),
      Angle::new(225.0)
    );
    assert_eq!(
      GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Right),
        vertical: Some(VerticalKeyword::Bottom)
      }
      .to_angle(),
      Angle::new(135.0)
    );
  }

  #[test]
  fn test_parse_linear_gradient_mixed_hints_and_colors() {
    assert_eq!(
      LinearGradient::from_css_str("linear-gradient(45deg, #ff0000, 25%, #00ff00, 75%, #0000ff)"),
      Ok(LinearGradient {
        repeating: false,
        direction: LinearGradientDirection::Angle(Angle::new(45.0)),
        interpolation: ColorInterpolationMethod::LEGACY,
        stops: [
          GradientStop::ColorHint {
            color: Color([255, 0, 0, 255]).into(),
            hint: None,
          },
          GradientStop::Hint(StopPosition(Length::Percentage(25.0))),
          GradientStop::ColorHint {
            color: Color([0, 255, 0, 255]).into(),
            hint: None,
          },
          GradientStop::Hint(StopPosition(Length::Percentage(75.0))),
          GradientStop::ColorHint {
            color: Color([0, 0, 255, 255]).into(),
            hint: None,
          },
        ]
        .into(),
      })
    );
  }

  #[test]
  fn test_linear_gradient_at_simple() {
    let gradient = LinearGradient {
      repeating: false,
      direction: LinearGradientDirection::default(),
      interpolation: ColorInterpolationMethod::LEGACY,
      stops: red_blue_stops(
        Some(StopPosition(Length::Percentage(0.0))),
        Some(StopPosition(Length::Percentage(100.0))),
      )
      .into(),
    };

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 100, 100, &sizing, Color::black().into(), false);

    // Pixels sample at their centres, as Skia's shaders do, so the first row is half a pixel in.
    let color_top = demultiplied(tile.sample_pixel(50, 0));
    assert_eq!(color_top, [254, 0, 1, 255]);

    let color_bottom = demultiplied(tile.sample_pixel(50, 100));
    assert_eq!(color_bottom, [0, 0, 255, 255]);

    let color_middle = demultiplied(tile.sample_pixel(50, 50));
    assert_eq!(color_middle, [126, 0, 129, 255]);
  }

  #[test]
  fn test_linear_gradient_at_horizontal() {
    let gradient = LinearGradient {
      repeating: false,
      direction: LinearGradientDirection::Angle(Angle::new(90.0)),
      interpolation: ColorInterpolationMethod::LEGACY,
      stops: red_blue_stops(
        Some(StopPosition(Length::Percentage(0.0))),
        Some(StopPosition(Length::Percentage(100.0))),
      )
      .into(),
    };

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();

    let tile = LinearGradientTile::new(&gradient, 100, 100, &sizing, Color::black().into(), false);
    let color_left = demultiplied(tile.sample_pixel(0, 50));
    assert_eq!(color_left, [254, 0, 1, 255]);

    let color_right = demultiplied(tile.sample_pixel(100, 50));
    assert_eq!(color_right, [0, 0, 255, 255]);
  }

  #[test]
  fn test_keyword_corner_direction_uses_aspect_ratio() {
    let gradient = LinearGradient {
      repeating: false,
      direction: LinearGradientDirection::Keyword(GradientKeywordDirection {
        horizontal: Some(HorizontalKeyword::Right),
        vertical: Some(VerticalKeyword::Bottom),
      }),
      interpolation: ColorInterpolationMethod::LEGACY,
      stops: red_blue_stops(
        Some(StopPosition(Length::Percentage(0.0))),
        Some(StopPosition(Length::Percentage(100.0))),
      )
      .into(),
    };

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((200, 100)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 200, 100, &sizing, Color::black().into(), false);

    assert!((tile.dir_x - 0.4472136).abs() < 0.001);
    assert!((tile.dir_y - 0.8944272).abs() < 0.001);
  }

  #[test]
  fn test_linear_gradient_at_single_color() {
    let gradient = LinearGradient {
      repeating: false,
      direction: LinearGradientDirection::Angle(Angle::new(0.0)),
      interpolation: ColorInterpolationMethod::LEGACY,
      stops: [GradientStop::ColorHint {
        color: Color([255, 0, 0, 255]).into(), // Red
        hint: None,
      }]
      .into(),
    };

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 100, 100, &sizing, Color::black().into(), false);
    let color = demultiplied(tile.sample_pixel(50, 50));
    assert_eq!(color, [255, 0, 0, 255]);
  }

  #[test]
  fn test_linear_gradient_at_no_steps() {
    let gradient = LinearGradient {
      repeating: false,
      direction: LinearGradientDirection::Angle(Angle::new(0.0)),
      interpolation: ColorInterpolationMethod::LEGACY,
      stops: [].into(),
    };

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 100, 100, &sizing, Color::black().into(), false);
    let color = demultiplied(tile.sample_pixel(50, 50));
    assert_eq!(color, [0, 0, 0, 0]);
  }

  #[test]
  fn test_repeating_linear_gradient_stripes() {
    let gradient = LinearGradient::builder()
      .repeating(true)
      .direction(LinearGradientDirection::Angle(Angle::new(90.0)))
      .stops([
        GradientStop::ColorHint {
          color: Color([255, 0, 0, 255]).into(),
          hint: Some(StopPosition(Length::Px(0.0))),
        },
        GradientStop::ColorHint {
          color: Color([255, 0, 0, 255]).into(),
          hint: Some(StopPosition(Length::Px(5.0))),
        },
        GradientStop::ColorHint {
          color: Color([0, 0, 255, 255]).into(),
          hint: Some(StopPosition(Length::Px(5.0))),
        },
        GradientStop::ColorHint {
          color: Color([0, 0, 255, 255]).into(),
          hint: Some(StopPosition(Length::Px(10.0))),
        },
      ])
      .build();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((40, 1)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 40, 1, &sizing, Color::black().into(), false);

    assert_eq!(
      [
        demultiplied(tile.sample_pixel(2, 0)),
        demultiplied(tile.sample_pixel(7, 0)),
        demultiplied(tile.sample_pixel(12, 0)),
        demultiplied(tile.sample_pixel(17, 0)),
      ],
      [
        [255, 0, 0, 255],
        [0, 0, 255, 255],
        [255, 0, 0, 255],
        [0, 0, 255, 255],
      ]
    );
  }

  #[test]
  fn test_linear_gradient_px_stops_crisp_line() {
    let gradient =
      LinearGradient::from_css_str("linear-gradient(to right, grey 1px, transparent 1px)").unwrap();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((40, 40)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 40, 40, &sizing, Color::black().into(), false);

    let c0 = demultiplied(tile.sample_pixel(0, 0));
    assert_eq!(c0, [128, 128, 128, 255]);

    let c1 = demultiplied(tile.sample_pixel(1, 0));
    assert_eq!(c1, [0, 0, 0, 0]);

    let c2 = demultiplied(tile.sample_pixel(40, 0));
    assert_eq!(c2, [0, 0, 0, 0]);
  }

  #[test]
  fn test_linear_gradient_vertical_px_stops_top_pixel() {
    let gradient =
      LinearGradient::from_css_str("linear-gradient(to bottom, grey 1px, transparent 1px)")
        .unwrap();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((40, 40)))
      .build();
    let tile = LinearGradientTile::new(&gradient, 40, 40, &sizing, Color::black().into(), false);

    // color at top-left (0, 0) should be grey (1px hard stop)
    assert_eq!(demultiplied(tile.sample_pixel(0, 0)), [128, 128, 128, 255]);
  }

  #[test]
  fn test_stop_position_parsing() {
    for (input, expected) in [
      ("75%", StopPosition(Length::Percentage(75.0))),
      ("50%", StopPosition(Length::Percentage(50.0))),
      ("12px", StopPosition(Length::Px(12.0))),
      ("8px", StopPosition(Length::Px(8.0))),
    ] {
      assert_eq!(
        StopPosition::from_css_str(input),
        Ok(expected),
        "input: {input}"
      );
    }

    assert!(StopPosition::from_css_str("0.25").is_err());
  }

  #[test]
  fn resolve_stops_percentage_and_px_linear() {
    let gradient = LinearGradient::builder()
      .direction(LinearGradientDirection::Angle(Angle::new(0.0)))
      .stops([
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Percentage(0.0))),
        },
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Percentage(50.0))),
        },
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Px(100.0))),
        },
      ])
      .build();

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((200, 100)))
      .build();

    let resolved = ResolvedGradientStop::resolve(
      &gradient.stops,
      sizing.viewport.size.width.unwrap_or_default() as f32,
      &sizing,
      Color::black().into(),
    );
    assert_eq!(resolved.len(), 3);
    assert!((resolved[0].position - 0.0).abs() < 1e-3);
    assert!((resolved[1].position - 100.0).abs() < 1e-3);
    assert!((resolved[2].position - 100.0).abs() < 1e-3);
  }

  #[test]
  fn resolve_stops_equal_positions_allowed_linear() {
    let gradient = LinearGradient::builder()
      .direction(LinearGradientDirection::Angle(Angle::new(0.0)))
      .stops([
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Px(0.0))),
        },
        GradientStop::ColorHint {
          color: Color::black().into(),
          hint: Some(StopPosition(Length::Px(0.0))),
        },
      ])
      .build();
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((200, 100)))
      .build();

    let resolved = ResolvedGradientStop::resolve(
      &gradient.stops,
      sizing.viewport.size.width.unwrap_or_default() as f32,
      &sizing,
      Color::black().into(),
    );
    assert_eq!(resolved.len(), 2);
    assert!((resolved[0].position - 0.0).abs() < 1e-3);
    assert!((resolved[1].position - 0.0).abs() < 1e-3);
  }
}

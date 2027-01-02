use std::{
  fmt,
  hash::{Hash, Hasher},
  ops::{Deref, DerefMut, Mul, MulAssign},
};

use crate::geometry::Point;
use crate::math::{NEARLY_ZERO, eq_f32, hash_f32};
use cssparser::{ParseError as CssParseError, Parser, Token, match_ignore_ascii_case};

use crate::style::{
  Angle, ComputedValue, FromCss, Holds, InterpolationContext, Length, ListInterpolationStrategy,
  ParseMode, ParseResult, PercentageNumber, SizingContext, SpacePair, ToCss, ValueParser, discrete,
  impl_computed_fields, lerp, unexpected_token,
};

const DEFAULT_SCALE: f32 = 1.0;

/// Represents a single CSS transform operation
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Transform {
  /// Translates an element along the X-axis and Y-axis by the specified lengths
  Translate(Length, Length),
  /// Scales an element by the specified factors
  Scale(f32, f32),
  /// Scales an element along X, Y, and Z (`scale3d()` / `scaleZ()`, `native-motion` only).
  #[cfg(feature = "native-motion")]
  Scale3d(f32, f32, f32),
  /// Rotates an element (2D rotation) by angle in degrees
  Rotate(Angle),
  /// Skews an element by the specified angles
  Skew(Angle, Angle),
  /// Applies raw affine matrix values
  Matrix(Affine),
  /// Applies a 3D transform operation (`native-motion` only).
  #[cfg(feature = "native-motion")]
  Transform3d(Box<crate::style::Transform3d>),
}

impl ComputedValue for Transform {
  fn make_computed(&mut self, sizing: &SizingContext) {
    match self {
      Transform::Translate(x, y) => {
        x.make_computed(sizing);
        y.make_computed(sizing);
      }
      #[cfg(feature = "native-motion")]
      Transform::Transform3d(op) => op.make_computed(sizing),
      #[cfg(feature = "native-motion")]
      Transform::Scale3d(..) => {}
      Transform::Scale(..) | Transform::Rotate(_) | Transform::Skew(..) | Transform::Matrix(_) => {}
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::Translate(x, y) => x.list_bytes(held) + y.list_bytes(held),
      #[cfg(feature = "native-motion")]
      Self::Transform3d(op) => op.list_bytes(held),
      #[cfg(feature = "native-motion")]
      Self::Scale3d(..) => 0,
      Self::Scale(..) | Self::Rotate(_) | Self::Skew(..) | Self::Matrix(_) => 0,
    }
  }

  const LIST_INTERPOLATION: ListInterpolationStrategy =
    ListInterpolationStrategy::PadToLongestWithNeutral;

  fn neutral_value_like(other: &Self) -> Option<Self> {
    Some(match other {
      Transform::Translate(_, _) => Transform::Translate(Length::zero(), Length::zero()),
      Transform::Scale(_, _) => Transform::Scale(1.0, 1.0),
      #[cfg(feature = "native-motion")]
      Transform::Scale3d(_, _, _) => Transform::Scale3d(1.0, 1.0, 1.0),
      Transform::Rotate(_) => Transform::Rotate(Angle::zero()),
      Transform::Skew(_, _) => Transform::Skew(Angle::zero(), Angle::zero()),
      Transform::Matrix(_) => Transform::Matrix(Affine::IDENTITY),
      #[cfg(feature = "native-motion")]
      Transform::Transform3d(op) => op.neutral_value_like(),
    })
  }

  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match (from, to) {
      (Transform::Translate(from_x, from_y), Transform::Translate(to_x, to_y)) => {
        Transform::Translate(at.between(from_x, to_x), at.between(from_y, to_y))
      }
      (Transform::Scale(from_x, from_y), Transform::Scale(to_x, to_y)) => Transform::Scale(
        lerp(*from_x, *to_x, at.progress),
        lerp(*from_y, *to_y, at.progress),
      ),
      #[cfg(feature = "native-motion")]
      (Transform::Scale3d(fx, fy, fz), Transform::Scale3d(tx, ty, tz)) => Transform::Scale3d(
        lerp(*fx, *tx, at.progress),
        lerp(*fy, *ty, at.progress),
        lerp(*fz, *tz, at.progress),
      ),
      #[cfg(feature = "native-motion")]
      (Transform::Scale(fx, fy), Transform::Scale3d(tx, ty, tz)) => Transform::Scale3d(
        lerp(*fx, *tx, at.progress),
        lerp(*fy, *ty, at.progress),
        lerp(1.0, *tz, at.progress),
      ),
      #[cfg(feature = "native-motion")]
      (Transform::Scale3d(fx, fy, fz), Transform::Scale(tx, ty)) => Transform::Scale3d(
        lerp(*fx, *tx, at.progress),
        lerp(*fy, *ty, at.progress),
        lerp(*fz, 1.0, at.progress),
      ),
      (Transform::Rotate(from_angle), Transform::Rotate(to_angle)) => {
        Transform::Rotate(at.between(from_angle, to_angle))
      }
      (Transform::Skew(from_x, from_y), Transform::Skew(to_x, to_y)) => {
        Transform::Skew(at.between(from_x, to_x), at.between(from_y, to_y))
      }
      #[cfg(feature = "native-motion")]
      (Transform::Matrix(from_affine), Transform::Matrix(to_affine)) => {
        match crate::style::blend_mat4(
          crate::style::Mat4::from_affine(*from_affine),
          crate::style::Mat4::from_affine(*to_affine),
          f64::from(at.progress),
        ) {
          Some(m) => {
            if let Some(affine) = m.to_projective().to_affine() {
              Transform::Matrix(affine)
            } else {
              Transform::Transform3d(Box::new(crate::style::Transform3d::Matrix3d(
                m.to_f32_array(),
              )))
            }
          }
          None => discrete(from, to, at.progress),
        }
      }
      #[cfg(not(feature = "native-motion"))]
      (Transform::Matrix(from_affine), Transform::Matrix(to_affine)) => Transform::Matrix(Affine {
        a: lerp(from_affine.a, to_affine.a, at.progress),
        b: lerp(from_affine.b, to_affine.b, at.progress),
        c: lerp(from_affine.c, to_affine.c, at.progress),
        d: lerp(from_affine.d, to_affine.d, at.progress),
        x: lerp(from_affine.x, to_affine.x, at.progress),
        y: lerp(from_affine.y, to_affine.y, at.progress),
      }),
      #[cfg(feature = "native-motion")]
      (Transform::Transform3d(f), Transform::Transform3d(t)) => {
        crate::style::Transform3d::between(f, t, at)
      }
      #[cfg(feature = "native-motion")]
      (Transform::Transform3d(f), Transform::Translate(tx, ty)) => f
        .between_with_translate(tx, ty, true, at)
        .unwrap_or_else(|| discrete(from, to, at.progress)),
      #[cfg(feature = "native-motion")]
      (Transform::Translate(fx, fy), Transform::Transform3d(t)) => t
        .between_with_translate(fx, fy, false, at)
        .unwrap_or_else(|| discrete(from, to, at.progress)),
      #[cfg(feature = "native-motion")]
      (Transform::Transform3d(f), Transform::Rotate(ta)) => f
        .between_with_rotate(*ta, true, at)
        .unwrap_or_else(|| discrete(from, to, at.progress)),
      #[cfg(feature = "native-motion")]
      (Transform::Rotate(fa), Transform::Transform3d(t)) => t
        .between_with_rotate(*fa, false, at)
        .unwrap_or_else(|| discrete(from, to, at.progress)),
      _ => discrete(from, to, at.progress),
    }
  }
}

// | a c x |
// | b d y |
// | 0 0 1 |
/// An affine transform matrix, representing a combination of translation, rotation, scaling, and skewing.
#[derive(Debug, Clone, Copy, Default)]
pub struct Affine {
  /// Horizontal scaling / cosine of rotation
  pub a: f32,
  /// Horizontal shear / sine of rotation
  pub b: f32,
  /// Vertical shear / negative sine of rotation
  pub c: f32,
  /// Vertical scaling / cosine of rotation
  pub d: f32,
  /// Horizontal translation (always orthogonal regardless of rotation)
  pub x: f32,
  /// Vertical translation (always orthogonal regardless of rotation)
  pub y: f32,
}

impl PartialEq for Affine {
  fn eq(&self, other: &Self) -> bool {
    eq_f32(self.a, other.a)
      && eq_f32(self.b, other.b)
      && eq_f32(self.c, other.c)
      && eq_f32(self.d, other.d)
      && eq_f32(self.x, other.x)
      && eq_f32(self.y, other.y)
  }
}

impl Eq for Affine {}

impl Hash for Affine {
  fn hash<H: Hasher>(&self, state: &mut H) {
    for value in self.to_cols_array() {
      hash_f32(value, state);
    }
  }
}

impl Mul<Affine> for Affine {
  type Output = Affine;

  /// `SkMatrix::setConcat`: `self` after `rhs`, the scale-and-translate case in floats and the
  /// rest through `muladdmul`'s doubles.
  fn mul(self, rhs: Affine) -> Self::Output {
    if self == Affine::IDENTITY {
      return rhs;
    }

    if rhs == Affine::IDENTITY {
      return self;
    }

    if self.b == 0.0 && self.c == 0.0 && rhs.b == 0.0 && rhs.c == 0.0 {
      return Affine {
        a: self.a * rhs.a,
        b: 0.0,
        c: 0.0,
        d: self.d * rhs.d,
        x: self.a * rhs.x + self.x,
        y: self.d * rhs.y + self.y,
      };
    }

    let mul_add_mul = |a: f32, b: f32, c: f32, d: f32| {
      (f64::from(a) * f64::from(b) + f64::from(c) * f64::from(d)) as f32
    };

    Affine {
      a: mul_add_mul(self.a, rhs.a, self.c, rhs.b),
      b: mul_add_mul(self.b, rhs.a, self.d, rhs.b),
      c: mul_add_mul(self.a, rhs.c, self.c, rhs.d),
      d: mul_add_mul(self.b, rhs.c, self.d, rhs.d),
      x: mul_add_mul(self.a, rhs.x, self.c, rhs.y) + self.x,
      y: mul_add_mul(self.b, rhs.x, self.d, rhs.y) + self.y,
    }
  }
}

impl MulAssign<Affine> for Affine {
  fn mul_assign(&mut self, rhs: Affine) {
    *self = *self * rhs;
  }
}

impl Affine {
  /// Whether every entry is finite and neither axis collapses to a point. A rank-1 matrix passes,
  /// which `is_invertible` rejects, so it still reaches the paint it transforms.
  #[cfg(feature = "svg")]
  pub(crate) fn is_renderable(self) -> bool {
    let Point {
      x: scale_x,
      y: scale_y,
    } = self.row_scales();

    self.to_cols_array().iter().all(|entry| entry.is_finite())
      && scale_x > f32::EPSILON
      && scale_y > f32::EPSILON
  }

  /// The length of each row of the linear part, the scale the transform gives each axis.
  #[cfg(feature = "svg")]
  pub fn row_scales(self) -> Point<f32> {
    Point::new(self.a.hypot(self.c), self.b.hypot(self.d))
  }

  /// The scale Blink's `LayoutSVGShape::StrokeWidthForMarkerUnits` divides a non-scaling stroke by:
  /// the root mean square of the axis scales.
  #[cfg(feature = "svg")]
  pub(crate) fn root_mean_square_scale(self) -> f32 {
    let (x, y) = self.scale_components();

    ((x * x + y * y) / 2.0).sqrt()
  }

  /// Blink's `AffineTransform::Inverse` where `IsInvertible` holds: a normal determinant. It
  /// divides in double precision as Blink does. Approximate: the result rounds to `f32`, so a scale
  /// times its inverse can miss one by an ulp, and the determinant is tested after an `f32` cast
  /// where Blink tests the double.
  #[cfg(feature = "svg")]
  pub(crate) fn normal_inverse(self) -> Option<Self> {
    let [a, b, c, d, x, y] = [self.a, self.b, self.c, self.d, self.x, self.y].map(f64::from);
    let det = a * d - b * c;

    if !(det as f32).is_normal() {
      return None;
    }

    Some(Self {
      a: (d / det) as f32,
      b: (-b / det) as f32,
      c: (-c / det) as f32,
      d: (a / det) as f32,
      x: ((c * y - d * x) / det) as f32,
      y: ((b * x - a * y) / det) as f32,
    })
  }

  /// Converts the affine transform to a column-major array.
  pub fn to_cols_array(&self) -> [f32; 6] {
    [self.a, self.b, self.c, self.d, self.x, self.y]
  }

  /// Returns the identity transform
  pub const IDENTITY: Self = Self {
    a: 1.0,
    b: 0.0,
    c: 0.0,
    d: 1.0,
    x: 0.0,
    y: 0.0,
  };

  /// A singular zero matrix, used when a 3D Z scale of zero collapses the transform.
  pub const ZERO: Self = Self {
    a: 0.0,
    b: 0.0,
    c: 0.0,
    d: 0.0,
    x: 0.0,
    y: 0.0,
  };

  /// Returns true if the transform is the identity transform
  pub fn is_identity(self) -> bool {
    (self.a - 1.0).abs() < 1e-6
      && self.b.abs() < 1e-6
      && self.c.abs() < 1e-6
      && (self.d - 1.0).abs() < 1e-6
      && self.x.abs() < 1e-6
      && self.y.abs() < 1e-6
  }

  /// Geometric mean of the X and Y axis scales.
  pub fn uniform_scale(self) -> f32 {
    let sx = (self.a * self.a + self.b * self.b).sqrt();
    let sy = (self.c * self.c + self.d * self.d).sqrt();
    (sx * sy).sqrt()
  }

  /// Returns true if the transform is only a translation
  pub fn only_translation(self) -> bool {
    (self.a - 1.0).abs() < 1e-8
      && self.b.abs() < 1e-8
      && self.c.abs() < 1e-8
      && (self.d - 1.0).abs() < 1e-8
  }

  /// Creates a new rotation transform, as gfx's `Transform::Rotate` takes the angle's
  /// [`Angle::sin_cos_degrees`].
  pub fn rotation(angle: Angle) -> Self {
    let (sin, cos) = angle.sin_cos_degrees();

    Self {
      a: cos,
      b: sin,
      c: -sin,
      d: cos,
      x: 0.0,
      y: 0.0,
    }
  }

  /// Creates a new translation transform
  pub const fn translation(x: f32, y: f32) -> Self {
    Self {
      x,
      y,
      ..Self::IDENTITY
    }
  }

  /// Creates a new scale transform
  pub const fn scale(x: f32, y: f32) -> Self {
    Self {
      a: x,
      b: 0.0,
      c: 0.0,
      d: y,
      x: 0.0,
      y: 0.0,
    }
  }

  /// Transforms a point by the transform
  #[inline(always)]
  pub fn transform_point(self, x: f32, y: f32) -> (f32, f32) {
    // Exact, as Skia's type mask is, so a skew too small for `only_translation` still applies.
    if self.is_translation() {
      return (x + self.x, y + self.y);
    }

    (
      self.a * x + self.c * y + self.x,
      self.b * x + self.d * y + self.y,
    )
  }

  /// Skia's `SkMatrix::mapVector`: `(x, y)` under the linear part alone, translation left out.
  #[deprecated(note = "unused by takumi; removed in v3")]
  pub fn transform_vector(self, x: f32, y: f32) -> (f32, f32) {
    (self.a * x + self.c * y, self.b * x + self.d * y)
  }

  /// cc's `MathUtil::ComputeTransform2dScaleComponents`: how far the transform stretches its x
  /// and y axes.
  pub fn scale_components(self) -> (f32, f32) {
    (self.a.hypot(self.b), self.c.hypot(self.d))
  }

  /// cc's filtered render surface: its `surface_contents_scale`, how far the transform stretches
  /// each axis, and the transform left to place the surface, which
  /// `ConcatInverseSurfaceContentsScale` leaves whole when either scale is zero.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:cc/trees/draw_property_utils.cc>
  pub fn decompose_layer(self) -> (Point<f32>, Self) {
    let (x, y) = self.scale_components();
    let residual = if x != 0.0 && y != 0.0 {
      Self {
        a: self.a / x,
        b: self.b / x,
        c: self.c / y,
        d: self.d / y,
        ..self
      }
    } else {
      self
    };

    (Point { x, y }, residual)
  }

  /// The inverse of the residual [`Affine::decompose_layer`] leaves, the scale after the whole
  /// transform's inverse, so a residual too thin for [`Affine::invert`]'s cutoff still inverts
  /// wherever the transform does.
  pub fn invert_layer_residual(self) -> Option<Self> {
    let (x, y) = self.scale_components();
    let inverse = self.invert()?;

    if x != 0.0 && y != 0.0 {
      Some(Self::scale(x, y) * inverse)
    } else {
      Some(inverse)
    }
  }

  /// Whether the transform only moves, exactly, which a layer it places needs no resampling for.
  /// [`Affine::only_translation`] is the tolerant test.
  pub fn is_translation(self) -> bool {
    self.a == 1.0 && self.b == 0.0 && self.c == 0.0 && self.d == 1.0
  }

  /// Creates a new skew transform, as gfx's `Transform::Skew` takes `TanDegrees` of each angle in
  /// double precision.
  pub(crate) fn skew(x: Angle, y: Angle) -> Self {
    let tan_degrees = |angle: Angle| f64::from(*angle).to_radians().tan() as f32;
    let (tanx, tany) = (tan_degrees(x), tan_degrees(y));

    Self {
      a: 1.0,
      b: tany,
      c: tanx,
      d: 1.0,
      x: 0.0,
      y: 0.0,
    }
  }

  /// Calculates the determinant of the transform
  #[inline(always)]
  pub(crate) fn determinant(self) -> f32 {
    self.a * self.d - self.b * self.c
  }

  /// Returns true if the transform is invertible
  #[inline(always)]
  pub fn is_invertible(self) -> bool {
    self.determinant().abs() > f32::EPSILON
  }

  /// Inverts the transform, returns `None` if the transform is not invertible
  pub fn invert(self) -> Option<Self> {
    let det = self.determinant();
    if det.abs() < f32::EPSILON {
      return None;
    }

    let inv_det = 1.0 / det;

    Some(Self {
      a: self.d * inv_det,
      b: self.b * -inv_det,
      c: self.c * -inv_det,
      d: self.a * inv_det,
      x: (self.d * self.x - self.c * self.y) * -inv_det,
      y: (self.b * self.x - self.a * self.y) * inv_det,
    })
  }

  /// `SkMatrix::invert`: the inverse through doubles, none where the determinant is
  /// nearly zero or the inverse leaves the finite range.
  pub fn skia_invert(self) -> Option<Self> {
    let Affine { a, b, c, d, x, y } = self;

    if self == Affine::IDENTITY {
      return Some(self);
    }

    let inverse = if b == 0.0 && c == 0.0 {
      let inv_x = 1.0 / a;
      let inv_y = 1.0 / d;

      Affine {
        a: inv_x,
        b: 0.0,
        c: 0.0,
        d: inv_y,
        x: -x * inv_x,
        y: -y * inv_y,
      }
    } else {
      let det = f64::from(a) * f64::from(d) - f64::from(c) * f64::from(b);

      if (det as f32).abs() <= NEARLY_ZERO * NEARLY_ZERO * NEARLY_ZERO {
        return None;
      }

      let inv_det = 1.0 / det;
      let cross_scale = |p: f32, q: f32, r: f32, s: f32| {
        ((f64::from(p) * f64::from(q) - f64::from(r) * f64::from(s)) * inv_det) as f32
      };

      Affine {
        a: (f64::from(d) * inv_det) as f32,
        b: (-f64::from(b) * inv_det) as f32,
        c: (-f64::from(c) * inv_det) as f32,
        d: (f64::from(a) * inv_det) as f32,
        x: cross_scale(c, y, d, x),
        y: cross_scale(b, x, a, y),
      }
    };

    inverse
      .to_cols_array()
      .iter()
      .all(|value| value.is_finite())
      .then_some(inverse)
  }

  /// The transforms composed left to right into an [`Affine`].
  pub(crate) fn from_transforms<'a, I: Iterator<Item = &'a Transform>>(
    transforms: I,
    zoom: f32,
    width: f32,
    height: f32,
  ) -> Affine {
    let mut instance = Affine::IDENTITY;

    for transform in transforms {
      instance *= match transform {
        Transform::Translate(x_length, y_length) => Affine::translation(
          x_length.used_px(zoom, width),
          y_length.used_px(zoom, height),
        ),
        Transform::Scale(x_scale, y_scale) => Affine::scale(*x_scale, *y_scale),
        #[cfg(feature = "native-motion")]
        Transform::Scale3d(x_scale, y_scale, z_scale) => {
          if *z_scale == 0.0 {
            return Affine::ZERO;
          }
          Affine::scale(*x_scale, *y_scale)
        }
        Transform::Rotate(angle) => Affine::rotation(*angle),
        Transform::Skew(x_angle, y_angle) => Affine::skew(*x_angle, *y_angle),
        Transform::Matrix(affine) => *affine,
        #[cfg(feature = "native-motion")]
        Transform::Transform3d(_) => Affine::IDENTITY,
      };
    }

    instance
  }
}

impl Affine {
  fn parse<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let mut entries = [0.0; 6];

    for (index, entry) in entries.iter_mut().enumerate() {
      if index > 0 {
        input.mode.skip_separator(input)?;
      }

      *entry = input.expect_number()?;
    }

    let [a, b, c, d, x, y] = entries;

    Ok(Affine { a, b, c, d, x, y })
  }
}

impl<'i> FromCss<'i> for Affine {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Self::parse(input)
  }

  const VALID_TOKENS: &'static [&'static str] = &["<number>"];
}

/// An SVG `transform` attribute takes bare numbers as px and degrees, and optional commas.
impl ParseMode {
  /// The comma between two arguments, which an SVG attribute may leave out.
  fn skip_separator<'i>(self, input: &mut Parser<'i>) -> ParseResult<'i, ()> {
    if self == Self::SvgAttribute {
      let _ = input.try_parse(Parser::expect_comma);
    } else {
      input.expect_comma()?;
    }

    Ok(())
  }

  fn length<'i>(self, input: &mut Parser<'i>) -> ParseResult<'i, Length> {
    if self == Self::SvgAttribute {
      Ok(Length::Px(input.expect_number()?))
    } else {
      Length::from_css(input)
    }
  }

  fn angle<'i>(self, input: &mut Parser<'i>) -> ParseResult<'i, Angle> {
    if self == Self::SvgAttribute {
      Ok(Angle::new(input.expect_number()?))
    } else {
      Angle::from_css(input)
    }
  }
}

/// A collection of transform operations that can be applied together
#[derive(Debug, Clone, PartialEq)]
pub struct Transforms(pub Box<[Transform]>);

impl<'i> FromCss<'i> for Transforms {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Self::parse(input)
  }

  const VALID_TOKENS: &'static [&'static str] = Transform::VALID_TOKENS;
}

impl Transforms {
  fn parse<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let mut transforms = Vec::new();

    while !input.is_exhausted() {
      transforms.push(Transform::parse(input)?);

      if input.mode == ParseMode::SvgAttribute {
        let _ = input.try_parse(Parser::expect_comma);
      }
    }

    Ok(Transforms(transforms.into_boxed_slice()))
  }

  /// The list an SVG `transform` attribute writes, none when it is malformed.
  #[cfg(feature = "svg")]
  pub(crate) fn from_svg_attribute(text: &str) -> Option<Self> {
    Self::from_css_in(&mut ParseMode::SvgAttribute.parser(&mut Parser::new(text))).ok()
  }
}

impl ComputedValue for Transforms {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.0.make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.0.list_bytes(held)
  }

  fn missing_value() -> Option<Self> {
    <Box<[Transform]>>::missing_value().map(Self)
  }

  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    #[cfg(feature = "native-motion")]
    {
      Self(crate::style::interpolate_transforms(&from.0, &to.0, at))
    }
    #[cfg(not(feature = "native-motion"))]
    {
      Self(at.between(&from.0, &to.0))
    }
  }
}

impl Deref for Transforms {
  type Target = Box<[Transform]>;
  fn deref(&self) -> &Self::Target {
    &self.0
  }
}

impl DerefMut for Transforms {
  fn deref_mut(&mut self) -> &mut Self::Target {
    &mut self.0
  }
}

impl From<Box<[Transform]>> for Transforms {
  fn from(box_slice: Box<[Transform]>) -> Self {
    Self(box_slice)
  }
}

impl From<Vec<Transform>> for Transforms {
  fn from(vec: Vec<Transform>) -> Self {
    Self(vec.into_boxed_slice())
  }
}

impl<const N: usize> From<[Transform; N]> for Transforms {
  fn from(arr: [Transform; N]) -> Self {
    Self(Box::from(arr))
  }
}

fn write_pair<W: fmt::Write, T: ToCss>(dest: &mut W, name: &str, x: &T, y: &T) -> fmt::Result {
  dest.write_str(name)?;
  dest.write_char('(')?;
  x.to_css(dest)?;
  dest.write_str(", ")?;
  y.to_css(dest)?;
  dest.write_char(')')
}

impl ToCss for Transform {
  const LIST_SEPARATOR: &'static str = " ";

  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Translate(x, y) => write_pair(dest, "translate", x, y),
      Self::Scale(x, y) => write!(dest, "scale({x}, {y})"),
      #[cfg(feature = "native-motion")]
      Self::Scale3d(x, y, z) => write!(dest, "scale3d({x}, {y}, {z})"),
      Self::Rotate(a) => {
        dest.write_str("rotate(")?;
        a.to_css(dest)?;
        dest.write_char(')')
      }
      Self::Skew(x, y) => write_pair(dest, "skew", x, y),
      Self::Matrix(affine) => affine.to_css(dest),
      #[cfg(feature = "native-motion")]
      Self::Transform3d(op) => op.write_css(dest),
    }
  }
}

impl ToCss for Affine {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    let Self { a, b, c, d, x, y } = self;
    write!(dest, "matrix({a}, {b}, {c}, {d}, {x}, {y})")
  }
}

impl_computed_fields!(to_css Transforms);

#[cfg(not(feature = "native-motion"))]
fn parse_zero_z<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, ()> {
  if !Length::parse_fixed(input)?.is_zero() {
    return Err(CssParseError::unexpected_token());
  }

  Ok(())
}

#[cfg(not(feature = "native-motion"))]
fn parse_2d_matrix3d<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Affine> {
  let mut m = [0.0; 16];

  for (index, entry) in m.iter_mut().enumerate() {
    if index > 0 {
      input.expect_comma()?;
    }

    *entry = input.expect_number()?;
  }

  if m[15] != 1.0 || [2, 3, 6, 7, 8, 9, 11, 14].into_iter().any(|i| m[i] != 0.0) {
    return Err(CssParseError::unexpected_token());
  }
  if m[10] == 0.0 {
    return Ok(Affine {
      a: 0.0,
      b: 0.0,
      c: 0.0,
      d: 0.0,
      x: 0.0,
      y: 0.0,
    });
  }

  Ok(Affine {
    a: m[0],
    b: m[1],
    c: m[4],
    d: m[5],
    x: m[12],
    y: m[13],
  })
}

fn has_second_arg(input: &mut ValueParser<'_, '_>) -> bool {
  let has_comma = input.try_parse(Parser::expect_comma).is_ok();
  if input.mode == ParseMode::SvgAttribute {
    !input.is_exhausted()
  } else {
    has_comma
  }
}

impl Transform {
  fn parse<'i>(parser: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let function = match parser.next()?.clone() {
      Token::Function(function) => function,
      // An SVG attribute may put spaces between a function's name and its parenthesis.
      Token::Ident(function) if parser.mode == ParseMode::SvgAttribute => {
        parser.expect_parenthesis_block()?;

        function
      }
      _ => return Err(CssParseError::unexpected_token()),
    };

    let parse: fn(&mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> = match_ignore_ascii_case! {&function,
      "translate" => |input| {
        let x = input.mode.length(input)?;
        let y = if has_second_arg(input) {
          input.mode.length(input)?
        } else {
          Length::zero()
        };
        Ok(Self::Translate(x, y))
      },
      "translatex" => |input| Ok(Self::Translate(
        input.mode.length(input)?,
        Length::zero(),
      )),
      "translatey" => |input| Ok(Self::Translate(
        Length::zero(),
        input.mode.length(input)?,
      )),
      "translatez" => {
        if parser.mode != ParseMode::Css {
          return Err(unexpected_token!(&Token::Function(function)));
        }
        #[cfg(feature = "native-motion")]
        {
          return crate::style::parse_3d_transform_function(&function, parser);
        }
        #[cfg(not(feature = "native-motion"))]
        {
          |input| {
            parse_zero_z(input)?;
            Ok(Self::Translate(Length::zero(), Length::zero()))
          }
        }
      },
      "translate3d" => {
        if parser.mode != ParseMode::Css {
          return Err(unexpected_token!(&Token::Function(function)));
        }
        #[cfg(feature = "native-motion")]
        {
          return crate::style::parse_3d_transform_function(&function, parser);
        }
        #[cfg(not(feature = "native-motion"))]
        {
          |input| {
            let x = input.mode.length(input)?;
            input.expect_comma()?;
            let y = input.mode.length(input)?;
            input.expect_comma()?;
            parse_zero_z(input)?;
            Ok(Self::Translate(x, y))
          }
        }
      },
      "scale" => |input| {
        let PercentageNumber(x) = PercentageNumber::from_css(input)?;
        let y = if has_second_arg(input) {
          PercentageNumber::from_css(input)?.0
        } else {
          x
        };
        Ok(Self::Scale(x, y))
      },
      "scalex" => |input| Ok(Self::Scale(
        PercentageNumber::from_css(input)?.0,
        DEFAULT_SCALE,
      )),
      "scaley" => |input| Ok(Self::Scale(
        DEFAULT_SCALE,
        PercentageNumber::from_css(input)?.0,
      )),
      "scale3d" => {
        if parser.mode != ParseMode::Css {
          return Err(unexpected_token!(&Token::Function(function)));
        }
        |input| {
          let x = PercentageNumber::from_css(input)?.0;
          input.expect_comma()?;
          let y = PercentageNumber::from_css(input)?.0;
          input.expect_comma()?;
          let z = PercentageNumber::from_css(input)?.0;
          #[cfg(feature = "native-motion")]
          {
            Ok(Self::Scale3d(x, y, z))
          }
          #[cfg(not(feature = "native-motion"))]
          {
            if z == 0.0 {
              return Ok(Self::Scale(0.0, 0.0));
            }
            Ok(Self::Scale(x, y))
          }
        }
      },
      "skew" => |input| {
        let x = input.mode.angle(input)?;
        let has_comma = input.try_parse(Parser::expect_comma).is_ok();
        let y = if has_comma || input.mode == ParseMode::SvgAttribute {
          input.mode.angle(input)?
        } else {
          Angle::zero()
        };

        Ok(Self::Skew(x, y))
      },
      "skewx" => |input| Ok(Self::Skew(
        input.mode.angle(input)?,
        Angle::default(),
      )),
      "skewy" => |input| Ok(Self::Skew(
        Angle::default(),
        input.mode.angle(input)?,
      )),
      "rotate" => |input| {
        let angle = input.mode.angle(input)?;

        if input.mode == ParseMode::SvgAttribute {
          input.mode.skip_separator(input)?;

          if let Ok(x) = input.try_parse(Parser::expect_number) {
            input.mode.skip_separator(input)?;

            let y = input.expect_number()?;
            let about = Affine::translation(x, y) * Affine::rotation(angle) * Affine::translation(-x, -y);

            return Ok(Self::Matrix(about));
          }
        }

        Ok(Self::Rotate(angle))
      },
      "rotatez" => {
        if parser.mode != ParseMode::Css {
          return Err(unexpected_token!(&Token::Function(function)));
        }
        |input| Ok(Self::Rotate(input.mode.angle(input)?))
      },
      "matrix" => |input| Affine::parse(input).map(Self::Matrix),
      "matrix3d" => {
        if parser.mode != ParseMode::Css {
          return Err(unexpected_token!(&Token::Function(function)));
        }
        #[cfg(feature = "native-motion")]
        {
          return crate::style::parse_3d_transform_function(&function, parser);
        }
        #[cfg(not(feature = "native-motion"))]
        {
          |input| parse_2d_matrix3d(input).map(Self::Matrix)
        }
      },
      _ => {
        #[cfg(feature = "native-motion")]
        {
          return crate::style::parse_3d_transform_function(&function, parser);
        }
        #[cfg(not(feature = "native-motion"))]
        {
          return Err(unexpected_token!(&Token::Function(function)));
        }
      },
    };

    parser.nested(parse)
  }
}

/// The `scale` property: `none`, or an x with an optional y (which equals x when left out) and z.
pub(crate) fn parse_scale_property<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, Option<SpacePair<PercentageNumber>>> {
  if input
    .try_parse(|input| input.expect_ident_matching("none"))
    .is_ok()
  {
    return Ok(None);
  }

  let x = PercentageNumber::from_css_in(input)?;
  let mut z_zero = false;
  let y = match input.try_value(PercentageNumber::from_css_in) {
    Ok(y) => {
      if let Ok(z) = input.try_value(PercentageNumber::from_css_in) {
        z_zero = z.0 == 0.0;
      }
      y
    }
    Err(_) => x,
  };

  if z_zero {
    return Ok(Some(SpacePair::from_pair(
      PercentageNumber(0.0),
      PercentageNumber(0.0),
    )));
  }

  Ok(Some(SpacePair::from_pair(x, y)))
}

/// The `translate` property: `none`, or an x with an optional y, which is zero when left out.
pub(crate) fn parse_translate_property<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, Option<SpacePair<Length>>> {
  if input
    .try_parse(|input| input.expect_ident_matching("none"))
    .is_ok()
  {
    return Ok(None);
  }

  let x = Length::from_css_in(input)?;
  let y = input
    .try_value(Length::from_css_in)
    .unwrap_or_else(|_| Length::zero());

  Ok(Some(SpacePair::from_pair(x, y)))
}

impl<'i> FromCss<'i> for Transform {
  fn from_css_in(parser: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Self::parse(parser)
  }

  const VALID_TOKENS: &'static [&'static str] = &["<transform-function>"];
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  /// A skew steep enough that the residual's determinant falls under `invert`'s cutoff still
  /// inverts through the whole transform, which `invert` accepts.
  #[test]
  fn a_thin_layer_residual_inverts_through_the_whole_transform() {
    let steep = Affine {
      a: 10_000_000.0,
      b: 0.0,
      c: -10_000_000.0,
      d: 1.0,
      x: 0.0,
      y: 0.0,
    };
    let (_, residual) = steep.decompose_layer();
    let to_layer = steep
      .invert_layer_residual()
      .expect("the transform inverts");
    let identity = residual * to_layer;

    assert!(residual.invert().is_none());
    for (value, expected) in [
      (identity.a, 1.0),
      (identity.b, 0.0),
      (identity.c, 0.0),
      (identity.d, 1.0),
      (identity.x, 0.0),
      (identity.y, 0.0),
    ] {
      assert!((value - expected).abs() < 1e-3, "{identity:?}");
    }
  }

  #[cfg(feature = "svg")]
  #[test]
  fn a_scale_and_its_normal_inverse_multiply_back_to_identity() {
    let scale = Affine::scale(0.2, 0.2);
    let inverse = scale.normal_inverse().expect("a scale inverts");

    assert_eq!(
      (scale * inverse).to_cols_array(),
      Affine::IDENTITY.to_cols_array()
    );
  }

  #[test]
  fn a_zero_scale_has_no_skia_inverse() {
    assert_eq!(Affine::scale(0.0, 1.0).skia_invert(), None);
    assert_eq!(
      Affine {
        a: 1e-30,
        x: 1e30,
        ..Affine::IDENTITY
      }
      .skia_invert(),
      None
    );
  }

  #[test]
  fn concatenating_sums_the_products_in_doubles_as_skia_does() {
    let first = -1.048_f32;
    let second = -0.52_f32;
    let first_rhs = 0.177_f32;
    let second_rhs = 0.416_f32;
    let left = Affine {
      a: first,
      c: second,
      ..Affine::IDENTITY
    };
    let right = Affine {
      a: first_rhs,
      b: second_rhs,
      ..Affine::IDENTITY
    };
    let doubles =
      (f64::from(first) * f64::from(first_rhs) + f64::from(second) * f64::from(second_rhs)) as f32;

    assert_ne!(doubles, first * first_rhs + second * second_rhs);
    assert_eq!((left * right).a, doubles);
  }

  #[cfg(feature = "svg")]
  fn svg_matrix(text: &str) -> Option<[f32; 6]> {
    let transforms = Transforms::from_svg_attribute(text)?;

    Some(Affine::from_transforms(transforms.iter(), 1.0, 0.0, 0.0).to_cols_array())
  }

  #[cfg(feature = "svg")]
  #[test]
  fn an_svg_attribute_writes_its_lists_without_units() {
    assert_eq!(
      svg_matrix("translate(10 15) translate(0 5)"),
      Some([1.0, 0.0, 0.0, 1.0, 10.0, 20.0])
    );
    assert_eq!(svg_matrix("scale(2)"), Some([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]));
    assert_eq!(
      svg_matrix("translate(5), scale(2 3)"),
      Some([2.0, 0.0, 0.0, 3.0, 5.0, 0.0])
    );
    assert_eq!(
      svg_matrix("translate(10-5)"),
      Some([1.0, 0.0, 0.0, 1.0, 10.0, -5.0])
    );
    assert_eq!(svg_matrix(""), Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    assert_eq!(
      svg_matrix("rotate(90 10 10)").map(|matrix| matrix.map(f32::round)),
      Some([0.0, 1.0, -1.0, 0.0, 20.0, 0.0])
    );
    assert_eq!(
      svg_matrix("matrix(1 0 0 1 3,4)"),
      Some([1.0, 0.0, 0.0, 1.0, 3.0, 4.0])
    );
    assert_eq!(
      svg_matrix("  matrix  (  1 0 0 1 3 4  )  "),
      Some([1.0, 0.0, 0.0, 1.0, 3.0, 4.0])
    );
  }

  #[cfg(feature = "svg")]
  #[test]
  fn an_svg_attribute_with_a_bad_item_is_invalid() {
    assert_eq!(svg_matrix("translate(10) bogus(1)"), None);
    assert_eq!(svg_matrix("scale()"), None);
  }

  #[test]
  fn css_still_wants_commas_and_units() {
    assert!(Transform::from_css_str("translate(10 20)").is_err());
    assert!(Transform::from_css_str("rotate(10 1 1)").is_err());
  }

  #[test]
  fn a_small_translation_survives_a_product_with_a_large_scale() {
    let product = Affine::scale(1e6, 1e6) * Affine::translation(9e-7, 0.0);

    assert!((product.x - 0.9).abs() < 1e-4, "{product:?}");
  }

  #[test]
  fn test_transform_from_str() {
    assert_eq!(
      Transform::from_css_str("translate(10px, 20px)"),
      Ok(Transform::Translate(Length::Px(10.0), Length::Px(20.0)))
    );
    assert!(Transform::from_css_str("translate(10, 20px)").is_err());
  }

  #[test]
  fn test_transform_scale_from_str() {
    assert_eq!(
      Transform::from_css_str("scale(10)"),
      Ok(Transform::Scale(10.0, 10.0))
    );
  }

  #[test]
  fn transform_functions_keep_their_individual_grammars() {
    for (css, expected) in [
      (
        "translate(1px, 2px)",
        Transform::Translate(Length::Px(1.0), Length::Px(2.0)),
      ),
      (
        "translateX(1px)",
        Transform::Translate(Length::Px(1.0), Length::zero()),
      ),
      (
        "translateY(2px)",
        Transform::Translate(Length::zero(), Length::Px(2.0)),
      ),
      ("scale(2, 3)", Transform::Scale(2.0, 3.0)),
      ("scaleX(2)", Transform::Scale(2.0, DEFAULT_SCALE)),
      ("scaleY(3)", Transform::Scale(DEFAULT_SCALE, 3.0)),
      (
        "skew(1deg, 2deg)",
        Transform::Skew(Angle::new(1.0), Angle::new(2.0)),
      ),
      (
        "skewX(1deg)",
        Transform::Skew(Angle::new(1.0), Angle::default()),
      ),
      (
        "skewY(2deg)",
        Transform::Skew(Angle::default(), Angle::new(2.0)),
      ),
      ("rotate(3deg)", Transform::Rotate(Angle::new(3.0))),
      (
        "matrix(1, 0, 0, 1, 2, 3)",
        Transform::Matrix(Affine::translation(2.0, 3.0)),
      ),
    ] {
      assert_eq!(Transform::from_css_str(css), Ok(expected), "{css}");
    }
  }

  #[test]
  fn transform_errors_reject_missing_trailing_and_unknown_tokens() {
    assert!(Transforms::from_css_str("translateX(1px) trailing").is_err());
    assert!(Transforms::from_css_str("spin(1deg)").is_err());
  }

  #[test]
  fn an_omitted_second_argument_is_zero_for_translate_and_skew() {
    assert_eq!(
      Transform::from_css_str("translate(1px)"),
      Ok(Transform::Translate(Length::Px(1.0), Length::zero()))
    );
    assert_eq!(
      Transform::from_css_str("skew(20deg)"),
      Ok(Transform::Skew(Angle::new(20.0), Angle::zero()))
    );
    assert_eq!(
      Transform::from_css_str("skew(0, 0)"),
      Ok(Transform::Skew(Angle::zero(), Angle::zero()))
    );
  }

  #[test]
  fn transform_arguments_need_their_commas() {
    for css in ["translate(1px,)", "translate()", "skew(20deg 10deg)"] {
      assert!(Transform::from_css_str(css).is_err(), "{css}");
    }
  }

  #[test]
  fn test_transform_negative_scale_reflects() {
    assert_eq!(
      Transform::from_css_str("scale(-1)"),
      Ok(Transform::Scale(-1.0, -1.0))
    );
    assert_eq!(
      Transform::from_css_str("scaleX(-1)"),
      Ok(Transform::Scale(-1.0, DEFAULT_SCALE))
    );
    assert_eq!(
      Transform::from_css_str("scaleY(-2)"),
      Ok(Transform::Scale(DEFAULT_SCALE, -2.0))
    );
  }

  #[test]
  fn quarter_turns_rotate_exactly() {
    for (degrees, (sin, cos)) in [
      (0.0, (0.0, 1.0)),
      (90.0, (1.0, 0.0)),
      (180.0, (0.0, -1.0)),
      (270.0, (-1.0, 0.0)),
      (-90.0, (-1.0, 0.0)),
      (450.0, (1.0, 0.0)),
    ] {
      let rotation = Affine::rotation(Angle::new(degrees));

      assert_eq!(
        (rotation.a, rotation.b, rotation.c, rotation.d),
        (cos, sin, -sin, cos),
        "{degrees}deg"
      );
    }
  }

  /// gfx's `SinCosDegrees` and `TanDegrees` read the specified degrees in double precision.
  #[test]
  fn rotation_and_skew_read_the_specified_degrees() {
    for degrees in [30.0_f32, 400.0, -330.0, 1000.5, 98765.4] {
      let radians = f64::from(degrees).to_radians();
      let rotation = Affine::rotation(Angle::new(degrees));
      let skew = Affine::skew(Angle::new(degrees), Angle::zero());

      assert_eq!(
        (rotation.a, rotation.b),
        (radians.cos() as f32, radians.sin() as f32),
        "{degrees}deg"
      );
      assert_eq!(skew.c, radians.tan() as f32, "{degrees}deg");
    }
  }

  #[test]
  fn test_transform_invert() {
    let transform = Affine::rotation(Angle::new(45.0));

    assert!(transform.invert().is_some_and(|inverse| {
      let (x, y) = (1234.0, -5678.0);

      let (transformed_x, transformed_y) = transform.transform_point(x, y);
      let (processed_x, processed_y) = inverse.transform_point(transformed_x, transformed_y);

      (x - processed_x).abs() < 1.0 && (y - processed_y).abs() < 1.0
    }));
  }

  #[test]
  fn accepts_2d_equivalent_3d_transforms_and_rejects_real_3d() {
    assert_eq!(
      Transform::from_css_str("translate3d(10px, -50%, 0)"),
      Ok(Transform::Translate(
        Length::Px(10.0),
        Length::Percentage(-50.0)
      ))
    );
    assert_eq!(
      Transform::from_css_str("translate3d(0, 0, 0px)"),
      Ok(Transform::Translate(Length::zero(), Length::zero()))
    );
    assert_eq!(
      Transform::from_css_str("translateZ(0)"),
      Ok(Transform::Translate(Length::zero(), Length::zero()))
    );
    #[cfg(feature = "native-motion")]
    {
      assert_eq!(
        Transform::from_css_str("scale3d(2, 0.5, 1)"),
        Ok(Transform::Scale3d(2.0, 0.5, 1.0))
      );
      assert_eq!(
        Transform::from_css_str("scale3d(1.5, 1.5, 1.5)"),
        Ok(Transform::Scale3d(1.5, 1.5, 1.5))
      );
      assert_eq!(
        Transform::from_css_str("scale3d(1, 1, 0)"),
        Ok(Transform::Scale3d(1.0, 1.0, 0.0))
      );
      assert_eq!(
        Transform::from_css_str("scaleZ(0.5)"),
        Ok(Transform::Scale3d(1.0, 1.0, 0.5))
      );
      assert_eq!(
        Transform::from_css_str("matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 12, -34, 0, 1)"),
        Ok(Transform::Transform3d(Box::new(
          crate::style::Transform3d::Matrix3d([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0, -34.0, 0.0, 1.0
          ])
        )))
      );
      assert_eq!(
        Transform::from_css_str("matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 12, -34, 0, 1)"),
        Ok(Transform::Transform3d(Box::new(
          crate::style::Transform3d::Matrix3d([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 12.0, -34.0, 0.0, 1.0
          ])
        )))
      );
    }
    #[cfg(not(feature = "native-motion"))]
    {
      assert_eq!(
        Transform::from_css_str("scale3d(2, 0.5, 1)"),
        Ok(Transform::Scale(2.0, 0.5))
      );
      assert_eq!(
        Transform::from_css_str("scale3d(1.5, 1.5, 1.5)"),
        Ok(Transform::Scale(1.5, 1.5))
      );
      assert_eq!(
        Transform::from_css_str("scale3d(1, 1, 0)"),
        Ok(Transform::Scale(0.0, 0.0))
      );
      assert_eq!(
        Transform::from_css_str("matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 12, -34, 0, 1)"),
        Ok(Transform::Matrix(Affine {
          a: 0.0,
          b: 0.0,
          c: 0.0,
          d: 0.0,
          x: 0.0,
          y: 0.0,
        }))
      );
      assert_eq!(
        Transform::from_css_str("matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 12, -34, 0, 1)"),
        Ok(Transform::Matrix(Affine {
          a: 1.0,
          b: 0.0,
          c: 0.0,
          d: 1.0,
          x: 12.0,
          y: -34.0,
        }))
      );
    }
    let parse_scale = |css: &str| {
      let mut parser = cssparser::Parser::new(css);
      let mut value_parser = ParseMode::Css.parser(&mut parser);
      parse_scale_property(&mut value_parser).ok()
    };
    assert_eq!(
      parse_scale("2 3 1"),
      Some(Some(SpacePair::from_pair(
        PercentageNumber(2.0),
        PercentageNumber(3.0)
      )))
    );
    assert_eq!(
      parse_scale("2 3 0"),
      Some(Some(SpacePair::from_pair(
        PercentageNumber(0.0),
        PercentageNumber(0.0)
      )))
    );
    assert_eq!(
      Transform::from_css_str("rotateZ(45deg)"),
      Ok(Transform::Rotate(Angle::new(45.0)))
    );

    // Percentages in Z are always rejected.
    for invalid in ["translate3d(0, 0, 0%)", "translateZ(0%)"] {
      assert!(Transform::from_css_str(invalid).is_err(), "{invalid}");
    }
    // Non-zero Z, perspective, and out-of-plane 3D are rejected without native-motion and accepted with it.
    for td in [
      "translate3d(0, 0, 1px)",
      "translateZ(10px)",
      "perspective(500px)",
      "rotateX(30deg)",
      "rotateY(30deg)",
      "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, -0.002, 0, 0, 0, 1)",
      "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 5, 1)",
      "matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 2)",
    ] {
      #[cfg(not(feature = "native-motion"))]
      assert!(Transform::from_css_str(td).is_err(), "{td}");
      #[cfg(feature = "native-motion")]
      assert!(Transform::from_css_str(td).is_ok(), "{td}");
    }
  }

  #[cfg(feature = "svg")]
  #[test]
  fn svg_transform_attribute_rejects_3d_function_names() {
    for attr in [
      "translate3d(40,0,0)",
      "translateZ(0)",
      "scale3d(2,0.5,1)",
      "rotateZ(45)",
      "matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,10,20,0,1)",
    ] {
      assert!(
        Transforms::from_svg_attribute(attr).is_none(),
        "SVG attribute should reject {attr}"
      );
    }
    assert!(Transforms::from_svg_attribute("translate(40, 0)").is_some());
  }

  #[cfg(not(feature = "native-motion"))]
  #[test]
  fn non_native_motion_rejects_3d_properties_and_functions() {
    use crate::style::StyleDeclarationBlock;

    for css in [
      "perspective: 500px",
      "perspective-origin: 50% 40%",
      "backface-visibility: hidden",
      "transform-style: preserve-3d",
      "transform: rotateY(35deg)",
      "transform: translateZ(10px)",
    ] {
      let block = StyleDeclarationBlock::parse_loosy(css);
      assert!(block.is_empty(), "expected `{css}` to be rejected");
    }
  }
}

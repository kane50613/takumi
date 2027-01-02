mod math;

pub use math::*;

use std::fmt;

use cssparser::{Token, match_ignore_ascii_case};

use crate::{
  context::BoxStyle,
  diagnostics::WarningKind,
  geometry::{ComputedLayout, Point},
  layout::tree::{BoxRef, LayoutResults},
  style::{
    Affine, Angle, ComputedStyle, ComputedValue, FromCss, Holds, InterpolationContext, Length,
    NonNegative, ParseMode, ParseResult, PercentageNumber, SizingContext, SpacePair, ToCss,
    Transform, ValueError, ValueParser, discrete, impl_css_enum, lerp, unexpected_token,
  },
};

fn interpolate_perspective(
  from: Option<&Length>,
  to: Option<&Length>,
  progress: f32,
) -> Option<Length> {
  let inv = |len: Option<&Length>| match len {
    Some(Length::Px(d)) => 1.0 / d.max(1.0),
    _ => 0.0,
  };
  let p = lerp(inv(from), inv(to), progress);
  (p > 1e-6).then_some(Length::Px(1.0 / p))
}

/// The `perspective` CSS property (`none | <length [0,∞]>`).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Perspective {
  /// No perspective projection.
  #[default]
  None,
  /// Distance from the viewer to the `z = 0` plane.
  Length(Length),
}

impl Perspective {
  /// Whether perspective is active (`!= none`).
  pub fn is_some(&self) -> bool {
    matches!(self, Self::Length(_))
  }

  /// Resolves the perspective distance in CSS px (clamped to `>= 1px` per CSS Transforms 2 §15).
  pub fn distance(&self, zoom: f32) -> Option<f32> {
    match self {
      Self::None => None,
      Self::Length(len) => Some(len.used_px(zoom, 0.0).max(1.0)),
    }
  }

  fn as_length(&self) -> Option<&Length> {
    match self {
      Self::None => None,
      Self::Length(len) => Some(len),
    }
  }
}

impl<'i> FromCss<'i> for Perspective {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("none"))
      .is_ok()
    {
      return Ok(Self::None);
    }
    let len = Length::parse_fixed(input)?
      .non_negative()
      .ok_or_else(|| ValueError::invalid("perspective must be non-negative"))?;
    Ok(Self::Length(len))
  }

  const VALID_TOKENS: &'static [&'static str] = &["none", "<length [0,∞]>"];
}

impl ToCss for Perspective {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::None => dest.write_str("none"),
      Self::Length(len) => len.to_css(dest),
    }
  }
}

impl ComputedValue for Perspective {
  fn make_computed(&mut self, sizing: &SizingContext) {
    if let Self::Length(len) = self {
      len.make_computed(sizing);
    }
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    match self {
      Self::None => 0,
      Self::Length(len) => len.list_bytes(held),
    }
  }

  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    match interpolate_perspective(from.as_length(), to.as_length(), at.progress) {
      Some(len) => Self::Length(len),
      None => Self::None,
    }
  }
}

impl_css_enum! {
  /// The `backface-visibility` CSS property.
  keywords BackfaceVisibility {
    /// The back face is visible when turned toward the viewer.
    #[default]
    Visible => "visible",
    /// The back face is hidden when turned toward the viewer.
    Hidden => "hidden",
  }
}

impl_css_enum! {
  /// The `transform-style` CSS property.
  keywords TransformStyle {
    /// Children flatten into the element's plane.
    #[default]
    Flat => "flat",
    /// Requests a shared 3D space (flattened with a warning in Takumi).
    Preserve3d => "preserve-3d",
  }
}

/// Internal 3D rotation axis for the `rotate` CSS property.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotateAxis(pub [f32; 3]);

impl Default for RotateAxis {
  fn default() -> Self {
    Self([0.0, 0.0, 1.0])
  }
}

impl RotateAxis {
  #[inline]
  pub(crate) fn is_positive_z(self) -> bool {
    self.0[0] == 0.0 && self.0[1] == 0.0 && self.0[2] > 0.0
  }
}

impl<'i> FromCss<'i> for RotateAxis {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Err(unexpected_token!(input.next()?))
  }

  const VALID_TOKENS: &'static [&'static str] = &[];
}

impl ToCss for RotateAxis {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{} {} {}", self.0[0], self.0[1], self.0[2])
  }
}

impl ComputedValue for RotateAxis {
  // Owned jointly with `LonghandId::Rotate` in `ComputedStyle::interpolate_property`.
  const IS_DISCRETE: bool = true;
}

/// Internal Z scale factor for the `scale` CSS property.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaleZ(pub f32);

impl Default for ScaleZ {
  fn default() -> Self {
    Self(1.0)
  }
}

impl<'i> FromCss<'i> for ScaleZ {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Err(unexpected_token!(input.next()?))
  }

  const VALID_TOKENS: &'static [&'static str] = &[];
}

impl ToCss for ScaleZ {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    write!(dest, "{}", self.0)
  }
}

impl ComputedValue for ScaleZ {
  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    Self(lerp(from.0, to.0, at.progress))
  }
}

pub(crate) fn parse_translate_3d<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, (Option<SpacePair<Length>>, Length)> {
  if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
    return Ok((None, Length::zero()));
  }
  let x = Length::from_css_in(input)?;
  let (y, z) = match input.try_value(Length::from_css_in) {
    Ok(y) => {
      let z = input
        .try_value(Length::parse_fixed)
        .unwrap_or_else(|_| Length::zero());
      (y, z)
    }
    Err(_) => (Length::zero(), Length::zero()),
  };
  Ok((Some(SpacePair::from_pair(x, y)), z))
}

fn parse_rotate_axis<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, RotateAxis> {
  if let Ok(axis) = input.try_value(|i| {
    let ident = i.expect_ident()?;
    match_ignore_ascii_case! { ident,
      "x" => Ok(RotateAxis([1.0, 0.0, 0.0])),
      "y" => Ok(RotateAxis([0.0, 1.0, 0.0])),
      "z" => Ok(RotateAxis([0.0, 0.0, 1.0])),
      _ => Err(unexpected_token!(RotateAxis, &Token::Ident(ident.clone()))),
    }
  }) {
    return Ok(axis);
  }
  let x = input.expect_number()?;
  let y = input.expect_number()?;
  let z = input.expect_number()?;
  Ok(RotateAxis([x, y, z]))
}

pub(crate) fn parse_rotate_3d<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, (Option<Angle>, RotateAxis)> {
  if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
    return Ok((None, RotateAxis::default()));
  }
  if let Ok(axis) = input.try_value(parse_rotate_axis) {
    let angle = Angle::from_css_in(input)?;
    return Ok((Some(angle), axis));
  }
  let angle = Angle::from_css_in(input)?;
  let axis = input.try_value(parse_rotate_axis).unwrap_or_default();
  Ok((Some(angle), axis))
}

pub(crate) fn parse_scale_3d<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, (Option<SpacePair<PercentageNumber>>, ScaleZ)> {
  if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
    return Ok((None, ScaleZ::default()));
  }
  let x = PercentageNumber::from_css_in(input)?;
  let (y, z) = match input.try_value(PercentageNumber::from_css_in) {
    Ok(y) => {
      let z = input
        .try_value(PercentageNumber::from_css_in)
        .map(|v| ScaleZ(v.0))
        .unwrap_or_default();
      (y, z)
    }
    Err(_) => (x, ScaleZ::default()),
  };
  Ok((Some(SpacePair::from_pair(x, y)), z))
}

/// A 3D transform operation stored inside [`Transform::Transform3d`].
#[derive(Debug, Clone, PartialEq)]
pub enum Transform3d {
  /// Translates an element in 3D (`translate3d` / `translateZ`).
  Translate3d([Length; 3]),
  /// Rotates an element around a 3D axis (`rotateX`, `rotateY`, `rotate3d`).
  Rotate3d(f32, f32, f32, Angle),
  /// Applies a perspective projection distance (`perspective(none | <length>)`).
  Perspective(Option<Length>),
  /// Applies a raw 4×4 column-major matrix (`matrix3d(...)`).
  Matrix3d([f32; 16]),
  /// Deferred matrix-decomposition interpolation for mismatched lists containing `%` lengths.
  #[doc(hidden)]
  Interpolated(Box<[Transform]>, Box<[Transform]>, f32),
}

fn rotate3d_from_interp(
  from: ([f64; 3], f64),
  to: ([f64; 3], f64),
  progress: f32,
) -> Transform3d {
  let (axis, angle) =
    interpolate_rotation(Some(from), Some(to), f64::from(progress)).unwrap_or(([0.0, 0.0, 1.0], 0.0));
  Transform3d::Rotate3d(
    axis[0] as f32,
    axis[1] as f32,
    axis[2] as f32,
    Angle::new(angle as f32),
  )
}

impl Transform3d {
  pub(crate) fn make_computed(&mut self, sizing: &SizingContext) {
    match self {
      Self::Translate3d(xyz) => {
        for v in xyz.iter_mut() {
          v.make_computed(sizing);
        }
      }
      Self::Perspective(Some(d)) => d.make_computed(sizing),
      Self::Interpolated(from, to, _) => {
        from.make_computed(sizing);
        to.make_computed(sizing);
      }
      Self::Rotate3d(..) | Self::Perspective(None) | Self::Matrix3d(_) => {}
    }
  }

  pub(crate) fn list_bytes(&self, held: &mut Holds) -> usize {
    std::mem::size_of::<Self>()
      + match self {
        Self::Translate3d(xyz) => {
          xyz[0].list_bytes(held) + xyz[1].list_bytes(held) + xyz[2].list_bytes(held)
        }
        Self::Perspective(Some(d)) => d.list_bytes(held),
        Self::Interpolated(from, to, _) => from.list_bytes(held) + to.list_bytes(held),
        Self::Rotate3d(..) | Self::Perspective(None) | Self::Matrix3d(_) => 0,
      }
  }

  pub(crate) fn neutral_value_like(&self) -> Transform {
    Transform::Transform3d(Box::new(match *self {
      Self::Translate3d(_) => Self::Translate3d([Length::zero(), Length::zero(), Length::zero()]),
      Self::Rotate3d(x, y, z, _) => Self::Rotate3d(x, y, z, Angle::zero()),
      Self::Perspective(_) => Self::Perspective(None),
      Self::Matrix3d(_) | Self::Interpolated(..) => Self::Matrix3d(Mat4::IDENTITY_F32),
    }))
  }

  pub(crate) fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Transform {
    Transform::Transform3d(Box::new(match (from, to) {
      (Self::Translate3d(f), Self::Translate3d(t)) => Self::Translate3d([
        at.between(&f[0], &t[0]),
        at.between(&f[1], &t[1]),
        at.between(&f[2], &t[2]),
      ]),
      (Self::Rotate3d(fx, fy, fz, fa), Self::Rotate3d(tx, ty, tz, ta)) => rotate3d_from_interp(
        ([f64::from(*fx), f64::from(*fy), f64::from(*fz)], f64::from(**fa)),
        ([f64::from(*tx), f64::from(*ty), f64::from(*tz)], f64::from(**ta)),
        at.progress,
      ),
      (Self::Perspective(f), Self::Perspective(t)) => {
        Self::Perspective(interpolate_perspective(f.as_ref(), t.as_ref(), at.progress))
      }
      (Self::Matrix3d(f), Self::Matrix3d(t)) => {
        match blend_mat4(Mat4(f.map(f64::from)), Mat4(t.map(f64::from)), f64::from(at.progress)) {
          Some(m) => Self::Matrix3d(m.to_f32_array()),
          None => discrete(from, to, at.progress),
        }
      }
      _ => discrete(from, to, at.progress),
    }))
  }

  pub(crate) fn between_with_translate(
    &self,
    other_x: &Length,
    other_y: &Length,
    self_is_from: bool,
    at: &InterpolationContext<'_>,
  ) -> Option<Transform> {
    let Self::Translate3d(xyz) = self else {
      return None;
    };
    let zero = Length::zero();
    let (fx, fy, fz, tx, ty, tz) = if self_is_from {
      (&xyz[0], &xyz[1], &xyz[2], other_x, other_y, &zero)
    } else {
      (other_x, other_y, &zero, &xyz[0], &xyz[1], &xyz[2])
    };
    Some(Transform::Transform3d(Box::new(Self::Translate3d([
      at.between(fx, tx),
      at.between(fy, ty),
      at.between(fz, tz),
    ]))))
  }

  pub(crate) fn between_with_rotate(
    &self,
    other: Angle,
    self_is_from: bool,
    at: &InterpolationContext<'_>,
  ) -> Option<Transform> {
    let Self::Rotate3d(x, y, z, angle) = *self else {
      return None;
    };
    let self_rot = ([f64::from(x), f64::from(y), f64::from(z)], f64::from(*angle));
    let other_rot = ([0.0, 0.0, 1.0], f64::from(*other));
    let (from_rot, to_rot) = if self_is_from {
      (self_rot, other_rot)
    } else {
      (other_rot, self_rot)
    };
    Some(Transform::Transform3d(Box::new(rotate3d_from_interp(
      from_rot,
      to_rot,
      at.progress,
    ))))
  }

  pub(crate) fn to_mat4(&self, zoom: f32, width: f32, height: f32) -> Mat4 {
    match self {
      Self::Translate3d(xyz) => Mat4::translation(
        f64::from(xyz[0].used_px(zoom, width)),
        f64::from(xyz[1].used_px(zoom, height)),
        f64::from(xyz[2].used_px(zoom, 0.0)),
      ),
      Self::Rotate3d(x, y, z, angle) => {
        Mat4::rotation_3d(f64::from(*x), f64::from(*y), f64::from(*z), f64::from(**angle))
      }
      Self::Perspective(Some(d)) => Mat4::perspective(f64::from(d.used_px(zoom, 0.0))),
      Self::Perspective(None) => Mat4::IDENTITY,
      Self::Matrix3d(m) => Mat4(m.map(f64::from)).zoom(f64::from(zoom)),
      Self::Interpolated(from, to, progress) => {
        let fm = compose_transforms(from, zoom, width, height);
        let tm = compose_transforms(to, zoom, width, height);
        blend_mat4(fm, tm, f64::from(*progress)).unwrap_or(if *progress < 0.5 { fm } else { tm })
      }
    }
  }

  pub(crate) fn write_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match self {
      Self::Translate3d(xyz) => {
        dest.write_str("translate3d(")?;
        xyz[0].to_css(dest)?;
        dest.write_str(", ")?;
        xyz[1].to_css(dest)?;
        dest.write_str(", ")?;
        xyz[2].to_css(dest)?;
        dest.write_char(')')
      }
      Self::Rotate3d(x, y, z, angle) => {
        write!(dest, "rotate3d({x}, {y}, {z}, ")?;
        angle.to_css(dest)?;
        dest.write_char(')')
      }
      Self::Perspective(Some(d)) => {
        dest.write_str("perspective(")?;
        d.to_css(dest)?;
        dest.write_char(')')
      }
      Self::Perspective(None) => dest.write_str("perspective(none)"),
      Self::Matrix3d(m) => write_matrix3d(dest, m),
      Self::Interpolated(..) => write_matrix3d(dest, &self.to_mat4(1.0, 0.0, 0.0).to_f32_array()),
    }
  }
}

fn write_matrix3d<W: fmt::Write>(dest: &mut W, m: &[f32; 16]) -> fmt::Result {
  dest.write_str("matrix3d(")?;
  for (i, v) in m.iter().enumerate() {
    if i > 0 {
      dest.write_str(", ")?;
    }
    write!(dest, "{v}")?;
  }
  dest.write_char(')')
}

fn is_matrix_transform(t: &Transform) -> bool {
  match t {
    Transform::Matrix(_) => true,
    Transform::Transform3d(op) => {
      matches!(**op, Transform3d::Matrix3d(_) | Transform3d::Interpolated(..))
    }
    _ => false,
  }
}

fn transforms_compatible(a: &Transform, b: &Transform) -> bool {
  match (a, b) {
    (Transform::Translate(..), Transform::Translate(..))
    | (Transform::Scale(..), Transform::Scale(..))
    | (Transform::Scale(..), Transform::Scale3d(..))
    | (Transform::Scale3d(..), Transform::Scale(..))
    | (Transform::Scale3d(..), Transform::Scale3d(..))
    | (Transform::Rotate(_), Transform::Rotate(_))
    | (Transform::Skew(..), Transform::Skew(..)) => true,
    (Transform::Translate(..), Transform::Transform3d(op))
    | (Transform::Transform3d(op), Transform::Translate(..)) => {
      matches!(**op, Transform3d::Translate3d(_))
    }
    (Transform::Rotate(_), Transform::Transform3d(op))
    | (Transform::Transform3d(op), Transform::Rotate(_)) => {
      matches!(**op, Transform3d::Rotate3d(..))
    }
    (Transform::Transform3d(fa), Transform::Transform3d(tb)) => matches!(
      (&**fa, &**tb),
      (Transform3d::Translate3d(_), Transform3d::Translate3d(_))
        | (Transform3d::Rotate3d(..), Transform3d::Rotate3d(..))
        | (Transform3d::Perspective(_), Transform3d::Perspective(_))
    ),
    _ => false,
  }
}

fn transform_has_percentage(t: &Transform) -> bool {
  match t {
    Transform::Translate(x, y) => x.has_percentage() || y.has_percentage(),
    Transform::Transform3d(op) => match &**op {
      Transform3d::Translate3d([x, y, _]) => x.has_percentage() || y.has_percentage(),
      Transform3d::Interpolated(..) => true,
      Transform3d::Rotate3d(..) | Transform3d::Perspective(_) | Transform3d::Matrix3d(_) => false,
    },
    Transform::Scale(..)
    | Transform::Scale3d(..)
    | Transform::Rotate(_)
    | Transform::Skew(..)
    | Transform::Matrix(_) => false,
  }
}

fn compose_transforms(list: &[Transform], zoom: f32, width: f32, height: f32) -> Mat4 {
  let mut m = Mat4::IDENTITY;
  for t in list {
    m.post_mul(transform_to_mat4(t, zoom, width, height));
  }
  m
}

/// Interpolates two CSS `transform` lists per CSS Transforms 2 §14: matching prefix pairwise,
/// then either neutral padding (when one side is empty without raw matrices) or CSS Transforms 2
/// §16 matrix decomposition for mismatched tails and `matrix`/`matrix3d`.
pub(crate) fn interpolate_transforms(
  from: &[Transform],
  to: &[Transform],
  at: &InterpolationContext<'_>,
) -> Box<[Transform]> {
  let matched = from
    .iter()
    .zip(to.iter())
    .take_while(|(a, b)| transforms_compatible(a, b))
    .count();

  let rem_from = &from[matched..];
  let rem_to = &to[matched..];

  let mut out = Vec::with_capacity(matched + rem_from.len().max(rem_to.len()).max(1));
  for i in 0..matched {
    out.push(Transform::between(&from[i], &to[i], at));
  }

  if rem_from.is_empty() && rem_to.is_empty() {
    return out.into_boxed_slice();
  }

  if rem_from.is_empty() && !rem_to.iter().any(is_matrix_transform) {
    for item in rem_to {
      if let Some(neutral) = Transform::neutral_value_like(item) {
        out.push(Transform::between(&neutral, item, at));
      } else {
        out.push(item.clone());
      }
    }
    return out.into_boxed_slice();
  }

  if rem_to.is_empty() && !rem_from.iter().any(is_matrix_transform) {
    for item in rem_from {
      if let Some(neutral) = Transform::neutral_value_like(item) {
        out.push(Transform::between(item, &neutral, at));
      } else {
        out.push(item.clone());
      }
    }
    return out.into_boxed_slice();
  }

  if rem_from.iter().any(transform_has_percentage) || rem_to.iter().any(transform_has_percentage) {
    out.push(Transform::Transform3d(Box::new(Transform3d::Interpolated(
      rem_from.into(),
      rem_to.into(),
      at.progress,
    ))));
    return out.into_boxed_slice();
  }

  let fm = compose_transforms(rem_from, 1.0, 0.0, 0.0);
  let tm = compose_transforms(rem_to, 1.0, 0.0, 0.0);
  match blend_mat4(fm, tm, f64::from(at.progress)) {
    Some(m) => {
      out.push(Transform::Transform3d(Box::new(Transform3d::Matrix3d(
        m.to_f32_array(),
      ))));
    }
    None => {
      let chosen = if at.progress < 0.5 { rem_from } else { rem_to };
      out.extend(chosen.iter().cloned());
    }
  }
  out.into_boxed_slice()
}

/// Parses 3D transform functions (`translateZ`, `translate3d`, `rotateX`, `rotateY`, `rotate3d`,
/// `perspective`, `matrix3d`).
pub(crate) fn parse_3d_transform_function<'i>(
  function: &str,
  parser: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, Transform> {
  if parser.mode != ParseMode::Css {
    return Err(unexpected_token!(
      Transform,
      &Token::Function(function.to_owned().into())
    ));
  }
  match_ignore_ascii_case! { function,
    "scalez" => parser.nested(|input| {
      Ok(Transform::Scale3d(
        1.0,
        1.0,
        crate::style::PercentageNumber::from_css(input)?.0,
      ))
    }),
    "translatez" => parser.nested(|input| {
      let z = Length::parse_fixed(input)?;
      if z.is_zero_fixed() {
        Ok(Transform::Translate(Length::zero(), Length::zero()))
      } else {
        Ok(Transform::Transform3d(Box::new(Transform3d::Translate3d([
          Length::zero(),
          Length::zero(),
          z,
        ]))))
      }
    }),
    "translate3d" => parser.nested(|input| {
      let x = Length::from_css_in(input)?;
      input.expect_comma()?;
      let y = Length::from_css_in(input)?;
      input.expect_comma()?;
      let z = Length::parse_fixed(input)?;
      if z.is_zero_fixed() {
        Ok(Transform::Translate(x, y))
      } else {
        Ok(Transform::Transform3d(Box::new(Transform3d::Translate3d([x, y, z]))))
      }
    }),
    "rotatex" => parser.nested(|input| {
      Ok(Transform::Transform3d(Box::new(Transform3d::Rotate3d(
        1.0,
        0.0,
        0.0,
        Angle::from_css(input)?,
      ))))
    }),
    "rotatey" => parser.nested(|input| {
      Ok(Transform::Transform3d(Box::new(Transform3d::Rotate3d(
        0.0,
        1.0,
        0.0,
        Angle::from_css(input)?,
      ))))
    }),
    "rotate3d" => parser.nested(|input| {
      let x = input.expect_number()?;
      input.expect_comma()?;
      let y = input.expect_number()?;
      input.expect_comma()?;
      let z = input.expect_number()?;
      input.expect_comma()?;
      let angle = Angle::from_css(input)?;
      Ok(Transform::Transform3d(Box::new(Transform3d::Rotate3d(x, y, z, angle))))
    }),
    "perspective" => parser.nested(|input| {
      if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
        return Ok(Transform::Transform3d(Box::new(Transform3d::Perspective(None))));
      }
      let d = Length::parse_fixed(input)?
        .non_negative()
        .ok_or_else(|| ValueError::invalid("perspective must be non-negative"))?;
      Ok(Transform::Transform3d(Box::new(Transform3d::Perspective(Some(d)))))
    }),
    "matrix3d" => parser.nested(|input| {
      let mut m = [0.0f32; 16];
      for (i, slot) in m.iter_mut().enumerate() {
        if i > 0 {
          input.expect_comma()?;
        }
        *slot = input.expect_number()?;
      }
      Ok(Transform::Transform3d(Box::new(Transform3d::Matrix3d(m))))
    }),
    _ => Err(unexpected_token!(
      Transform,
      &Token::Function(function.to_owned().into())
    )),
  }
}

/// Perspective passed from a parent element to its direct children.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ParentPerspective {
  distance: f32,
  origin: Point<f32>,
}

/// Computes the parent perspective passed from `parent` to its direct child.
#[cold]
#[inline(never)]
fn parent_perspective(
  current: BoxRef<'_>,
  layout_results: &LayoutResults,
) -> Option<ParentPerspective> {
  let parent = current.parent()?;
  let distance = parent
    .context
    .style
    .misc4_data
    .perspective
    .distance(parent.context.zoom())?;
  let parent_layout = layout_results.layout(parent.id);
  let (ox, oy) = parent.context.style.misc4_data.perspective_origin.to_point(
    parent.context.zoom(),
    parent_layout.size.width,
    parent_layout.size.height,
  );
  Some(ParentPerspective {
    distance,
    origin: Point::new(ox, oy),
  })
}

/// Emits one deduplicated warning when `transform-style: preserve-3d` is used.
#[inline]
pub(crate) fn warn_preserve_3d(context: &BoxStyle) {
  if context.style.misc4_data.transform_style == TransformStyle::Preserve3d {
    push_preserve_3d_warning(context);
  }
}

#[cold]
#[inline(never)]
fn push_preserve_3d_warning(context: &BoxStyle) {
  context
    .resources
    .warnings()
    .push_once("transform-style: preserve-3d", || {
      WarningKind::UnsupportedValue {
        message: "transform-style: preserve-3d is not supported; flattening children to 2D."
          .to_owned(),
      }
    });
}

/// Whether `style` sets a 3D transform-related property (`perspective` or `transform-style: preserve-3d`).
#[inline]
pub(crate) fn has_3d_transform_related_property(style: &ComputedStyle) -> bool {
  style.misc4_data.perspective.is_some()
    || style.misc4_data.transform_style == TransformStyle::Preserve3d
}

/// Whether this element requires 4×4 matrix evaluation instead of the 2D `Affine` fast path.
#[inline]
pub(crate) fn has_3d_transform(style: &ComputedStyle) -> bool {
  style.svg_data.transform.as_ref().is_some_and(|t| {
    t.iter().any(|op| {
      matches!(op, Transform::Transform3d(_))
        || matches!(op, Transform::Scale3d(_, _, z) if *z != 1.0)
    })
  }) || (style.misc4_data.translate.is_some() && !style.misc4_data.translate_z.is_zero_fixed())
    || (style.misc3_data.rotate.is_some() && !style.misc4_data.rotate_axis.is_positive_z())
    || (style.misc3_data.scale.is_some() && style.misc4_data.scale_z.0 != 1.0)
}

fn transform_to_mat4(transform: &Transform, zoom: f32, width: f32, height: f32) -> Mat4 {
  match transform {
    Transform::Translate(x, y) => Mat4::translation(
      f64::from(x.used_px(zoom, width)),
      f64::from(y.used_px(zoom, height)),
      0.0,
    ),
    Transform::Scale(x, y) => Mat4::scale(f64::from(*x), f64::from(*y), 1.0),
    Transform::Scale3d(x, y, z) => Mat4::scale(f64::from(*x), f64::from(*y), f64::from(*z)),
    Transform::Rotate(angle) => Mat4::rotation_3d(0.0, 0.0, 1.0, f64::from(**angle)),
    Transform::Skew(x, y) => Mat4::from_affine(Affine::skew(*x, *y)),
    Transform::Matrix(affine) => Mat4::from_affine(*affine).zoom(f64::from(zoom)),
    Transform::Transform3d(op) => op.to_mat4(zoom, width, height),
  }
}

/// Evaluates an element's full 4×4 transform in `f64`, applying parent perspective and backface
/// culling, then decides once at the end with exact zeros whether the result is 2D affine.
#[cold]
#[inline(never)]
pub(crate) fn resolve_3d_transform(
  current: BoxRef<'_>,
  layout: ComputedLayout,
  layout_results: &LayoutResults,
  base_transform: Affine,
) -> Option<(Affine, Point<f32>, Option<ProjectiveLayer>)> {
  let context = &current.context;
  let parent_perspective = parent_perspective(current, layout_results);
  let style = &context.style;
  let zoom = context.zoom();
  let (width, height) = (layout.size.width, layout.size.height);
  let (ox, oy) = style
    .svg_data
    .transform_origin
    .to_point(zoom, width, height);
  let oz = style.misc4_data.transform_origin_z.used_px(zoom, 0.0);
  let (ox64, oy64, oz64) = (f64::from(ox), f64::from(oy), f64::from(oz));
  let mut local = Mat4::translation(ox64, oy64, oz64);

  if let Some(translate) = &style.misc4_data.translate {
    local.post_mul(Mat4::translation(
      f64::from(translate.x.used_px(zoom, width)),
      f64::from(translate.y.used_px(zoom, height)),
      f64::from(style.misc4_data.translate_z.used_px(zoom, 0.0)),
    ));
  }
  if let Some(rotate) = style.misc3_data.rotate {
    let axis = style.misc4_data.rotate_axis;
    local.post_mul(Mat4::rotation_3d(
      f64::from(axis.0[0]),
      f64::from(axis.0[1]),
      f64::from(axis.0[2]),
      f64::from(*rotate),
    ));
  }
  if let Some(scale) = style.misc3_data.scale {
    local.post_mul(Mat4::scale(
      f64::from(scale.x.0),
      f64::from(scale.y.0),
      f64::from(style.misc4_data.scale_z.0),
    ));
  }
  if let Some(motion) = context.offset_path_affine(ox, oy, width, height) {
    local.post_mul(Mat4::from_affine(motion));
  }
  if let Some(node_transform) = &style.svg_data.transform {
    for transform in node_transform.iter() {
      local.post_mul(transform_to_mat4(transform, zoom, width, height));
    }
  }
  local.post_mul(Mat4::translation(-ox64, -oy64, -oz64));

  let mut m = Mat4::translation(f64::from(layout.location.x), f64::from(layout.location.y), 0.0);
  m.post_mul(local);
  if let Some(parent_p) = parent_perspective {
    let (px, py) = (f64::from(parent_p.origin.x), f64::from(parent_p.origin.y));
    let mut p = Mat4::translation(px, py, 0.0);
    p.post_mul(Mat4::perspective(f64::from(parent_p.distance)));
    p.post_mul(Mat4::translation(-px, -py, 0.0));
    p.post_mul(m);
    m = p;
  }
  let mut m_world = Mat4::from_affine(base_transform);
  m_world.post_mul(m);
  let det4 = m_world.determinant();
  if !det4.is_normal() {
    return None;
  }
  let proj = m_world.to_projective();
  let det3 = proj.determinant();
  if style.misc4_data.backface_visibility == BackfaceVisibility::Hidden
    && (!det3.is_normal() || det3 * det4 < 0.0)
  {
    return None;
  }
  if !proj.has_perspective() {
    if !det3.is_normal() {
      return None;
    }
    let affine = proj.to_affine()?;
    let next_offset = if affine.is_translation() {
      Point::new(affine.x, affine.y)
    } else {
      Point::ZERO
    };
    Some((affine, next_offset, None))
  } else {
    proj.invert()?;
    Some((
      Affine::IDENTITY,
      Point::ZERO,
      Some(ProjectiveLayer {
        map: proj,
        center: Point::new(width * 0.5, height * 0.5),
      }),
    ))
  }
}

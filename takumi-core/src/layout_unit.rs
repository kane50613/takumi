//! Fixed-point pixel lengths, after
//! [`layout_unit.h`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/geometry/layout_unit.h):
//! `LayoutUnit` holds 1/64px in an `i32`, `TextRunLayoutUnit` 1/65536px in an `i32` for a run of
//! text, and `InlineLayoutUnit` 1/65536px in an `i64` for a whole line. Each saturates at the ends
//! of its range. Follows Blink under the notice in LICENSE-CHROMIUM.

use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

use crate::geometry::{Point, Rect, Size};

macro_rules! unit {
  ($name:ident, $storage:ty, $bits:expr) => {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
    pub(crate) struct $name($storage);

    impl $name {
      const SCALE: $storage = 1 << $bits;
      pub(crate) const ZERO: Self = Self(0);

      pub(crate) fn from_float_round(value: f32) -> Self {
        Self((value * Self::SCALE as f32).round() as $storage)
      }

      pub(crate) fn to_float(self) -> f32 {
        self.0 as f32 / Self::SCALE as f32
      }
    }
    impl Add for $name {
      type Output = Self;

      fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
      }
    }

    impl AddAssign for $name {
      fn add_assign(&mut self, other: Self) {
        *self = *self + other;
      }
    }

    impl Sub for $name {
      type Output = Self;

      fn sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
      }
    }

    impl SubAssign for $name {
      fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
      }
    }

    impl Neg for $name {
      type Output = Self;

      fn neg(self) -> Self {
        Self(self.0.saturating_neg())
      }
    }

    impl Div<i32> for $name {
      type Output = Self;

      fn div(self, other: i32) -> Self {
        Self(self.0 / <$storage>::from(other))
      }
    }
  };
}
unit!(LayoutUnit, i32, 6);
unit!(TextRunLayoutUnit, i32, 16);
unit!(InlineLayoutUnit, i64, 16);

const TEXT_SCALE: i64 = InlineLayoutUnit::SCALE / LayoutUnit::SCALE as i64;

fn narrow(value: i64) -> i32 {
  value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl From<LayoutUnit> for InlineLayoutUnit {
  fn from(value: LayoutUnit) -> Self {
    Self(i64::from(value.0) * TEXT_SCALE)
  }
}

impl From<TextRunLayoutUnit> for InlineLayoutUnit {
  fn from(value: TextRunLayoutUnit) -> Self {
    Self(i64::from(value.0))
  }
}

macro_rules! pixel_constructors {
  ($name:ident, $storage:ty) => {
    impl $name {
      pub(crate) fn from_float(value: f32) -> Self {
        Self((value * Self::SCALE as f32) as $storage)
      }
      pub(crate) const fn from_raw_value(value: $storage) -> Self {
        Self(value)
      }
    }
  };
}
pixel_constructors!(LayoutUnit, i32);
pixel_constructors!(TextRunLayoutUnit, i32);
#[cfg(test)]
pixel_constructors!(InlineLayoutUnit, i64);

#[cfg(test)]
impl InlineLayoutUnit {
  pub(crate) fn from_int(value: i32) -> Self {
    Self(i64::from(value) * Self::SCALE)
  }
}
impl TextRunLayoutUnit {
  #[cfg(test)]
  pub(crate) fn from_int(value: i32) -> Self {
    Self(value.saturating_mul(Self::SCALE))
  }
  #[cfg(test)]
  pub(crate) fn raw_value(self) -> i32 {
    self.0
  }
  pub(crate) fn to_layout(self) -> LayoutUnit {
    LayoutUnit(self.0.div_euclid(TEXT_SCALE as i32))
  }
}

impl InlineLayoutUnit {
  pub(crate) fn to_run(self) -> TextRunLayoutUnit {
    TextRunLayoutUnit(narrow(self.0))
  }
  pub(crate) fn ceil_to_layout(self) -> LayoutUnit {
    LayoutUnit(narrow(
      self.0.saturating_add(TEXT_SCALE - 1).div_euclid(TEXT_SCALE),
    ))
  }
  pub(crate) fn clamp_negative_to_zero(self) -> Self {
    self.max(Self::ZERO)
  }
}

impl LayoutUnit {
  pub(crate) const fn from_int(value: i32) -> Self {
    Self(value.saturating_mul(Self::SCALE))
  }

  pub(crate) const MAX: Self = Self(i32::MAX);
  pub(crate) const MIN: Self = Self(i32::MIN);
  pub(crate) const NEARLY_MAX: Self = Self(i32::MAX - Self::SCALE / 2);
  pub(crate) const fn raw_value(self) -> i32 {
    self.0
  }
  pub(crate) fn from_double(value: f64) -> Self {
    Self((value * f64::from(Self::SCALE)) as i32)
  }
  pub(crate) fn from_double_round(value: f64) -> Self {
    Self((value * f64::from(Self::SCALE)).round() as i32)
  }
  pub(crate) fn from_float_floor(value: f32) -> Self {
    Self((value * Self::SCALE as f32).floor() as i32)
  }
  pub(crate) fn from_float_ceil(value: f32) -> Self {
    Self((value * Self::SCALE as f32).ceil() as i32)
  }
  pub(crate) fn to_double(self) -> f64 {
    f64::from(self.0) / f64::from(Self::SCALE)
  }
  pub(crate) const fn to_int(self) -> i32 {
    self.0 / Self::SCALE
  }
  pub(crate) const fn abs(self) -> Self {
    Self(self.0.saturating_abs())
  }
  pub(crate) const fn ceil(self) -> i32 {
    self
      .0
      .saturating_add(Self::SCALE - 1)
      .div_euclid(Self::SCALE)
  }
  pub(crate) const fn floor(self) -> i32 {
    self.0.div_euclid(Self::SCALE)
  }
  pub(crate) const fn round(self) -> i32 {
    ((self.0 as i64 + (Self::SCALE / 2) as i64).div_euclid(Self::SCALE as i64)) as i32
  }
  pub(crate) fn clamp_negative_to_zero(self) -> Self {
    self.max(Self::ZERO)
  }
  pub(crate) fn clamp_positive_to_zero(self) -> Self {
    self.min(Self::ZERO)
  }
  pub(crate) const fn fraction(self) -> Self {
    Self(self.0 % Self::SCALE)
  }
  pub(crate) fn might_be_saturated(self) -> bool {
    self == Self::MAX || self == Self::MIN
  }
  #[cfg(any(feature = "fragmentation", test))]
  pub(crate) fn epsilon() -> f32 {
    1.0 / Self::SCALE as f32
  }
  pub(crate) const fn add_epsilon(self) -> Self {
    Self(self.0.saturating_add(1))
  }
  pub(crate) fn mul_div(self, m: Self, d: Self) -> Self {
    Self(narrow(i64::from(self.0) * i64::from(m.0) / i64::from(d.0)))
  }
}

impl Mul<i32> for InlineLayoutUnit {
  type Output = Self;
  fn mul(self, other: i32) -> Self {
    Self(self.0.saturating_mul(i64::from(other)))
  }
}

impl Mul<i32> for LayoutUnit {
  type Output = Self;
  fn mul(self, other: i32) -> Self {
    Self(self.0.saturating_mul(other))
  }
}

impl Div for LayoutUnit {
  type Output = Self;
  fn div(self, other: Self) -> Self {
    self.mul_div(Self::from_int(1), other)
  }
}

/// Blink's `operator*=(LayoutUnit&, float)`, truncating the product.
impl MulAssign<f32> for LayoutUnit {
  fn mul_assign(&mut self, other: f32) {
    *self = Self::from_float(self.to_float() * other);
  }
}

impl Mul<LayoutUnit> for i32 {
  type Output = LayoutUnit;

  fn mul(self, other: LayoutUnit) -> LayoutUnit {
    other * self
  }
}

impl LayoutUnit {
  /// Blink's `IntMod`: the remainder after a division with a whole result, so that
  /// `a = (a / b).to_int() * b + a.int_mod(b)`.
  pub(crate) const fn int_mod(self, divisor: Self) -> Self {
    Self(self.0 % divisor.0)
  }
}

/// Blink's `SnapSizeToPixel`: the whole px `size` covers from `location`, never snapping a size
/// of more than 4/64 px to zero.
pub(crate) fn snap_size_to_pixel(size: LayoutUnit, location: LayoutUnit) -> i32 {
  let result = snap_size_to_pixel_allowing_zero(size, location);

  if result == 0 && (size.0 > 4 || size.0 < -4) {
    return if size > LayoutUnit::ZERO { 1 } else { -1 };
  }

  result
}

/// Blink's `SnapSizeToPixelAllowingZero`.
pub(crate) fn snap_size_to_pixel_allowing_zero(size: LayoutUnit, location: LayoutUnit) -> i32 {
  let fraction = location.fraction();

  (fraction + size).round() - fraction.round()
}

/// Blink's `PhysicalBoxStrut`: a length on each side of a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct BoxStrut {
  /// The top side.
  pub top: LayoutUnit,
  /// The right side.
  pub right: LayoutUnit,
  /// The bottom side.
  pub bottom: LayoutUnit,
  /// The left side.
  pub left: LayoutUnit,
}

impl BoxStrut {
  pub(crate) const ZERO: Self = Self {
    top: LayoutUnit::ZERO,
    right: LayoutUnit::ZERO,
    bottom: LayoutUnit::ZERO,
    left: LayoutUnit::ZERO,
  };

  /// Whether every side is zero.
  pub fn is_zero(self) -> bool {
    self == Self::default()
  }

  /// The offset the top and left sides move a box's origin by.
  pub fn offset(self) -> UnitOffset {
    UnitOffset {
      left: self.left,
      top: self.top,
    }
  }
}

impl From<Rect<LayoutUnit>> for BoxStrut {
  fn from(rect: Rect<LayoutUnit>) -> Self {
    Self {
      top: rect.top,
      right: rect.right,
      bottom: rect.bottom,
      left: rect.left,
    }
  }
}

impl Neg for BoxStrut {
  type Output = Self;

  fn neg(self) -> Self {
    Self {
      top: -self.top,
      right: -self.right,
      bottom: -self.bottom,
      left: -self.left,
    }
  }
}

impl Add for BoxStrut {
  type Output = Self;

  fn add(self, other: Self) -> Self {
    Self {
      top: self.top + other.top,
      right: self.right + other.right,
      bottom: self.bottom + other.bottom,
      left: self.left + other.left,
    }
  }
}

/// Blink's `PhysicalOffset`: a point in layout units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct UnitOffset {
  /// The distance from the left.
  pub left: LayoutUnit,
  /// The distance from the top.
  pub top: LayoutUnit,
}

impl UnitOffset {
  /// The offset in px.
  pub(crate) fn to_point(self) -> Point<f32> {
    Point {
      x: self.left.to_float(),
      y: self.top.to_float(),
    }
  }
}

impl Add for UnitOffset {
  type Output = Self;

  fn add(self, other: Self) -> Self {
    Self {
      left: self.left + other.left,
      top: self.top + other.top,
    }
  }
}

impl Sub for UnitOffset {
  type Output = Self;

  fn sub(self, other: Self) -> Self {
    Self {
      left: self.left - other.left,
      top: self.top - other.top,
    }
  }
}

/// Blink's `PhysicalSize`: a size in layout units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct UnitSize {
  /// The width.
  pub width: LayoutUnit,
  /// The height.
  pub height: LayoutUnit,
}

impl UnitSize {
  /// Blink's `FromSizeFFloor`.
  pub(crate) fn from_size_floor(size: Size<f32>) -> Self {
    Self {
      width: LayoutUnit::from_float_floor(size.width),
      height: LayoutUnit::from_float_floor(size.height),
    }
  }

  /// Blink's `IsEmpty`: whether either side is zero.
  pub fn is_empty(self) -> bool {
    self.width == LayoutUnit::ZERO || self.height == LayoutUnit::ZERO
  }

  /// The size with a negative side set to zero.
  pub(crate) fn clamp_negative_to_zero(self) -> Self {
    Self {
      width: self.width.clamp_negative_to_zero(),
      height: self.height.clamp_negative_to_zero(),
    }
  }

  /// Blink's `FitToAspectRatio`: the size scaled on one side to `aspect_ratio`, growing to cover
  /// or shrinking to fit.
  pub(crate) fn fit_to_aspect_ratio(self, aspect_ratio: Self, grow: bool) -> Self {
    let constrained_height = self.width.mul_div(aspect_ratio.height, aspect_ratio.width);

    if (grow && constrained_height < self.height) || (!grow && constrained_height > self.height) {
      return Self {
        width: self.height.mul_div(aspect_ratio.width, aspect_ratio.height),
        height: self.height,
      };
    }

    Self {
      width: self.width,
      height: constrained_height,
    }
  }

  /// The size in px.
  pub(crate) fn to_size(self) -> Size<f32> {
    Size {
      width: self.width.to_float(),
      height: self.height.to_float(),
    }
  }
}

impl Add for UnitSize {
  type Output = Self;

  fn add(self, other: Self) -> Self {
    Self {
      width: self.width + other.width,
      height: self.height + other.height,
    }
  }
}

impl Sub for UnitSize {
  type Output = Self;

  fn sub(self, other: Self) -> Self {
    Self {
      width: self.width - other.width,
      height: self.height - other.height,
    }
  }
}

/// Blink's `PhysicalRect`: a rectangle in layout units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct UnitRect {
  /// The top-left corner.
  pub offset: UnitOffset,
  /// The size.
  pub size: UnitSize,
}

impl UnitRect {
  /// The rectangle of `size` px at `offset`, each in the nearest layout units.
  pub fn nearest(offset: Point<f32>, size: Size<f32>) -> Self {
    Self {
      offset: UnitOffset {
        left: LayoutUnit::from_float_round(offset.x),
        top: LayoutUnit::from_float_round(offset.y),
      },
      size: UnitSize {
        width: LayoutUnit::from_float_round(size.width),
        height: LayoutUnit::from_float_round(size.height),
      },
    }
  }

  /// The left edge.
  pub fn x(self) -> LayoutUnit {
    self.offset.left
  }

  /// The top edge.
  pub fn y(self) -> LayoutUnit {
    self.offset.top
  }

  /// The width.
  pub fn width(self) -> LayoutUnit {
    self.size.width
  }

  /// The height.
  pub fn height(self) -> LayoutUnit {
    self.size.height
  }

  /// The right edge.
  pub fn right(self) -> LayoutUnit {
    self.x() + self.width()
  }

  /// The bottom edge.
  pub fn bottom(self) -> LayoutUnit {
    self.y() + self.height()
  }

  /// Whether the rectangle encloses no area.
  pub fn is_empty(self) -> bool {
    self.size.is_empty()
  }

  /// Blink's `Expand`: the rectangle grown by `strut` on each side.
  pub fn expand(self, strut: BoxStrut) -> Self {
    Self {
      offset: UnitOffset {
        left: self.x() - strut.left,
        top: self.y() - strut.top,
      },
      size: UnitSize {
        width: self.width() + strut.left + strut.right,
        height: self.height() + strut.top + strut.bottom,
      },
    }
  }

  /// Blink's `Contract`: the rectangle shrunk by `strut` on each side.
  pub fn contract(self, strut: BoxStrut) -> Self {
    self.expand(-strut)
  }

  /// The rectangle with a negative width or height set to zero.
  pub(crate) fn clamp_negative_size_to_zero(self) -> Self {
    Self {
      offset: self.offset,
      size: self.size.clamp_negative_to_zero(),
    }
  }

  /// Blink's `PhysicalRect::EnclosingRect`: the smallest rectangle in layout units around `rect`.
  pub(crate) fn enclosing(rect: Rect<f32>) -> Self {
    let offset = UnitOffset {
      left: LayoutUnit::from_float_floor(rect.left),
      top: LayoutUnit::from_float_floor(rect.top),
    };

    Self {
      offset,
      size: UnitSize {
        width: LayoutUnit::from_float_ceil(rect.right) - offset.left,
        height: LayoutUnit::from_float_ceil(rect.bottom) - offset.top,
      },
    }
  }

  /// Blink's `ToPixelSnappedRect`, back in layout units, a negative size clamped to zero as
  /// `gfx::Rect` clamps it.
  pub(crate) fn pixel_snapped(self) -> Self {
    Self {
      offset: UnitOffset {
        left: LayoutUnit::from_int(self.x().round()),
        top: LayoutUnit::from_int(self.y().round()),
      },
      size: UnitSize {
        width: LayoutUnit::from_int(snap_size_to_pixel(self.width(), self.x()).max(0)),
        height: LayoutUnit::from_int(snap_size_to_pixel(self.height(), self.y()).max(0)),
      },
    }
  }

  /// Blink's `Intersect`: the overlap with `other`, or an empty rectangle at the origin.
  pub fn intersect(self, other: Self) -> Self {
    let left = self.x().max(other.x());
    let top = self.y().max(other.y());
    let right = self.right().min(other.right());
    let bottom = self.bottom().min(other.bottom());

    if left >= right || top >= bottom {
      return Self::default();
    }

    Self {
      offset: UnitOffset { left, top },
      size: UnitSize {
        width: right - left,
        height: bottom - top,
      },
    }
  }

  /// Whether `other` lies wholly inside.
  pub fn contains(self, other: Self) -> bool {
    self.x() <= other.x()
      && self.y() <= other.y()
      && self.right() >= other.right()
      && self.bottom() >= other.bottom()
  }

  /// The rectangle in px.
  pub(crate) fn to_rect(self) -> Rect<f32> {
    Rect {
      left: self.x().to_float(),
      top: self.y().to_float(),
      right: self.right().to_float(),
      bottom: self.bottom().to_float(),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{InlineLayoutUnit, LayoutUnit, TextRunLayoutUnit, UnitOffset, UnitRect, UnitSize};

  #[test]
  fn floats_convert_as_blink_rounds_them() {
    assert_eq!(LayoutUnit::from_float(1.999).raw_value(), 127);
    assert_eq!(LayoutUnit::from_float(-1.999).raw_value(), -127);
    assert_eq!(LayoutUnit::from_float_floor(-1.999).raw_value(), -128);
    assert_eq!(LayoutUnit::from_float_ceil(1.001).raw_value(), 65);
    assert_eq!(LayoutUnit::from_float_round(0.5 / 64.0).raw_value(), 1);
    assert_eq!(LayoutUnit::from_float(f32::NAN), LayoutUnit::ZERO);
    assert_eq!(LayoutUnit::from_float(1e12).raw_value(), i32::MAX);
  }

  #[test]
  fn whole_pixels_round_as_blink_rounds_them() {
    let px = |raw| LayoutUnit::from_raw_value(raw);

    assert_eq!(px(96).round(), 2);
    assert_eq!(px(95).round(), 1);
    assert_eq!(px(-96).round(), -1);
    assert_eq!(px(-97).round(), -2);
    assert_eq!(px(-1).floor(), -1);
    assert_eq!(px(-1).ceil(), 0);
    assert_eq!(px(65).ceil(), 2);
    assert_eq!(px(-65).to_int(), -1);
  }

  #[test]
  fn arithmetic_saturates_and_truncates() {
    let px = LayoutUnit::from_int;

    assert_eq!((px(7) / px(2)).raw_value(), 224);
    assert_eq!((px(-7) / px(2)).raw_value(), -224);
    assert_eq!(px(7).int_mod(px(2)), px(1));
    assert_eq!(px(-7).int_mod(px(2)), px(-1));
    assert_eq!(LayoutUnit::from_int(i32::MAX).raw_value(), i32::MAX);
    assert_eq!(
      (LayoutUnit::from_raw_value(i32::MAX) + px(1)).raw_value(),
      i32::MAX
    );
    assert_eq!(
      (-LayoutUnit::from_raw_value(i32::MIN)).raw_value(),
      i32::MAX
    );
  }

  #[test]
  fn pixel_snapping_follows_the_location_fraction() {
    let rect = UnitRect {
      offset: UnitOffset {
        left: LayoutUnit::from_float(10.5),
        top: LayoutUnit::from_float(0.25),
      },
      size: UnitSize {
        width: LayoutUnit::from_float(20.25),
        height: LayoutUnit::from_float(0.1),
      },
    }
    .pixel_snapped();

    assert_eq!(rect.x(), LayoutUnit::from_int(11));
    assert_eq!(rect.width(), LayoutUnit::from_int(20));
    assert_eq!(rect.height(), LayoutUnit::from_int(1));
  }

  // The tests below follow `LayoutUnitTest` in Blink's `layout_unit_test.cc`.

  #[test]
  fn text_precision_and_saturation() {
    let raw = 0x1234_5678;
    let run = TextRunLayoutUnit::from_raw_value(raw);
    assert_eq!(run.to_layout().raw_value(), raw >> 10);
    assert_eq!(
      TextRunLayoutUnit::from_raw_value(-1)
        .to_layout()
        .raw_value(),
      -1
    );
    for value in [1.0, 1.5, -1.0, 1.0 + LayoutUnit::epsilon() * 234.] {
      let layout = LayoutUnit::from_float(value);
      let run = TextRunLayoutUnit::from_float(value);
      let line = InlineLayoutUnit::from_float(value);
      assert_eq!(InlineLayoutUnit::from(layout), line);
      assert_eq!(InlineLayoutUnit::from(run), line);
      assert_eq!(line.to_run(), run);
      assert_eq!(run.to_layout(), layout);
      assert_eq!(line.ceil_to_layout(), layout);
      assert_eq!(
        InlineLayoutUnit(line.0 + 1).ceil_to_layout(),
        layout.add_epsilon()
      );
    }
    for (raw, limit) in [(i64::MIN, i32::MIN), (i64::MAX, i32::MAX)] {
      assert_eq!(InlineLayoutUnit(raw).to_run().raw_value(), limit);
      assert_eq!(InlineLayoutUnit(raw).ceil_to_layout().raw_value(), limit);
    }
  }

  #[test]
  fn scaled_product_saturates_by_sign() {
    let max = LayoutUnit::MAX;
    let one = LayoutUnit::from_int(1);
    assert_eq!(max.mul_div(LayoutUnit::from_int(2), one), LayoutUnit::MAX);
    assert_eq!(max.mul_div(LayoutUnit::from_int(-2), one), LayoutUnit::MIN);
  }
}

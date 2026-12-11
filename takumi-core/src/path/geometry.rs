//! The curve helpers of Skia's `src/core/SkGeometry.cpp` that bound, evaluate, and split paths.

use std::ops::Deref;

use super::Point;

/// `valid_unit_divide`: `numer / denom` where it lies strictly inside 0 to 1.
fn valid_unit_divide(mut numer: f32, mut denom: f32) -> Option<f32> {
  if numer < 0.0 {
    numer = -numer;
    denom = -denom;
  }

  if denom == 0.0 || numer == 0.0 || numer >= denom {
    return None;
  }

  let ratio = numer / denom;

  (!ratio.is_nan() && ratio != 0.0).then_some(ratio)
}

/// Up to `N` parameters along a curve, ascending, as Skia's root finders fill a `T values[N]` and
/// return how many they found.
#[derive(Clone, Copy, Debug)]
pub struct CurveRoots<const N: usize> {
  values: [f32; N],
  len: usize,
}

impl<const N: usize> CurveRoots<N> {
  /// The first `len` of `values`.
  pub(crate) fn from_parts(values: [f32; N], len: usize) -> Self {
    Self { values, len }
  }

  fn push(&mut self, value: Option<f32>) {
    if let Some(value) = value {
      self.values[self.len] = value;
      self.len += 1;
    }
  }
}

impl<const N: usize> Default for CurveRoots<N> {
  fn default() -> Self {
    Self::from_parts([0.0; N], 0)
  }
}

impl<const N: usize> PartialEq for CurveRoots<N> {
  fn eq(&self, other: &Self) -> bool {
    **self == **other
  }
}

impl<const N: usize> Deref for CurveRoots<N> {
  type Target = [f32];

  fn deref(&self) -> &[f32] {
    &self.values[..self.len]
  }
}

/// `SkFindUnitQuadRoots`: the roots of `a t² + b t + c` strictly inside 0 to 1, ascending.
pub fn find_unit_quad_roots(a: f32, b: f32, c: f32) -> CurveRoots<2> {
  let mut roots = CurveRoots::default();

  if a == 0.0 {
    roots.push(valid_unit_divide(-c, b));
    return roots;
  }

  let discriminant = f64::from(b) * f64::from(b) - 4.0 * f64::from(a) * f64::from(c);

  if discriminant < 0.0 {
    return roots;
  }

  let r = discriminant.sqrt() as f32;

  if !r.is_finite() {
    return roots;
  }

  let q = if b < 0.0 {
    -(b - r) / 2.0
  } else {
    -(b + r) / 2.0
  };

  roots.push(valid_unit_divide(q, a));
  roots.push(valid_unit_divide(c, q));

  if roots.len == 2 {
    if roots.values[0] > roots.values[1] {
      roots.values.swap(0, 1);
    } else if roots.values[0] == roots.values[1] {
      roots.len = 1;
    }
  }

  roots
}

/// `SkFindQuadExtrema`: where the quad through `a`, `b`, `c` turns.
pub fn find_quad_extrema(a: f32, b: f32, c: f32) -> Option<f32> {
  valid_unit_divide(a - b, a - b - b + c)
}

/// `SkFindCubicExtrema`: where the cubic through `a` to `d` turns.
pub fn find_cubic_extrema(a: f32, b: f32, c: f32, d: f32) -> CurveRoots<2> {
  find_unit_quad_roots(d - a + 3.0 * (b - c), 2.0 * (a - b - b + c), b - a)
}

/// `SkEvalQuadAt`: the point at `t` on `quad`, from its polynomial coefficients.
pub(crate) fn eval_quad_at(quad: &[Point<f32>; 3], t: f32) -> Point<f32> {
  let axis = |p0: f32, p1: f32, p2: f32| {
    let a = p2 - (p1 + p1) + p0;
    let b = (p1 - p0) + (p1 - p0);

    (a * t + b) * t + p0
  };

  Point::new(
    axis(quad[0].x, quad[1].x, quad[2].x),
    axis(quad[0].y, quad[1].y, quad[2].y),
  )
}

/// `SkEvalCubicPosAt`: the point at `t` on `cubic`, from its polynomial coefficients.
pub(crate) fn eval_cubic_pos_at(cubic: &[Point<f32>; 4], t: f32) -> Point<f32> {
  let axis = |p0: f32, p1: f32, p2: f32, p3: f32| {
    let a = p3 + 3.0 * (p1 - p2) - p0;
    let b = 3.0 * (p2 - (p1 + p1) + p0);
    let c = 3.0 * (p1 - p0);

    ((a * t + b) * t + c) * t + p0
  };

  Point::new(
    axis(cubic[0].x, cubic[1].x, cubic[2].x, cubic[3].x),
    axis(cubic[0].y, cubic[1].y, cubic[2].y, cubic[3].y),
  )
}

/// `SkEvalQuadTangentAt`.
pub(crate) fn eval_quad_tangent(quad: &[Point<f32>; 3], t: f32) -> Point<f32> {
  if (t == 0.0 && quad[0] == quad[1]) || (t == 1.0 && quad[1] == quad[2]) {
    return quad[2] - quad[0];
  }

  let b = quad[1] - quad[0];
  let a = quad[2] - quad[1] - b;
  let tangent = a.scale(t) + b;

  tangent + tangent
}

/// `eval_cubic_derivative`.
pub(crate) fn eval_cubic_derivative(cubic: &[Point<f32>; 4], t: f32) -> Point<f32> {
  let axis = |p0: f32, p1: f32, p2: f32, p3: f32| {
    let a = p3 + 3.0 * (p1 - p2) - p0;
    let inner = p2 - (p1 + p1) + p0;
    let b = inner + inner;
    let c = p1 - p0;

    (a * t + b) * t + c
  };

  Point::new(
    axis(cubic[0].x, cubic[1].x, cubic[2].x, cubic[3].x),
    axis(cubic[0].y, cubic[1].y, cubic[2].y, cubic[3].y),
  )
}

/// `SkEvalCubicAt`'s tangent.
pub(crate) fn eval_cubic_tangent(cubic: &[Point<f32>; 4], t: f32) -> Point<f32> {
  if (t == 0.0 && cubic[0] == cubic[1]) || (t == 1.0 && cubic[2] == cubic[3]) {
    let tangent = if t == 0.0 {
      cubic[2] - cubic[0]
    } else {
      cubic[3] - cubic[1]
    };

    if tangent == Point::ZERO {
      cubic[3] - cubic[0]
    } else {
      tangent
    }
  } else {
    eval_cubic_derivative(cubic, t)
  }
}

/// `SkChopQuadAt`: the two halves of `src` split at `t`, sharing their middle point.
pub fn chop_quad_at(src: [Point<f32>; 3], t: f32) -> [Point<f32>; 5] {
  let p01 = src[0].lerp(src[1], t);
  let p12 = src[1].lerp(src[2], t);

  [src[0], p01, p01.lerp(p12, t), p12, src[2]]
}

/// The control points `SkChopCubicAt` interpolates at `t`: `ab`, `bc`, `cd`, `abc`, `bcd`, `abcd`.
fn cubic_split(src: &[Point<f32>; 4], t: f32) -> [Point<f32>; 6] {
  let ab = src[0].lerp(src[1], t);
  let bc = src[1].lerp(src[2], t);
  let cd = src[2].lerp(src[3], t);
  let abc = ab.lerp(bc, t);
  let bcd = bc.lerp(cd, t);

  [ab, bc, cd, abc, bcd, abc.lerp(bcd, t)]
}

/// `SkChopCubicAt` into seven points.
pub fn chop_cubic_at(cubic: &[Point<f32>; 4], t: f32) -> [Point<f32>; 7] {
  if t == 1.0 {
    return [
      cubic[0], cubic[1], cubic[2], cubic[3], cubic[3], cubic[3], cubic[3],
    ];
  }

  let [ab, _, cd, abc, bcd, abcd] = cubic_split(cubic, t);

  [cubic[0], ab, abc, abcd, bcd, cd, cubic[3]]
}

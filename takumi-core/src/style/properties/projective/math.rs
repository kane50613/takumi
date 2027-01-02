use crate::{
  geometry::Point,
  scene::SceneBounds,
  style::{Affine, Angle},
};

/// Minimum homogeneous W kept in front of the eye when clipping at the near plane.
pub const PROJECTIVE_W_MIN: f32 = 1e-4;

/// A column-major 4×4 transform matrix matching CSS `matrix3d()` order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
  /// The 4×4 identity matrix.
  pub const IDENTITY: Self = Self([
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
  ]);

  /// Lifts a 2D [`Affine`] onto the `z = 0` plane.
  pub const fn from_affine(a: Affine) -> Self {
    Self([
      a.a, a.b, 0.0, 0.0, a.c, a.d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, a.x, a.y, 0.0, 1.0,
    ])
  }

  /// A 3D translation matrix.
  pub const fn translation(x: f32, y: f32, z: f32) -> Self {
    Self([
      1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0,
    ])
  }

  /// A 3D scale matrix.
  pub const fn scale(x: f32, y: f32, z: f32) -> Self {
    Self([
      x, 0.0, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 0.0, z, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
  }

  /// A 3D rotation around `(x, y, z)` by `angle`, matching CSS Transforms 2 §15.
  pub fn rotation_3d(x: f32, y: f32, z: f32, angle: Angle) -> Self {
    let len = (x * x + y * y + z * z).sqrt();
    if len == 0.0 || !len.is_finite() {
      return Self::IDENTITY;
    }
    let (ux, uy, uz) = (x / len, y / len, z / len);
    let (s, c) = angle.sin_cos_degrees();
    let t = 1.0 - c;

    Self([
      t * ux * ux + c,
      t * ux * uy + s * uz,
      t * ux * uz - s * uy,
      0.0,
      t * ux * uy - s * uz,
      t * uy * uy + c,
      t * uy * uz + s * ux,
      0.0,
      t * ux * uz + s * uy,
      t * uy * uz - s * ux,
      t * uz * uz + c,
      0.0,
      0.0,
      0.0,
      0.0,
      1.0,
    ])
  }

  /// A perspective matrix `perspective(d)`, clamping `d < 1px` to `1px` per CSS Transforms 2 §15.
  pub fn perspective(distance: f32) -> Self {
    if !distance.is_finite() {
      return Self::IDENTITY;
    }
    let mut m = Self::IDENTITY;
    m.0[11] = -1.0 / distance.max(1.0);
    m
  }

  /// Concatenates `self * rhs`.
  pub fn concat(self, rhs: Self) -> Self {
    let mut out = [0.0f32; 16];
    let (a, b) = (self.0, rhs.0);
    for col in 0..4 {
      let c = col * 4;
      for row in 0..4 {
        out[c + row] =
          a[row] * b[c] + a[4 + row] * b[c + 1] + a[8 + row] * b[c + 2] + a[12 + row] * b[c + 3];
      }
    }
    Self(out)
  }

  /// Multiplies `self` in place on the right (`*self = self.concat(rhs)`).
  pub fn post_mul(&mut self, rhs: Self) {
    *self = self.concat(rhs);
  }

  /// Exact 4×4 determinant in double precision.
  pub fn determinant(self) -> f64 {
    let m = self.0.map(f64::from);
    let s0 = m[0] * m[5] - m[4] * m[1];
    let s1 = m[0] * m[6] - m[4] * m[2];
    let s2 = m[0] * m[7] - m[4] * m[3];
    let s3 = m[1] * m[6] - m[5] * m[2];
    let s4 = m[1] * m[7] - m[5] * m[3];
    let s5 = m[2] * m[7] - m[6] * m[3];

    let c5 = m[10] * m[15] - m[14] * m[11];
    let c4 = m[9] * m[15] - m[13] * m[11];
    let c3 = m[9] * m[14] - m[13] * m[10];
    let c2 = m[8] * m[15] - m[12] * m[11];
    let c1 = m[8] * m[14] - m[12] * m[10];
    let c0 = m[8] * m[13] - m[12] * m[9];

    s0 * c5 - s1 * c4 + s2 * c3 + s3 * c2 - s4 * c1 + s5 * c0
  }

  /// Reduces the 4×4 matrix on the `z = 0` plane to a 3×3 homography.
  pub const fn to_projective(self) -> Projective {
    let m = self.0;
    Projective([m[0], m[1], m[3], m[4], m[5], m[7], m[12], m[13], m[15]])
  }
}

/// Up to five `(local, screen)` vertices produced by near-plane clipping of a rectangle.
pub type ClippedQuad = ([(Point<f32>, Point<f32>); 5], usize);

/// A column-major 3×3 projective homography mapping `(x, y, 1)` to `(X, Y, W)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projective(pub [f32; 9]);

impl Projective {
  /// Whether the homography has non-zero perspective terms.
  pub fn has_perspective(self) -> bool {
    self.0[2].abs() > 1e-7 || self.0[5].abs() > 1e-7
  }

  /// Exact 3×3 determinant in double precision.
  pub fn determinant(self) -> f64 {
    let m = self.0.map(f64::from);
    m[0] * (m[4] * m[8] - m[7] * m[5]) - m[3] * (m[1] * m[8] - m[7] * m[2])
      + m[6] * (m[1] * m[5] - m[4] * m[2])
  }

  /// Collapses an orthographic homography into a 2D [`Affine`].
  pub fn to_affine(self) -> Option<Affine> {
    if self.has_perspective() {
      return None;
    }
    let w = self.0[8];
    if !w.is_finite() || w <= PROJECTIVE_W_MIN {
      return None;
    }
    let inv = 1.0 / w;
    Some(Affine {
      a: self.0[0] * inv,
      b: self.0[1] * inv,
      c: self.0[3] * inv,
      d: self.0[4] * inv,
      x: self.0[6] * inv,
      y: self.0[7] * inv,
    })
  }

  /// Composes `lhs * self` where `lhs` is a 2D [`Affine`].
  pub fn pre_mul_affine(self, lhs: Affine) -> Self {
    if lhs == Affine::IDENTITY {
      return self;
    }
    let m = self.0;
    let mut out = [0.0f32; 9];
    for col in 0..3 {
      let i = col * 3;
      let (x, y, w) = (m[i], m[i + 1], m[i + 2]);
      out[i] = lhs.a * x + lhs.c * y + lhs.x * w;
      out[i + 1] = lhs.b * x + lhs.d * y + lhs.y * w;
      out[i + 2] = w;
    }
    Self(out)
  }

  /// Composes `self * rhs` where `rhs` is a 2D [`Affine`].
  pub fn post_mul_affine(self, rhs: Affine) -> Self {
    if rhs == Affine::IDENTITY {
      return self;
    }
    let m = self.0;
    let cols = [
      [rhs.a, rhs.b, 0.0],
      [rhs.c, rhs.d, 0.0],
      [rhs.x, rhs.y, 1.0],
    ];
    let mut out = [0.0f32; 9];
    for (col, [x, y, w]) in cols.into_iter().enumerate() {
      let i = col * 3;
      out[i] = m[0] * x + m[3] * y + m[6] * w;
      out[i + 1] = m[1] * x + m[4] * y + m[7] * w;
      out[i + 2] = m[2] * x + m[5] * y + m[8] * w;
    }
    Self(out)
  }

  /// Maps `(x, y, 1)` to homogeneous `(X, Y, W)`.
  #[inline]
  pub fn map_homogeneous(self, x: f32, y: f32) -> [f32; 3] {
    let m = self.0;
    [
      m[0] * x + m[3] * y + m[6],
      m[1] * x + m[4] * y + m[7],
      m[2] * x + m[5] * y + m[8],
    ]
  }

  /// Exact 3×3 inverse in double precision so that `H⁻¹ * H = I` (implying `Q = 1/W`).
  pub fn invert(self) -> Option<Self> {
    let m = self.0.map(f64::from);
    let c00 = m[4] * m[8] - m[7] * m[5];
    let c01 = -(m[1] * m[8] - m[7] * m[2]);
    let c02 = m[1] * m[5] - m[4] * m[2];
    let det = m[0] * c00 + m[3] * c01 + m[6] * c02;
    if !det.is_finite() || det.abs() <= 1e-12 {
      return None;
    }
    let inv_det = 1.0 / det;
    let out = [
      (c00 * inv_det) as f32,
      (c01 * inv_det) as f32,
      (c02 * inv_det) as f32,
      (-(m[3] * m[8] - m[6] * m[5]) * inv_det) as f32,
      ((m[0] * m[8] - m[6] * m[2]) * inv_det) as f32,
      (-(m[0] * m[5] - m[3] * m[2]) * inv_det) as f32,
      ((m[3] * m[7] - m[6] * m[4]) * inv_det) as f32,
      (-(m[0] * m[7] - m[6] * m[1]) * inv_det) as f32,
      ((m[0] * m[4] - m[3] * m[1]) * inv_det) as f32,
    ];
    out.iter().all(|v| v.is_finite()).then_some(Self(out))
  }

  /// Clips `[left, right] × [top, bottom]` in homogeneous space against `W >= PROJECTIVE_W_MIN`.
  pub fn clip_rect_near_plane(self, left: f32, top: f32, right: f32, bottom: f32) -> ClippedQuad {
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let verts = corners.map(|(u, v)| {
      let [x, y, w] = self.map_homogeneous(u, v);
      [u, v, x, y, w]
    });
    let mut out = [(Point::ZERO, Point::ZERO); 5];
    let mut count = 0usize;

    for i in 0..4 {
      let a = verts[i];
      let b = verts[(i + 1) & 3];
      let a_in = a[4] >= PROJECTIVE_W_MIN;
      let b_in = b[4] >= PROJECTIVE_W_MIN;
      let mut push = |v: [f32; 5]| {
        if count < 5 && v[4] > 0.0 {
          let inv_w = 1.0 / v[4];
          let (sx, sy) = (v[2] * inv_w, v[3] * inv_w);
          if sx.is_finite() && sy.is_finite() {
            out[count] = (Point::new(v[0], v[1]), Point::new(sx, sy));
            count += 1;
          }
        }
      };
      if a_in {
        push(a);
      }
      if a_in != b_in {
        let t = (PROJECTIVE_W_MIN - a[4]) / (b[4] - a[4]);
        push([
          a[0] + (b[0] - a[0]) * t,
          a[1] + (b[1] - a[1]) * t,
          a[2] + (b[2] - a[2]) * t,
          a[3] + (b[3] - a[3]) * t,
          PROJECTIVE_W_MIN,
        ]);
      }
    }

    (out, count)
  }

  /// Projected integer bounds of `bounds`, clipped at the near plane (`empty` if behind the eye).
  pub fn map_bounds(self, bounds: SceneBounds) -> SceneBounds {
    let (verts, count) = self.clip_rect_near_plane(
      bounds.left as f32,
      bounds.top as f32,
      bounds.right as f32,
      bounds.bottom as f32,
    );
    if count == 0 {
      return SceneBounds {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
    }
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for &(_, p) in &verts[..count] {
      min_x = min_x.min(p.x);
      min_y = min_y.min(p.y);
      max_x = max_x.max(p.x);
      max_y = max_y.max(p.y);
    }
    const LIMIT: f32 = 1e7;
    SceneBounds::enclosing(
      min_x.clamp(-LIMIT, LIMIT),
      min_y.clamp(-LIMIT, LIMIT),
      max_x.clamp(-LIMIT, LIMIT),
      max_y.clamp(-LIMIT, LIMIT),
    )
  }

  /// First-order affine linearization (`J_H(u, v)` anchored at `H(u, v)`) when in front of the eye.
  pub fn jacobian_at(self, u: f32, v: f32) -> Option<Affine> {
    let [x, y, w] = self.map_homogeneous(u, v);
    if !w.is_finite() || w < PROJECTIVE_W_MIN {
      return None;
    }
    let inv_w = 1.0 / w;
    let (px, py) = (x * inv_w, y * inv_w);
    let a = (self.0[0] - px * self.0[2]) * inv_w;
    let b = (self.0[1] - py * self.0[2]) * inv_w;
    let c = (self.0[3] - px * self.0[5]) * inv_w;
    let d = (self.0[4] - py * self.0[5]) * inv_w;
    let out = Affine {
      a,
      b,
      c,
      d,
      x: px - a * u - c * v,
      y: py - b * u - d * v,
    };
    out
      .to_cols_array()
      .iter()
      .all(|v| v.is_finite())
      .then_some(out)
  }

  /// Best 2D affine approximation at `center` for vector backends (SVG/PDF).
  pub fn best_affine(self, center: Point<f32>) -> Option<Affine> {
    let affine = self.jacobian_at(center.x, center.y)?;
    let (sx, sy) = affine.scale_components();
    (affine.is_invertible() && sx <= 100.0 && sy <= 100.0).then_some(affine)
  }
}

/// Handle to a [`ProjectiveLayer`] stored on [`crate::paint_property::PropertyTrees`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectiveId(pub(crate) u32);

/// A projective homography layer mapping an element's local flat plane into its enclosing space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectiveLayer {
  /// Local border-box space to enclosing layer/device space.
  pub map: Projective,
  /// Element's border-box center in local space, used by vector fallbacks.
  pub center: Point<f32>,
}

impl ProjectiveLayer {
  /// Best 2D affine approximation around [`Self::center`] for vector backends.
  pub fn best_affine(self) -> Option<Affine> {
    self.map.best_affine(self.center)
  }

  /// Projects `bounds` through [`Self::map`], clipped at the near plane.
  pub fn map_bounds(self, bounds: SceneBounds) -> SceneBounds {
    self.map.map_bounds(bounds)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn projective_perspective_invert_and_near_plane_clip() {
    let mut m = Mat4::translation(100.0, 50.0, 0.0);
    m.post_mul(Mat4::perspective(400.0));
    m.post_mul(Mat4::rotation_3d(0.0, 1.0, 0.0, Angle::new(45.0)));
    m.post_mul(Mat4::translation(-100.0, -50.0, 0.0));
    let proj = m.to_projective();
    assert!(proj.has_perspective());
    let inv = proj.invert().expect("invertible homography");
    let [x, y, w] = proj.map_homogeneous(150.0, 80.0);
    let [rx, ry, rw] = inv.map_homogeneous(x / w, y / w);
    assert!((rx / rw - 150.0).abs() < 1e-2);
    assert!((ry / rw - 80.0).abs() < 1e-2);

    let mut behind = Mat4::perspective(100.0);
    behind.post_mul(Mat4::rotation_3d(0.0, 1.0, 0.0, Angle::new(75.0)));
    let (verts, count) = behind
      .to_projective()
      .clip_rect_near_plane(-200.0, -50.0, 200.0, 50.0);
    assert!((3..=5).contains(&count));
    assert!(
      verts[..count]
        .iter()
        .all(|(_, s)| s.x.is_finite() && s.y.is_finite())
    );
    assert!(proj.best_affine(Point::new(100.0, 50.0)).is_some());
  }
}

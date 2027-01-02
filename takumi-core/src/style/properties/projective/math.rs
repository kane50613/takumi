use crate::{
  geometry::Point,
  scene::SceneBounds,
  style::{Affine, values::math_functions::sin_cos_degrees},
};

/// Minimum homogeneous W kept in front of the eye when clipping at the near plane.
pub const PROJECTIVE_W_MIN: f32 = 1e-4;

/// A column-major 4×4 transform matrix matching CSS `matrix3d()` order, evaluated in `f64`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4(pub [f64; 16]);

impl Mat4 {
  /// The 4×4 identity matrix.
  pub const IDENTITY: Self = Self([
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
  ]);

  /// Identity entries in `f32` for [`crate::style::Transform3d::Matrix3d`].
  pub(crate) const IDENTITY_F32: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
  ];

  /// Lifts a 2D [`Affine`] onto the `z = 0` plane.
  pub const fn from_affine(a: Affine) -> Self {
    Self([
      a.a as f64, a.b as f64, 0.0, 0.0, a.c as f64, a.d as f64, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
      a.x as f64, a.y as f64, 0.0, 1.0,
    ])
  }

  /// A 3D translation matrix.
  pub const fn translation(x: f64, y: f64, z: f64) -> Self {
    Self([
      1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0,
    ])
  }

  /// A 3D scale matrix.
  pub const fn scale(x: f64, y: f64, z: f64) -> Self {
    Self([
      x, 0.0, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 0.0, z, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
  }

  /// A 3D rotation around `(x, y, z)` by `angle_deg`, matching CSS Transforms 2 §15.
  pub fn rotation_3d(x: f64, y: f64, z: f64, angle_deg: f64) -> Self {
    let Some([ux, uy, uz]) = normalize_axis([x, y, z]) else {
      return Self::IDENTITY;
    };
    let (s, c) = sin_cos_degrees(angle_deg);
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
  pub fn perspective(distance: f64) -> Self {
    if !distance.is_finite() {
      return Self::IDENTITY;
    }
    let mut m = Self::IDENTITY;
    m.0[11] = -1.0 / distance.max(1.0);
    m
  }

  /// Applies a device/CSS zoom factor (`S * self * S⁻¹`, matching `gfx::Matrix44::Zoom`).
  pub fn zoom(mut self, factor: f64) -> Self {
    if factor != 1.0 && factor > 0.0 && factor.is_finite() {
      self.0[12] *= factor;
      self.0[13] *= factor;
      self.0[14] *= factor;
      self.0[3] /= factor;
      self.0[7] /= factor;
      self.0[11] /= factor;
    }
    self
  }

  /// Concatenates `self * rhs`.
  pub fn concat(self, rhs: Self) -> Self {
    let mut out = [0.0f64; 16];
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

  fn sub_determinants(self) -> ([f64; 6], [f64; 6], f64) {
    let m = self.0;
    let s = [
      m[0] * m[5] - m[4] * m[1],
      m[0] * m[6] - m[4] * m[2],
      m[0] * m[7] - m[4] * m[3],
      m[1] * m[6] - m[5] * m[2],
      m[1] * m[7] - m[5] * m[3],
      m[2] * m[7] - m[6] * m[3],
    ];
    let c = [
      m[8] * m[13] - m[12] * m[9],
      m[8] * m[14] - m[12] * m[10],
      m[8] * m[15] - m[12] * m[11],
      m[9] * m[14] - m[13] * m[10],
      m[9] * m[15] - m[13] * m[11],
      m[10] * m[15] - m[14] * m[11],
    ];
    let det = s[0] * c[5] - s[1] * c[4] + s[2] * c[3] + s[3] * c[2] - s[4] * c[1] + s[5] * c[0];
    (s, c, det)
  }

  /// Exact 4×4 determinant in double precision.
  pub fn determinant(self) -> f64 {
    self.sub_determinants().2
  }

  /// Exact 4×4 inverse in double precision, `None` when singular (`!det.is_normal()`).
  pub fn invert(self) -> Option<Self> {
    let (s, c, det) = self.sub_determinants();
    if !det.is_normal() {
      return None;
    }
    let m = self.0;
    let inv = 1.0 / det;
    let out = [
      (m[5] * c[5] - m[6] * c[4] + m[7] * c[3]) * inv,
      (-m[1] * c[5] + m[2] * c[4] - m[3] * c[3]) * inv,
      (m[13] * s[5] - m[14] * s[4] + m[15] * s[3]) * inv,
      (-m[9] * s[5] + m[10] * s[4] - m[11] * s[3]) * inv,
      (-m[4] * c[5] + m[6] * c[2] - m[7] * c[1]) * inv,
      (m[0] * c[5] - m[2] * c[2] + m[3] * c[1]) * inv,
      (-m[12] * s[5] + m[14] * s[2] - m[15] * s[1]) * inv,
      (m[8] * s[5] - m[10] * s[2] + m[11] * s[1]) * inv,
      (m[4] * c[4] - m[5] * c[2] + m[7] * c[0]) * inv,
      (-m[0] * c[4] + m[1] * c[2] - m[3] * c[0]) * inv,
      (m[12] * s[4] - m[13] * s[2] + m[15] * s[0]) * inv,
      (-m[8] * s[4] + m[9] * s[2] - m[11] * s[0]) * inv,
      (-m[4] * c[3] + m[5] * c[1] - m[6] * c[0]) * inv,
      (m[0] * c[3] - m[1] * c[1] + m[2] * c[0]) * inv,
      (-m[12] * s[3] + m[13] * s[1] - m[14] * s[0]) * inv,
      (m[8] * s[3] - m[9] * s[1] + m[10] * s[0]) * inv,
    ];
    out.iter().all(|v| v.is_finite()).then_some(Self(out))
  }

  /// Converts the matrix entries to `f32`.
  pub(crate) fn to_f32_array(self) -> [f32; 16] {
    self.0.map(|v| v as f32)
  }

  /// Reduces the 4×4 matrix on the `z = 0` plane to a normalized 3×3 homography.
  pub fn to_projective(self) -> Projective {
    let m = self.0;
    let h = [m[0], m[1], m[3], m[4], m[5], m[7], m[12], m[13], m[15]];
    // Homogeneous coordinates are invariant under positive scaling; normalizing in `f64` keeps
    // small-W matrices well-conditioned in `f32` while preserving the sign of W and det3.
    let scale = h[2].abs().max(h[5].abs()).max(h[8].abs());
    let norm = if scale.is_normal() {
      h.map(|v| (v / scale) as f32)
    } else {
      h.map(|v| v as f32)
    };
    Projective(norm)
  }
}

fn normalize_axis(axis: [f64; 3]) -> Option<[f64; 3]> {
  let len = axis[0].hypot(axis[1]).hypot(axis[2]);
  if !len.is_normal() {
    return None;
  }
  let out = [axis[0] / len, axis[1] / len, axis[2] / len];
  out.iter().all(|v| v.is_finite()).then_some(out)
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
  a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
  [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ]
}

fn lerp_arr<const N: usize>(a: [f64; N], b: [f64; N], t: f64) -> [f64; N] {
  std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Unit quaternion `[x, y, z, w]` in double precision for CSS 3D rotation interpolation.
#[derive(Debug, Clone, Copy)]
struct Quaternion([f64; 4]);

impl Quaternion {
  const IDENTITY: Self = Self([0.0, 0.0, 0.0, 1.0]);

  fn from_axis_angle(axis: [f64; 3], angle_deg: f64) -> Self {
    let Some([ux, uy, uz]) = normalize_axis(axis) else {
      return Self::IDENTITY;
    };
    let (s, c) = sin_cos_degrees(angle_deg * 0.5);
    Self([ux * s, uy * s, uz * s, c])
  }

  fn normalize(self) -> Self {
    let [x, y, z, w] = self.0;
    let len = x.hypot(y).hypot(z).hypot(w);
    if !len.is_normal() {
      return Self::IDENTITY;
    }
    Self([x / len, y / len, z / len, w / len])
  }

  fn to_axis_angle(self) -> ([f64; 3], f64) {
    let q = self.normalize().0;
    let [x, y, z, w] = if q[3] < 0.0 {
      [-q[0], -q[1], -q[2], -q[3]]
    } else {
      q
    };
    let sin_half = x.hypot(y).hypot(z);
    if sin_half < 1e-12 {
      return ([0.0, 0.0, 1.0], 0.0);
    }
    let angle_deg = 2.0 * sin_half.atan2(w).to_degrees();
    ([x / sin_half, y / sin_half, z / sin_half], angle_deg)
  }

  /// Shortest-path spherical linear interpolation matching Chromium `gfx::Quaternion::Slerp`.
  fn slerp(self, mut other: Self, t: f64) -> Self {
    let a = self.0;
    let mut b = other.0;
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
      dot = -dot;
      b = [-b[0], -b[1], -b[2], -b[3]];
      other = Self(b);
    }
    if 1.0 - dot < 1e-5 {
      return Self(lerp_arr(a, other.0, t)).normalize();
    }
    let theta = dot.min(1.0).acos();
    let sin_theta = theta.sin();
    let wa = ((1.0 - t) * theta).sin() / sin_theta;
    let wb = (t * theta).sin() / sin_theta;
    Self([
      a[0] * wa + b[0] * wb,
      a[1] * wa + b[1] * wb,
      a[2] * wa + b[2] * wb,
      a[3] * wa + b[3] * wb,
    ])
    .normalize()
  }

  fn from_rotation_columns(r0: [f64; 3], r1: [f64; 3], r2: [f64; 3]) -> Self {
    let trace = r0[0] + r1[1] + r2[2];
    let q = if trace > 0.0 {
      let s = 0.5 / (trace + 1.0).sqrt();
      [
        (r1[2] - r2[1]) * s,
        (r2[0] - r0[2]) * s,
        (r0[1] - r1[0]) * s,
        0.25 / s,
      ]
    } else if r0[0] > r1[1] && r0[0] > r2[2] {
      let s = 2.0 * (1.0 + r0[0] - r1[1] - r2[2]).sqrt();
      [
        0.25 * s,
        (r1[0] + r0[1]) / s,
        (r2[0] + r0[2]) / s,
        (r1[2] - r2[1]) / s,
      ]
    } else if r1[1] > r2[2] {
      let s = 2.0 * (1.0 + r1[1] - r0[0] - r2[2]).sqrt();
      [
        (r1[0] + r0[1]) / s,
        0.25 * s,
        (r2[1] + r1[2]) / s,
        (r2[0] - r0[2]) / s,
      ]
    } else {
      let s = 2.0 * (1.0 + r2[2] - r0[0] - r1[1]).sqrt();
      [
        (r2[0] + r0[2]) / s,
        (r2[1] + r1[2]) / s,
        0.25 * s,
        (r0[1] - r1[0]) / s,
      ]
    };
    Self(q).normalize()
  }

  fn to_mat4(self) -> Mat4 {
    let [x, y, z, w] = self.0;
    Mat4([
      1.0 - 2.0 * (y * y + z * z),
      2.0 * (x * y + z * w),
      2.0 * (x * z - y * w),
      0.0,
      2.0 * (x * y - z * w),
      1.0 - 2.0 * (x * x + z * z),
      2.0 * (y * z + x * w),
      0.0,
      2.0 * (x * z + y * w),
      2.0 * (y * z - x * w),
      1.0 - 2.0 * (x * x + y * y),
      0.0,
      0.0,
      0.0,
      0.0,
      1.0,
    ])
  }
}

/// Interpolates two CSS 3D rotations as a single rotation (common axis when one end is `none` or
/// zero or axes are parallel, else quaternion slerp), matching Blink `Rotation::GetCommonAxis` /
/// `Rotation::Slerp` and CSS Transforms 2 §14.
pub(crate) fn interpolate_rotation(
  from: Option<([f64; 3], f64)>,
  to: Option<([f64; 3], f64)>,
  progress: f64,
) -> Option<([f64; 3], f64)> {
  if from.is_none() && to.is_none() {
    return None;
  }
  let a = from.and_then(|(axis, deg)| {
    if deg == 0.0 {
      return None;
    }
    normalize_axis(axis).map(|u| (u, deg))
  });
  let b = to.and_then(|(axis, deg)| {
    if deg == 0.0 {
      return None;
    }
    normalize_axis(axis).map(|u| (u, deg))
  });

  match (a, b) {
    (None, None) => Some(([0.0, 0.0, 1.0], 0.0)),
    (None, Some((ub, tb))) => Some((ub, progress * tb)),
    (Some((ua, fa)), None) => Some((ua, (1.0 - progress) * fa)),
    (Some((ua, fa)), Some((ub, tb))) => {
      let d = dot3(ua, ub);
      if d > 1.0 - 1e-6 {
        Some((ua, fa + (tb - fa) * progress))
      } else if d < -1.0 + 1e-6 {
        Some((ua, fa + (-tb - fa) * progress))
      } else {
        let qa = Quaternion::from_axis_angle(ua, fa);
        let qb = Quaternion::from_axis_angle(ub, tb);
        Some(qa.slerp(qb, progress).to_axis_angle())
      }
    }
  }
}

/// CSS Transforms 2 §16 matrix decomposition in double precision.
#[derive(Debug, Clone, Copy)]
struct DecomposedMat4 {
  translate: [f64; 3],
  scale: [f64; 3],
  skew: [f64; 3], // [xy, xz, yz]
  perspective: [f64; 4],
  quaternion: Quaternion,
}

impl DecomposedMat4 {
  fn decompose(mat: Mat4) -> Option<Self> {
    if !mat.0[15].is_normal() {
      return None;
    }
    let m = mat.0.map(|v| v / mat.0[15]);

    let mut pm = m;
    pm[3] = 0.0;
    pm[7] = 0.0;
    pm[11] = 0.0;
    pm[15] = 1.0;
    if !Mat4(pm).determinant().is_normal() {
      return None;
    }

    let perspective = if m[3] != 0.0 || m[7] != 0.0 || m[11] != 0.0 {
      let rhs = [m[3], m[7], m[11], m[15]];
      let inv = Mat4(pm).invert()?.0;
      [
        inv[0] * rhs[0] + inv[1] * rhs[1] + inv[2] * rhs[2] + inv[3] * rhs[3],
        inv[4] * rhs[0] + inv[5] * rhs[1] + inv[6] * rhs[2] + inv[7] * rhs[3],
        inv[8] * rhs[0] + inv[9] * rhs[1] + inv[10] * rhs[2] + inv[11] * rhs[3],
        inv[12] * rhs[0] + inv[13] * rhs[1] + inv[14] * rhs[2] + inv[15] * rhs[3],
      ]
    } else {
      [0.0, 0.0, 0.0, 1.0]
    };

    let translate = [m[12], m[13], m[14]];

    // CSS Transforms 2 §16 names the 3 basis columns `row[0..3]`.
    let c0 = [m[0], m[1], m[2]];
    let c1 = [m[4], m[5], m[6]];
    let c2 = [m[8], m[9], m[10]];

    let mut sx = c0[0].hypot(c0[1]).hypot(c0[2]);
    if !sx.is_normal() {
      return None;
    }
    let mut r0 = [c0[0] / sx, c0[1] / sx, c0[2] / sx];

    let mut skew_xy = dot3(r0, c1);
    let c1p = [
      c1[0] - skew_xy * r0[0],
      c1[1] - skew_xy * r0[1],
      c1[2] - skew_xy * r0[2],
    ];
    let mut sy = c1p[0].hypot(c1p[1]).hypot(c1p[2]);
    if !sy.is_normal() {
      return None;
    }
    let mut r1 = [c1p[0] / sy, c1p[1] / sy, c1p[2] / sy];
    skew_xy /= sy;

    let mut skew_xz = dot3(r0, c2);
    let c2p = [
      c2[0] - skew_xz * r0[0],
      c2[1] - skew_xz * r0[1],
      c2[2] - skew_xz * r0[2],
    ];
    let mut skew_yz = dot3(r1, c2p);
    let c2pp = [
      c2p[0] - skew_yz * r1[0],
      c2p[1] - skew_yz * r1[1],
      c2p[2] - skew_yz * r1[2],
    ];
    let mut sz = c2pp[0].hypot(c2pp[1]).hypot(c2pp[2]);
    if !sz.is_normal() {
      return None;
    }
    let mut r2 = [c2pp[0] / sz, c2pp[1] / sz, c2pp[2] / sz];
    skew_xz /= sz;
    skew_yz /= sz;

    if dot3(r0, cross3(r1, r2)) < 0.0 {
      sx = -sx;
      sy = -sy;
      sz = -sz;
      r0 = [-r0[0], -r0[1], -r0[2]];
      r1 = [-r1[0], -r1[1], -r1[2]];
      r2 = [-r2[0], -r2[1], -r2[2]];
    }

    let quaternion = Quaternion::from_rotation_columns(r0, r1, r2);
    Some(Self {
      translate,
      scale: [sx, sy, sz],
      skew: [skew_xy, skew_xz, skew_yz],
      perspective,
      quaternion,
    })
  }

  fn blend(self, other: Self, t: f64) -> Self {
    Self {
      translate: lerp_arr(self.translate, other.translate, t),
      scale: lerp_arr(self.scale, other.scale, t),
      skew: lerp_arr(self.skew, other.skew, t),
      perspective: lerp_arr(self.perspective, other.perspective, t),
      quaternion: self.quaternion.slerp(other.quaternion, t),
    }
  }

  fn recompose(self) -> Mat4 {
    let mut m = Mat4::IDENTITY;
    m.0[3] = self.perspective[0];
    m.0[7] = self.perspective[1];
    m.0[11] = self.perspective[2];
    m.0[15] = self.perspective[3];

    m.post_mul(Mat4::translation(
      self.translate[0],
      self.translate[1],
      self.translate[2],
    ));
    m.post_mul(self.quaternion.to_mat4());

    if self.skew[2] != 0.0 {
      let mut tmp = Mat4::IDENTITY;
      tmp.0[9] = self.skew[2];
      m.post_mul(tmp);
    }
    if self.skew[1] != 0.0 {
      let mut tmp = Mat4::IDENTITY;
      tmp.0[8] = self.skew[1];
      m.post_mul(tmp);
    }
    if self.skew[0] != 0.0 {
      let mut tmp = Mat4::IDENTITY;
      tmp.0[4] = self.skew[0];
      m.post_mul(tmp);
    }

    m.post_mul(Mat4::scale(self.scale[0], self.scale[1], self.scale[2]));
    m
  }
}

/// Blends two 4×4 matrices using CSS Transforms 2 §16 decomposition, returning `None` if either
/// matrix is non-decomposable (singular).
pub(crate) fn blend_mat4(from: Mat4, to: Mat4, progress: f64) -> Option<Mat4> {
  let df = DecomposedMat4::decompose(from)?;
  let dt = DecomposedMat4::decompose(to)?;
  Some(df.blend(dt, progress).recompose())
}

/// Up to five `(local, screen)` vertices produced by near-plane clipping of a rectangle.
pub type ClippedQuad = ([(Point<f32>, Point<f32>); 5], usize);

/// A column-major 3×3 projective homography mapping `(x, y, 1)` to `(X, Y, W)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projective(pub [f32; 9]);

impl Projective {
  /// Whether the homography has non-zero perspective terms.
  pub fn has_perspective(self) -> bool {
    self.0[2] != 0.0 || self.0[5] != 0.0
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
    let w = f64::from(self.0[8]);
    if !w.is_normal() || w <= 0.0 {
      return None;
    }
    let inv = 1.0 / w;
    Some(Affine {
      a: (f64::from(self.0[0]) * inv) as f32,
      b: (f64::from(self.0[1]) * inv) as f32,
      c: (f64::from(self.0[3]) * inv) as f32,
      d: (f64::from(self.0[4]) * inv) as f32,
      x: (f64::from(self.0[6]) * inv) as f32,
      y: (f64::from(self.0[7]) * inv) as f32,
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
    if !det.is_normal() {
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
    m.post_mul(Mat4::rotation_3d(0.0, 1.0, 0.0, 45.0));
    m.post_mul(Mat4::translation(-100.0, -50.0, 0.0));
    let proj = m.to_projective();
    assert!(proj.has_perspective());
    let inv = proj.invert().expect("invertible homography");
    let [x, y, w] = proj.map_homogeneous(150.0, 80.0);
    let [rx, ry, rw] = inv.map_homogeneous(x / w, y / w);
    assert!((rx / rw - 150.0).abs() < 1e-2);
    assert!((ry / rw - 80.0).abs() < 1e-2);

    let mut behind = Mat4::perspective(100.0);
    behind.post_mul(Mat4::rotation_3d(0.0, 1.0, 0.0, 75.0));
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

  #[test]
  fn decompose_round_trips_and_blends_opposite_y_rotations_to_identity() {
    let from = Mat4::rotation_3d(0.0, 1.0, 0.0, -60.0);
    let to = Mat4::rotation_3d(0.0, 1.0, 0.0, 60.0);
    let mid = blend_mat4(from, to, 0.5).expect("decomposable");
    for (i, (&got, &expected)) in mid.0.iter().zip(&Mat4::IDENTITY.0).enumerate() {
      assert!(
        (got - expected).abs() < 1e-10,
        "entry {i}: got {got}, expected {expected}",
      );
    }

    let mut composed = Mat4::perspective(500.0);
    composed.post_mul(Mat4::translation(12.0, -34.0, 56.0));
    composed.post_mul(Mat4::rotation_3d(1.0, 2.0, 3.0, 40.0));
    composed.post_mul(Mat4::scale(1.5, -2.0, 0.75));
    let round_trip = DecomposedMat4::decompose(composed)
      .expect("decomposable")
      .recompose();
    let expected = composed.0.map(|v| v / composed.0[15]);
    for (i, (&got, &exp)) in round_trip.0.iter().zip(&expected).enumerate() {
      assert!(
        (got - exp).abs() < 1e-9,
        "entry {i}: got {got}, expected {exp}",
      );
    }
  }
}

//! The transfer functions and gamut matrices of skcms, Skia's color management library, with the
//! named ones Skia's `SkNamedTransferFn` and `SkNamedGamut` give.
//! <https://skia.googlesource.com/skcms/+/refs/heads/main/skcms.cc>

/// `skcms_TransferFunction`: `c * x + f` below `d`, and `(a * x + b)^g + e` from `d` on, mirrored
/// for negative `x`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransferFunction {
  /// The exponent.
  pub g: f32,
  /// The scale inside the power.
  pub a: f32,
  /// The offset inside the power.
  pub b: f32,
  /// The slope of the linear segment.
  pub c: f32,
  /// Where the power takes over from the linear segment.
  pub d: f32,
  /// The offset after the power.
  pub e: f32,
  /// The offset of the linear segment.
  pub f: f32,
}

/// `skcms_Matrix3x3`, row-major.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix3x3(pub [[f32; 3]; 3]);

impl TransferFunction {
  /// `SkNamedTransferFn::kSRGB`.
  pub const SRGB: Self = Self {
    g: 2.4,
    a: (1.0 / 1.055) as f32,
    b: (0.055 / 1.055) as f32,
    c: (1.0 / 12.92) as f32,
    d: 0.04045,
    e: 0.0,
    f: 0.0,
  };
  /// `SkNamedTransferFn::kLinear`.
  pub const LINEAR: Self = Self::gamma(1.0);
  /// `SkNamedTransferFn::k2Dot2`, which `kA98RGB` is.
  pub(crate) const TWO_DOT_TWO: Self = Self::gamma(2.2);
  /// `SkNamedTransferFn::kRec2020`.
  pub(crate) const REC2020: Self = Self {
    g: 2.22222,
    a: 0.909672,
    b: 0.0903276,
    c: 0.222222,
    d: 0.0812429,
    e: 0.0,
    f: 0.0,
  };
  /// `SkNamedTransferFn::kProPhotoRGB`.
  pub(crate) const PROPHOTO_RGB: Self = Self::gamma(1.8);

  const fn gamma(g: f32) -> Self {
    Self {
      g,
      a: 1.0,
      b: 0.0,
      c: 0.0,
      d: 0.0,
      e: 0.0,
      f: 0.0,
    }
  }

  /// Whether skcms' `classify` takes this for an sRGB-like curve, the only kind skcms inverts here.
  fn is_srgbish(&self) -> bool {
    let sum = self.a + self.b + self.c + self.d + self.e + self.f + self.g;

    sum * 0.0 == 0.0
      && self.a >= 0.0
      && self.c >= 0.0
      && self.d >= 0.0
      && self.g >= 0.0
      && self.a * self.d + self.b >= 0.0
  }

  /// `skcms_TransferFunction_eval` of an sRGB-like curve, with skcms' approximate `powf_`.
  pub fn eval(&self, x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x * sign;

    sign
      * if x < self.d {
        self.c * x + self.f
      } else {
        powf(self.a * x + self.b, self.g) + self.e
      }
  }

  /// `skcms_TransferFunction_invert` of an sRGB-like curve, with skcms' approximate `powf_`.
  pub fn invert(&self) -> Option<Self> {
    if !self.is_srgbish() {
      return None;
    }

    let d_l = self.c * self.d + self.f;
    let d_r = powf(self.a * self.d + self.b, self.g) + self.e;

    if (d_l - d_r).abs() > 1.0 / 512.0 {
      return None;
    }

    let mut inverse = Self {
      g: 0.0,
      a: 0.0,
      b: 0.0,
      c: 0.0,
      d: d_l,
      e: 0.0,
      f: 0.0,
    };

    if inverse.d > 0.0 {
      inverse.c = 1.0 / self.c;
      inverse.f = -self.f / self.c;
    }

    let k = powf(self.a, -self.g);

    inverse.g = 1.0 / self.g;
    inverse.a = k;
    inverse.b = -k * self.e;
    inverse.e = -self.b / self.a;

    if inverse.a < 0.0 {
      return None;
    }
    if inverse.a * inverse.d + inverse.b < 0.0 {
      inverse.b = -inverse.a * inverse.d;
    }
    if !inverse.is_srgbish() {
      return None;
    }

    // Keeps `inverse(self(1)) == 1`.
    let s = self.eval(1.0);

    if s * 0.0 != 0.0 {
      return None;
    }

    let sign = if s < 0.0 { -1.0 } else { 1.0 };
    let s = s * sign;

    if s < inverse.d {
      inverse.f = 1.0 - sign * inverse.c * s;
    } else {
      inverse.e = 1.0 - sign * powf(inverse.a * s + inverse.b, inverse.g);
    }

    inverse.is_srgbish().then_some(inverse)
  }

  /// Chromium's `skcms::TransferFunction_eval` from `skia/ext/skcms_ext.cc`, which raises with the
  /// exact `powf`.
  pub(crate) fn eval_exact(&self, x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();

    if x <= self.d {
      return sign * (self.c * x + self.f);
    }

    let base = (self.a * x + self.b).max(0.0);

    if self.g == 1.0 {
      return sign * (base + self.e);
    }

    sign * (base.powf(self.g) + self.e)
  }

  /// Chromium's `skcms::TransferFunction_invert` from `skia/ext/skcms_ext.cc`, which raises with the
  /// exact `powf` and checks no curve type, so it takes only the named color spaces' curves.
  pub(crate) fn invert_exact(&self) -> Option<Self> {
    let d_l = self.c * self.d + self.f;
    let d_r = (self.a * self.d + self.b).powf(self.g) + self.e;

    if (d_l - d_r).abs() > 1.0 / 512.0 {
      return None;
    }

    let mut inverse = Self {
      g: 0.0,
      a: 0.0,
      b: 0.0,
      c: 0.0,
      d: d_l,
      e: 0.0,
      f: 0.0,
    };

    if inverse.d > 0.0 {
      inverse.c = 1.0 / self.c;
      inverse.f = -self.f / self.c;
    }

    let k = self.a.powf(-self.g);

    inverse.g = 1.0 / self.g;
    inverse.a = k;
    inverse.b = -k * self.e;
    inverse.e = -self.b / self.a;

    if inverse.a < 0.0 {
      return None;
    }
    if inverse.a * inverse.d + inverse.b < 0.0 {
      inverse.b = -inverse.a * inverse.d;
    }

    let s = self.eval_exact(1.0);

    if !s.is_finite() {
      return None;
    }

    let sign = if s < 0.0 { -1.0 } else { 1.0 };
    let s = s * sign;

    if s < inverse.d {
      inverse.f = 1.0 - sign * inverse.c * s;
    } else {
      inverse.e = 1.0 - sign * (inverse.a * s + inverse.b).powf(inverse.g);
    }

    Some(inverse)
  }
}

impl Matrix3x3 {
  /// `SkNamedGamut::kSRGB`, in skcms' 16.16 fixed point.
  pub const SRGB: Self = Self::fixed([
    [0x6FA2, 0x6299, 0x24A0],
    [0x38F5, 0xB785, 0x0F84],
    [0x0390, 0x18DA, 0xB6CF],
  ]);
  /// `SkNamedGamut::kAdobeRGB`, in 16.16 fixed point.
  pub(crate) const ADOBE_RGB: Self = Self::fixed([
    [0x9c18, 0x348d, 0x2631],
    [0x4fa5, 0xa02c, 0x102f],
    [0x04fc, 0x0f95, 0xbe9c],
  ]);
  /// `SkNamedGamut::kDisplayP3`.
  pub(crate) const DISPLAY_P3: Self = Self([
    [0.515102, 0.291965, 0.157153],
    [0.241182, 0.692236, 0.0665819],
    [-0.00104941, 0.0418818, 0.784378],
  ]);
  /// `SkNamedGamut::kRec2020`.
  pub(crate) const REC2020: Self = Self([
    [0.673459, 0.165661, 0.125100],
    [0.279033, 0.675338, 0.0456288],
    [-0.00193139, 0.0299794, 0.797162],
  ]);
  /// `SkNamedGamut::kXYZ`, the identity.
  pub const XYZ: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

  /// `SkFixedToFloat` of each entry.
  const fn fixed(entries: [[i32; 3]; 3]) -> Self {
    let mut matrix = [[0.0; 3]; 3];
    let mut row = 0;

    while row < 3 {
      let mut column = 0;

      while column < 3 {
        matrix[row][column] = entries[row][column] as f32 * (1.0 / 65536.0);
        column += 1;
      }
      row += 1;
    }

    Self(matrix)
  }

  /// `SkNamedPrimaries::kProPhotoRGB`'s `toXYZD50`.
  pub(crate) fn prophoto_rgb() -> Option<Self> {
    Self::from_primaries(
      [0.7347, 0.2653],
      [0.1596, 0.8404],
      [0.0366, 0.0001],
      [0.34567, 0.35850],
    )
  }

  /// `skcms_PrimariesToXYZD50`: the map from linear RGB of these chromaticities to XYZ D50.
  fn from_primaries(
    red: [f32; 2],
    green: [f32; 2],
    blue: [f32; 2],
    white: [f32; 2],
  ) -> Option<Self> {
    let unit = |value: f32| (0.0..=1.0).contains(&value);

    if ![red, green, blue]
      .iter()
      .flatten()
      .all(|&value| unit(value))
    {
      return None;
    }

    let primaries = Self([
      [red[0], green[0], blue[0]],
      [red[1], green[1], blue[1]],
      [
        1.0 - red[0] - red[1],
        1.0 - green[0] - green[1],
        1.0 - blue[0] - blue[1],
      ],
    ]);
    let white_xyz = white_point_xyz(white)?;
    let [x, y, z] = primaries.invert()?.apply(white_xyz);
    let to_xyz = primaries.concat(&Self([[x, 0.0, 0.0], [0.0, y, 0.0], [0.0, 0.0, z]]));
    let matrix = Self::adapt_to_xyz_d50(white)?.concat(&to_xyz);

    matrix.is_finite().then_some(matrix)
  }

  /// `skcms_AdaptToXYZD50`: the Bradford adaptation from the white point at chromaticity `white` to
  /// D50.
  pub(crate) fn adapt_to_xyz_d50(white: [f32; 2]) -> Option<Self> {
    const XYZ_TO_LMS: Matrix3x3 = Matrix3x3([
      [0.8951, 0.2664, -0.1614],
      [-0.7502, 1.7135, 0.0367],
      [0.0389, -0.0685, 1.0296],
    ]);
    const LMS_TO_XYZ: Matrix3x3 = Matrix3x3([
      [0.9869929, -0.1470543, 0.1599627],
      [0.4323053, 0.5183603, 0.0492912],
      [-0.0085287, 0.0400428, 0.9684867],
    ]);

    let source = XYZ_TO_LMS.apply(white_point_xyz(white)?);
    let destination = XYZ_TO_LMS.apply([0.96422, 1.0, 0.82521]);

    if source.contains(&0.0) {
      return None;
    }

    let scale = Self([
      [destination[0] / source[0], 0.0, 0.0],
      [0.0, destination[1] / source[1], 0.0],
      [0.0, 0.0, destination[2] / source[2]],
    ]);
    let matrix = LMS_TO_XYZ.concat(&scale.concat(&XYZ_TO_LMS));

    matrix.is_finite().then_some(matrix)
  }

  /// `skcms_Matrix3x3_invert`, in doubles.
  pub fn invert(&self) -> Option<Self> {
    let m = self.0.map(|row| row.map(f64::from));
    let (a00, a01, a02) = (m[0][0], m[1][0], m[2][0]);
    let (a10, a11, a12) = (m[0][1], m[1][1], m[2][1]);
    let (a20, a21, a22) = (m[0][2], m[1][2], m[2][2]);
    let mut b0 = a00 * a11 - a01 * a10;
    let mut b1 = a00 * a12 - a02 * a10;
    let mut b2 = a01 * a12 - a02 * a11;
    let mut b3 = a20;
    let mut b4 = a21;
    let mut b5 = a22;
    let determinant = b0 * b5 - b1 * b4 + b2 * b3;

    if determinant == 0.0 {
      return None;
    }

    let inverse_determinant = 1.0 / determinant;

    if !(inverse_determinant as f32).is_finite() {
      return None;
    }

    for value in [&mut b0, &mut b1, &mut b2, &mut b3, &mut b4, &mut b5] {
      *value *= inverse_determinant;
    }

    let mut inverse = [[0.0; 3]; 3];

    inverse[0][0] = (a11 * b5 - a12 * b4) as f32;
    inverse[1][0] = (a02 * b4 - a01 * b5) as f32;
    inverse[2][0] = b2 as f32;
    inverse[0][1] = (a12 * b3 - a10 * b5) as f32;
    inverse[1][1] = (a00 * b5 - a02 * b3) as f32;
    inverse[2][1] = -b1 as f32;
    inverse[0][2] = (a10 * b4 - a11 * b3) as f32;
    inverse[1][2] = (a01 * b3 - a00 * b4) as f32;
    inverse[2][2] = b0 as f32;

    let inverse = Self(inverse);

    inverse.is_finite().then_some(inverse)
  }

  /// `skcms_Matrix3x3_concat`: `self` after `other`.
  pub fn concat(&self, other: &Self) -> Self {
    let (a, b) = (&self.0, &other.0);

    Self(std::array::from_fn(|row| {
      std::array::from_fn(|column| {
        a[row][0] * b[0][column] + a[row][1] * b[1][column] + a[row][2] * b[2][column]
      })
    }))
  }

  /// skcms' `mv_mul`: `self` applied to the column `vector`.
  pub fn apply(&self, vector: [f32; 3]) -> [f32; 3] {
    self
      .0
      .map(|row| row[0] * vector[0] + row[1] * vector[1] + row[2] * vector[2])
  }

  fn is_finite(&self) -> bool {
    self.0.iter().flatten().all(|value| value * 0.0 == 0.0)
  }
}

/// The XYZ of the white point at chromaticity `white`, with Y at 1, or `None` for one skcms rejects.
fn white_point_xyz([x, y]: [f32; 2]) -> Option<[f32; 3]> {
  if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) || y == 0.0 {
    return None;
  }

  Some([x / y, 1.0, (1.0 - x - y) / y])
}

/// skcms' `powf_`, built on its approximate `log2f_` and `exp2f_`.
fn powf(x: f32, y: f32) -> f32 {
  if x <= 0.0 {
    return 0.0;
  }
  if x == 1.0 {
    return 1.0;
  }

  exp2f(log2f(x) * y)
}

/// skcms' `log2f_`.
#[allow(clippy::excessive_precision)]
fn log2f(x: f32) -> f32 {
  let bits = x.to_bits() as i32;
  let e = bits as f32 * (1.0 / (1 << 23) as f32);
  let m = f32::from_bits(((bits & 0x007f_ffff) | 0x3f00_0000) as u32);

  e - 124.225_514_990 - 1.498_030_302 * m - 1.725_879_990 / (0.352_088_706_8 + m)
}

/// skcms' `exp2f_`.
#[allow(clippy::excessive_precision)]
fn exp2f(x: f32) -> f32 {
  if x > 128.0 {
    return f32::INFINITY;
  }
  if x < -127.0 {
    return 0.0;
  }

  // skcms' `floorf_`.
  let truncated = x as i32 as f32;
  let floor = if truncated > x {
    truncated - 1.0
  } else {
    truncated
  };
  let fract = x - floor;
  let bits = (1 << 23) as f32
    * (x + 121.274_057_500 - 1.490_129_070 * fract + 27.728_023_300 / (4.842_525_68 - fract));

  if bits >= i32::MAX as f32 {
    return f32::INFINITY;
  }
  if bits < 0.0 {
    return 0.0;
  }

  f32::from_bits(bits as i32 as u32)
}

#[cfg(test)]
mod tests {
  use super::*;

  /// skcms ships the inverse it computes for sRGB as `skcms_sRGB_Inverse_TransferFunction`.
  #[test]
  #[allow(clippy::excessive_precision)]
  fn inverting_srgb_gives_skcms_inverse() {
    let inverse = TransferFunction::SRGB.invert().unwrap();

    assert_eq!(
      [
        inverse.g, inverse.a, inverse.b, inverse.c, inverse.d, inverse.e, inverse.f
      ],
      [
        0.416_666_657,
        1.137_283_325,
        -0.0,
        12.920_000_076,
        0.003_130_805,
        -0.054_969_788,
        -0.0
      ]
    );
  }
}

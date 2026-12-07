//! The colour spaces a CSS colour can be written in, and the conversions between them.
//!
//! `ColorSpace` follows Blink's `Color::ColorSpace` in
//! third_party/blink/renderer/platform/graphics/color.h, the conversions follow
//! ui/gfx/color_conversions.cc and skia/ext/skcms_ext.cc, and the transfer functions and matrices
//! follow skcms, under the notices in LICENSE-CHROMIUM.

use std::{array::from_fn, f32::consts::PI};

use color::ColorSpaceTag;

/// Blink's `Color::ColorSpace`: the space a colour's three parameters are in.
// Blink's `kRec2100Linear` stays out while its runtime feature is experimental.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorSpace {
  /// `color(srgb …)`, parameters from 0 to 1.
  Srgb,
  /// `color(srgb-linear …)`.
  SrgbLinear,
  /// `color(display-p3 …)`.
  DisplayP3,
  /// `color(display-p3-linear …)`.
  DisplayP3Linear,
  /// `color(a98-rgb …)`.
  A98Rgb,
  /// `color(prophoto-rgb …)`.
  ProPhotoRgb,
  /// `color(rec2020 …)`.
  Rec2020,
  /// `color(xyz-d50 …)`.
  XyzD50,
  /// `color(xyz-d65 …)` and `color(xyz …)`.
  XyzD65,
  /// `lab()`: lightness from 0 to 100, then the unbounded a and b axes.
  Lab,
  /// `oklab()`: lightness from 0 to 1, then the unbounded a and b axes.
  Oklab,
  /// `lch()`: lightness from 0 to 100, non-negative chroma, then hue in degrees.
  Lch,
  /// `oklch()`: lightness from 0 to 1, non-negative chroma, then hue in degrees.
  Oklch,
  /// `rgb()`, a hex colour or a named colour: red, green and blue from 0 to 255.
  SrgbLegacy,
  /// `hsl()`: hue in degrees, then saturation and lightness from 0 to 1.
  Hsl,
  /// `hwb()`: hue in degrees, then whiteness and blackness from 0 to 1.
  Hwb,
}

impl ColorSpace {
  /// Blink's `Color::IsPredefinedColorSpace`, the spaces `color()` names.
  pub(crate) const fn is_predefined(self) -> bool {
    matches!(
      self,
      Self::Srgb
        | Self::SrgbLinear
        | Self::DisplayP3
        | Self::DisplayP3Linear
        | Self::A98Rgb
        | Self::ProPhotoRgb
        | Self::Rec2020
        | Self::XyzD50
        | Self::XyzD65
    )
  }

  /// Blink's `Color::IsLightnessFirstComponent`.
  pub(crate) const fn is_lightness_first_component(self) -> bool {
    matches!(self, Self::Lab | Self::Oklab | Self::Lch | Self::Oklch)
  }

  /// Blink's `Color::IsChromaSecondComponent`.
  pub(crate) const fn is_chroma_second_component(self) -> bool {
    matches!(self, Self::Lch | Self::Oklch)
  }

  /// Blink's `Color::IsLegacyColorSpace`, the spaces that predate CSS Color 4.
  pub(crate) const fn is_legacy(self) -> bool {
    matches!(self, Self::SrgbLegacy | Self::Hsl | Self::Hwb)
  }

  /// Blink's `Color::HueComponentIndex`.
  pub(crate) const fn hue_component_index(self) -> Option<usize> {
    match self {
      Self::Hsl | Self::Hwb => Some(0),
      Self::Lch | Self::Oklch => Some(2),
      _ => None,
    }
  }

  /// Blink's `GetSkColorSpaceParams`: the matrix to XYZ D50 and the transfer function of an RGB or
  /// XYZ space.
  fn rgb_params(self) -> Option<(Matrix3x3, TransferFunction)> {
    Some(match self {
      Self::Srgb => (SRGB_GAMUT, TransferFunction::SRGB),
      Self::SrgbLinear => (SRGB_GAMUT, TransferFunction::LINEAR),
      Self::DisplayP3 => (DISPLAY_P3_GAMUT, TransferFunction::SRGB),
      Self::DisplayP3Linear => (DISPLAY_P3_GAMUT, TransferFunction::LINEAR),
      Self::A98Rgb => (ADOBE_RGB_GAMUT, TransferFunction::TWO_DOT_TWO),
      Self::ProPhotoRgb => (pro_photo_rgb_gamut(), TransferFunction::PRO_PHOTO_RGB),
      Self::Rec2020 => (REC2020_GAMUT, TransferFunction::REC2020),
      Self::XyzD50 => (XYZ_GAMUT, TransferFunction::LINEAR),
      Self::XyzD65 => (xyz_d65_to_xyz_d50(), TransferFunction::LINEAR),
      _ => return None,
    })
  }

  /// Blink's `Gradient::ResolveSkInterpolation`: the space a gradient interpolates in, every
  /// linear space as sRGB-linear.
  pub(crate) const fn gradient_interpolation_space(self) -> ColorSpaceTag {
    match self {
      Self::XyzD65 | Self::XyzD50 | Self::SrgbLinear | Self::DisplayP3Linear => {
        ColorSpaceTag::LinearSrgb
      }
      Self::Lab => ColorSpaceTag::Lab,
      Self::Oklab => ColorSpaceTag::Oklab,
      Self::Lch => ColorSpaceTag::Lch,
      Self::Oklch => ColorSpaceTag::Oklch,
      Self::Srgb | Self::SrgbLegacy => ColorSpaceTag::Srgb,
      Self::Hsl => ColorSpaceTag::Hsl,
      Self::Hwb => ColorSpaceTag::Hwb,
      Self::DisplayP3 => ColorSpaceTag::DisplayP3,
      Self::A98Rgb => ColorSpaceTag::A98Rgb,
      Self::ProPhotoRgb => ColorSpaceTag::ProphotoRgb,
      Self::Rec2020 => ColorSpaceTag::Rec2020,
    }
  }

  /// The name `color()` and Blink's `Color::ColorSpaceToString` give the space.
  pub(crate) const fn name(self) -> &'static str {
    match self {
      Self::Srgb => "srgb",
      Self::SrgbLinear => "srgb-linear",
      Self::DisplayP3 => "display-p3",
      Self::DisplayP3Linear => "display-p3-linear",
      Self::A98Rgb => "a98-rgb",
      Self::ProPhotoRgb => "prophoto-rgb",
      Self::Rec2020 => "rec2020",
      Self::XyzD50 => "xyz-d50",
      Self::XyzD65 => "xyz-d65",
      Self::Lab => "lab",
      Self::Oklab => "oklab",
      Self::Lch => "lch",
      Self::Oklch => "oklch",
      Self::SrgbLegacy => "rgb",
      Self::Hsl => "hsl",
      Self::Hwb => "hwb",
    }
  }
}

/// An `skcms_Matrix3x3`, row-major.
pub(crate) type Matrix3x3 = [[f32; 3]; 3];

/// An `skcms_TransferFunction`: `c·x + f` below `d`, `(a·x + b)^g + e` above it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TransferFunction {
  g: f32,
  a: f32,
  b: f32,
  c: f32,
  d: f32,
  e: f32,
  f: f32,
}

impl TransferFunction {
  /// `SkNamedTransferFn::kSRGB`.
  const SRGB: Self = Self {
    g: 2.4,
    a: (1.0 / 1.055) as f32,
    b: (0.055 / 1.055) as f32,
    c: (1.0 / 12.92) as f32,
    d: 0.04045,
    e: 0.0,
    f: 0.0,
  };
  /// `SkNamedTransferFn::k2Dot2`, which `kA98RGB` aliases.
  const TWO_DOT_TWO: Self = Self::gamma(2.2);
  /// `SkNamedTransferFn::kProPhotoRGB`.
  const PRO_PHOTO_RGB: Self = Self::gamma(1.8);
  /// `SkNamedTransferFn::kRec2020`.
  const REC2020: Self = Self {
    g: 2.22222,
    a: 0.909672,
    b: 0.0903276,
    c: 0.222222,
    d: 0.0812429,
    e: 0.0,
    f: 0.0,
  };
  /// `SkNamedTransferFn::kLinear`.
  const LINEAR: Self = Self::gamma(1.0);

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

  /// `skcms::TransferFunction_eval` from skia/ext/skcms_ext.cc, odd-extended to negative values.
  fn eval(self, x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let abs_x = x.abs();

    if abs_x <= self.d {
      return sign * (self.c * abs_x + self.f);
    }

    let base = (self.a * abs_x + self.b).max(0.0);

    if self.g == 1.0 {
      return sign * (base + self.e);
    }

    sign * (base.powf(self.g) + self.e)
  }

  /// `skcms::TransferFunction_invert` from skia/ext/skcms_ext.cc.
  fn invert(self) -> Self {
    let d_l = self.c * self.d + self.f;
    let k = self.a.powf(-self.g);
    let mut inverse = Self {
      g: 1.0 / self.g,
      a: k,
      b: -k * self.e,
      c: 0.0,
      d: d_l,
      e: -self.b / self.a,
      f: 0.0,
    };

    if inverse.d > 0.0 {
      inverse.c = 1.0 / self.c;
      inverse.f = -self.f / self.c;
    }

    if inverse.a * inverse.d + inverse.b < 0.0 {
      inverse.b = -inverse.a * inverse.d;
    }

    let s = self.eval(1.0);
    let sign = if s < 0.0 { -1.0 } else { 1.0 };
    let s = s * sign;

    if s < inverse.d {
      inverse.f = 1.0 - sign * inverse.c * s;
    } else {
      inverse.e = 1.0 - sign * (inverse.a * s + inverse.b).powf(inverse.g);
    }

    inverse
  }

  /// `skcms_TransferFunction_eval` for an sRGB-ish function, which raises to a power with skcms's
  /// polynomial `powf_` rather than the C library's.
  fn eval_skcms(self, x: f32) -> f32 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x * sign;

    sign
      * if x < self.d {
        self.c * x + self.f
      } else {
        skcms_powf(self.a * x + self.b, self.g) + self.e
      }
  }

  /// `skcms_TransferFunction_invert` for an sRGB-ish function.
  fn invert_skcms(self) -> Self {
    let d_l = self.c * self.d + self.f;
    let k = skcms_powf(self.a, -self.g);
    let mut inverse = Self {
      g: 1.0 / self.g,
      a: k,
      b: -k * self.e,
      c: 0.0,
      d: d_l,
      e: -self.b / self.a,
      f: 0.0,
    };

    if inverse.d > 0.0 {
      inverse.c = 1.0 / self.c;
      inverse.f = -self.f / self.c;
    }

    if inverse.a * inverse.d + inverse.b < 0.0 {
      inverse.b = -inverse.a * inverse.d;
    }

    let s = self.eval_skcms(1.0);
    let sign = if s < 0.0 { -1.0 } else { 1.0 };
    let s = s * sign;

    if s < inverse.d {
      inverse.f = 1.0 - sign * inverse.c * s;
    } else {
      inverse.e = 1.0 - sign * skcms_powf(inverse.a * s + inverse.b, inverse.g);
    }

    inverse
  }

  /// `skcms::TransferFunction_apply`.
  fn apply(self, [x, y, z]: [f32; 3]) -> [f32; 3] {
    [self.eval(x), self.eval(y), self.eval(z)]
  }

  /// `skcms::TransferFunction_apply_inverse`.
  fn apply_inverse(self, value: [f32; 3]) -> [f32; 3] {
    if self == Self::LINEAR {
      return value;
    }

    self.invert().apply(value)
  }
}

/// skcms's `log2f_`, a polynomial fit on the float's bits, its constants kept as written there.
#[allow(clippy::excessive_precision)]
fn skcms_log2f(x: f32) -> f32 {
  let bits = x.to_bits() as i32;
  let e = bits as f32 * (1.0 / (1 << 23) as f32);
  let m = f32::from_bits(((bits & 0x007f_ffff) | 0x3f00_0000) as u32);

  e - 124.225514990 - 1.498030302 * m - 1.725879990 / (0.3520887068 + m)
}

/// skcms's `exp2f_`, a polynomial fit written into the float's bits, its constants kept as written
/// there.
#[allow(clippy::excessive_precision)]
fn skcms_exp2f(x: f32) -> f32 {
  if x > 128.0 {
    return f32::INFINITY;
  }

  if x < -127.0 {
    return 0.0;
  }

  let truncated = x as i32 as f32;
  let floor = if truncated > x {
    truncated - 1.0
  } else {
    truncated
  };
  let fract = x - floor;
  let fbits = (1 << 23) as f32
    * (x + 121.274057500 - 1.490129070 * fract + 27.728023300 / (4.84252568 - fract));

  if fbits >= i32::MAX as f32 {
    return f32::INFINITY;
  }

  if fbits < 0.0 {
    return 0.0;
  }

  f32::from_bits(fbits as i32 as u32)
}

/// skcms's `powf_`.
fn skcms_powf(x: f32, y: f32) -> f32 {
  if x <= 0.0 {
    return 0.0;
  }

  if x == 1.0 {
    return 1.0;
  }

  skcms_exp2f(skcms_log2f(x) * y)
}

/// `SkFixedToFloat` of a 16.16 fixed-point value.
const fn fixed_to_float(fixed: i32) -> f32 {
  fixed as f32 * (1.0 / 65536.0)
}

/// `SkNamedGamut::kSRGB`.
const SRGB_GAMUT: Matrix3x3 = [
  [
    fixed_to_float(0x6FA2),
    fixed_to_float(0x6299),
    fixed_to_float(0x24A0),
  ],
  [
    fixed_to_float(0x38F5),
    fixed_to_float(0xB785),
    fixed_to_float(0x0F84),
  ],
  [
    fixed_to_float(0x0390),
    fixed_to_float(0x18DA),
    fixed_to_float(0xB6CF),
  ],
];

/// `SkNamedGamut::kAdobeRGB`.
const ADOBE_RGB_GAMUT: Matrix3x3 = [
  [
    fixed_to_float(0x9c18),
    fixed_to_float(0x348d),
    fixed_to_float(0x2631),
  ],
  [
    fixed_to_float(0x4fa5),
    fixed_to_float(0xa02c),
    fixed_to_float(0x102f),
  ],
  [
    fixed_to_float(0x04fc),
    fixed_to_float(0x0f95),
    fixed_to_float(0xbe9c),
  ],
];

/// `SkNamedGamut::kDisplayP3`.
const DISPLAY_P3_GAMUT: Matrix3x3 = [
  [0.515102, 0.291965, 0.157153],
  [0.241182, 0.692236, 0.066_581_9],
  [-0.001_049_41, 0.041_881_8, 0.784378],
];

/// `SkNamedGamut::kRec2020`.
const REC2020_GAMUT: Matrix3x3 = [
  [0.673459, 0.165661, 0.125100],
  [0.279033, 0.675338, 0.045_628_8],
  [-0.001_931_39, 0.029_979_4, 0.797162],
];

/// `SkNamedGamut::kXYZ`.
const XYZ_GAMUT: Matrix3x3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// D50, as ui/gfx/color_conversions.cc writes it.
const D50: [f32; 3] = [0.9642, 1.0, 0.8251];

/// The D65 white point's chromaticity.
const D65_WHITE_POINT: (f32, f32) = (0.3127, 0.3290);

/// `kXYZD65_to_LMS` from ui/gfx/color_conversions.cc, its digits kept as written there.
#[allow(clippy::excessive_precision)]
const XYZ_D65_TO_LMS: Matrix3x3 = [
  [0.8190224432164319, 0.3619062562801221, -0.12887378261216414],
  [0.0329836671980271, 0.9292868468965546, 0.03614466816999844],
  [
    0.048177199566046255,
    0.26423952494422764,
    0.6335478258136937,
  ],
];

/// `kOklab_to_LMS` from ui/gfx/color_conversions.cc, its digits kept as written there.
#[allow(clippy::excessive_precision)]
const OKLAB_TO_LMS: Matrix3x3 = [
  [
    0.99999999845051981432,
    0.39633779217376785678,
    0.21580375806075880339,
  ],
  [
    1.0000000088817607767,
    -0.1055613423236563494,
    -0.063854174771705903402,
  ],
  [
    1.0000000546724109177,
    -0.089484182094965759684,
    -1.2914855378640917399,
  ],
];

/// `skcms::Matrix3x3_apply`.
fn matrix_apply(m: &Matrix3x3, [x, y, z]: [f32; 3]) -> [f32; 3] {
  m.map(|row| row[0] * x + row[1] * y + row[2] * z)
}

/// `skcms_Matrix3x3_concat`.
fn matrix_concat(a: &Matrix3x3, b: &Matrix3x3) -> Matrix3x3 {
  from_fn(|r| from_fn(|c| a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c]))
}

/// `skcms_Matrix3x3_invert`, which works in double precision.
fn matrix_invert(src: &Matrix3x3) -> Matrix3x3 {
  let [a00, a01, a02] = [src[0][0], src[1][0], src[2][0]].map(f64::from);
  let [a10, a11, a12] = [src[0][1], src[1][1], src[2][1]].map(f64::from);
  let [a20, a21, a22] = [src[0][2], src[1][2], src[2][2]].map(f64::from);
  let b0 = a00 * a11 - a01 * a10;
  let b1 = a00 * a12 - a02 * a10;
  let b2 = a01 * a12 - a02 * a11;
  let [b3, b4, b5] = [a20, a21, a22];
  let invdet = 1.0 / (b0 * b5 - b1 * b4 + b2 * b3);
  let [b0, b1, b2, b3, b4, b5] = [b0, b1, b2, b3, b4, b5].map(|b| b * invdet);

  [
    [
      a11 * b5 - a12 * b4,
      a12 * b3 - a10 * b5,
      a10 * b4 - a11 * b3,
    ],
    [
      a02 * b4 - a01 * b5,
      a00 * b5 - a02 * b3,
      a01 * b3 - a00 * b4,
    ],
    [b2, -b1, b0],
  ]
  .map(|row| row.map(|value| value as f32))
}

/// `skcms::Matrix3x3_apply_inverse`.
fn matrix_apply_inverse(m: &Matrix3x3, value: [f32; 3]) -> [f32; 3] {
  if *m == XYZ_GAMUT {
    return value;
  }

  matrix_apply(&matrix_invert(m), value)
}

/// `skcms_AdaptToXYZD50`: the Bradford adaptation from the white point `(wx, wy)` to D50.
fn adapt_to_xyz_d50((wx, wy): (f32, f32)) -> Matrix3x3 {
  const XYZ_TO_LMS: Matrix3x3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
  ];
  const LMS_TO_XYZ: Matrix3x3 = [
    [0.986_992_9, -0.147_054_3, 0.159_962_7],
    [0.432_305_3, 0.518_360_3, 0.049_291_2],
    [-0.008_528_7, 0.040_042_8, 0.968_486_7],
  ];

  let white = [wx / wy, 1.0, (1.0 - wx - wy) / wy];
  let source_cone = matrix_apply(&XYZ_TO_LMS, white);
  let destination_cone = matrix_apply(&XYZ_TO_LMS, [0.96422, 1.0, 0.82521]);
  let scale = [
    [destination_cone[0] / source_cone[0], 0.0, 0.0],
    [0.0, destination_cone[1] / source_cone[1], 0.0],
    [0.0, 0.0, destination_cone[2] / source_cone[2]],
  ];

  matrix_concat(&LMS_TO_XYZ, &matrix_concat(&scale, &XYZ_TO_LMS))
}

/// `getXYDZ65toXYZD50matrix` from ui/gfx/color_conversions.cc.
fn xyz_d65_to_xyz_d50() -> Matrix3x3 {
  adapt_to_xyz_d50(D65_WHITE_POINT)
}

/// `SkNamedPrimaries::kProPhotoRGB.toXYZD50`, through `skcms_PrimariesToXYZD50`.
fn pro_photo_rgb_gamut() -> Matrix3x3 {
  let [rx, ry, gx, gy, bx, by] = [0.7347, 0.2653, 0.1596, 0.8404, 0.0366, 0.0001];
  let white = (0.34567, 0.35850);
  let primaries = [
    [rx, gx, bx],
    [ry, gy, by],
    [1.0 - rx - ry, 1.0 - gx - gy, 1.0 - bx - by],
  ];
  let white_xyz = [white.0 / white.1, 1.0, (1.0 - white.0 - white.1) / white.1];
  let [x, y, z] = matrix_apply(&matrix_invert(&primaries), white_xyz);
  let to_xyz = matrix_concat(&primaries, &[[x, 0.0, 0.0], [0.0, y, 0.0], [0.0, 0.0, z]]);

  matrix_concat(&adapt_to_xyz_d50(white), &to_xyz)
}

/// gfx's `powExt`, odd-extended to negative values.
fn pow_ext(x: f32, p: f32) -> f32 {
  if x < 0.0 { -(-x).powf(p) } else { x.powf(p) }
}

/// The parameters of an RGB or XYZ space `space`, in XYZ D50.
pub(crate) fn rgb_to_xyz_d50(space: ColorSpace, value: [f32; 3]) -> [f32; 3] {
  let Some((matrix, transfer)) = space.rgb_params() else {
    return value;
  };

  matrix_apply(&matrix, transfer.apply(value))
}

/// XYZ D50 in the RGB or XYZ space `space`.
pub(crate) fn xyz_d50_to_rgb(space: ColorSpace, value: [f32; 3]) -> [f32; 3] {
  let Some((matrix, transfer)) = space.rgb_params() else {
    return value;
  };

  transfer.apply_inverse(matrix_apply_inverse(&matrix, value))
}

/// Blink's `Color::ToSRGB` for `srgb-linear`, which goes through skcms's own transfer function
/// inverse.
pub(crate) fn srgb_linear_to_srgb(value: [f32; 3]) -> [f32; 3] {
  let inverse = TransferFunction::SRGB.invert_skcms();

  value.map(|channel| inverse.eval_skcms(channel))
}

/// gfx's `LabToXYZD50`.
pub(crate) fn lab_to_xyz_d50([l, a, b]: [f32; 3]) -> [f32; 3] {
  let inverse_transfer = |t: f32| {
    const DELTA: f32 = 24.0 / 116.0;

    if t <= DELTA {
      return (108.0 / 841.0) * (t - (16.0 / 116.0));
    }

    t * t * t
  };
  let y = (l + 16.0) / 116.0;
  let x = y + a / 500.0;
  let z = y - b / 200.0;

  [
    inverse_transfer(x) * D50[0],
    inverse_transfer(y) * D50[1],
    inverse_transfer(z) * D50[2],
  ]
}

/// gfx's `XYZD50ToLab`.
pub(crate) fn xyz_d50_to_lab([x, y, z]: [f32; 3]) -> [f32; 3] {
  let transfer = |t: f32| {
    const DELTA_LIMIT: f32 = (24.0 / 116.0) * (24.0 / 116.0) * (24.0 / 116.0);

    if t <= DELTA_LIMIT {
      (841.0 / 108.0) * t + (16.0 / 116.0)
    } else {
      t.powf(1.0 / 3.0)
    }
  };
  let x = transfer(x / D50[0]);
  let y = transfer(y / D50[1]);
  let z = transfer(z / D50[2]);

  [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// gfx's `OklabToXYZD50`, without the gamut mapping Blink's disabled `kBakedGamutMapping` feature
/// adds.
pub(crate) fn oklab_to_xyz_d50(value: [f32; 3]) -> [f32; 3] {
  let lms = matrix_apply(&OKLAB_TO_LMS, value);
  let lms_cubed = lms.map(|channel| channel * channel * channel);
  let xyz_d65 = matrix_apply_inverse(&XYZ_D65_TO_LMS, lms_cubed);

  matrix_apply(&xyz_d65_to_xyz_d50(), xyz_d65)
}

/// gfx's `XYZD50ToOklab`.
pub(crate) fn xyz_d50_to_oklab(value: [f32; 3]) -> [f32; 3] {
  let xyz_d65 = matrix_apply_inverse(&xyz_d65_to_xyz_d50(), value);
  let lms_cubed = matrix_apply(&XYZ_D65_TO_LMS, xyz_d65);
  let lms = lms_cubed.map(|channel| pow_ext(channel, 1.0 / 3.0));

  matrix_apply_inverse(&OKLAB_TO_LMS, lms)
}

/// gfx's `LchToLab`.
pub(crate) fn lch_to_lab([l, c, h]: [f32; 3]) -> [f32; 3] {
  let radians = h * PI / 180.0;

  [l, c * radians.cos(), c * radians.sin()]
}

/// gfx's `LabToLch`.
pub(crate) fn lab_to_lch([l, a, b]: [f32; 3]) -> [f32; 3] {
  [l, (a * a + b * b).sqrt(), b.atan2(a) * 180.0 / PI]
}

/// gfx's `SRGBToSRGBLegacy`.
pub(crate) fn srgb_to_srgb_legacy(value: [f32; 3]) -> [f32; 3] {
  value.map(|channel| (f64::from(channel) * 255.0) as f32)
}

/// gfx's `SRGBLegacyToSRGB`.
pub(crate) fn srgb_legacy_to_srgb(value: [f32; 3]) -> [f32; 3] {
  value.map(|channel| (f64::from(channel) / 255.0) as f32)
}

/// gfx's `HSLToSRGB`.
pub(crate) fn hsl_to_srgb([h, s, l]: [f32; 3]) -> [f32; 3] {
  if s == 0.0 {
    return [l, l, l];
  }

  let channel = |n: f32| {
    let k = (f64::from(n + h / 30.0) % 12.0) as f32;
    let a = s * l.min(1.0 - l);

    l - a * (-1.0_f32).max((k - 3.0).min(9.0 - k).min(1.0))
  };

  [channel(0.0), channel(8.0), channel(4.0)]
}

/// The hue of gfx's `SRGBToHSL` and `SRGBToHue`, before it wraps past 360.
fn srgb_hue([r, g, b]: [f32; 3], min: f32, max: f32) -> f32 {
  let d = max - min;

  if d == 0.0 {
    return 0.0;
  }

  60.0
    * if max == r {
      (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
      (b - r) / d + 2.0
    } else {
      (r - g) / d + 4.0
    }
}

/// gfx's `SRGBToHSL`.
pub(crate) fn srgb_to_hsl(rgb: [f32; 3]) -> [f32; 3] {
  let [r, g, b] = rgb;
  let min = r.min(g).min(b);
  let max = r.max(g).max(b);
  let lightness = midpoint(min, max);
  let mut hue = srgb_hue(rgb, min, max);
  let mut saturation = 0.0;

  if max - min != 0.0 {
    saturation = if lightness == 0.0 || lightness == 1.0 {
      0.0
    } else {
      (max - lightness) / lightness.min(1.0 - lightness)
    };
  }

  // https://github.com/w3c/csswg-drafts/issues/9222
  if saturation < 0.0 {
    hue += 180.0;
    saturation = saturation.abs();
  }

  if hue >= 360.0 {
    hue -= 360.0;
  }

  [hue, saturation, lightness]
}

/// libc++'s `std::midpoint` of two floats far from overflow.
fn midpoint(a: f32, b: f32) -> f32 {
  (a + b) / 2.0
}

/// gfx's `HWBToSRGB`.
pub(crate) fn hwb_to_srgb([h, w, b]: [f32; 3]) -> [f32; 3] {
  if w + b >= 1.0 {
    let gray = w / (w + b);

    return [gray, gray, gray];
  }

  hsl_to_srgb([h, 1.0, 0.5]).map(|channel| channel + (w - (w + b) * channel))
}

/// gfx's `SRGBToHWB`.
pub(crate) fn srgb_to_hwb(rgb: [f32; 3]) -> [f32; 3] {
  let [r, g, b] = rgb;
  let min = r.min(g).min(b);
  let max = r.max(g).max(b);
  let mut hue = srgb_hue(rgb, min, max);

  if hue >= 360.0 {
    hue -= 360.0;
  }

  [hue, min, 1.0 - max]
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn skcms_pow_approximates_the_power() {
    assert!((skcms_powf(0.5, 2.4) - 0.5_f32.powf(2.4)).abs() < 1e-4);
    assert_eq!(skcms_powf(1.0, 2.4), 1.0);
    assert_eq!(skcms_powf(0.0, 2.4), 0.0);
  }

  #[test]
  fn srgb_round_trips_through_xyz() {
    let rgb = [0.2, 0.5, 0.8];
    let back = xyz_d50_to_rgb(ColorSpace::Srgb, rgb_to_xyz_d50(ColorSpace::Srgb, rgb));

    for (expected, actual) in rgb.into_iter().zip(back) {
      assert!(
        (expected - actual).abs() < 1e-5,
        "{rgb:?} came back as {back:?}"
      );
    }
  }

  #[test]
  fn oklab_of_white_is_unit_lightness() {
    let [l, a, b] = xyz_d50_to_oklab(rgb_to_xyz_d50(ColorSpace::Srgb, [1.0, 1.0, 1.0]));

    assert!((l - 1.0).abs() < 1e-4, "{l}");
    assert!(a.abs() < 1e-3 && b.abs() < 1e-3, "{a} {b}");
  }
}

//! Colors and the spaces they are written in.

use pdf_writer::{Name, Obj, Ref};

/// An opaque RGB color.
#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy, Default)]
pub struct Color(pub [u8; 3]);

impl Color {
  /// The components as PDF numbers. Four decimals resolve far finer than the 1/255 a component
  /// came from, where the shortest round-trip would spell out `0.047058824`.
  pub(crate) fn components(self) -> [f32; 3] {
    self
      .0
      .map(|value| (f32::from(value) / 255.0 * 10_000.0).round() / 10_000.0)
  }
}

/// The space of a paint, a mask or an image, which a PDF/A document states through an ICC profile
/// of its own, see `SerializeContext::icc_space`.
#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy)]
pub enum ColorSpace {
  /// What masks and gray images are in.
  Gray,
  /// What every paint is in.
  Rgb,
  /// The space CMYK JPEGs draw in.
  Cmyk,
}

impl ColorSpace {
  /// How many numbers a color takes.
  pub(crate) fn components(self) -> u8 {
    match self {
      Self::Gray => 1,
      Self::Rgb => 3,
      Self::Cmyk => 4,
    }
  }

  /// Writes the space as its profile `icc`, or as the device's own without one.
  pub(crate) fn write(self, icc: Option<Ref>, target: Obj<'_>) {
    match icc {
      Some(icc) => target.primitive(icc),
      None => target.primitive(Name(match self {
        Self::Gray => b"DeviceGray",
        Self::Rgb => b"DeviceRGB",
        Self::Cmyk => b"DeviceCMYK",
      })),
    }
  }
}

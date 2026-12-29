use pdf_writer::Pdf;
use std::sync::LazyLock;
use xmp_writer::XmpWriter;

#[cfg(feature = "images")]
use crate::writer::graphics::icc::ICCMetadata;
use crate::writer::graphics::icc::ICCProfile;

/// The version of a PDF document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum PdfVersion {
  /// PDF 1.7.
  #[default]
  Pdf17,
  /// PDF 2.0.
  Pdf20,
}

impl PdfVersion {
  pub(crate) fn write_xmp(&self, xmp: &mut XmpWriter) {
    match self {
      PdfVersion::Pdf17 => xmp.pdf_version("1.7"),
      PdfVersion::Pdf20 => xmp.pdf_version("2.0"),
    };
  }

  /// Get a string representation of the PDF version.
  pub fn as_str(self) -> &'static str {
    match self {
      PdfVersion::Pdf17 => "PDF 1.7",
      PdfVersion::Pdf20 => "PDF 2.0",
    }
  }

  #[cfg(feature = "images")]
  pub(crate) fn supports_icc(&self, metadata: &ICCMetadata) -> bool {
    let max_version = match self {
      PdfVersion::Pdf17 => (4, 2),
      PdfVersion::Pdf20 => (4, 3),
    };

    (metadata.major, metadata.minor) <= max_version
  }

  /// Whether the version itself supports the `/AF` key.
  pub(crate) fn specifies_associated_files(&self) -> bool {
    *self >= PdfVersion::Pdf20
  }

  pub(crate) fn set_version(&self, pdf: &mut Pdf) {
    match self {
      PdfVersion::Pdf17 => pdf.set_version(1, 7),
      PdfVersion::Pdf20 => pdf.set_version(2, 0),
    };
  }

  pub(crate) fn deprecates_proc_sets(&self) -> bool {
    *self >= PdfVersion::Pdf20
  }
}

/// The bundled ICC v4 profile for sRGB.
#[expect(
  clippy::unwrap_used,
  reason = "the bundled profile parses, as a test checks"
)]
pub(crate) static SRGB_ICC: LazyLock<ICCProfile<3>> =
  LazyLock::new(|| ICCProfile::new(include_bytes!("../../../icc/sRGB-v4.icc")).unwrap());
/// The bundled ICC v4 profile for sGray.
#[expect(
  clippy::unwrap_used,
  reason = "the bundled profile parses, as a test checks"
)]
pub(crate) static GREY_ICC: LazyLock<ICCProfile<1>> =
  LazyLock::new(|| ICCProfile::new(include_bytes!("../../../icc/sGrey-v4.icc")).unwrap());

#[cfg(test)]
mod bundled_profile_tests {
  use std::sync::LazyLock;

  use super::{GREY_ICC, SRGB_ICC};

  #[test]
  fn every_bundled_profile_parses() {
    LazyLock::force(&SRGB_ICC);
    LazyLock::force(&GREY_ICC);
  }
}

#[cfg(all(test, feature = "images"))]
mod tests {
  use super::PdfVersion;
  use crate::writer::graphics::icc::{ICCColorSpace, ICCMetadata};

  fn icc_metadata(major: u8, minor: u8) -> ICCMetadata {
    ICCMetadata {
      major,
      minor,
      color_space: ICCColorSpace::Cmyk,
    }
  }

  #[test]
  fn icc_max_version_per_pdf_version() {
    assert!(PdfVersion::Pdf17.supports_icc(&icc_metadata(4, 2)));
    assert!(!PdfVersion::Pdf17.supports_icc(&icc_metadata(4, 3)));
    assert!(PdfVersion::Pdf20.supports_icc(&icc_metadata(4, 3)));
    assert!(!PdfVersion::Pdf20.supports_icc(&icc_metadata(4, 4)));
  }
}

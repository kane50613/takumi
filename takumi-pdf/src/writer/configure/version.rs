use pdf_writer::Pdf;
use xmp_writer::XmpWriter;

#[cfg(feature = "images")]
use crate::writer::graphics::icc::ICCMetadata;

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
  /// The minimum supported PDF version.
  pub const MIN: Self = Self::Pdf17;
  /// The maximum supported PDF version.
  pub const MAX: Self = Self::Pdf20;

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

  /// Whether the version supports the `/AF` key.
  ///
  /// Note that support for the `/AF` key may instead be provided by the
  /// PDF/A-3 standard for 1.x series files.
  pub(crate) fn specifies_associated_files(&self) -> bool {
    *self == PdfVersion::Pdf20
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
    assert!(PdfVersion::Pdf17.supports_icc(&icc_metadata(2, 4)));
    assert!(PdfVersion::Pdf17.supports_icc(&icc_metadata(4, 2)));
    assert!(!PdfVersion::Pdf17.supports_icc(&icc_metadata(4, 3)));
    assert!(PdfVersion::Pdf20.supports_icc(&icc_metadata(4, 3)));
    assert!(!PdfVersion::Pdf20.supports_icc(&icc_metadata(4, 4)));
  }
}

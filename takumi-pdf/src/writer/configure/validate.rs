//! The PDF/A and PDF/UA rules a document is checked against.
//!
//! The writer writes what a standard requires on its own. What depends on the input is
//! checked while the file is written, and each rule found broken comes back from
//! `Document::finish` as a [`ValidationError`].
//!
//! Rules about meaning are not checked, such as a logical reading order in the tag tree or
//! information that only colour conveys, so a file that serializes may still break those.

use pdf_writer::types::OutputIntentSubtype;
use xmp_writer::{XmpWriter, pdfa::PdfAExtSchemasWriter};

use crate::{
  options::XmpSchema,
  writer::{
    configure::PdfVersion,
    interchange::{embed::EmbedError, metadata::write_custom_schemas},
    surface::Location,
    text::{Font, GlyphId},
  },
};

/// A rule of a standard the document breaks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ValidationError {
  /// There was a string that was longer than the maximum allowed length (32767).
  ///
  /// Can for example occur if you set a title or an author that is longer than
  /// the given length.
  TooLongString,
  /// There was a name that was longer than the maximum allowed length (127).
  ///
  /// Can for example occur if the font name is too long.
  TooLongName,
  /// The PDF exceeds the upper limit for indirect objects (8388607).
  ///
  /// Occurs if the PDF is simply too long.
  TooManyIndirectObjects,
  /// The PDF contains a content stream that exceeds maximum allowed q/Q nesting level (28).
  ///
  /// Can only occur if the user stacks many clip paths.
  TooHighQNestingLevel,
  /// The PDF contains PostScript code, which is forbidden by some export formats.
  ///
  /// Occurs if a gradient with spread method `Repeat`/`Reflect` or a sweep gradient was used.
  ContainsPostScript(Option<Location>),
  /// No CMYK ICC profile was provided, even though one is necessary.
  ///
  /// Occurs if the export format requires a device-independent color representation,
  /// and a CMYK image was used in the document.
  MissingCMYKProfile,
  /// The `.notdef` glyph was used, which is forbidden by some export formats.
  ///
  /// Can occur if a glyph could not be found in the font for a corresponding codepoint
  /// in the input text, or if it was explicitly mapped that way.
  ///
  /// The third argument contains the text range of the glyph.
  ContainsNotDefGlyph(Font, Option<Location>, String),
  /// A glyph was mapped to no codepoint at all, which is forbidden by some
  /// standards.
  NoCodepointMapping(Font, GlyphId, Option<Location>),
  /// A glyph was mapped either to the codepoint 0x0, 0xFEFF or 0xFFFE, which
  /// is forbidden by some standards.
  ///
  /// Can occur if those codepoints appeared in the input text, or were
  /// explicitly mapped to that glyph.
  InvalidCodepointMapping(Font, GlyphId, char, Option<Location>),
  /// A glyph was mapped to a codepoint in the Unicode private use area, which is forbidden
  /// by some standards, like for example PDF/A-2a.
  // Note that the standard doesn't explicitly forbid it, but instead requires an ActualText
  // attribute to be present. But we just completely forbid it, for simplicity.
  UnicodePrivateArea(Font, GlyphId, char, Option<Location>),
  /// A font has a license that requires explicit permission of the legal owner for embedding
  /// but the standard requires font programs to be legally embeddable for universal rendering.
  RestrictedLicense(Font),
  /// No document language was set via the metadata, even though it is required
  /// by the standard.
  NoDocumentLanguage,
  /// No title was provided for the document, even though it is required by
  /// the standard.
  NoDocumentTitle,
  /// A figure or formula is missing an alt text.
  MissingAltText(Option<Location>),
  /// A heading is missing a title.
  MissingHeadingTitle,
  /// The document does not contain an outline.
  MissingDocumentOutline,
  /// An annotation is missing an alt text.
  MissingAnnotationAltText(Option<Location>),
  /// The date of the document is missing.
  // We need this because for some standards we need to add the
  // xmp:History attribute.
  MissingDocumentDate,
  /// The PDF contains an image with `interpolate` set to `true`.
  ImageInterpolation(Option<Location>),
  /// The PDF contains an embedded file.
  EmbeddedFile(EmbedError, Option<Location>),
  /// The PDF contains no tagging.
  MissingTagging,
}

/// The standards a document is written to, at most one of each kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Validators {
  a: Option<Archival>,
  ua: Option<Accessibility>,
}

impl Validators {
  /// At most one standard of each kind.
  pub(super) fn new(a: Option<Archival>, ua: Option<Accessibility>) -> Self {
    Self { a, ua }
  }

  /// The standards among these that prohibit `error`, or `None` if none does.
  pub fn prohibits(self, error: &ValidationError) -> Option<Self> {
    let a = self.a.filter(|v| v.prohibits(error));
    let ua = self.ua.filter(|v| v.prohibits(error));

    (a.is_some() || ua.is_some()).then_some(Self { a, ua })
  }

  /// The names of the standards, such as `PDF/A-2b`.
  pub fn names(self) -> impl Iterator<Item = &'static str> {
    [
      self.a.map(Archival::as_str),
      self.ua.map(Accessibility::as_str),
    ]
    .into_iter()
    .flatten()
  }

  /// Returns the PDF/A validator, if set.
  pub fn archival(self) -> Option<Archival> {
    self.a
  }

  /// Returns the PDF/UA accessibility validator, if set.
  pub fn accessibility(self) -> Option<Accessibility> {
    self.ua
  }

  /// Whether Tagged PDF must be enabled.
  pub(crate) fn requires_tagging(self) -> bool {
    self.ua.is_some() || matches!(self.a, Some(Archival::A2_A | Archival::A3_A))
  }

  /// Whether the `/Info` dictionary is left out of the trailer, as PDF/A-4 requires.
  pub(crate) fn prohibits_info_dict(self) -> bool {
    matches!(self.a, Some(Archival::A4 | Archival::A4F))
  }

  /// Whether `EmbeddedFiles` is written even when empty.
  pub(crate) fn requires_embedded_files_when_empty(self) -> bool {
    self.a == Some(Archival::A4F)
  }

  /// Whether the standard itself names the `/AF` key, which PDF 2.0 does anyway.
  pub(crate) fn specifies_associated_files(self) -> bool {
    matches!(
      self.a,
      Some(Archival::A3_A | Archival::A3_B | Archival::A3_U)
    )
  }

  pub(crate) fn output_intent(self) -> Option<OutputIntentSubtype<'static>> {
    self.a.map(|_| OutputIntentSubtype::PDFA)
  }

  pub(crate) fn write_xmp<'n>(self, xmp: &mut XmpWriter<'n>, custom_schemas: &'n [XmpSchema]) {
    // PDF/A-4 dropped the inline "pdfaSchema" description of extension schemata.
    let describes_schemas = !matches!(self.a, None | Some(Archival::A4 | Archival::A4F));

    // A packet carries at most one schema bag, so the caller's descriptions go
    // in the same one the validators write.
    if describes_schemas || !custom_schemas.is_empty() {
      let mut extension_schemas = xmp.extension_schemas();

      if describes_schemas {
        extension_schemas
          .xmp_media_management()
          .properties()
          .describe_instance_id();
        extension_schemas.pdf().properties().describe_all();
      }

      if let Some(ua) = self.ua {
        ua.write_xmp_extension_schema_description(&mut extension_schemas);
      }

      write_custom_schemas(&mut extension_schemas, custom_schemas);
    }

    if let Some(a) = self.a {
      a.write_xmp(xmp);
    }

    if let Some(ua) = self.ua {
      ua.write_xmp(xmp);
    }
  }
}

/// A PDF/A conformance level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(non_camel_case_types)]
pub enum Archival {
  /// PDF/A-2a.
  A2_A,
  /// PDF/A-2b.
  A2_B,
  /// PDF/A-2u.
  A2_U,
  /// PDF/A-3a.
  A3_A,
  /// PDF/A-3b.
  A3_B,
  /// PDF/A-3u.
  A3_U,
  /// PDF/A-4.
  A4,
  /// PDF/A-4f.
  A4F,
}

impl Archival {
  fn prohibits(self, error: &ValidationError) -> bool {
    let four = matches!(self, Self::A4 | Self::A4F);
    let three = matches!(self, Self::A3_A | Self::A3_B | Self::A3_U);
    // The accessible levels, "a".
    let accessible = matches!(self, Self::A2_A | Self::A3_A);

    match error {
      ValidationError::MissingCMYKProfile
      | ValidationError::ContainsNotDefGlyph(..)
      | ValidationError::RestrictedLicense(_)
      | ValidationError::MissingDocumentDate
      | ValidationError::ImageInterpolation(_) => true,
      ValidationError::NoDocumentTitle
      | ValidationError::MissingHeadingTitle
      | ValidationError::MissingDocumentOutline => false,
      ValidationError::TooLongString
      | ValidationError::TooLongName
      | ValidationError::TooManyIndirectObjects
      | ValidationError::TooHighQNestingLevel
      | ValidationError::ContainsPostScript(_) => !four,
      ValidationError::NoDocumentLanguage
      | ValidationError::MissingAltText(_)
      | ValidationError::MissingAnnotationAltText(_)
      | ValidationError::MissingTagging => accessible,
      ValidationError::UnicodePrivateArea(..) => accessible || four,
      ValidationError::NoCodepointMapping(..) | ValidationError::InvalidCodepointMapping(..) => {
        !matches!(self, Self::A2_B | Self::A3_B)
      }
      ValidationError::EmbeddedFile(EmbedError::Existence, _) => !three && self != Self::A4F,
      ValidationError::EmbeddedFile(EmbedError::MissingDate | EmbedError::MissingMimeType, _) => {
        three
      }
      ValidationError::EmbeddedFile(EmbedError::MissingDescription, _) => three || self == Self::A4,
    }
  }

  /// The PDF version the standard is written against.
  pub(super) fn version(self) -> PdfVersion {
    match self {
      Self::A4 | Self::A4F => PdfVersion::Pdf20,
      _ => PdfVersion::Pdf17,
    }
  }

  fn write_xmp(self, xmp: &mut XmpWriter) {
    let (part, conformance) = match self {
      Self::A2_A => (2, Some("A")),
      Self::A2_B => (2, Some("B")),
      Self::A2_U => (2, Some("U")),
      Self::A3_A => (3, Some("A")),
      Self::A3_B => (3, Some("B")),
      Self::A3_U => (3, Some("U")),
      Self::A4 => (4, None),
      Self::A4F => (4, Some("F")),
    };

    xmp.pdfa_part(part);

    if part == 4 {
      xmp.pdfa_rev(2020);
    }

    if let Some(conformance) = conformance {
      xmp.pdfa_conformance(conformance);
    }
  }

  /// Returns a human-readable string representation of the conformance level.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::A2_A => "PDF/A-2a",
      Self::A2_B => "PDF/A-2b",
      Self::A2_U => "PDF/A-2u",
      Self::A3_A => "PDF/A-3a",
      Self::A3_B => "PDF/A-3b",
      Self::A3_U => "PDF/A-3u",
      Self::A4 => "PDF/A-4",
      Self::A4F => "PDF/A-4f",
    }
  }
}

/// A PDF/UA standard.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Accessibility {
  /// PDF/UA-1, against PDF 1.7.
  UA1,
  /// PDF/UA-2, against PDF 2.0, where every structure element carries a namespace.
  UA2,
}

impl Accessibility {
  fn prohibits(self, error: &ValidationError) -> bool {
    match error {
      // ISO 14289-2, 8.4.4 requires the catalog to declare the default
      // natural language. PDF/UA-1 only recommends it.
      ValidationError::NoDocumentLanguage => self == Self::UA2,
      ValidationError::ContainsNotDefGlyph(..)
      | ValidationError::NoCodepointMapping(..)
      | ValidationError::InvalidCodepointMapping(..)
      | ValidationError::RestrictedLicense(_)
      | ValidationError::NoDocumentTitle
      | ValidationError::MissingAltText(_)
      | ValidationError::MissingHeadingTitle
      | ValidationError::MissingDocumentOutline
      | ValidationError::MissingAnnotationAltText(_)
      | ValidationError::EmbeddedFile(EmbedError::MissingDescription, _)
      | ValidationError::MissingTagging => true,
      ValidationError::TooLongString
      | ValidationError::TooLongName
      | ValidationError::TooManyIndirectObjects
      | ValidationError::TooHighQNestingLevel
      | ValidationError::ContainsPostScript(_)
      | ValidationError::MissingCMYKProfile
      | ValidationError::UnicodePrivateArea(..)
      | ValidationError::ImageInterpolation(_)
      | ValidationError::EmbeddedFile(
        EmbedError::Existence | EmbedError::MissingDate | EmbedError::MissingMimeType,
        _,
      )
      | ValidationError::MissingDocumentDate => false,
    }
  }

  /// The PDF version the standard is written against.
  pub(super) fn version(self) -> PdfVersion {
    match self {
      Self::UA1 => PdfVersion::Pdf17,
      Self::UA2 => PdfVersion::Pdf20,
    }
  }

  fn write_xmp(self, xmp: &mut XmpWriter) {
    match self {
      Self::UA1 => {
        xmp.pdfua_part(1);
      }
      Self::UA2 => {
        xmp.pdfua_part(2);
        xmp.pdfua_rev(2024);
      }
    }
  }

  fn write_xmp_extension_schema_description(
    self,
    extension_schemas: &mut PdfAExtSchemasWriter<'_, '_>,
  ) {
    // Needs to be updated if [`Self::write_xmp`] gains more properties.
    let mut schema = extension_schemas.pdfua_id();
    let mut properties = schema.properties();

    properties.describe_part();
    if self == Self::UA2 {
      properties.describe_rev();
    }
  }

  /// Returns a human-readable string representation of the accessibility level.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::UA1 => "PDF/UA-1",
      Self::UA2 => "PDF/UA-2",
    }
  }
}

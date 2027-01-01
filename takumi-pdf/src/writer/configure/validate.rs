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
  ContainsPostScript,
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
  /// The argument is the text of the glyph.
  ContainsNotDefGlyph(String),
  /// A glyph was mapped to no codepoint at all, which is forbidden by some
  /// standards.
  NoCodepointMapping,
  /// A glyph was mapped either to the codepoint 0x0, 0xFEFF or 0xFFFE, which
  /// is forbidden by some standards.
  ///
  /// Can occur if those codepoints appeared in the input text, or were
  /// explicitly mapped to that glyph.
  InvalidCodepointMapping(char),
  /// A glyph was mapped to a codepoint in the Unicode private use area, which is forbidden
  /// by some standards, like for example PDF/A-2a.
  // Note that the standard doesn't explicitly forbid it, but instead requires an ActualText
  // attribute to be present. But we just completely forbid it, for simplicity.
  UnicodePrivateArea(char),
  /// A font has a license that requires explicit permission of the legal owner for embedding
  /// but the standard requires font programs to be legally embeddable for universal rendering.
  RestrictedLicense,
  /// No document language was set via the metadata, even though it is required
  /// by the standard.
  NoDocumentLanguage,
  /// No title was provided for the document, even though it is required by
  /// the standard.
  NoDocumentTitle,
  /// A figure or formula is missing an alt text.
  MissingAltText,
  /// A heading is missing a title.
  MissingHeadingTitle,
  /// The document does not contain an outline.
  MissingDocumentOutline,
  /// An annotation is missing an alt text.
  MissingAnnotationAltText,
  /// The date of the document is missing.
  // We need this because for some standards we need to add the
  // xmp:History attribute.
  MissingDocumentDate,
  /// The PDF contains an embedded file.
  EmbeddedFile(EmbedError),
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

// One bit per standard: Archival variants at 0..8, Accessibility at 8..10.
const A_ALL: u16 = 0x0FF;
const A_23: u16 = 0x03F;
const A_3: u16 = 0x038;
const A_4: u16 = 1 << Archival::A4 as u16;
const A_4F: u16 = 1 << Archival::A4F as u16;
const A_ACCESS: u16 = (1 << Archival::A2_A as u16) | (1 << Archival::A3_A as u16);
const A_B: u16 = (1 << Archival::A2_B as u16) | (1 << Archival::A3_B as u16);
const UA_ALL: u16 = 0x300;
const UA_2: u16 = 1 << (8 + Accessibility::UA2 as u16);

impl ValidationError {
  /// Bitmask of the standards that prohibit this error.
  fn prohibited_by(&self) -> u16 {
    match self {
      Self::ContainsNotDefGlyph(..) | Self::RestrictedLicense => A_ALL | UA_ALL,
      Self::MissingCMYKProfile | Self::MissingDocumentDate => A_ALL,
      Self::NoDocumentTitle | Self::MissingHeadingTitle | Self::MissingDocumentOutline => UA_ALL,
      Self::TooLongString
      | Self::TooLongName
      | Self::TooManyIndirectObjects
      | Self::TooHighQNestingLevel
      | Self::ContainsPostScript => A_23,
      // ISO 14289-2, 8.4.4 requires the catalog to declare the default natural language.
      // PDF/UA-1 only recommends it.
      Self::NoDocumentLanguage => A_ACCESS | UA_2,
      Self::MissingAltText | Self::MissingAnnotationAltText | Self::MissingTagging => {
        A_ACCESS | UA_ALL
      }
      Self::UnicodePrivateArea(..) => A_ACCESS | A_4 | A_4F,
      Self::NoCodepointMapping | Self::InvalidCodepointMapping(..) => (A_ALL & !A_B) | UA_ALL,
      Self::EmbeddedFile(EmbedError::Existence) => A_ALL & !A_3 & !A_4F,
      Self::EmbeddedFile(EmbedError::MissingDate | EmbedError::MissingMimeType) => A_3,
      Self::EmbeddedFile(EmbedError::MissingDescription) => A_3 | A_4 | UA_ALL,
    }
  }
}

const ARCHIVAL_INFO: [(i32, Option<&str>, &str); 8] = [
  (2, Some("A"), "PDF/A-2a"),
  (2, Some("B"), "PDF/A-2b"),
  (2, Some("U"), "PDF/A-2u"),
  (3, Some("A"), "PDF/A-3a"),
  (3, Some("B"), "PDF/A-3b"),
  (3, Some("U"), "PDF/A-3u"),
  (4, None, "PDF/A-4"),
  (4, Some("F"), "PDF/A-4f"),
];

impl Archival {
  fn prohibits(self, error: &ValidationError) -> bool {
    error.prohibited_by() & (1 << self as u16) != 0
  }

  /// The PDF version the standard is written against.
  pub(super) fn version(self) -> PdfVersion {
    if ARCHIVAL_INFO[self as usize].0 == 4 {
      PdfVersion::Pdf20
    } else {
      PdfVersion::Pdf17
    }
  }

  fn write_xmp(self, xmp: &mut XmpWriter) {
    let (part, conformance, _) = ARCHIVAL_INFO[self as usize];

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
    ARCHIVAL_INFO[self as usize].2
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
    error.prohibited_by() & (1 << (8 + self as u16)) != 0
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

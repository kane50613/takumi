//! Error handling.
//!
//! There are a lot of things that can go wrong when writing a PDF, like for example when
//! invalid fonts are provided. This module provides the basic error types the writer uses.

use std::{
  borrow::Cow,
  error::Error,
  fmt::{self, Display, Formatter},
};

#[cfg(feature = "images")]
use crate::writer::graphics::image::Image;
use crate::writer::{
  configure::{ValidationError, Validators, validate::Validator},
  interchange::embed::EmbedError,
  surface::Location,
  tagging::TagId,
  text::Font,
};

/// A wrapper type for writer errors.
pub type WriterResult<T> = Result<T, WriterError>;

/// An error in the writer.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum WriterError {
  /// An error while attempting to embed a font.
  Font(Font, String),
  /// A list of validation errors. Can only occur if you set the `validator` in
  /// the [`SerializeSettings`] to something else than the dummy validator.
  ///
  /// [`SerializeSettings`]: crate::writer::SerializeSettings
  Validation(Vec<(ValidationError, Validators)>),
  /// A hard limit of the selected PDF version was exceeded.
  Limit(LimitError),
  /// A duplicate [`Tag::id`] was provided.
  ///
  /// [`Tag::id`]: crate::writer::interchange::tagging::Tag::id
  DuplicateTagId(TagId, Option<Location>),
  /// The tag tree references content that does not exist, references it
  /// twice, or omits recorded content.
  ///
  /// [`TagTree`]: crate::writer::interchange::tagging::TagTree
  TagTree(String),
  /// An image couldn't be processed properly.
  ///
  /// The third argument contains the error message.
  #[cfg(feature = "images")]
  Image(Image, Option<Location>, String),
  /// A sixteen bit image was used, even though it isn't
  /// supported by the used PDF version (only available in PDF 1.5+).
  #[cfg(feature = "images")]
  SixteenBitImage(Image, Option<Location>),
}

impl Display for WriterError {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    match self {
      WriterError::Font(_, message) => write!(f, "failed to embed font: {message}"),
      WriterError::Validation(errors) => write_broken_rules(f, errors),
      WriterError::Limit(error) => write!(f, "PDF version limit exceeded: {error}"),
      WriterError::DuplicateTagId(id, location) => {
        write!(
          f,
          "duplicate tag id {}",
          String::from_utf8_lossy(id.as_bytes())
        )?;
        write_location(f, *location)
      }
      WriterError::TagTree(message) => write!(f, "invalid tag tree: {message}"),
      #[cfg(feature = "images")]
      WriterError::Image(_, location, message) => {
        write!(f, "failed to process image")?;
        write_location(f, *location)?;
        write!(f, ": {message}")
      }
      #[cfg(feature = "images")]
      WriterError::SixteenBitImage(_, location) => {
        write!(
          f,
          "sixteen bit images require PDF 1.5 or newer, but the selected PDF version does not support them"
        )?;
        write_location(f, *location)
      }
    }
  }
}

impl Error for WriterError {
  fn source(&self) -> Option<&(dyn Error + 'static)> {
    match self {
      WriterError::Limit(error) => Some(error),
      _ => None,
    }
  }
}

/// A limit imposed by the selected PDF version.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum LimitError {
  /// A float exceeded the maximum allowed size for the PDF version.
  TooLargeFloat,
  /// An array exceeded the maximum allowed length for the PDF version.
  TooLongArray,
  /// A dictionary exceeded the maximum allowed number of entries for the PDF version.
  TooLongDictionary,
}

impl Display for LimitError {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    match self {
      LimitError::TooLargeFloat => write!(f, "a float exceeded the maximum allowed size"),
      LimitError::TooLongArray => write!(f, "an array exceeded the maximum allowed length"),
      LimitError::TooLongDictionary => {
        write!(
          f,
          "a dictionary exceeded the maximum allowed number of entries"
        )
      }
    }
  }
}

impl Error for LimitError {}

/// One line for each rule broken: the standards that have it, what is wrong, and what to change.
fn write_broken_rules(
  f: &mut Formatter<'_>,
  errors: &[(ValidationError, Validators)],
) -> fmt::Result {
  let mut lines: Vec<String> = Vec::new();

  for (error, validators) in errors {
    let standards: Vec<&str> = validators.into_iter().map(Validator::as_str).collect();
    let line = format!("{}: {}", standards.join(" and "), broken_rule(error));

    if !lines.contains(&line) {
      lines.push(line);
    }
  }

  f.write_str("the document does not conform.")?;
  for line in lines {
    write!(f, "\n- {line}")?;
  }
  Ok(())
}

/// What `error` found, then what to change, in the names the options and HTML use.
fn broken_rule(error: &ValidationError) -> Cow<'static, str> {
  match error {
    ValidationError::NoDocumentTitle => "the document has no title. Set `metadata.title`, or `<title>` or `--title` with the CLI.".into(),
    ValidationError::NoDocumentLanguage => "the document has no language. Set the `lang` option, or `<html lang>` with the CLI.".into(),
    ValidationError::MissingDocumentDate => "the document has no creation date. Set `metadata.creationDate`, or `--creation-date` with the CLI.".into(),
    ValidationError::MissingAltText(_) => "an image has no alternative text. Add `alt` to every `<img>`, or `alt=\"\"` to a decorative one.".into(),
    ValidationError::MissingAnnotationAltText(_) => "a link has no text that describes it. Give every `<a href>` a target.".into(),
    ValidationError::MissingHeadingTitle => "a heading is empty. Give every `<h1>` to `<h6>` text.".into(),
    ValidationError::MissingDocumentOutline => "the document has no heading to bookmark. Add an `<h1>` to `<h6>`.".into(),
    ValidationError::MissingTagging => "the document has no tags. Keep `tagged` on, without `--no-tagged` with the CLI.".into(),
    ValidationError::EmbeddedFile(EmbedError::Existence, _) => "attachments are not allowed. Use PDF/A-3b, 3u, 3a or 4f, or attach nothing.".into(),
    ValidationError::EmbeddedFile(EmbedError::MissingMimeType, _) => "an attachment has no MIME type. Set its `mimeType`.".into(),
    ValidationError::EmbeddedFile(EmbedError::MissingDescription, _) => "an attachment has no description. Set its `description`.".into(),
    ValidationError::EmbeddedFile(EmbedError::MissingDate, _) => "an attachment has no date. Set its `modificationDate`, or the document's `metadata.creationDate` (`--creation-date` with the CLI).".into(),
    ValidationError::ContainsNotDefGlyph(_, _, text) => format!("no font draws `{text}`. Register a font that does.").into(),
    ValidationError::NoCodepointMapping(..) => "a glyph stands for no character, so its text cannot be extracted. Use another font for that text.".into(),
    ValidationError::InvalidCodepointMapping(_, _, character, _) => format!("the text holds U+{:04X}, which is not allowed. Remove it.", u32::from(*character)).into(),
    ValidationError::UnicodePrivateArea(_, _, character, _) => format!("the text holds the private use character U+{:04X}, such as an icon font draws. Draw it as an image with `alt`.", u32::from(*character)).into(),
    ValidationError::RestrictedLicense(_) => "a font's license forbids embedding it. Use another font.".into(),
    ValidationError::Transparency(_) => "the document uses transparency. Remove `opacity`, alpha colors and images with alpha.".into(),
    ValidationError::ImageInterpolation(_) => "an image asks for smoothing. Set `image-rendering: pixelated` on it.".into(),
    ValidationError::MissingCMYKProfile => "an image is CMYK with no color profile. Convert it to RGB.".into(),
    ValidationError::ContainsPostScript(_) => "a gradient needs PostScript. Replace repeating and conic gradients.".into(),
    ValidationError::EmbeddedPDF(_) => "another PDF is embedded as a page. Draw it as an image.".into(),
    ValidationError::RequiresNewerPdfVersion(..) => "the document needs a newer PDF version. Use a standard based on PDF 1.7 or 2.0.".into(),
    ValidationError::TooLongString => "a string is longer than 32767 bytes. Shorten the title, authors, link or `alt` text.".into(),
    ValidationError::TooLongName => "a name is longer than 127 bytes. Shorten the font family name.".into(),
    ValidationError::TooLongArray | ValidationError::TooLongDictionary | ValidationError::TooLargeFloat => "a value is past the limit of this PDF version. Simplify or shorten the page.".into(),
    ValidationError::TooManyIndirectObjects => "the document holds too many objects. Split it.".into(),
    ValidationError::TooHighQNestingLevel => "clips and transforms nest more than 28 deep. Flatten the elements that clip or transform.".into(),
  }
}

fn write_location(f: &mut Formatter<'_>, location: Option<Location>) -> fmt::Result {
  if let Some(location) = location {
    write!(f, " at location {location}")
  } else {
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use std::error::Error as _;

  use super::{LimitError, WriterError};

  #[test]
  fn writer_error_implements_error() {
    let error = WriterError::Limit(LimitError::TooLongArray);

    assert_eq!(
      error.to_string(),
      "PDF version limit exceeded: an array exceeded the maximum allowed length"
    );
    assert!(error.source().is_some());
  }
}

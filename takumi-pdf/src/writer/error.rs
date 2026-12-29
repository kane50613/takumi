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
  configure::{ValidationError, Validators},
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
}

impl Display for WriterError {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    match self {
      WriterError::Font(_, message) => write!(f, "failed to embed font: {message}"),
      WriterError::Validation(errors) => write_broken_rules(f, errors),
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
    }
  }
}

impl Error for WriterError {}

/// One line for each rule broken: the standards that have it, what is wrong, and what to change.
fn write_broken_rules(
  f: &mut Formatter<'_>,
  errors: &[(ValidationError, Validators)],
) -> fmt::Result {
  let mut lines: Vec<String> = Vec::new();

  for (error, validators) in errors {
    let standards: Vec<&str> = validators.names().collect();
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
    ValidationError::ImageInterpolation(_) => "an image asks for smoothing. Set `image-rendering: pixelated` on it.".into(),
    ValidationError::MissingCMYKProfile => "an image is CMYK with no color profile. Convert it to RGB.".into(),
    ValidationError::ContainsPostScript(_) => "a gradient needs PostScript. Replace repeating and conic gradients.".into(),
    ValidationError::TooLongString => "a string is longer than 32767 bytes. Shorten the title, authors, link or `alt` text.".into(),
    ValidationError::TooLongName => "a name is longer than 127 bytes. Shorten the font family name.".into(),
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

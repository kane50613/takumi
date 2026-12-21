//! Error handling.
//!
//! There are a lot of things that can go wrong when writing a PDF, like for example when
//! invalid fonts are provided. This module provides the basic error types the writer uses.

use std::{
  error::Error,
  fmt::{self, Display, Formatter},
};

#[cfg(feature = "images")]
use crate::writer::graphics::image::Image;
use crate::writer::{
  configure::{ValidationError, Validators},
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
      WriterError::Validation(errors) => {
        let count = errors.len();
        write!(
          f,
          "validation failed with {count} {}",
          if count == 1 { "error" } else { "errors" }
        )
      }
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

fn write_location(f: &mut Formatter<'_>, location: Option<Location>) -> fmt::Result {
  if let Some(location) = location {
    write!(f, " at location {location}")
  } else {
    Ok(())
  }
}

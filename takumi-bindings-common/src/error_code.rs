//! The code a binding gives every error it throws, so a caller can branch on what went wrong.

#[cfg(feature = "wasm")]
use std::fmt::Display;

use takumi_core::{
  Error,
  resources::{deflate::DeflateError, font::FontError},
  style::CssSourceError,
};

use crate::job::JobError;

/// What went wrong, as `TakumiError.code` names it in JavaScript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
  /// A node tree, markup, style sheet, or option that cannot be read, or a value out of range.
  InvalidInput,
  /// A font that failed to load or decode where the call needed it.
  Font,
  /// An image that failed the render instead of being left out.
  Image,
  /// The output that could not be encoded.
  Encode,
  /// Anything takumi does not expect to fail.
  Internal,
}

impl ErrorCode {
  /// The code's name, as JavaScript sees it.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::InvalidInput => "invalid-input",
      Self::Font => "font",
      Self::Image => "image",
      Self::Encode => "encode",
      Self::Internal => "internal",
    }
  }
}

/// An error that knows its [`ErrorCode`].
pub trait Coded {
  /// The code a binding throws this error with.
  fn code(&self) -> ErrorCode;
}

impl Coded for Error {
  fn code(&self) -> ErrorCode {
    match self {
      Self::InvalidViewport
      | Self::InvalidPageSize
      | Self::InvalidRgbaBufferLength { .. }
      | Self::InvalidAlphaBufferLength { .. }
      | Self::EmptyAnimationFrames
      | Self::AnimationFrameRateTooHigh { .. }
      | Self::GifFrameDimensionsTooLarge { .. }
      | Self::Parse(_)
      | Self::TooManyPages(_)
      | Self::InvalidLanguageTag(_) => ErrorCode::InvalidInput,
      Self::FontError(_) => ErrorCode::Font,
      Self::ImageResolveError(_) => ErrorCode::Image,
      Self::IoError(_) | Self::Encode(_) | Self::WebPError(_) => ErrorCode::Encode,
      Self::MixedAnimationFrameDimensions
      | Self::Layout(_)
      | Self::InvalidLayoutNode(_)
      | Self::PageReleased(_) => ErrorCode::Internal,
      // A variant added later counts as unexpected until it gets its own code.
      _ => ErrorCode::Internal,
    }
  }
}

impl Coded for JobError {
  fn code(&self) -> ErrorCode {
    ErrorCode::Font
  }
}

impl Coded for FontError {
  fn code(&self) -> ErrorCode {
    ErrorCode::Font
  }
}

impl Coded for DeflateError {
  fn code(&self) -> ErrorCode {
    ErrorCode::Encode
  }
}

impl Coded for CssSourceError {
  fn code(&self) -> ErrorCode {
    ErrorCode::InvalidInput
  }
}

#[cfg(feature = "pdf")]
impl Coded for takumi_pdf::PdfError {
  fn code(&self) -> ErrorCode {
    use takumi_pdf::PdfError;

    match self {
      PdfError::Render(error) => error.code(),
      PdfError::Font(_) | PdfError::UncoveredCharacters(_) => ErrorCode::Font,
      PdfError::UndrawableImage(_) => ErrorCode::Image,
      PdfError::Writer(_) | PdfError::Deflate(_) => ErrorCode::Encode,
      PdfError::InvalidPageSize
      | PdfError::MissingViewport
      | PdfError::InvalidStandard
      | PdfError::InvalidMimeType(_)
      | PdfError::DuplicateAttachment(_)
      | PdfError::InvalidXmpSchema(_)
      | PdfError::TooManyPages(_)
      | PdfError::UnsupportedFilter(_)
      | PdfError::PlaceholderForbidden { .. }
      | PdfError::InvalidPageRange(_)
      | PdfError::PageRangesOutOfBounds(_) => ErrorCode::InvalidInput,
    }
  }
}

#[cfg(feature = "wasm")]
impl Coded for serde_wasm_bindgen::Error {
  fn code(&self) -> ErrorCode {
    ErrorCode::InvalidInput
  }
}

#[cfg(feature = "html")]
impl Coded for takumi_core::html::HtmlError {
  fn code(&self) -> ErrorCode {
    ErrorCode::InvalidInput
  }
}

#[cfg(feature = "json")]
impl Coded for serde_json::Error {
  fn code(&self) -> ErrorCode {
    ErrorCode::InvalidInput
  }
}

/// `error` as a JavaScript `Error` whose `code` is the error's [`ErrorCode`].
#[cfg(feature = "wasm")]
pub fn js_error<E: Display + Coded>(error: E) -> js_sys::Error {
  coded_js_error(error.code(), error)
}

/// A JavaScript `Error` with `message`, whose `code` is `code`.
#[cfg(feature = "wasm")]
pub fn coded_js_error(code: ErrorCode, message: impl Display) -> js_sys::Error {
  let error = js_sys::Error::new(&message.to_string());

  // Setting a property on a fresh `Error` cannot fail.
  let _ = js_sys::Reflect::set(&error, &"code".into(), &code.as_str().into());

  error
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn core_errors_map_to_the_codes_bindings_throw() {
    assert_eq!(Error::InvalidViewport.code(), ErrorCode::InvalidInput);
    assert_eq!(Error::EmptyAnimationFrames.code(), ErrorCode::InvalidInput);
    assert_eq!(Error::Layout("broken".into()).code(), ErrorCode::Internal);
    assert_eq!(ErrorCode::InvalidInput.as_str(), "invalid-input");
  }
}

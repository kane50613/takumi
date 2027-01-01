//! A font file before registration. Only decoded bytes carry a glyph cache identity.

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]

use crate::{bytes::Bytes, content_key::ContentKey};
use std::{
  borrow::Cow,
  fmt::{self, Debug, Formatter},
  sync::Arc,
};

#[cfg(feature = "woff")]
use super::woff;
#[cfg(feature = "woff2")]
use super::woff2::Woff2;
use super::{FontError, SharedBytes};

enum Source<'a> {
  Inline(Cow<'a, [u8]>),
  Shared(SharedBytes, Option<ContentKey>),
  Static(&'static [u8]),
}

/// The file bytes of a font or collection.
pub struct FontSource<'a>(Source<'a>);

impl Debug for FontSource<'_> {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.debug_tuple("FontSource")
      .field(&self.as_ref().len())
      .finish()
  }
}

impl<'a, T: Into<Cow<'a, [u8]>>> From<T> for FontSource<'a> {
  fn from(bytes: T) -> Self {
    Self(Source::Inline(bytes.into()))
  }
}

impl AsRef<[u8]> for FontSource<'_> {
  fn as_ref(&self) -> &[u8] {
    match &self.0 {
      Source::Inline(bytes) => bytes,
      Source::Shared(bytes, _) => (**bytes).as_ref(),
      Source::Static(bytes) => bytes,
    }
  }
}

impl FontSource<'_> {
  /// Shares the file with its caller.
  pub fn from_shared(bytes: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Self {
    Self(Source::Shared(bytes, None))
  }

  /// Uses the address and length of a process-lifetime file as its identity.
  pub fn from_static(bytes: &'static [u8]) -> Self {
    Self(Source::Static(bytes))
  }

  /// Decompresses once and returns the decoded length.
  pub fn into_decoded(self) -> Result<(FontSource<'static>, usize), FontError> {
    let (data, id) = self.into_sfnt_with_id()?;
    let len = (*data).as_ref().len();
    Ok((Self::decoded(data, id), len))
  }

  /// An id of a decoded source's bytes in this process.
  pub fn id(&self) -> Option<u64> {
    self.key().map(ContentKey::to_u64)
  }

  /// The key caches find a decoded source by.
  #[doc(hidden)]
  pub fn key(&self) -> Option<ContentKey> {
    match &self.0 {
      Source::Shared(_, id) => *id,
      _ => None,
    }
  }

  pub(super) fn decoded(data: SharedBytes, id: ContentKey) -> FontSource<'static> {
    FontSource(Source::Shared(data, Some(id)))
  }

  pub(super) fn into_owned(self) -> FontSource<'static> {
    FontSource(match self.0 {
      Source::Inline(bytes) => Source::Inline(Cow::Owned(bytes.into_owned())),
      Source::Shared(bytes, id) => Source::Shared(bytes, id),
      Source::Static(bytes) => Source::Static(bytes),
    })
  }

  /// Shared by the bindings that identify a font file by content.
  #[doc(hidden)]
  #[inline(never)]
  pub fn hash(bytes: &[u8]) -> ContentKey {
    ContentKey::of(bytes)
  }

  pub(crate) fn into_sfnt_with_id(self) -> Result<(SharedBytes, ContentKey), FontError> {
    let id = match self.0 {
      Source::Shared(data, Some(id)) => return Ok((data, id)),
      // A static slice is told apart by where it lies.
      Source::Static(bytes) => Some(ContentKey::of_value(&(bytes.as_ptr().addr(), bytes.len()))),
      _ => None,
    };
    let bytes = self.as_ref();
    let data: SharedBytes = match Bytes::new(bytes).array::<4>().as_ref() {
      Ok(b"OTTO" | b"ttcf" | [0, 1, 0, 0]) => match self.0 {
        Source::Shared(data, _) => data,
        Source::Static(data) => Arc::new(data),
        Source::Inline(data) => Arc::new(data.into_owned()),
      },
      #[cfg(feature = "woff")]
      Ok(b"wOFF") => decode_woff(bytes)?,
      #[cfg(not(feature = "woff"))]
      Ok(b"wOFF") => return Err(FontError::FormatLeftOut("WOFF")),
      #[cfg(feature = "woff2")]
      Ok(b"wOF2") => decode_woff2(bytes)?,
      #[cfg(not(feature = "woff2"))]
      Ok(b"wOF2") => return Err(FontError::FormatLeftOut("WOFF2")),
      _ => return Err(FontError::UnsupportedFormat),
    };
    let id = id.unwrap_or_else(|| Self::hash((*data).as_ref()));
    Ok((data, id))
  }
}

#[cfg(feature = "woff")]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn decode_woff(bytes: &[u8]) -> Result<SharedBytes, FontError> {
  Ok(Arc::new(
    woff::decode(bytes).map_err(|e| FontError::Woff(Box::new(e)))?,
  ))
}

#[cfg(feature = "woff2")]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn decode_woff2(bytes: &[u8]) -> Result<SharedBytes, FontError> {
  Ok(Arc::new(
    Woff2::parse(bytes)
      .and_then(Woff2::into_sfnt)
      .map_err(|e| FontError::Woff(Box::new(e)))?,
  ))
}

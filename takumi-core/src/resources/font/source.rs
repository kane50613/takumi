//! A font file before registration. Only decoded bytes carry a glyph cache identity.

use std::{
  borrow::Cow,
  fmt::{self, Debug, Formatter},
  sync::Arc,
};

use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

#[cfg(feature = "woff")]
use super::woff;
#[cfg(feature = "woff2")]
use super::woff2::Woff2;
use super::{FontError, SharedBytes};

enum Source<'a> {
  Inline(Cow<'a, [u8]>),
  Shared(SharedBytes, Option<u64>),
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

  /// The glyph cache identity of a decoded source.
  pub fn id(&self) -> Option<u64> {
    match &self.0 {
      Source::Shared(_, id) => *id,
      _ => None,
    }
  }

  pub(super) fn decoded(data: SharedBytes, id: u64) -> FontSource<'static> {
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
  pub fn hash(bytes: &[u8]) -> u64 {
    xxh3_64(bytes)
  }

  pub(crate) fn into_sfnt_with_id(self) -> Result<(SharedBytes, u64), FontError> {
    let id = match self.0 {
      Source::Shared(data, Some(id)) => return Ok((data, id)),
      Source::Static(bytes) => {
        let mut hash = Xxh3Default::new();
        hash.update(&bytes.as_ptr().addr().to_le_bytes());
        hash.update(&bytes.len().to_le_bytes());
        Some(hash.digest())
      }
      _ => None,
    };
    let bytes = self.as_ref();
    let data: SharedBytes = match bytes.first_chunk::<4>() {
      Some(b"OTTO" | b"ttcf" | [0, 1, 0, 0]) => match self.0 {
        Source::Shared(data, _) => data,
        Source::Static(data) => Arc::new(data),
        Source::Inline(data) => Arc::new(data.into_owned()),
      },
      #[cfg(feature = "woff")]
      Some(b"wOFF") => Arc::new(woff::decode(bytes).map_err(|e| FontError::Woff(Box::new(e)))?),
      #[cfg(not(feature = "woff"))]
      Some(b"wOFF") => return Err(FontError::FormatLeftOut("WOFF")),
      #[cfg(feature = "woff2")]
      Some(b"wOF2") => Arc::new(
        Woff2::parse(bytes)
          .and_then(Woff2::into_sfnt)
          .map_err(|e| FontError::Woff(Box::new(e)))?,
      ),
      #[cfg(not(feature = "woff2"))]
      Some(b"wOF2") => return Err(FontError::FormatLeftOut("WOFF2")),
      _ => return Err(FontError::UnsupportedFormat),
    };
    let id = id.unwrap_or_else(|| Self::hash((*data).as_ref()));
    Ok((data, id))
  }
}

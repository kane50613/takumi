// Vendored from krilla 0.8.2 (https://github.com/LaurenzV/krilla, MIT OR
// Apache-2.0), stripped of the `pdf`, `simple-text`, `comemo` and `rayon`
// features and of everything takumi-pdf does not call.

//! The PDF writer under takumi-pdf: documents, pages, a drawing surface, fonts, images, and
//! the tag tree, serialized through pdf-writer. Only what takumi draws is kept.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

mod graphics;
mod interactive;
mod interchange;
mod object_stream;
mod output;
mod resource;
mod serialize;
mod util;
mod xref;

pub(crate) mod content;

pub(crate) mod configure;
pub(crate) mod error;
pub(crate) mod geom;
pub(crate) mod num;
pub(crate) mod page;
pub(crate) mod stream;
pub(crate) use content as surface;
pub(crate) mod text;

pub(crate) use graphics::*;
pub(crate) use interactive::*;
pub(crate) use interchange::*;
pub(crate) use serialize::{SerializeContext as Document, SerializeSettings};

use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  sync::Arc,
};

#[cfg(feature = "images")]
use takumi_core::resources::image::EncodedBitmap;

/// Shared immutable bytes held by a PDF font or embedded image.
#[derive(Clone)]
pub struct Data(Arc<dyn AsRef<[u8]> + Send + Sync>);

impl Data {
  pub(crate) fn new(bytes: impl AsRef<[u8]> + Send + Sync + 'static) -> Self {
    Self(Arc::new(bytes))
  }

  pub(crate) fn from_shared(bytes: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Self {
    Self(bytes)
  }

  #[cfg(feature = "images")]
  pub(crate) fn from_bitmap(bitmap: Arc<EncodedBitmap>) -> Self {
    struct BitmapBytes(Arc<EncodedBitmap>);
    impl AsRef<[u8]> for BitmapBytes {
      fn as_ref(&self) -> &[u8] {
        self.0.bytes()
      }
    }
    Self::new(BitmapBytes(bitmap))
  }
}

impl AsRef<[u8]> for Data {
  fn as_ref(&self) -> &[u8] {
    (*self.0).as_ref()
  }
}

impl Hash for Data {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.as_ref().hash(state);
  }
}

impl Debug for Data {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    f.write_str("Data {..}")
  }
}

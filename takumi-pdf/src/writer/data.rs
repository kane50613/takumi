use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  sync::Arc,
};

#[cfg(feature = "images")]
use takumi_core::resources::image::EncodedBitmap;

/// A type that holds some bytes.
#[derive(Clone)]
pub enum Data {
  /// Shared file bytes.
  Shared(Arc<dyn AsRef<[u8]> + Send + Sync>),
  /// The original bytes of an image in the resource cache.
  #[cfg(feature = "images")]
  Bitmap(Arc<EncodedBitmap>),
}

#[cfg(feature = "images")]
impl From<Arc<EncodedBitmap>> for Data {
  fn from(value: Arc<EncodedBitmap>) -> Self {
    Self::Bitmap(value)
  }
}

impl AsRef<[u8]> for Data {
  fn as_ref(&self) -> &[u8] {
    match self {
      Self::Shared(bytes) => bytes.as_ref().as_ref(),
      #[cfg(feature = "images")]
      Self::Bitmap(bitmap) => bitmap.bytes(),
    }
  }
}

impl Hash for Data {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.as_ref().hash(state);
  }
}

impl From<Arc<dyn AsRef<[u8]> + Send + Sync>> for Data {
  fn from(value: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Self {
    Self::Shared(value)
  }
}

impl From<&'static [u8]> for Data {
  fn from(value: &'static [u8]) -> Self {
    Self::Shared(Arc::new(value))
  }
}

impl From<Vec<u8>> for Data {
  fn from(value: Vec<u8>) -> Self {
    Self::Shared(Arc::new(value))
  }
}

impl From<Arc<Vec<u8>>> for Data {
  fn from(value: Arc<Vec<u8>>) -> Self {
    Self::Shared(value)
  }
}

impl Debug for Data {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    write!(f, "Data {{..}}")
  }
}

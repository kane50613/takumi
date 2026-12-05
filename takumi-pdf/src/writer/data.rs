use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  sync::Arc,
};

/// A type that holds some bytes.
#[derive(Clone)]
pub struct Data(pub(crate) Arc<dyn AsRef<[u8]> + Send + Sync>);

impl AsRef<[u8]> for Data {
  fn as_ref(&self) -> &[u8] {
    self.0.as_ref().as_ref()
  }
}

impl Hash for Data {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.as_ref().hash(state);
  }
}

impl From<Arc<dyn AsRef<[u8]> + Send + Sync>> for Data {
  fn from(value: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Self {
    Self(value)
  }
}

impl From<&'static [u8]> for Data {
  fn from(value: &'static [u8]) -> Self {
    Self(Arc::new(value))
  }
}

impl From<Vec<u8>> for Data {
  fn from(value: Vec<u8>) -> Self {
    Self(Arc::new(value))
  }
}

impl From<Arc<Vec<u8>>> for Data {
  fn from(value: Arc<Vec<u8>>) -> Self {
    Self(value)
  }
}

impl From<Arc<[u8]>> for Data {
  fn from(value: Arc<[u8]>) -> Self {
    struct SharedBytes(Arc<[u8]>);

    impl AsRef<[u8]> for SharedBytes {
      fn as_ref(&self) -> &[u8] {
        &self.0
      }
    }

    Self(Arc::new(SharedBytes(value)))
  }
}

impl Debug for Data {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    write!(f, "Data {{..}}")
  }
}

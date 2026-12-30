//! Unicode normalization, from ICU4X, or in a WebAssembly build with the `host-text` feature, from
//! the host's `String.prototype.normalize`.

use std::borrow::Cow;

#[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
use icu_normalizer::DecomposingNormalizerBorrowed;
#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
use js_sys::JsString;

/// `text` in Normalization Form D.
pub fn decompose(text: &str) -> Cow<'_, str> {
  if text.is_ascii() {
    return Cow::Borrowed(text);
  }

  #[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
  return DecomposingNormalizerBorrowed::new_nfd().normalize(text);
  #[cfg(all(target_arch = "wasm32", feature = "host-text"))]
  return Cow::Owned(JsString::from(text).normalize("NFD").into());
}

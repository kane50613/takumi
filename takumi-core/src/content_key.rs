//! What a shared cache finds content by. [`ContentKey`] is the only name content has across the
//! renders of a process, so the one place that decides how sure a name is.
//!
//! A key covers everything that tells two sources apart. It holds only while the process runs, so
//! it is never written out or kept, and no output depends on it.

use std::{
  fmt,
  hash::{Hash, Hasher},
  sync::OnceLock,
};

use xxhash_rust::xxh3::{Xxh3, xxh3_128, xxh3_128_with_secret};

/// The bytes of XXH3's secret.
const SECRET_BYTES: usize = 192;

type Secret = [u8; SECRET_BYTES];

/// The secret of this process, drawn when the first key is made. None while the host refuses to
/// draw one, as Cloudflare Workers do outside a request. Keys made then stay apart from later ones,
/// so what they name is only made again.
fn secret() -> Option<&'static Secret> {
  static SECRET: OnceLock<Secret> = OnceLock::new();

  SECRET
    .get()
    .or_else(|| draw_secret().map(|secret| SECRET.get_or_init(|| secret)))
}

/// Draws a secret from the keys the standard library takes from the system for its hash maps.
#[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
fn draw_secret() -> Option<Secret> {
  use std::hash::{BuildHasher, RandomState};

  let state = RandomState::new();
  let mut secret = [0; SECRET_BYTES];
  let (words, _) = secret.as_chunks_mut::<8>();

  for (index, word) in words.iter_mut().enumerate() {
    *word = state.hash_one(index).to_le_bytes();
  }

  Some(secret)
}

/// Draws a secret from the JavaScript host's `crypto`, or its `Math.random` where the host has no
/// global `crypto`, as Node.js 18.
#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
fn draw_secret() -> Option<Secret> {
  use wasm_bindgen::prelude::*;

  #[wasm_bindgen]
  extern "C" {
    type Crypto;

    #[wasm_bindgen(thread_local_v2, js_namespace = globalThis, js_name = crypto)]
    static CRYPTO: Option<Crypto>;

    #[wasm_bindgen(method, catch, js_name = getRandomValues)]
    fn get_random_values(this: &Crypto, bytes: &mut [u8]) -> Result<(), JsValue>;
  }

  let mut secret = [0; SECRET_BYTES];

  CRYPTO.with(|crypto| match crypto {
    Some(crypto) => crypto.get_random_values(&mut secret).ok(),
    None => {
      secret.fill_with(|| (js_sys::Math::random() * 256.0) as u8);
      Some(())
    }
  })?;

  Some(secret)
}

/// The name of some content while this process runs. Contents of one key are the same content.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ContentKey(u128);

impl ContentKey {
  /// The key of `bytes`.
  pub fn of(bytes: &[u8]) -> Self {
    Self::hashed(match secret() {
      Some(secret) => xxh3_128_with_secret(bytes, secret),
      None => return Self::without_secret(bytes),
    })
  }

  /// The key [`Self::of`] gave `bytes` while the host refused a secret.
  pub(crate) fn without_secret(bytes: &[u8]) -> Self {
    Self::hashed(xxh3_128(bytes))
  }

  /// The key of what `value` feeds a hasher.
  pub fn of_value(value: &(impl Hash + ?Sized)) -> Self {
    let mut hasher = ContentHasher::new();

    value.hash(&mut hasher);
    hasher.key()
  }

  /// The key of contents in no order, each by its own.
  #[cfg(all(feature = "svg", feature = "font-face"))]
  pub(crate) fn of_set(keys: impl Iterator<Item = Self>) -> Self {
    Self(keys.fold(0, |sum, Self(key)| sum.wrapping_add(key)))
  }

  /// The key of what `id` alone tells apart, such as a counter.
  pub const fn exact(id: u128) -> Self {
    Self(id)
  }

  /// The key's bytes, to make another key from.
  pub const fn to_bytes(self) -> [u8; 16] {
    self.0.to_le_bytes()
  }

  /// The low half of the key, for an id a host reads as a number. No cache finds content by it.
  pub(crate) const fn to_u64(self) -> u64 {
    self.0 as u64
  }

  /// The key as text for a host to hold while the process runs.
  pub fn to_text(self) -> String {
    format!("{:032x}", self.0)
  }

  fn hashed(key: u128) -> Self {
    #[cfg(test)]
    if tests::GIVES_ONE_KEY.get() {
      return Self(1);
    }
    Self(key)
  }
}

impl fmt::Debug for ContentKey {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("ContentKey")
  }
}

/// Makes the [`ContentKey`] of content that comes in parts.
pub struct ContentHasher(Xxh3);

impl ContentHasher {
  /// A hasher that has read nothing.
  #[allow(clippy::new_without_default)]
  pub fn new() -> Self {
    Self(match secret() {
      Some(secret) => Xxh3::with_secret(*secret),
      None => Xxh3::new(),
    })
  }

  /// Reads `bytes`.
  pub fn update(&mut self, bytes: &[u8]) {
    self.0.update(bytes);
  }

  /// The key of what it read.
  pub fn key(&self) -> ContentKey {
    ContentKey::hashed(self.0.digest128())
  }
}

impl Hasher for ContentHasher {
  fn write(&mut self, bytes: &[u8]) {
    self.update(bytes);
  }

  fn finish(&self) -> u64 {
    self.0.digest()
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use std::cell::Cell;

  use super::*;

  thread_local! {
    pub(super) static GIVES_ONE_KEY: Cell<bool> = const { Cell::new(false) };
  }

  /// Runs `test` while every content hashed on this thread gets the same key.
  #[cfg(feature = "png")]
  pub(crate) fn with_one_key<T>(test: impl FnOnce() -> T) -> T {
    GIVES_ONE_KEY.set(true);

    let result = test();

    GIVES_ONE_KEY.set(false);
    result
  }

  #[test]
  fn a_key_is_the_same_whole_or_in_parts() {
    let bytes: Vec<u8> = (0..=255).cycle().take(5_000).collect();

    for len in [0, 1, 3, 8, 16, 17, 128, 129, 240, 241, 1_024, 5_000] {
      let mut hasher = ContentHasher::new();

      for part in bytes[..len].chunks(7) {
        hasher.update(part);
      }
      assert!(hasher.key() == ContentKey::of(&bytes[..len]), "{len}");
    }
  }

  #[test]
  fn a_seed_is_made_once_and_differs_by_draw() {
    assert_eq!(secret(), secret());
    assert_ne!(draw_secret(), draw_secret());
  }
}

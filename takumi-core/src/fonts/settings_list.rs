//! A list of font settings that compares in one step, however long it is.

use std::{
  hash::{Hash, Hasher},
  ops::Deref,
};

use harfrust::{Feature, Tag, font::Variation};

use crate::content_key::{ContentHasher, ContentKey};

/// Settings in the order a style gives them, with the key of them all.
#[derive(Clone, Debug)]
pub(crate) struct SettingsList<T> {
  settings: Vec<T>,
  /// The default key for no settings, which most styles have.
  key: ContentKey,
}

/// A setting as its key reads it.
pub(crate) trait Setting {
  fn hash_setting(&self, hasher: &mut ContentHasher);
}

impl Setting for Variation {
  fn hash_setting(&self, hasher: &mut ContentHasher) {
    (self.tag, self.value.to_bits()).hash(hasher);
  }
}

macro_rules! impl_hash_setting {
  ($($ty:ty),*) => {
    $(impl Setting for $ty {
      fn hash_setting(&self, hasher: &mut ContentHasher) {
        self.hash(hasher);
      }
    })*
  };
}
impl_hash_setting!(Feature, Tag);

impl<T: Setting> FromIterator<T> for SettingsList<T> {
  fn from_iter<I: IntoIterator<Item = T>>(settings: I) -> Self {
    let settings: Vec<T> = settings.into_iter().collect();

    if settings.is_empty() {
      return Self::default();
    }

    let mut hasher = ContentHasher::new();

    for setting in &settings {
      setting.hash_setting(&mut hasher);
    }
    Self {
      key: hasher.key(),
      settings,
    }
  }
}

impl<T> Default for SettingsList<T> {
  fn default() -> Self {
    Self {
      settings: Vec::new(),
      key: ContentKey::default(),
    }
  }
}

impl<T> Deref for SettingsList<T> {
  type Target = [T];

  fn deref(&self) -> &[T] {
    &self.settings
  }
}

impl<T> PartialEq for SettingsList<T> {
  fn eq(&self, other: &Self) -> bool {
    self.key == other.key
  }
}

impl<T> Hash for SettingsList<T> {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.key.hash(state);
  }
}

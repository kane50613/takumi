//! Distinct values numbered in the order they first come.

use std::hash::Hash;

use rustc_hash::FxHashMap;

pub(crate) struct Interner<T> {
  numbers: FxHashMap<T, usize>,
  values: Vec<T>,
}

impl<T> Default for Interner<T> {
  fn default() -> Self {
    Self {
      numbers: FxHashMap::default(),
      values: Vec::new(),
    }
  }
}

impl<T: Clone + Eq + Hash> Interner<T> {
  pub(crate) fn get(&self, value: &T) -> Option<usize> {
    self.numbers.get(value).copied()
  }

  /// The number of `value`, the next free one when it is new.
  pub(crate) fn insert(&mut self, value: T) -> usize {
    if let Some(number) = self.get(&value) {
      return number;
    }

    let number = self.values.len();

    self.values.push(value.clone());
    self.numbers.insert(value, number);
    number
  }

  /// The values, each at its number.
  pub(crate) fn values(&self) -> &[T] {
    &self.values
  }

  pub(crate) fn into_values(self) -> Vec<T> {
    self.values
  }
}

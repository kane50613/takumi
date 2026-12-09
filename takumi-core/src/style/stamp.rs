//! Values that carry a stamp, so that two copies of one value compare equal without comparing
//! their contents.

use std::{
  fmt,
  ops::{Deref, DerefMut},
  sync::atomic::{AtomicU64, Ordering},
};

/// A value and the stamp it took when it was made or last changed. Two values with the same stamp
/// are copies of one value, since every mutable access takes a fresh stamp.
#[derive(Clone)]
pub struct Stamped<T> {
  stamp: u64,
  value: T,
}

impl<T> Stamped<T> {
  /// `value` with a fresh stamp.
  pub fn new(value: T) -> Self {
    Self {
      stamp: next_stamp(),
      value,
    }
  }
}

/// A stamp no other value took, on any thread.
fn next_stamp() -> u64 {
  static NEXT: AtomicU64 = AtomicU64::new(0);

  NEXT.fetch_add(1, Ordering::Relaxed)
}

impl<T: Default> Default for Stamped<T> {
  fn default() -> Self {
    Self::new(T::default())
  }
}

impl<T> From<T> for Stamped<T> {
  fn from(value: T) -> Self {
    Self::new(value)
  }
}

impl<T> Deref for Stamped<T> {
  type Target = T;

  fn deref(&self) -> &T {
    &self.value
  }
}

impl<T> DerefMut for Stamped<T> {
  fn deref_mut(&mut self) -> &mut T {
    self.stamp = next_stamp();
    &mut self.value
  }
}

/// Equal stamps mean equal values only while `T` changes through `&mut` alone, which the style
/// groups and registrations do, since they hold no shared mutability.
impl<T: PartialEq> PartialEq for Stamped<T> {
  fn eq(&self, other: &Self) -> bool {
    self.stamp == other.stamp || self.value == other.value
  }
}

impl<T: fmt::Debug> fmt::Debug for Stamped<T> {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    self.value.fmt(f)
  }
}

#[cfg(test)]
mod tests {
  use super::Stamped;

  #[test]
  fn a_copy_keeps_its_stamp_until_it_changes() {
    let value = Stamped::new(vec![1]);
    let mut copy = value.clone();

    assert_eq!(copy.stamp, value.stamp);
    copy.push(2);
    assert_ne!(copy.stamp, value.stamp);
    assert_ne!(copy, value);
  }

  #[test]
  fn equal_values_with_other_stamps_compare_equal() {
    assert_eq!(Stamped::new(vec![1]), Stamped::new(vec![1]));
  }
}

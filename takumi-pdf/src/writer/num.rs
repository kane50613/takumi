//! Numerical types.

use std::{
  cmp::Ordering,
  hash::{Hash, Hasher},
};

/// An immutable, finite `f32` in a 0..=1 range.
#[derive(Copy, Clone, PartialEq, Debug)]
#[repr(transparent)]
pub struct NormalizedF32(f32);

impl NormalizedF32 {
  /// A `NormalizedF32` value initialized with zero.
  pub const ZERO: Self = NormalizedF32(0.0);
  /// A `NormalizedF32` value initialized with one.
  pub const ONE: Self = NormalizedF32(1.0);

  /// The number, none where it is not finite or not within 0 to 1.
  pub fn new(num: f32) -> Option<Self> {
    (0.0..=1.0).contains(&num).then_some(Self(num))
  }

  /// Returns the value as a primitive type.
  #[inline]
  pub const fn get(self) -> f32 {
    self.0
  }
}

impl Eq for NormalizedF32 {}

impl Hash for NormalizedF32 {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.0.to_bits().hash(state);
  }
}

impl Ord for NormalizedF32 {
  fn cmp(&self, other: &Self) -> Ordering {
    // Finite floats always compare.
    self.0.partial_cmp(&other.0).unwrap_or(Ordering::Equal)
  }
}

impl PartialOrd for NormalizedF32 {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

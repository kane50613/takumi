//! A property's value behind its type, so that what moves values between styles is compiled once
//! for each type instead of once for each property.

use std::{any::Any, mem};

use crate::style::values::*;

/// Any property's value.
pub(crate) type AnyValue = dyn PropertyValue;

/// What [`AnyValue`] does with other values. One of another type is never equal and changes
/// nothing.
pub(crate) trait PropertyValue: Any {
  fn equals(&self, other: &AnyValue) -> bool;

  fn copy_from(&mut self, source: &AnyValue);

  fn swap_with(&mut self, other: &mut AnyValue);

  /// Becomes the value between `from` and `to`.
  fn set_between(&mut self, from: &AnyValue, to: &AnyValue, context: &InterpolationContext<'_>);
}

impl<T: ComputedValue + PartialEq + 'static> PropertyValue for T {
  fn equals(&self, other: &AnyValue) -> bool {
    typed(other).is_some_and(|other| self == other)
  }

  fn copy_from(&mut self, source: &AnyValue) {
    if let Some(source) = typed(source) {
      self.clone_from(source);
    }
  }

  fn swap_with(&mut self, other: &mut AnyValue) {
    if let Some(other) = (other as &mut dyn Any).downcast_mut() {
      mem::swap(self, other);
    }
  }

  fn set_between(&mut self, from: &AnyValue, to: &AnyValue, context: &InterpolationContext<'_>) {
    if let Some((from, to)) = typed(from).zip(typed(to)) {
      *self = context.between(from, to);
    }
  }
}

/// `value` as a `T`, when it is one.
#[inline(never)]
fn typed<T: 'static>(value: &AnyValue) -> Option<&T> {
  let value: &dyn Any = value;
  let value = value.downcast_ref();

  debug_assert!(value.is_some(), "two properties of different types");
  value
}

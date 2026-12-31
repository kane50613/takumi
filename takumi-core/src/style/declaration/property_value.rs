//! A property's value behind its type, so that what moves values between styles is compiled once
//! for each type instead of once for each property.

use std::any::Any;

use crate::style::{SizingContext, values::*};

/// Any property's value.
pub(crate) type AnyValue = dyn PropertyValue;

/// What [`AnyValue`] does with other values. One of another type is never equal and changes
/// nothing.
pub(crate) trait PropertyValue: Any {
  fn equals(&self, other: &AnyValue) -> bool;

  fn copy_from(&mut self, source: &AnyValue);

  /// Makes a specified value absolute against `sizing`.
  fn compute(&mut self, sizing: &SizingContext);

  /// Becomes the value between `from` and `to`.
  fn set_between(&mut self, from: &AnyValue, to: &AnyValue, context: &InterpolationContext<'_>);
}

impl<T: ComputedValue + PartialEq + 'static> PropertyValue for T {
  fn equals(&self, other: &AnyValue) -> bool {
    typed(other).is_some_and(|other| self == other)
  }

  fn copy_from(&mut self, source: &AnyValue) {
    if let Some(source) = typed::<Self>(source) {
      *self = source.clone();
    }
  }

  fn compute(&mut self, sizing: &SizingContext) {
    self.make_computed(sizing);
  }

  fn set_between(&mut self, from: &AnyValue, to: &AnyValue, context: &InterpolationContext<'_>) {
    if !T::IS_DISCRETE
      && let Some((from, to)) = typed(from).zip(typed(to))
    {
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

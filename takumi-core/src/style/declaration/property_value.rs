//! A property's value behind its type, so that what moves values between styles is compiled once
//! for each type instead of once for each property.

use std::{any::Any, mem};

use crate::style::{SizingContext, values::*};

/// Where between two keyframes a value is, and what it resolves against.
#[derive(Clone, Copy)]
pub(crate) struct InterpolationContext<'a> {
  pub(crate) progress: f32,
  pub(crate) sizing: &'a SizingContext,
  pub(crate) current_color: AbsoluteColor,
}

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
    let other: &mut dyn Any = other;

    if let Some(other) = other.downcast_mut() {
      mem::swap(self, other);
    }
  }

  fn set_between(&mut self, from: &AnyValue, to: &AnyValue, context: &InterpolationContext<'_>) {
    if let (Some(from), Some(to)) = (typed(from), typed(to)) {
      self.interpolate(
        from,
        to,
        context.progress,
        context.sizing,
        context.current_color,
      );
    }
  }
}

/// `value` as a `T`, when it is one.
fn typed<T: 'static>(value: &AnyValue) -> Option<&T> {
  let value: &dyn Any = value;
  let value = value.downcast_ref();

  debug_assert!(value.is_some(), "two properties of different types");
  value
}

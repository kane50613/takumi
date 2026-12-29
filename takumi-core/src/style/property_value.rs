//! A property's value behind its type, so that what moves values between styles is compiled once
//! for each type instead of once for each property.

use std::{any::Any, mem};

use crate::style::{SizingContext, properties::*};

/// Where between two keyframes a value is, and what it resolves against.
#[derive(Clone, Copy)]
pub(crate) struct InterpolationContext<'a> {
  pub(crate) progress: f32,
  pub(crate) sizing: &'a SizingContext,
  pub(crate) current_color: AbsoluteColor,
}

/// Any property's value.
pub(crate) type AnyValue = dyn PropertyValue;

/// What [`AnyValue`] does with other values once it knows they have its own type. Checking that
/// here would give each type its own copy of code that is the same for most of them.
pub(crate) trait PropertyValue: Any {
  /// # Safety
  ///
  /// `other` has the type of `self`.
  unsafe fn equals_same(&self, other: &AnyValue) -> bool;

  /// # Safety
  ///
  /// `source` has the type of `self`.
  unsafe fn copy_same(&mut self, source: &AnyValue);

  /// # Safety
  ///
  /// `other` has the type of `self`.
  unsafe fn swap_same(&mut self, other: &mut AnyValue);

  /// # Safety
  ///
  /// `from` and `to` have the type of `self`.
  unsafe fn interpolate_same(
    &mut self,
    from: &AnyValue,
    to: &AnyValue,
    context: &InterpolationContext<'_>,
  );
}

impl<T: Animatable + PartialEq + 'static> PropertyValue for T {
  unsafe fn equals_same(&self, other: &AnyValue) -> bool {
    // SAFETY: The caller passes a `T`.
    self == unsafe { typed(other) }
  }

  unsafe fn copy_same(&mut self, source: &AnyValue) {
    // SAFETY: The caller passes a `T`.
    self.clone_from(unsafe { typed(source) });
  }

  unsafe fn swap_same(&mut self, other: &mut AnyValue) {
    // SAFETY: The caller passes a `T`, borrowed mutably for as long as the result is used.
    mem::swap(self, unsafe { &mut *(&raw mut *other).cast() });
  }

  unsafe fn interpolate_same(
    &mut self,
    from: &AnyValue,
    to: &AnyValue,
    context: &InterpolationContext<'_>,
  ) {
    // SAFETY: The caller passes two `T`.
    let (from, to) = unsafe { (typed(from), typed(to)) };

    self.interpolate(
      from,
      to,
      context.progress,
      context.sizing,
      context.current_color,
    );
  }
}

/// # Safety
///
/// `value` is a `T`.
unsafe fn typed<T: 'static>(value: &AnyValue) -> &T {
  // SAFETY: The caller says that it points at a `T`, which stays borrowed as long as `value`.
  unsafe { &*(&raw const *value).cast() }
}

/// A value of another type than `self` is never equal and changes nothing.
impl dyn PropertyValue {
  fn has_type_of(&self, other: &Self) -> bool {
    let same = self.type_id() == other.type_id();

    debug_assert!(same, "two properties of different types");
    same
  }

  pub(crate) fn equals(&self, other: &Self) -> bool {
    // SAFETY: They have the same type.
    self.has_type_of(other) && unsafe { self.equals_same(other) }
  }

  pub(crate) fn copy_from(&mut self, source: &Self) {
    if self.has_type_of(source) {
      // SAFETY: They have the same type.
      unsafe { self.copy_same(source) }
    }
  }

  pub(crate) fn swap_with(&mut self, other: &mut Self) {
    if self.has_type_of(other) {
      // SAFETY: They have the same type.
      unsafe { self.swap_same(other) }
    }
  }

  /// Becomes the value between `from` and `to`.
  pub(crate) fn set_between(&mut self, from: &Self, to: &Self, context: &InterpolationContext<'_>) {
    if self.has_type_of(from) && self.has_type_of(to) {
      // SAFETY: They have the same type.
      unsafe { self.interpolate_same(from, to, context) }
    }
  }
}

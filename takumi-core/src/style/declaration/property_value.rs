//! A property's value behind its type, so that what moves values between styles is compiled once
//! for each type instead of once for each property.

#[cfg(any(test, debug_assertions))]
use std::any::TypeId;

use crate::style::{LonghandId, SizingContext, values::*};

type AnyValue = dyn PropertyValue;

/// A borrowed property value tagged with the [`LonghandId`] it came from, so comparisons and
/// copies verify matching types by property ID without `Any::type_id` hashes in release builds.
#[derive(Clone, Copy)]
pub(crate) struct PropertyRef<'a> {
  id: LonghandId,
  value: &'a AnyValue,
  #[cfg(any(test, debug_assertions))]
  type_id: TypeId,
}

/// A mutably borrowed property value tagged with the [`LonghandId`] it came from.
pub(crate) struct PropertyMut<'a> {
  id: LonghandId,
  value: &'a mut AnyValue,
  #[cfg(any(test, debug_assertions))]
  type_id: TypeId,
}

/// A borrowed property value proven to share the same concrete Rust type as the receiver.
/// Only [`match_same_type`] constructs this wrapper.
pub(in crate::style::declaration) struct MatchedRef<'a>(&'a AnyValue);

impl<'a> MatchedRef<'a> {
  /// # Safety
  /// `self` must have been produced by [`match_same_type`] against a receiver of concrete type `T`.
  #[inline]
  unsafe fn into_typed<T: PropertyValue>(self) -> &'a T {
    // SAFETY: `match_same_type` checked that the receiver's and source's `LonghandId`s share
    // the same concrete Rust type in `define_style!`.
    unsafe { &*core::ptr::from_ref(self.0).cast::<T>() }
  }
}

/// The single place that pairs two tagged values and certifies they have the same concrete type.
#[inline]
fn match_same_type<'a>(
  expected_id: LonghandId,
  #[cfg(any(test, debug_assertions))] expected_type: TypeId,
  other: PropertyRef<'a>,
) -> Option<MatchedRef<'a>> {
  let same = expected_id.shares_value_type(other.id);
  debug_assert!(same, "two properties of different types");
  if !same {
    return None;
  }
  #[cfg(any(test, debug_assertions))]
  assert_eq!(
    expected_type, other.type_id,
    "LonghandId tag mismatch between {expected_id:?} and {:?}",
    other.id
  );
  Some(MatchedRef(other.value))
}

impl<'a> PropertyRef<'a> {
  /// # Safety
  /// `T` must be the concrete value type defined for `id` in `define_style!`.
  #[inline(always)]
  pub(in crate::style::declaration) unsafe fn from_field<T: PropertyValue + 'static>(
    id: LonghandId,
    value: &'a T,
  ) -> Self {
    Self {
      id,
      value,
      #[cfg(any(test, debug_assertions))]
      type_id: TypeId::of::<T>(),
    }
  }

  #[cfg(test)]
  pub(in crate::style::declaration) fn id(self) -> LonghandId {
    self.id
  }

  #[cfg(test)]
  pub(in crate::style::declaration) fn debug_type_id(self) -> TypeId {
    self.type_id
  }

  pub(crate) fn equals(self, other: Self) -> bool {
    let Some(other) = match_same_type(
      self.id,
      #[cfg(any(test, debug_assertions))]
      self.type_id,
      other,
    ) else {
      return false;
    };
    // SAFETY: `match_same_type` verified `self` and `other` share the same concrete Rust type.
    unsafe { self.value.equals_same(other) }
  }
}

impl<'a> PropertyMut<'a> {
  /// # Safety
  /// `T` must be the concrete value type defined for `id` in `define_style!`.
  #[inline(always)]
  pub(in crate::style::declaration) unsafe fn from_field<T: PropertyValue + 'static>(
    id: LonghandId,
    value: &'a mut T,
  ) -> Self {
    Self {
      id,
      value,
      #[cfg(any(test, debug_assertions))]
      type_id: TypeId::of::<T>(),
    }
  }

  #[cfg(test)]
  pub(in crate::style::declaration) fn id(&self) -> LonghandId {
    self.id
  }

  #[cfg(test)]
  pub(in crate::style::declaration) fn debug_type_id(&self) -> TypeId {
    self.type_id
  }

  pub(crate) fn copy_from(&mut self, source: PropertyRef<'_>) {
    if let Some(source) = match_same_type(
      self.id,
      #[cfg(any(test, debug_assertions))]
      self.type_id,
      source,
    ) {
      // SAFETY: `match_same_type` verified `self` and `source` share the same concrete Rust type.
      unsafe { self.value.copy_from_same(source) };
    }
  }

  pub(crate) fn compute(&mut self, sizing: &SizingContext) {
    self.value.compute(sizing);
  }

  pub(crate) fn set_between(
    &mut self,
    from: PropertyRef<'_>,
    to: PropertyRef<'_>,
    context: &InterpolationContext<'_>,
  ) {
    if let Some((from, to)) = match_same_type(
      self.id,
      #[cfg(any(test, debug_assertions))]
      self.type_id,
      from,
    )
    .zip(match_same_type(
      self.id,
      #[cfg(any(test, debug_assertions))]
      self.type_id,
      to,
    )) {
      // SAFETY: `match_same_type` verified `from` and `to` share `self`'s concrete Rust type.
      unsafe { self.value.set_between_same(from, to, context) };
    }
  }
}

/// Operations on a property value whose concrete type has already been matched by [`match_same_type`].
pub(in crate::style::declaration) trait PropertyValue {
  /// # Safety
  /// `other` must have been matched against `self`'s concrete type.
  unsafe fn equals_same(&self, other: MatchedRef<'_>) -> bool;

  /// # Safety
  /// `source` must have been matched against `self`'s concrete type.
  unsafe fn copy_from_same(&mut self, source: MatchedRef<'_>);

  /// Makes a specified value absolute against `sizing`.
  fn compute(&mut self, sizing: &SizingContext);

  /// Becomes the value between `from` and `to`.
  ///
  /// # Safety
  /// `from` and `to` must have been matched against `self`'s concrete type.
  unsafe fn set_between_same(
    &mut self,
    from: MatchedRef<'_>,
    to: MatchedRef<'_>,
    context: &InterpolationContext<'_>,
  );
}

impl<T: ComputedValue + PartialEq + 'static> PropertyValue for T {
  unsafe fn equals_same(&self, other: MatchedRef<'_>) -> bool {
    // SAFETY: Caller guarantees `other` was matched against `Self`.
    self == unsafe { other.into_typed::<Self>() }
  }

  unsafe fn copy_from_same(&mut self, source: MatchedRef<'_>) {
    // SAFETY: Caller guarantees `source` was matched against `Self`.
    *self = unsafe { source.into_typed::<Self>() }.clone();
  }

  fn compute(&mut self, sizing: &SizingContext) {
    self.make_computed(sizing);
  }

  unsafe fn set_between_same(
    &mut self,
    from: MatchedRef<'_>,
    to: MatchedRef<'_>,
    context: &InterpolationContext<'_>,
  ) {
    if !T::IS_DISCRETE {
      // SAFETY: Caller guarantees `from` and `to` were matched against `Self`.
      let (from, to) = unsafe { (from.into_typed::<Self>(), to.into_typed::<Self>()) };
      *self = context.between(from, to);
    }
  }
}

//! The longhand table: what each longhand's value type is and where its computed field lives, so
//! that an operation on a declaration or a computed field compiles once per value type and looks
//! the longhand up, as Blink's `StyleBuilder::ApplyPhysicalProperty` in
//! `third_party/blink/renderer/core/css/resolver/style_builder.cc` dispatches through the
//! `CSSProperty::Get` table in `third_party/blink/renderer/core/css/properties/css_property.h`.
//! A declaration reads its value through the layout `#[repr(u16)]` gives it, as Stylo's
//! `PropertyDeclarationVariantRepr` in `style/properties/properties.mako.rs` does.

#[cfg(test)]
use std::alloc::Layout;
use std::{
  marker::PhantomData,
  mem::{ManuallyDrop, MaybeUninit},
  ptr,
};

use cssparser::Parser;

use super::{
  ComputedStyle, INITIAL_STYLE, InterpolationContext, LonghandId, StyleDeclaration, StyleGroupId,
};
use crate::style::{Animatable, Direction, FromCss, NonNegative, ParseMode, ParseResult};

/// A `StyleDeclaration` variant that holds a `T`, laid out as its `#[repr(u16)]` lays it out.
/// <https://doc.rust-lang.org/reference/type-layout.html#primitive-representation-of-enums-with-fields>
#[repr(C)]
struct DeclarationRepr<T> {
  tag: u16,
  value: T,
}

/// A computed field: the group that holds it and its byte offset in the group.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FieldSlot {
  group: StyleGroupId,
  offset: u16,
}

impl FieldSlot {
  /// The field at `offset`, which `offset_of!` gave on `group`'s type.
  pub(super) const fn new(group: StyleGroupId, offset: usize) -> Self {
    assert!(
      offset <= u16::MAX as usize,
      "a style group outgrew u16 offsets"
    );

    Self {
      group,
      offset: offset as u16,
    }
  }
}

/// What the table knows of one longhand.
pub(super) struct LonghandDescriptor {
  pub(super) ops: &'static ValueOps,
  /// The field it sets in a `direction: ltr` box, then in a `direction: rtl` one.
  pub(super) slots: [FieldSlot; 2],
}

impl LonghandDescriptor {
  /// Whether it is a logical longhand, which has no field of its own.
  fn is_logical(&self) -> bool {
    self.slots[0] != self.slots[1]
  }
}

/// Longhand `longhand`, whose value type is `T`.
///
/// Holding one vouches that `T` is the type of `longhand`'s `StyleDeclaration` variant and of the
/// fields its descriptor's slots name, so this is the one place that reads a declaration's value
/// or a computed field by its layout.
struct TypedLonghand<T> {
  longhand: LonghandId,
  value_type: PhantomData<fn() -> T>,
}

impl<T> Clone for TypedLonghand<T> {
  fn clone(&self) -> Self {
    *self
  }
}

impl<T> Copy for TypedLonghand<T> {}

impl<T> TypedLonghand<T> {
  /// # Safety
  ///
  /// `T` is `longhand`'s value type.
  unsafe fn new(longhand: LonghandId) -> Self {
    Self {
      longhand,
      value_type: PhantomData,
    }
  }

  /// The declaration of `value`.
  fn declaration(self, value: T) -> StyleDeclaration {
    let mut declaration = MaybeUninit::<StyleDeclaration>::uninit();

    // SAFETY: `#[repr(u16)]` lays the variant out as `DeclarationRepr<T>`, and the variant of
    // `self.longhand` has the tag `self.longhand as u16` and holds a `T`, so the write initializes
    // a valid declaration.
    unsafe {
      declaration
        .as_mut_ptr()
        .cast::<DeclarationRepr<T>>()
        .write(DeclarationRepr {
          tag: self.longhand as u16,
          value,
        });
      declaration.assume_init()
    }
  }

  /// # Safety
  ///
  /// `declaration` holds a value of this longhand.
  unsafe fn value(self, declaration: &StyleDeclaration) -> &T {
    debug_assert_eq!(declaration.value_longhand(), Some(self.longhand));

    // SAFETY: the declaration is this longhand's variant, laid out as `DeclarationRepr<T>`.
    unsafe { &(*ptr::from_ref(declaration).cast::<DeclarationRepr<T>>()).value }
  }

  /// # Safety
  ///
  /// `declaration` holds a value of this longhand.
  unsafe fn into_value(self, declaration: StyleDeclaration) -> T {
    let declaration = ManuallyDrop::new(declaration);

    // SAFETY: the declaration holds a `T`, which moves out of it once, as it never drops.
    unsafe { ptr::read(self.value(&declaration)) }
  }

  /// The address of the field the longhand sets in a `direction: rtl` box when `rtl`.
  fn field_offset(self, rtl: bool) -> (StyleGroupId, usize) {
    let slot = self.longhand.descriptor().slots[usize::from(rtl)];

    (slot.group, usize::from(slot.offset))
  }

  /// The field the longhand sets in `style`, as in a `direction: rtl` box when `rtl`.
  fn field(self, style: &ComputedStyle, rtl: bool) -> &T {
    let (group, offset) = self.field_offset(rtl);

    // SAFETY: `offset_of!` on the group's type gave `offset`, and the field there is a `T`.
    unsafe { &*style.group_ptr(group).add(offset).cast::<T>() }
  }

  /// [`Self::field`] to change, its group copied first when another box shares it.
  fn field_mut(self, style: &mut ComputedStyle, rtl: bool) -> &mut T {
    let (group, offset) = self.field_offset(rtl);

    // SAFETY: `offset_of!` on the group's type gave `offset`, the field there is a `T`, and
    // `style` alone owns the group `group_mut_ptr` gives.
    unsafe { &mut *style.group_mut_ptr(group).add(offset).cast::<T>() }
  }
}

/// Parses a longhand's value into its declaration.
///
/// # Safety
///
/// The longhand's descriptor holds the function.
pub(super) type ParseFn =
  for<'i> unsafe fn(LonghandId, &mut Parser<'i>, ParseMode) -> ParseResult<'i, StyleDeclaration>;

/// Operations on a value type. Each takes a longhand whose descriptor holds them, and its
/// declarations and fields.
pub(super) struct ValueOps {
  parse: ParseFn,
  /// Its value in Blink's `kNonNegative` range, for a longhand that has one.
  non_negative: Option<unsafe fn(LonghandId, StyleDeclaration) -> Option<StyleDeclaration>>,
  interpolate: unsafe fn(
    LonghandId,
    &mut ComputedStyle,
    &ComputedStyle,
    &ComputedStyle,
    InterpolationContext<'_>,
  ),
  clone: unsafe fn(LonghandId, &StyleDeclaration) -> StyleDeclaration,
  apply: unsafe fn(LonghandId, StyleDeclaration, &mut ComputedStyle, bool),
  copy: unsafe fn(LonghandId, &mut ComputedStyle, bool, &ComputedStyle, bool),
  #[cfg(feature = "svg")]
  field_eq: unsafe fn(LonghandId, &ComputedStyle, &ComputedStyle) -> bool,
  /// The layouts of the value type and of a declaration variant that holds it.
  #[cfg(test)]
  layouts: (Layout, Layout),
}

impl ValueOps {
  /// These operations parsing with `parse`, a longhand's own parser.
  pub(super) const fn with_parse(self, parse: ParseFn) -> Self {
    Self { parse, ..self }
  }
}

/// The operations on `T`.
pub(super) struct TypedOps<T>(PhantomData<T>);

impl<T: Clone + PartialEq + Animatable + for<'i> FromCss<'i>> TypedOps<T> {
  pub(super) const OPS: ValueOps = ValueOps {
    parse: parse_value::<T>,
    non_negative: None,
    interpolate: interpolate_value::<T>,
    clone: clone_value::<T>,
    apply: apply_value::<T>,
    copy: copy_value::<T>,
    #[cfg(feature = "svg")]
    field_eq: field_eq::<T>,
    #[cfg(test)]
    layouts: (Layout::new::<T>(), Layout::new::<DeclarationRepr<T>>()),
  };
}

impl<T: Clone + PartialEq + Animatable + NonNegative + for<'i> FromCss<'i>> TypedOps<T> {
  /// The operations on a `T` in Blink's `kNonNegative` range.
  pub(super) const NON_NEGATIVE_OPS: ValueOps = ValueOps {
    non_negative: Some(non_negative_value::<T>),
    interpolate: interpolate_non_negative_value::<T>,
    ..Self::OPS
  };

  /// The operations on a `T` that parses in Blink's `kSVGAttributeMode` wherever it is written,
  /// as Blink's `ParserModeOverridingScope` parses it.
  pub(super) const SVG_ATTRIBUTE_OPS: ValueOps = ValueOps {
    parse: parse_svg_attribute_value::<T>,
    ..Self::OPS
  };

  /// [`Self::NON_NEGATIVE_OPS`] parsing as [`Self::SVG_ATTRIBUTE_OPS`] does.
  pub(super) const NON_NEGATIVE_SVG_ATTRIBUTE_OPS: ValueOps = ValueOps {
    parse: parse_svg_attribute_value::<T>,
    ..Self::NON_NEGATIVE_OPS
  };
}

impl StyleDeclaration {
  /// The declaration of `value`, parsed by a longhand's own parser.
  ///
  /// # Safety
  ///
  /// `T` is `longhand`'s value type.
  pub(super) unsafe fn from_parsed<T>(longhand: LonghandId, value: T) -> Self {
    // SAFETY: the caller vouches for `T`.
    unsafe { TypedLonghand::new(longhand) }.declaration(value)
  }

  fn tag(&self) -> u16 {
    // SAFETY: `#[repr(u16)]` puts the tag first.
    unsafe { *ptr::from_ref(self).cast::<u16>() }
  }

  /// The longhand whose value this declaration holds, `None` for any other declaration.
  pub(super) fn value_longhand(&self) -> Option<LonghandId> {
    LonghandId::ALL.get(usize::from(self.tag())).copied()
  }

  /// The longhand whose value this declaration holds and its operations. It holds one: every
  /// caller has matched the other variants away.
  fn value_ops(&self) -> (LonghandId, &'static ValueOps) {
    let longhand = LonghandId::ALL[usize::from(self.tag())];

    (longhand, longhand.descriptor().ops)
  }

  /// A copy of this declaration of a longhand's value.
  pub(super) fn clone_value(&self) -> Self {
    let (longhand, ops) = self.value_ops();

    // SAFETY: the declaration holds a value of `longhand`, whose descriptor holds `ops`.
    unsafe { (ops.clone)(longhand, self) }
  }

  /// The declaration in the range of the longhand it sets, `None` when the value is a literal
  /// outside it.
  pub(super) fn in_property_range(self) -> Option<Self> {
    let Some(longhand) = self.value_longhand() else {
      return Some(self);
    };

    match longhand.descriptor().ops.non_negative {
      // SAFETY: the declaration holds a value of `longhand`, whose descriptor holds the function.
      Some(non_negative) => unsafe { non_negative(longhand, self) },
      None => Some(self),
    }
  }

  /// Sets the field this declaration of a longhand's value sets in `style`, a `direction: rtl`
  /// one when `rtl`.
  pub(super) fn apply_value(self, style: &mut ComputedStyle, rtl: bool) {
    let (longhand, ops) = self.value_ops();

    // SAFETY: the declaration holds a value of `longhand`, whose descriptor holds `ops`.
    unsafe { (ops.apply)(longhand, self, style, rtl) }
  }
}

impl LonghandId {
  /// Parses the longhand's value into its declaration.
  pub(super) fn parse_value<'i>(
    self,
    input: &mut Parser<'i>,
    mode: ParseMode,
  ) -> ParseResult<'i, StyleDeclaration> {
    // SAFETY: the longhand's descriptor holds the parser.
    unsafe { (self.descriptor().ops.parse)(self, input, mode) }
  }
}

impl ComputedStyle {
  /// Copies `property`'s field from `source`; a logical longhand has no field of its own, so it
  /// copies nothing.
  pub(crate) fn copy_longhand(&mut self, property: LonghandId, source: &Self) {
    let descriptor = property.descriptor();

    if !descriptor.is_logical() {
      // SAFETY: `property`'s descriptor holds the operations.
      unsafe { (descriptor.ops.copy)(property, self, false, source, false) }
    }
  }

  /// Sets the field `longhand` sets to its value in `source`, or its initial value without one.
  /// A logical longhand reads the field it maps to in `source`'s direction and sets the one it
  /// maps to in this style's, as Blink applies a surrogate's `inherit`.
  pub(super) fn inherit_longhand(&mut self, longhand: LonghandId, source: Option<&Self>) {
    let copy = longhand.descriptor().ops.copy;
    let rtl = self.inherited_data.direction == Direction::Rtl;
    let mut inherit = |source: &Self| {
      let source_rtl = source.inherited_data.direction == Direction::Rtl;

      // SAFETY: `longhand`'s descriptor holds `copy`.
      unsafe { copy(longhand, self, rtl, source, source_rtl) }
    };

    match source {
      Some(source) => inherit(source),
      None => INITIAL_STYLE.with(inherit),
    }
  }

  /// Whether `property` holds its initial value; a logical longhand has no field of its own, so it
  /// always does.
  #[cfg(feature = "svg")]
  pub(crate) fn is_initial_longhand(&self, property: LonghandId) -> bool {
    let descriptor = property.descriptor();

    // SAFETY: `property`'s descriptor holds the operations.
    descriptor.is_logical()
      || INITIAL_STYLE.with(|initial| unsafe { (descriptor.ops.field_eq)(property, self, initial) })
  }

  /// Sets `property` back to its initial value.
  #[cfg(feature = "svg")]
  pub(crate) fn reset_longhand(&mut self, property: LonghandId) {
    INITIAL_STYLE.with(|initial| self.copy_longhand(property, initial));
  }

  /// Sets `property`'s field to the value `context.progress` of the way from `from`'s to `to`'s; a
  /// logical longhand has no field of its own, so it sets nothing.
  pub(super) fn interpolate_longhand(
    &mut self,
    property: LonghandId,
    from: &Self,
    to: &Self,
    context: InterpolationContext<'_>,
  ) {
    let descriptor = property.descriptor();

    if !descriptor.is_logical() {
      // SAFETY: `property`'s descriptor holds the operations.
      unsafe { (descriptor.ops.interpolate)(property, self, from, to, context) }
    }
  }
}

/// # Safety
///
/// `T` is `longhand`'s value type.
unsafe fn parse_value<'i, T: for<'a> FromCss<'a>>(
  longhand: LonghandId,
  input: &mut Parser<'i>,
  mode: ParseMode,
) -> ParseResult<'i, StyleDeclaration> {
  let value = T::from_css_in(input, mode)?;

  // SAFETY: the caller vouches for `T`.
  Ok(unsafe { TypedLonghand::new(longhand) }.declaration(value))
}

/// [`parse_value`] in Blink's `kSVGAttributeMode`, whatever the mode it is written in.
///
/// # Safety
///
/// `T` is `longhand`'s value type.
unsafe fn parse_svg_attribute_value<'i, T: for<'a> FromCss<'a>>(
  longhand: LonghandId,
  input: &mut Parser<'i>,
  _mode: ParseMode,
) -> ParseResult<'i, StyleDeclaration> {
  // SAFETY: the caller vouches for `T`.
  unsafe { parse_value::<T>(longhand, input, ParseMode::SvgAttribute) }
}

/// # Safety
///
/// `T` is `longhand`'s value type, and `declaration` holds a value of `longhand`.
unsafe fn clone_value<T: Clone>(
  longhand: LonghandId,
  declaration: &StyleDeclaration,
) -> StyleDeclaration {
  // SAFETY: the caller vouches for `T` and the declaration.
  let longhand = unsafe { TypedLonghand::<T>::new(longhand) };

  // SAFETY: as above.
  longhand.declaration(unsafe { longhand.value(declaration) }.clone())
}

/// # Safety
///
/// `T` is `longhand`'s value type, and `declaration` holds a value of `longhand`.
unsafe fn apply_value<T>(
  longhand: LonghandId,
  declaration: StyleDeclaration,
  style: &mut ComputedStyle,
  rtl: bool,
) {
  // SAFETY: the caller vouches for `T` and the declaration.
  let longhand = unsafe { TypedLonghand::<T>::new(longhand) };

  // SAFETY: as above.
  *longhand.field_mut(style, rtl) = unsafe { longhand.into_value(declaration) };
}

/// Copies the field `longhand` sets in `source`, as in a `direction: rtl` box when `source_rtl`,
/// to the one it sets in `style`, as in a `direction: rtl` box when `rtl`, leaving a group shared
/// when the values match.
///
/// # Safety
///
/// `T` is `longhand`'s value type.
unsafe fn copy_value<T: Clone + PartialEq>(
  longhand: LonghandId,
  style: &mut ComputedStyle,
  rtl: bool,
  source: &ComputedStyle,
  source_rtl: bool,
) {
  // SAFETY: the caller vouches for `T`.
  let longhand = unsafe { TypedLonghand::<T>::new(longhand) };
  let value = longhand.field(source, source_rtl);

  if longhand.field(style, rtl) != value {
    longhand.field_mut(style, rtl).clone_from(value);
  }
}

/// # Safety
///
/// `T` is `longhand`'s value type.
#[cfg(feature = "svg")]
unsafe fn field_eq<T: PartialEq>(
  longhand: LonghandId,
  style: &ComputedStyle,
  other: &ComputedStyle,
) -> bool {
  // SAFETY: the caller vouches for `T`.
  let longhand = unsafe { TypedLonghand::<T>::new(longhand) };

  longhand.field(style, false) == longhand.field(other, false)
}

/// The declaration in its longhand's `kNonNegative` range, `None` for a negative literal.
///
/// # Safety
///
/// `T` is `longhand`'s value type, and `declaration` holds a value of `longhand`.
unsafe fn non_negative_value<T: NonNegative>(
  longhand: LonghandId,
  declaration: StyleDeclaration,
) -> Option<StyleDeclaration> {
  // SAFETY: the caller vouches for `T` and the declaration.
  let longhand = unsafe { TypedLonghand::<T>::new(longhand) };

  // SAFETY: as above.
  unsafe { longhand.into_value(declaration) }
    .non_negative()
    .map(|value| longhand.declaration(value))
}

/// Sets the field `longhand` sets in `style` to the value `context.progress` of the way from
/// `from`'s to `to`'s.
///
/// # Safety
///
/// `T` is `longhand`'s value type.
unsafe fn interpolate_value<T: Animatable>(
  longhand: LonghandId,
  style: &mut ComputedStyle,
  from: &ComputedStyle,
  to: &ComputedStyle,
  context: InterpolationContext<'_>,
) {
  // SAFETY: the caller vouches for `T`.
  let longhand = unsafe { TypedLonghand::<T>::new(longhand) };

  longhand.field_mut(style, false).interpolate(
    longhand.field(from, false),
    longhand.field(to, false),
    context.progress,
    context.sizing,
    context.current_color,
  );
}

/// [`interpolate_value`], brought into the `kNonNegative` range.
///
/// # Safety
///
/// `T` is `longhand`'s value type.
unsafe fn interpolate_non_negative_value<T: Animatable + NonNegative>(
  longhand: LonghandId,
  style: &mut ComputedStyle,
  from: &ComputedStyle,
  to: &ComputedStyle,
  context: InterpolationContext<'_>,
) {
  // SAFETY: the caller vouches for `T`.
  unsafe { interpolate_value::<T>(longhand, style, from, to, context) };
  // SAFETY: as above.
  unsafe { TypedLonghand::<T>::new(longhand) }
    .field_mut(style, false)
    .clamp_interpolated();
}

impl Clone for StyleDeclaration {
  fn clone(&self) -> Self {
    match self {
      Self::CustomProperty(name, value) => Self::CustomProperty(name.clone(), value.clone()),
      Self::Deferred(deferred) => Self::Deferred(deferred.clone()),
      Self::VarRef(var_ref) => Self::VarRef(var_ref.clone()),
      Self::CssWideKeyword(longhand, keyword) => Self::CssWideKeyword(*longhand, *keyword),
      declaration => declaration.clone_value(),
    }
  }
}

#[cfg(test)]
mod tests {
  use std::{alloc::Layout, mem::discriminant};

  use super::{ComputedStyle, LonghandId, StyleDeclaration};
  use crate::style::{ToCss, stylesheets::CssWideKeyword};

  #[test]
  fn each_longhand_variant_takes_its_id_as_its_tag() {
    let declarations = StyleDeclaration::initial_declarations();

    assert_eq!(declarations.len(), LonghandId::COUNT);
    for (declaration, longhand) in declarations.iter().zip(LonghandId::ALL) {
      assert_eq!(declaration.value_longhand(), Some(longhand));
      assert_eq!(declaration.longhand_id(), longhand);
    }
    for declaration in [
      StyleDeclaration::CustomProperty(String::new(), String::new()),
      StyleDeclaration::CssWideKeyword(LonghandId::Display, CssWideKeyword::Unset),
    ] {
      assert_eq!(declaration.value_longhand(), None);
    }
  }

  #[test]
  fn each_descriptor_names_a_field_its_value_fits() {
    for longhand in LonghandId::ALL {
      let descriptor = longhand.descriptor();
      let (value, variant) = descriptor.ops.layouts;

      assert!(variant.size() <= Layout::new::<StyleDeclaration>().size());
      assert!(variant.align() <= Layout::new::<StyleDeclaration>().align());
      for slot in descriptor.slots {
        let group = ComputedStyle::group_layout(slot.group);
        let offset = usize::from(slot.offset);

        assert!(offset + value.size() <= group.size(), "{longhand:?}");
        assert_eq!(offset % value.align(), 0, "{longhand:?}");
        assert!(value.align() <= group.align(), "{longhand:?}");
      }
    }
  }

  #[test]
  fn each_longhand_clones_and_applies_through_the_table() {
    let initial = ComputedStyle::default();

    for declaration in StyleDeclaration::initial_declarations() {
      let clone = declaration.clone();
      let mut style = ComputedStyle::default();

      assert_eq!(discriminant(&clone), discriminant(&declaration));
      assert_eq!(clone, declaration);
      assert_eq!(clone.to_css_string(), declaration.to_css_string());
      clone.apply(&mut style, Some(&initial));
      assert_eq!(style, initial, "{declaration:?}");
    }
  }
}

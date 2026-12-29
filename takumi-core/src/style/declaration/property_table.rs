use std::{
  fmt,
  ops::DerefMut,
  rc::Rc,
  sync::{Arc, LazyLock, OnceLock},
};

use pastey::paste;
use smallvec::SmallVec;

use crate::style::{
  CssWideKeyword, CustomProperties, DeferredDeclaration, Lang, PropertyId, PropertyMask,
  SizingContext, Stamped, Style, TwVarRef,
  cascade::computed_style::{COMPUTED_INITIAL_STYLE, INITIAL_STYLE, share_group},
  declaration::{property_id::snake_to_css_name, property_value::AnyValue},
  properties::*,
  values::*,
};

/// Whether a longhand declared `where inherit = true` inherits.
macro_rules! longhand_inherits {
  ($inherit:tt) => {
    true
  };
  () => {
    false
  };
}

/// What an anonymous box takes from its box: inherited properties and the ones flagged `anonymous`.
macro_rules! define_anonymous_default {
  ($parent:expr, $default:expr, inherit $inherit:tt $(, anonymous $anonymous:tt)?) => {
    $parent.to_owned()
  };
  ($parent:expr, $default:expr, anonymous $anonymous:tt) => {
    $parent.to_owned()
  };
  ($parent:expr, $default:expr) => {
    $default
  };
}

/// Whether a style group's fields inherit; a group holds only inherited or only non-inherited
/// fields, like Blink's.
const fn group_inherits(fields: &[bool]) -> bool {
  let inherits = fields[0];
  let mut index = 1;

  while index < fields.len() {
    assert!(
      fields[index] == inherits,
      "a style group mixes inherited and non-inherited fields"
    );
    index += 1;
  }
  inherits
}

pub(crate) type ParsedDeclarations = SmallVec<[StyleDeclaration; 8]>;

macro_rules! push_expanded_declarations {
  ($target:expr; $($declaration:expr),+ $(,)?) => {{
    $(
      $target.push($declaration);
    )+
  }};
}

macro_rules! push_axis_declarations {
  ($target:expr, $value:expr, $first:ident, $second:ident) => {{
    let value = $value;
    push_expanded_declarations!(
      $target;
      StyleDeclaration::$first(value.x),
      StyleDeclaration::$second(value.y),
    );
  }};
}

macro_rules! push_four_side_declarations {
  ($target:expr, $values:expr, $top:ident, $right:ident, $bottom:ident, $left:ident) => {{
    let [top, right, bottom, left] = $values;
    push_expanded_declarations!(
      $target;
      StyleDeclaration::$top(top),
      StyleDeclaration::$right(right),
      StyleDeclaration::$bottom(bottom),
      StyleDeclaration::$left(left),
    );
  }};
}

/// Rejects negative literals on properties Blink parses in the `kNonNegative` range.
pub(super) fn restrict_to_range<'i>(
  declarations: ParsedDeclarations,
) -> ParseResult<'i, ParsedDeclarations> {
  declarations
    .into_iter()
    .map(StyleDeclaration::in_property_range)
    .collect::<Option<_>>()
    .ok_or_else(|| ValueError::invalid("a negative value is invalid here"))
}

/// Brings `value` into Blink's `kNonNegative` range, `false` for a negative literal.
fn restrict<T: NonNegative + Clone>(value: &mut T) -> bool {
  value
    .clone()
    .non_negative()
    .map(|restricted| *value = restricted)
    .is_some()
}

macro_rules! define_style {
  // Field default for `ComputedStyle`: explicit `= expr` when given, else the type's `Default`.
  (@default $default:expr) => { $default };
  (@default) => { ::core::default::Default::default() };
  // `where builder = manual` keeps the generated constructor out of the way of a
  // hand-written one.
  // `where non_negative = true` parses the value in Blink's `kNonNegative` range.
  (@restrict $value:ident, true) => { restrict($value) };
  (@restrict $value:ident) => { true };
  (@clamp_interpolated $value:expr, true) => { NonNegative::clamp_interpolated(&mut $value) };
  (@clamp_interpolated $value:expr) => {};
  // `where parse = path` parses the property with `path` instead of its type's `FromCss`.
  (@parse $ty:ty, $input:ident, $mode:expr, $parse:path) => { $parse($input, $mode) };
  (@parse $ty:ty, $input:ident, $mode:expr) => { <$ty as FromCss>::from_css_in($input, $mode) };
  // `where mode = SvgAttribute` parses the property in that mode wherever it is written, as
  // Blink's `ParserModeOverridingScope`.
  (@mode $mode:ident, $forced:ident) => { ParseMode::$forced };
  (@mode $mode:ident) => { $mode };
  (@builder $name:ident, $ty:ty, manual) => {};
  (@builder $name:ident, $ty:ty) => {
    paste! {
      /// Returns a declaration for this property.
      pub fn $name(value: $ty) -> Self {
        Self::[<$name:camel>](value)
      }

    }
  };
  (
    groups {
      $(
        $(#[doc = $group_doc:literal])*
        $group:ident: $group_ty:ident {
          $(
            $longhand:ident: $longhand_ty:ty
              $(where inherit = $longhand_inherit:literal)?
              $(where anonymous = $longhand_anonymous:literal)?
              $(where builder = $longhand_builder:ident)?
              $(where non_negative = $longhand_non_negative:literal)?
              $(where parse = $longhand_parse:path)?
              $(where mode = $longhand_mode:ident)?
              $(= $longhand_default:expr)?,
          )*
        }
      )*

    }
    // `name: type => (group.ltr_field, group.rtl_field)` — apply resolves to one of them.
    transient_longhands {
      $(
        $transient:ident: $transient_ty:ty
          $(where non_negative = $transient_non_negative:literal)?
          => ($ltr_group:ident . $transient_ltr:ident, $rtl_group:ident . $transient_rtl:ident),
      )*

    }
    shorthands {
      $(
        $shorthand:ident: $shorthand_ty:ty
          => [$($target:ident),+ $(,)?]
          |$value:ident, $target_var:ident|
          $expand:block,
      )*

    }
  ) => {
    paste! {
      /// Identifies a single longhand property.
      // As wide as `StyleDeclaration`'s discriminant, which `longhand_id` then returns unmapped.
      #[repr(u16)]
      #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
      #[non_exhaustive]
      pub(crate) enum LonghandId {
        $($(
          #[doc = concat!("The `", stringify!($longhand), "` longhand.")]
          [<$longhand:camel>],
        )*)*
        $(
          #[doc = concat!("The `", stringify!($transient), "` logical-axis longhand.")]
          [<$transient:camel>],
        )*
      }

      impl LonghandId {
        pub(crate) const COUNT: usize = [$($(Self::[<$longhand:camel>],)*)* $(Self::[<$transient:camel>],)*].len();

        pub(super) const ALL: [Self; Self::COUNT] = [
          $($(Self::[<$longhand:camel>],)*)*
          $(Self::[<$transient:camel>],)*
        ];

        pub(in crate::style) const SNAKE_NAMES: [&'static str; Self::COUNT] = [
          $($(stringify!($longhand),)*)*
          $(stringify!($transient),)*
        ];

        /// Whether each longhand inherits, which decides what `unset` resets it to.
        pub(in crate::style) const INHERITED: [bool; Self::COUNT] = [
          $($(longhand_inherits!($($longhand_inherit)?),)*)*
          $({ let _ = stringify!($transient); false },)*
        ];

        /// The longhands `all` resets: every one but `direction`, `unicode-bidi`, and the logical-axis
        /// ones, which resolve onto the others.
        /// <https://drafts.csswg.org/css-cascade-4/#all-shorthand>
        pub(in crate::style) fn affected_by_all() -> PropertyMask {
          static AFFECTED: LazyLock<PropertyMask> = LazyLock::new(|| {
            [$($(LonghandId::[<$longhand:camel>],)*)*]
              .into_iter()
              .filter(|property| {
                !matches!(property, LonghandId::Direction | LonghandId::UnicodeBidi)
              })
              .collect()
          });

          *AFFECTED
        }

        /// The physical longhand this one sets in a `direction: rtl` element when `rtl`, as Blink's
        /// `ResolveSurrogate` maps a logical property: itself unless it is logical.
        pub(crate) fn physical(self, rtl: bool) -> Self {
          match self {
            $(
              Self::[<$transient:camel>] => {
                if rtl {
                  Self::[<$transient_rtl:camel>]
                } else {
                  Self::[<$transient_ltr:camel>]
                }
              }
            )*
            _ => self,
          }
        }
      }

      /// Identifies a shorthand property that expands into longhands.
      #[repr(u8)]
      #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
      #[non_exhaustive]
      pub(crate) enum ShorthandId {
        $(
          #[doc = concat!("The `", stringify!($shorthand), "` shorthand.")]
          [<$shorthand:camel>],
        )*
      }

      impl LonghandId {
        pub(in crate::style) fn parse_value<'i>(
          self,
          input: &mut cssparser::Parser<'i>,
          mode: ParseMode,
        ) -> ParseResult<'i, StyleDeclaration> {
          Ok(match self {
            $($(
              Self::[<$longhand:camel>] => StyleDeclaration::[<$longhand:camel>](
                define_style!(
                  @parse $longhand_ty,
                  input,
                  define_style!(@mode mode $(, $longhand_mode)?)
                  $(, $longhand_parse)?
                )?,
              ),
            )*)*
            $(
              Self::[<$transient:camel>] => StyleDeclaration::[<$transient:camel>](
                <$transient_ty as FromCss>::from_css_in(input, mode)?,
              ),
            )*
          })
        }

        pub(in crate::style) const EXPECT_INFO: [(CssExpectedMessage, &'static [&'static str]); Self::COUNT] = [
          $($((<$longhand_ty as FromCss>::EXPECT_MESSAGE, <$longhand_ty as FromCss>::VALID_TOKENS),)*)*
          $((<$transient_ty as FromCss>::EXPECT_MESSAGE, <$transient_ty as FromCss>::VALID_TOKENS),)*
        ];
      }

      impl ShorthandId {
        pub(in crate::style) fn parse_values<'i>(
          self,
          input: &mut cssparser::Parser<'i>,
          mode: ParseMode,
        ) -> ParseResult<'i, ParsedDeclarations> {
          let mut declarations = ParsedDeclarations::new();

          match self {
            $(
              Self::[<$shorthand:camel>] => StyleDeclaration::[<push_ $shorthand>](
                <$shorthand_ty as FromCss>::from_css_in(input, mode)?,
                &mut declarations,
              ),
            )*
          }

          Ok(declarations)
        }

        pub(in crate::style) const EXPECT_INFO: [(CssExpectedMessage, &'static [&'static str]);
          [$(Self::[<$shorthand:camel>]),*].len()] = [
          $((<$shorthand_ty as FromCss>::EXPECT_MESSAGE, <$shorthand_ty as FromCss>::VALID_TOKENS),)*
        ];

        pub(in crate::style) const SNAKE_NAMES: [&'static str; Self::EXPECT_INFO.len()] =
          [$(stringify!($shorthand),)*];

        /// The property's CSS name, e.g. `border-radius`.
        pub(crate) fn css_name(self) -> &'static str {
          static NAMES: OnceLock<Box<[Box<str>]>> = OnceLock::new();
          let names =
            NAMES.get_or_init(|| ShorthandId::SNAKE_NAMES.iter().map(snake_to_css_name).collect());

          &names[self as usize]
        }
      }

      impl PropertyId {
        pub(super) fn from_normalized_name(name: &str) -> Self {
          match name {
            $($(stringify!($longhand) => Self::Longhand(LonghandId::[<$longhand:camel>]),)*)*
            $(stringify!($transient) => Self::Longhand(LonghandId::[<$transient:camel>]),)*
            $(stringify!($shorthand) => Self::Shorthand(ShorthandId::[<$shorthand:camel>]),)*
            "all" => Self::All,
            _ => Self::Ignored,
          }
        }

        /// Longhands this property expands into (shorthand-expansion targets; unrelated to `!important`).
        pub(crate) fn target_longhands(self) -> PropertyMask {
          match self {
            Self::Ignored | Self::Custom => PropertyMask::default(),
            Self::Longhand(property) => [property].into_iter().collect(),
            Self::Shorthand(property) => match property {
              $(ShorthandId::[<$shorthand:camel>] => {
                [$(LonghandId::$target),+].into_iter().collect()
              })*
            },
            Self::All => LonghandId::affected_by_all(),
          }
        }
      }

      impl Style {
        $($(
          #[doc = concat!("Sets `", stringify!($longhand), "`.")]
          pub fn $longhand(self, value: impl Into<$longhand_ty>) -> Self {
            self.with(StyleDeclaration::[<$longhand:camel>](value.into()))
          }
        )*)*

        $(
          #[doc = concat!("Sets `", stringify!($transient), "`.")]
          pub fn $transient(self, value: impl Into<$transient_ty>) -> Self {
            self.with(StyleDeclaration::[<$transient:camel>](value.into()))
          }
        )*

        $(
          #[doc = concat!("Sets `", stringify!($shorthand), "`, expanded and appended in source order.")]
          pub fn $shorthand(self, value: impl Into<$shorthand_ty>) -> Self {
            self.with_declarations(StyleDeclaration::[<expand_ $shorthand>](value.into()), false)
          }

          /// Returns a new style with this shorthand expanded and appended in source order.
          #[deprecated(note = "use the method of the same name without the `with_` prefix")]
          pub fn [<with_ $shorthand>](self, value: $shorthand_ty) -> Self {
            self.$shorthand(value)
          }
        )*
      }

      $(
        $(#[doc = $group_doc])*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $group_ty {
          $(
            #[doc = concat!("Computed `", stringify!($longhand), "` value.")]
            pub $longhand: $longhand_ty,
          )*
        }

        impl Default for $group_ty {
          fn default() -> Self {
            Self {
              $($longhand: define_style!(@default $($longhand_default)?),)*
            }
          }
        }

        impl $group_ty {
          /// Whether this group's fields inherit.
          const INHERITED: bool = group_inherits(&[$(longhand_inherits!($($longhand_inherit)?)),*]);

          /// Resolves relative units against the sizing context.
          fn make_computed(&mut self, sizing: &SizingContext) {
            $(self.$longhand.make_computed(sizing);)*
          }
        }
      )*

      /// The computed style snapshot used during layout and rendering, in Blink's field groups:
      /// boxes that leave a group's values alone share one copy of the group.
      #[derive(Clone, Debug, PartialEq)]
      pub struct ComputedStyle {
        /// Custom properties in scope: their specified values and the `@property`
        /// rules that govern them.
        pub custom_properties: CustomProperties,
        /// Resolved BCP-47 language, inherited from the `lang` attribute. Drives
        /// locale-aware shaping (Han unification, line-breaking). Has no CSS property.
        pub lang: Option<Lang>,
        /// The inherited `lang` attribute's text where `lang` does not spell it, which `:lang()`
        /// matches as Blink's `Element::ComputeInheritedLanguage` keeps it.
        pub lang_text: Option<Arc<str>>,
        /// `display` before an out-of-flow or floating box blockified it, as Blink's
        /// `OriginalDisplay`.
        pub original_display: Display,
        $(
          $(#[doc = $group_doc])*
          pub $group: Rc<Stamped<$group_ty>>,
        )*
      }

      impl Default for ComputedStyle {
        fn default() -> Self {
          Self {
            custom_properties: Default::default(),
            lang: None,
            lang_text: None,
            original_display: Display::default(),
            $($group: Rc::default(),)*
          }
        }
      }

      impl ComputedStyle {
        $(
          #[doc = concat!("`", stringify!($group), "` to change in place, copied first when another box shares it.")]
          pub(crate) fn [<$group _mut>](&mut self) -> &mut $group_ty {
            Rc::make_mut(&mut self.$group).deref_mut()
          }
        )*

        /// `property`'s value, `None` for a logical-axis longhand, which has no field of its own.
        pub(in crate::style) fn value(&self, property: LonghandId) -> Option<&AnyValue> {
          Some(match property {
            $($(LonghandId::[<$longhand:camel>] => &self.$group.$longhand,)*)*
            $(LonghandId::[<$transient:camel>] => return None,)*
          })
        }

        /// [`Self::value`] to change in place.
        pub(in crate::style) fn value_mut(&mut self, property: LonghandId) -> Option<&mut AnyValue> {
          Some(match property {
            $($(LonghandId::[<$longhand:camel>] => &mut self.[<$group _mut>]().$longhand,)*)*
            $(LonghandId::[<$transient:camel>] => return None,)*
          })
        }

        /// Brings an interpolated value back into the range of `property`.
        pub(in crate::style) fn clamp_interpolated(&mut self, property: LonghandId) {
          match property {
            $($(LonghandId::[<$longhand:camel>] => {
              define_style!(@clamp_interpolated self.[<$group _mut>]().$longhand $(, $longhand_non_negative)?);
            })*)*
            $(LonghandId::[<$transient:camel>] => {})*
          }
        }

        /// Points each group still at its initial values to the computed one every such box
        /// shares.
        pub(in crate::style) fn share_computed_initial_groups(&mut self) {
          INITIAL_STYLE.with(|initial| {
            $(
              if Rc::ptr_eq(&self.$group, &initial.$group) {
                self.$group = COMPUTED_INITIAL_STYLE.with(|computed| Rc::clone(&computed.$group));
              }
            )*
          });
        }

        /// Resolves relative units in the groups this style owns alone. A shared group came
        /// from the parent or the computed initial style, which resolved it already.
        pub(in crate::style) fn make_computed_values(&mut self, sizing: &SizingContext) {
          $(
            if let Some(group) = Rc::get_mut(&mut self.$group) {
              group.make_computed(sizing);
            }
          )*
        }

        /// A copy that shares no group, for checking the shared groups against values resolved
        /// in full.
        #[cfg(debug_assertions)]
        pub(in crate::style) fn unshared(&self) -> Self {
          Self {
            $($group: Rc::new((*self.$group).clone()),)*
            ..self.clone()
          }
        }
      }

      /// A single specified declaration stored in a declaration block.
      #[allow(private_interfaces)]
      #[derive(Debug, Clone, PartialEq)]
      #[non_exhaustive]
      pub enum StyleDeclaration {
        $($(
          /// An explicit specified value for a non-shorthand property.
          [<$longhand:camel>]($longhand_ty),
        )*)*
        $(
          /// Logical-axis value, resolved to a physical side at apply time.
          [<$transient:camel>]($transient_ty),
        )*
        /// A custom property declaration such as `--token: value`.
        CustomProperty(String, String),
        /// A property value that must be resolved after `var()` substitution.
        Deferred(DeferredDeclaration),
        /// A CSS variable with the built-in utility scale as its fallback.
        VarRef(TwVarRef),
        /// A CSS-wide keyword targeting a longhand property.
        CssWideKeyword(LonghandId, CssWideKeyword),
        /// The `all` property, which sets every longhand but `direction` and `unicode-bidi`.
        All(CssWideKeyword),
      }

      impl ComputedStyle {
        /// Builds a child computed style inheriting from a parent: an inherited group is the
        /// parent's, a non-inherited one the initial one.
        pub(crate) fn from_parent(parent: &Self) -> Self {
          INITIAL_STYLE.with(|initial| Self {
            custom_properties: parent.custom_properties.inherited(),
            lang: parent.lang,
            lang_text: parent.lang_text.clone(),
            original_display: Display::default(),
            $(
              $group: Rc::clone(if $group_ty::INHERITED { &parent.$group } else { &initial.$group }),
            )*
          })
        }

        /// Whether a child that inherits nothing explicitly resolves the same against both, as
        /// Blink's `InheritedEqualIncludingInheritedVariables`.
        pub(crate) fn inherited_equal(&self, other: &Self) -> bool {
          self.custom_properties == other.custom_properties
            && self.lang == other.lang
            && self.lang_text == other.lang_text
            $(&& (!$group_ty::INHERITED || self.$group == other.$group))*
        }

        /// Whether the values only explicit inheritance reads match, as Blink's `NonInheritedEqual`.
        pub(crate) fn non_inherited_equal(&self, other: &Self) -> bool {
          self.original_display == other.original_display
            $(&& ($group_ty::INHERITED || self.$group == other.$group))*
        }

        /// Builds the style of an anonymous block box generated inside `parent`,
        /// resolved down to its used values like any other box's.
        pub(crate) fn for_anonymous(parent: &Self, sizing: &SizingContext) -> Self {
          let mut style = INITIAL_STYLE.with(|initial| Self {
            custom_properties: parent.custom_properties.inherited(),
            lang: parent.lang,
            lang_text: parent.lang_text.clone(),
            original_display: Display::default(),
            $(
              $group: share_group(
                $group_ty {
                  $($longhand: define_anonymous_default!(parent.$group.$longhand, define_style!(@default $($longhand_default)?) $(, inherit $longhand_inherit)? $(, anonymous $longhand_anonymous)?),)*
                },
                &parent.$group,
                &initial.$group,
              ),
            )*
          });

          // css 2.1 9.2.1.1: an anonymous box is a block container, and `display` starts
          // at its initial `inline`.
          style.base_data_mut().display.blockify();
          style.make_computed(sizing);
          // An anonymous block truncates as the box it stands in for, which clips for it.
          style.misc4_data_mut().text_overflow = if parent.clips_overflow() {
            parent.misc4_data.text_overflow.clone()
          } else {
            TextOverflow::Clip
          };
          // `continue` does not inherit, so an anonymous box clamps nothing itself.
          if style.misc_data.r#continue != Continue::Normal {
            style.misc_data_mut().r#continue = Continue::Normal;
          }
          style
        }
      }

      impl StyleDeclaration {
        /// The declaration in the range of the property it sets, `None` when the value is a
        /// literal outside it.
        pub(in crate::style) fn in_property_range(mut self) -> Option<Self> {
          let in_range = match &mut self {
            $($(
              Self::[<$longhand:camel>](_value) => {
                define_style!(@restrict _value $(, $longhand_non_negative)?)
              }
            )*)*
            $(
              Self::[<$transient:camel>](_value) => {
                define_style!(@restrict _value $(, $transient_non_negative)?)
              }
            )*
            _ => true,
          };
          in_range.then_some(self)
        }

        $($(
          define_style!(@builder $longhand, $longhand_ty $(, $longhand_builder)?);
        )*)*

        $(
          /// Returns a declaration for this property.
          pub fn $transient(value: $transient_ty) -> Self {
            Self::[<$transient:camel>](value)
          }
        )*

        $(
          /// The longhand declarations this shorthand value expands into.
          pub(crate) fn [<expand_ $shorthand>](value: $shorthand_ty) -> ParsedDeclarations {
            let mut declarations = ParsedDeclarations::new();

            Self::[<push_ $shorthand>](value, &mut declarations);
            declarations
          }

          fn [<push_ $shorthand>]($value: $shorthand_ty, $target_var: &mut ParsedDeclarations) $expand
        )*

        /// The value it sets its longhand to, when it has one of the longhand's type.
        pub(in crate::style) fn value_mut(&mut self) -> Option<&mut AnyValue> {
          Some(match self {
            $($(Self::[<$longhand:camel>](value) => value,)*)*
            $(Self::[<$transient:camel>](value) => value,)*
            _ => return None,
          })
        }

        /// The longhand this declaration targets.
        pub(crate) fn longhand_id(&self) -> LonghandId {
          match self {
            $($(Self::[<$longhand:camel>](..) => LonghandId::[<$longhand:camel>],)*)*
            $(Self::[<$transient:camel>](..) => LonghandId::[<$transient:camel>],)*
            Self::CustomProperty(..) | Self::Deferred(..) | Self::VarRef(..) | Self::All(..) => {
              unreachable!("custom, deferred and `all` declarations do not map to a single longhand")
            }
            Self::CssWideKeyword(id, _) => *id,
          }
        }

        pub(crate) fn affected_longhands(&self) -> PropertyMask {
          match self {
            Self::CssWideKeyword(id, _) => [*id].into_iter().collect(),
            Self::CustomProperty(..) => PropertyMask::default(),
            Self::All(..) => PropertyId::All.target_longhands(),
            Self::Deferred(deferred) => deferred.property.target_longhands(),
            Self::VarRef(var_ref) => var_ref.deferred.property.target_longhands(),
            _ => [self.longhand_id()].into_iter().collect(),
          }
        }

        /// Whether applying this declaration sets `longhand`.
        pub(crate) fn affects(&self, longhand: LonghandId) -> bool {
          match self {
            Self::CustomProperty(..) | Self::Deferred(..) | Self::VarRef(..) | Self::All(..) => {
              self.affected_longhands().contains(&longhand)
            }
            _ => self.longhand_id() == longhand,
          }
        }
      }

      impl ToCss for StyleDeclaration {
        fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
          match self {
            $($(
              Self::[<$longhand:camel>](value) => {
                dest.write_str(LonghandId::[<$longhand:camel>].css_name())?;
                dest.write_str(": ")?;
                value.to_css(dest)?;
                dest.write_str(";")
              }
            )*)*
            $(
              Self::[<$transient:camel>](value) => {
                dest.write_str(LonghandId::[<$transient:camel>].css_name())?;
                dest.write_str(": ")?;
                value.to_css(dest)?;
                dest.write_str(";")
              }
            )*
            Self::CustomProperty(name, value) => {
              write!(dest, "{}: {};", name, value)
            }
            Self::VarRef(var_ref) => var_ref.deferred.to_css(dest),
            Self::Deferred(deferred) => deferred.to_css(dest),
            Self::CssWideKeyword(id, keyword) => {
              write!(dest, "{}: {};", id.css_name(), keyword.name())
            }
            Self::All(keyword) => write!(dest, "all: {};", keyword.name()),
          }
        }
      }
    }
  };
}

define_style! {
  groups {
    /// Non-inherited fields Blink keeps on `ComputedStyleBase` itself rather than in a group.
    base_data: StyleBaseData {
      display: Display,
      position: Position,
      overflow_x: Overflow,
      overflow_y: Overflow,
      float: Float,
      clear: Clear,
      table_layout: TableLayout,
      vertical_align: VerticalAlign,
    }
    /// Blink's `box` field group: sizes, margins, padding, and border widths and styles.
    box_data: StyleBoxData {
      box_sizing: BoxSizing,
      width: Size where builder = manual where non_negative = true,
      height: Size where builder = manual where non_negative = true,
      max_width: MaxSize where non_negative = true,
      max_height: MaxSize where non_negative = true,
      min_width: Size where builder = manual where non_negative = true,
      min_height: Size where builder = manual where non_negative = true,
      padding_top: Length where non_negative = true = Length::zero(),
      padding_right: Length where non_negative = true = Length::zero(),
      padding_bottom: Length where non_negative = true = Length::zero(),
      padding_left: Length where non_negative = true = Length::zero(),
      margin_top: Length = Length::zero(),
      margin_right: Length = Length::zero(),
      margin_bottom: Length = Length::zero(),
      margin_left: Length = Length::zero(),
      justify_content: JustifyContent,
      align_items: AlignItems,
      z_index: ZIndex,
      border_top_width: LineWidth where non_negative = true,
      border_right_width: LineWidth where non_negative = true,
      border_bottom_width: LineWidth where non_negative = true,
      border_left_width: LineWidth where non_negative = true,
      border_top_style: BorderStyle,
      border_right_style: BorderStyle,
      border_bottom_style: BorderStyle,
      border_left_style: BorderStyle,
      box_decoration_break: BoxDecorationBreak,
      baseline_source: BaselineSource,
    }
    /// Blink's `surround` field group: insets, corner radii, and border colors.
    surround_data: StyleSurroundData {
      aspect_ratio: AspectRatio,
      top: Length,
      right: Length,
      bottom: Length,
      left: Length,
      border_top_left_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      border_top_right_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      border_bottom_right_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      border_bottom_left_radius: SpacePair<Length> where anonymous = true where non_negative = true = SpacePair::from_single(Length::zero()),
      corner_top_left_shape: Superellipse where anonymous = true,
      corner_top_right_shape: Superellipse where anonymous = true,
      corner_bottom_right_shape: Superellipse where anonymous = true,
      corner_bottom_left_shape: Superellipse where anonymous = true,
      border_top_color: ColorInput,
      border_right_color: ColorInput,
      border_bottom_color: ColorInput,
      border_left_color: ColorInput,
    }
    /// Blink's `background` field group.
    background_data: StyleBackgroundData {
      background_image: Option<BackgroundImages> where anonymous = true,
      background_position: PositionValues where anonymous = true,
      background_size: BackgroundSizes where anonymous = true,
      background_repeat: BackgroundRepeats where anonymous = true,
      background_blend_mode: BlendModes where anonymous = true,
      background_color: ColorInput where anonymous = true = ColorInput::transparent(),
      background_clip: BackgroundClip where anonymous = true,
      background_origin: BackgroundOrigin,
    }
    /// Blink's `visual` field group.
    visual_data: StyleVisualData {
      text_decoration_line: Option<TextDecorationLines>,
    }
    /// Blink's `svg` field group, where it keeps `opacity` and `transform` for SVG to read.
    svg_data: StyleSvgData {
      opacity: PercentageNumber,
      transform: Option<Transforms>,
      transform_origin: PositionValue
        where parse = PositionValue::parse_origin
        = PositionValue::center(),
      alignment_baseline: AlignmentBaseline,
      mask_type: MaskType,
      vector_effect: VectorEffect,
    }
    /// Blink's `svg->geometry` field group: the lengths and path SVG shapes are laid out from.
    svg_geometry_data: StyleSvgGeometryData {
      x: Length where mode = SvgAttribute = Length::zero(),
      y: Length where mode = SvgAttribute = Length::zero(),
      cx: Length where mode = SvgAttribute = Length::zero(),
      cy: Length where mode = SvgAttribute = Length::zero(),
      r: Length where non_negative = true where mode = SvgAttribute = Length::zero(),
      rx: Length where non_negative = true where mode = SvgAttribute = Length::Auto,
      ry: Length where non_negative = true where mode = SvgAttribute = Length::Auto,
      d: SvgPath,
    }
    /// Blink's `svg->stop` field group.
    svg_stop_data: StyleSvgStopData {
      stop_color: ColorInput = ColorInput::Value(AbsoluteColor::BLACK),
      stop_opacity: PercentageNumber,
    }
    /// Blink's `svg->svgmisc` field group.
    svg_misc_data: StyleSvgMiscData {
      baseline_shift: BaselineShift,
      flood_color: ColorInput = ColorInput::Value(AbsoluteColor::BLACK),
      flood_opacity: PercentageNumber,
      lighting_color: ColorInput = ColorInput::Value(AbsoluteColor::WHITE),
    }
    /// Blink's `misc` field group: its rarely set non-inherited fields under eight bits.
    misc_data: StyleMiscData {
      flex_direction: FlexDirection,
      box_orient: BoxOrient,
      justify_self: AlignItems,
      align_content: JustifyContent,
      justify_items: AlignItems,
      align_self: AlignItems,
      flex_wrap: FlexWrap,
      outline_style: BorderStyle,
      object_fit: ObjectFit where anonymous = true,
      r#continue: Continue where anonymous = true,
      unicode_bidi: UnicodeBidi,
      text_decoration_style: TextDecorationStyle,
      break_before: BreakBetween,
      break_after: BreakBetween,
      break_inside: BreakInside,
      contain: Contain,
      container_type: ContainerType,
      container_name: ContainerName,
      isolation: Isolation,
      mix_blend_mode: BlendMode,
    }
    /// Blink's `misc->misc1` field group, which Blink nests in `misc`.
    misc1_data: StyleMisc1Data {
      animation_delay: AnimationDurations,
      animation_direction: AnimationDirections,
      animation_duration: AnimationDurations where non_negative = true,
      animation_fill_mode: AnimationFillModes,
      animation_iteration_count: AnimationIterationCounts,
      animation_name: AnimationNames,
      animation_play_state: AnimationPlayStates,
      animation_timing_function: AnimationTimingFunctions,
      backdrop_filter: Filters,
      box_shadow: Option<BoxShadows>,
      clip_path: Option<BasicShape>,
      column_gap: Gap,
      content: ContentValue,
      counter_increment: CounterIncrement,
      counter_reset: CounterReset,
      counter_set: CounterSet,
      filter: Filters,
      flex_basis: Option<FlexBasis>,
      flex_grow: Option<FlexGrow>,
      page: PageName,
    }
    /// Blink's `misc->misc2` field group, which Blink nests in `misc`.
    misc2_data: StyleMisc2Data {
      flex_line_count: FlexLineCount,
      flex_shrink: Option<FlexGrow>,
      grid_auto_columns: Option<GridTrackSizes>,
      grid_auto_flow: GridAutoFlow,
      grid_auto_rows: Option<GridTrackSizes>,
      grid_column_end: GridPlacement,
      grid_column_start: GridPlacement,
      grid_row_end: GridPlacement,
      grid_row_start: GridPlacement,
      grid_template_areas: Option<GridTemplateAreas>,
      grid_template_columns: Option<GridTemplateComponents>,
      grid_template_rows: Option<GridTemplateComponents>,
      mask_clip: MaskBoxes,
      mask_composite: CompositeOperators,
      mask_image: Option<BackgroundImages>,
      mask_origin: MaskBoxes,
      mask_position: PositionValues,
      mask_repeat: BackgroundRepeats,
      mask_size: BackgroundSizes,
    }
    /// Blink's `misc->misc3` field group, which Blink nests in `misc`.
    misc3_data: StyleMisc3Data {
      appearance: Appearance,
      max_lines: MaxLines where anonymous = true,
      object_position: PositionValue where anonymous = true = PositionValue::center(),
      offset_anchor: OffsetAnchor,
      offset_distance: Length,
      offset_path: Option<OffsetPath>,
      offset_position: OffsetPosition,
      offset_rotate: OffsetRotate,
      order: Order,
      outline_color: ColorInput,
      outline_offset: Length,
      outline_width: LineWidth where non_negative = true,
      rotate: Option<Angle>,
      row_gap: Gap,
      scale: Option<SpacePair<PercentageNumber>>,
      text_decoration_color: ColorInput,
      text_decoration_inset: TextDecorationInset,
      text_decoration_thickness: TextDecorationThickness,
    }
    /// Blink's `misc->misc4` field group, which Blink nests in `misc`.
    misc4_data: StyleMisc4Data {
      text_overflow: TextOverflow where anonymous = true,
      translate: Option<SpacePair<Length>> where parse = parse_translate_property,
    }
    /// Blink's `inherited` field group, plus the inherited fields Blink keeps on `ComputedStyleBase` itself.
    inherited_data: StyleInheritedData {
      text_transform: TextTransform where inherit = true,
      font_style: FontStyle where inherit = true,
      font_stretch: FontStretch where inherit = true,
      color: ColorInput where inherit = true,
      color_scheme: ColorSchemes where inherit = true,
      font_size: FontSize where inherit = true where non_negative = true,
      font_family: FontFamily where inherit = true,
      line_height: LineHeight where inherit = true where non_negative = true,
      font_weight: FontWeight where inherit = true,
      font_variation_settings: FontVariationSettings where inherit = true,
      font_feature_settings: FontFeatureSettings where inherit = true,
      font_variant_ligatures: FontVariantLigatures where inherit = true,
      font_variant_numeric: FontVariantNumeric where inherit = true,
      font_variant_east_asian: FontVariantEastAsian where inherit = true,
      font_variant_caps: FontVariantCaps where inherit = true,
      font_variant_position: FontVariantPosition where inherit = true,
      font_kerning: FontKerning where inherit = true,
      font_optical_sizing: FontOpticalSizing where inherit = true,
      font_language_override: FontLanguageOverride where inherit = true,
      font_synthesis_weight: FontSynthesic where inherit = true,
      font_synthesis_style: FontSynthesic where inherit = true,
      font_synthesis_small_caps: FontSynthesic where inherit = true,
      text_align: TextAlign where inherit = true,
      text_align_last: TextAlignLast where inherit = true,
      letter_spacing: Length where inherit = true where parse = Length::parse_spacing,
      word_spacing: Length where inherit = true where parse = Length::parse_spacing,
      white_space_collapse: WhiteSpaceCollapse where inherit = true,
      text_wrap_mode: TextWrapMode where inherit = true,
      text_wrap_style: TextWrapStyle where inherit = true,
      direction: Direction where inherit = true,
      visibility: Visibility where inherit = true,
      caption_side: CaptionSide where inherit = true,
      border_collapse: BorderCollapse where inherit = true,
      empty_cells: EmptyCells where inherit = true,
      border_spacing: BorderSpacing where inherit = true,
      list_style_position: ListStylePosition where inherit = true,
    }
    /// Blink's `misc-inherited` field group: its rarely set inherited fields under eight bits.
    misc_inherited_data: StyleMiscInheritedData {
      accent_color: AccentColor where inherit = true,
      stroke_linejoin: LineJoin where inherit = true,
      text_underline_position: TextUnderlinePosition where inherit = true,
      text_decoration_skip_ink: TextDecorationSkipInk where inherit = true,
      image_rendering: ImageScalingAlgorithm where inherit = true,
      overflow_wrap: OverflowWrap where inherit = true,
      word_break: WordBreak where inherit = true,
      line_break: LineBreak where inherit = true,
      hyphens: Hyphens where inherit = true,
      text_justify: TextJustify where inherit = true,
      clip_rule: FillRule where inherit = true,
    }
    /// Blink's `misc-inherited->misc-inherited1` field group, which Blink nests in `misc-inherited`.
    misc_inherited1_data: StyleMiscInherited1Data {
      block_ellipsis: BlockEllipsis where inherit = true,
      hyphenate_character: HyphenateCharacter where inherit = true,
      list_style_image: ListStyleImage where inherit = true,
      list_style_type: ListStyleType where inherit = true,
      orphans: MinLines where inherit = true,
      tab_size: TabSize where inherit = true,
      text_fit: TextFit where inherit = true,
      text_indent: TextIndent where inherit = true,
      text_shadow: Option<TextShadows> where inherit = true,
      text_underline_offset: TextUnderlineOffset where inherit = true,
      webkit_text_fill_color: Option<ColorInput> where inherit = true,
      webkit_text_stroke_color: Option<ColorInput> where inherit = true,
      webkit_text_stroke_width: Option<Length>
        where inherit = true
        where non_negative = true
        where parse = parse_line_width_length,
      widows: MinLines where inherit = true,
    }
    /// Blink's `svginherited` field group.
    svg_inherited_data: StyleSvgInheritedData {
      color_interpolation: ColorInterpolation where inherit = true,
      color_interpolation_filters: ColorInterpolation where inherit = true = ColorInterpolation::LinearRgb,
      dominant_baseline: DominantBaseline where inherit = true,
      fill_rule: FillRule where inherit = true,
      paint_order: PaintOrder where inherit = true,
      shape_rendering: ShapeRendering where inherit = true,
      text_anchor: TextAnchor where inherit = true,
    }
    /// Blink's `svginherited->fill` field group.
    svg_fill_data: StyleSvgFillData {
      fill: SvgPaint where inherit = true = SvgPaint::Color(ColorInput::Value(AbsoluteColor::BLACK)),
      fill_opacity: PercentageNumber where inherit = true,
    }
    /// Blink's `svginherited->stroke` field group, but for `stroke-linejoin`, which `misc_inherited_data` keeps.
    svg_stroke_data: StyleSvgStrokeData {
      stroke: SvgPaint where inherit = true = SvgPaint::None,
      stroke_width: Length where inherit = true where non_negative = true where mode = SvgAttribute = Length::Px(1.0),
      stroke_opacity: PercentageNumber where inherit = true,
      stroke_dasharray: Option<StrokeDasharray> where inherit = true,
      stroke_dashoffset: Length where inherit = true where mode = SvgAttribute = Length::zero(),
      stroke_linecap: LineCap where inherit = true,
      stroke_miterlimit: StrokeMiterlimit where inherit = true,
    }
    /// Blink's `svginherited->resources` field group.
    svg_resources_data: StyleSvgResourcesData {
      marker_start: Option<SvgResource> where inherit = true,
      marker_mid: Option<SvgResource> where inherit = true,
      marker_end: Option<SvgResource> where inherit = true,
    }
  }
  transient_longhands {
    margin_inline_start: Length => (box_data.margin_left, box_data.margin_right),
    margin_inline_end: Length => (box_data.margin_right, box_data.margin_left),
    padding_inline_start: Length where non_negative = true => (box_data.padding_left, box_data.padding_right),
    padding_inline_end: Length where non_negative = true => (box_data.padding_right, box_data.padding_left),
    inset_inline_start: Length => (surround_data.left, surround_data.right),
    inset_inline_end: Length => (surround_data.right, surround_data.left),
    border_inline_start_width: LineWidth where non_negative = true => (box_data.border_left_width, box_data.border_right_width),
    border_inline_end_width: LineWidth where non_negative = true => (box_data.border_right_width, box_data.border_left_width),
    border_inline_start_style: BorderStyle => (box_data.border_left_style, box_data.border_right_style),
    border_inline_end_style: BorderStyle => (box_data.border_right_style, box_data.border_left_style),
    border_inline_start_color: ColorInput => (surround_data.border_left_color, surround_data.border_right_color),
    border_inline_end_color: ColorInput => (surround_data.border_right_color, surround_data.border_left_color),
    border_start_start_radius: SpacePair<Length> where non_negative = true => (surround_data.border_top_left_radius, surround_data.border_top_right_radius),
    border_start_end_radius: SpacePair<Length> where non_negative = true => (surround_data.border_top_right_radius, surround_data.border_top_left_radius),
    border_end_start_radius: SpacePair<Length> where non_negative = true => (surround_data.border_bottom_left_radius, surround_data.border_bottom_right_radius),
    border_end_end_radius: SpacePair<Length> where non_negative = true => (surround_data.border_bottom_right_radius, surround_data.border_bottom_left_radius),
  }
  shorthands {
    list_style: ListStyleShorthand => [ListStyleType, ListStylePosition, ListStyleImage] |value, target| {
      target.push(StyleDeclaration::list_style_type(value.style_type));
      target.push(StyleDeclaration::list_style_position(value.position));
      target.push(StyleDeclaration::list_style_image(value.image));
    },
    marker: Option<SvgResource> => [MarkerStart, MarkerMid, MarkerEnd] |value, target| {
      target.push(StyleDeclaration::marker_start(value.clone()));
      target.push(StyleDeclaration::marker_mid(value.clone()));
      target.push(StyleDeclaration::marker_end(value));
    },
    offset: OffsetShorthand => [OffsetPosition, OffsetPath, OffsetDistance, OffsetRotate, OffsetAnchor] |value, target| {
      target.push(StyleDeclaration::offset_position(value.position));
      target.push(StyleDeclaration::offset_path(value.path));
      target.push(StyleDeclaration::offset_distance(value.distance));
      target.push(StyleDeclaration::offset_rotate(value.rotate));
      target.push(StyleDeclaration::offset_anchor(value.anchor));
    },
    animation: Animations => [AnimationName, AnimationDuration, AnimationDelay, AnimationTimingFunction, AnimationIterationCount, AnimationDirection, AnimationFillMode, AnimationPlayState] |value, target| {
      target.push(StyleDeclaration::animation_duration(value.iter().map(|animation| animation.duration.clone()).collect()));
      target.push(StyleDeclaration::animation_delay(value.iter().map(|animation| animation.delay.clone()).collect()));
      target.push(StyleDeclaration::animation_timing_function(
        value
          .iter()
          .map(|animation| animation.timing_function)
          .collect(),
      ));
      target.push(StyleDeclaration::animation_iteration_count(
        value
          .iter()
          .map(|animation| animation.iteration_count)
          .collect(),
      ));
      target.push(StyleDeclaration::animation_direction(
        value.iter().map(|animation| animation.direction).collect(),
      ));
      target.push(StyleDeclaration::animation_fill_mode(
        value.iter().map(|animation| animation.fill_mode).collect(),
      ));
      target.push(StyleDeclaration::animation_play_state(
        value.iter().map(|animation| animation.play_state).collect(),
      ));
      target.push(StyleDeclaration::animation_name(value.into_iter().map(|animation| animation.name).collect()));
    },
    padding: Sides<Length> => [PaddingTop, PaddingRight, PaddingBottom, PaddingLeft] |value, target| {
      push_four_side_declarations!(
        target,
        value.0,
        padding_top,
        padding_right,
        padding_bottom,
        padding_left
      );
    },
    padding_inline: SpacePair<Length> => [PaddingInlineStart, PaddingInlineEnd] |value, target| {
      push_axis_declarations!(target, value, padding_inline_start, padding_inline_end);
    },
    padding_block: SpacePair<Length> => [PaddingTop, PaddingBottom] |value, target| {
      push_axis_declarations!(target, value, padding_top, padding_bottom);
    },
    // The block-axis and size logical properties map as in `writing-mode: horizontal-tb`, the
    // only writing mode takumi lays out.
    padding_block_start: Length => [PaddingTop] |value, target| {
      target.push(StyleDeclaration::padding_top(value));
    },
    padding_block_end: Length => [PaddingBottom] |value, target| {
      target.push(StyleDeclaration::padding_bottom(value));
    },
    margin: Sides<Length> => [MarginTop, MarginRight, MarginBottom, MarginLeft] |value, target| {
      push_four_side_declarations!(
        target,
        value.0,
        margin_top,
        margin_right,
        margin_bottom,
        margin_left
      );
    },
    margin_inline: SpacePair<Length> => [MarginInlineStart, MarginInlineEnd] |value, target| {
      push_axis_declarations!(target, value, margin_inline_start, margin_inline_end);
    },
    margin_block: SpacePair<Length> => [MarginTop, MarginBottom] |value, target| {
      push_axis_declarations!(target, value, margin_top, margin_bottom);
    },
    margin_block_start: Length => [MarginTop] |value, target| {
      target.push(StyleDeclaration::margin_top(value));
    },
    margin_block_end: Length => [MarginBottom] |value, target| {
      target.push(StyleDeclaration::margin_bottom(value));
    },
    inset: Sides<Length> => [Top, Right, Bottom, Left] |value, target| {
      push_four_side_declarations!(target, value.0, top, right, bottom, left);
    },
    inset_inline: SpacePair<Length> => [InsetInlineStart, InsetInlineEnd] |value, target| {
      push_axis_declarations!(target, value, inset_inline_start, inset_inline_end);
    },
    inset_block: SpacePair<Length> => [Top, Bottom] |value, target| {
      push_axis_declarations!(target, value, top, bottom);
    },
    inset_block_start: Length => [Top] |value, target| {
      target.push(StyleDeclaration::top(value));
    },
    inset_block_end: Length => [Bottom] |value, target| {
      target.push(StyleDeclaration::bottom(value));
    },
    inline_size: Size => [Width] |value, target| {
      target.push(StyleDeclaration::width(value));
    },
    block_size: Size => [Height] |value, target| {
      target.push(StyleDeclaration::height(value));
    },
    min_inline_size: Size => [MinWidth] |value, target| {
      target.push(StyleDeclaration::min_width(value));
    },
    min_block_size: Size => [MinHeight] |value, target| {
      target.push(StyleDeclaration::min_height(value));
    },
    max_inline_size: MaxSize => [MaxWidth] |value, target| {
      target.push(StyleDeclaration::max_width(value));
    },
    max_block_size: MaxSize => [MaxHeight] |value, target| {
      target.push(StyleDeclaration::max_height(value));
    },
    mask: MaskLayers => [MaskImage, MaskPosition, MaskSize, MaskRepeat, MaskClip, MaskOrigin, MaskComposite] |value, target| {
      target.push(StyleDeclaration::mask_clip(
        value.iter().map(|layer| layer.clip).collect(),
      ));
      target.push(StyleDeclaration::mask_origin(
        value.iter().map(|layer| layer.origin).collect(),
      ));
      target.push(StyleDeclaration::mask_composite(
        value.iter().map(|layer| layer.composite).collect(),
      ));
      target.push(StyleDeclaration::mask_position(
        value.iter().map(|background| background.position.clone()).collect(),
      ));
      target.push(StyleDeclaration::mask_size(
        value.iter().map(|background| background.size.clone()).collect(),
      ));
      target.push(StyleDeclaration::mask_repeat(
        value.iter().map(|background| background.repeat).collect(),
      ));
      target.push(StyleDeclaration::mask_image(Some(
        value
          .into_iter()
          .map(|background| background.image)
          .collect(),
      )));
    },
    gap: SpacePair<Gap> => [RowGap, ColumnGap] |value, target| {
      push_axis_declarations!(target, value, row_gap, column_gap);
    },
    container: Container => [ContainerName, ContainerType] |value, target| {
      target.push(StyleDeclaration::container_name(value.name));
      target.push(StyleDeclaration::container_type(value.container_type));
    },
    flex_flow: FlexFlow => [FlexDirection, FlexWrap] |value, target| {
      target.push(StyleDeclaration::flex_direction(value.direction));
      target.push(StyleDeclaration::flex_wrap(value.wrap));
    },
    box_pack: BoxPack => [JustifyContent] |value, target| {
      target.push(StyleDeclaration::justify_content(value.into()));
    },
    box_align: BoxAlign => [AlignItems] |value, target| {
      target.push(StyleDeclaration::align_items(value.into()));
    },
    flex: Flex => [FlexGrow, FlexShrink, FlexBasis] |value, target| {
      target.push(StyleDeclaration::flex_grow(Some(FlexGrow(value.grow))));
      target.push(StyleDeclaration::flex_shrink(Some(FlexGrow(value.shrink))));
      target.push(StyleDeclaration::flex_basis(Some(value.basis)));
    },
    place_items: PlaceItems => [AlignItems, JustifyItems] |value, target| {
      target.push(StyleDeclaration::align_items(value.align));
      target.push(StyleDeclaration::justify_items(value.justify));
    },
    place_content: PlaceContent => [AlignContent, JustifyContent] |value, target| {
      target.push(StyleDeclaration::align_content(value.align));
      target.push(StyleDeclaration::justify_content(value.justify));
    },
    place_self: PlaceSelf => [AlignSelf, JustifySelf] |value, target| {
      target.push(StyleDeclaration::align_self(value.align));
      target.push(StyleDeclaration::justify_self(value.justify));
    },
    grid_column: GridLine => [GridColumnStart, GridColumnEnd] |value, target| {
      target.push(StyleDeclaration::grid_column_start(value.start));
      target.push(StyleDeclaration::grid_column_end(value.end));
    },
    grid_row: GridLine => [GridRowStart, GridRowEnd] |value, target| {
      target.push(StyleDeclaration::grid_row_start(value.start));
      target.push(StyleDeclaration::grid_row_end(value.end));
    },
    grid_template: GridTemplate => [GridTemplateRows, GridTemplateColumns, GridTemplateAreas] |value, target| {
      target.push(StyleDeclaration::grid_template_rows(value.rows));
      target.push(StyleDeclaration::grid_template_columns(value.columns));
      target.push(StyleDeclaration::grid_template_areas(value.areas));
    },
    grid: Grid => [GridTemplateRows, GridTemplateColumns, GridTemplateAreas, GridAutoFlow, GridAutoRows, GridAutoColumns] |value, target| {
      target.push(StyleDeclaration::grid_template_rows(value.template.rows));
      target.push(StyleDeclaration::grid_template_columns(value.template.columns));
      target.push(StyleDeclaration::grid_template_areas(value.template.areas));
      target.push(StyleDeclaration::grid_auto_flow(value.auto_flow));
      target.push(StyleDeclaration::grid_auto_rows(value.auto_rows));
      target.push(StyleDeclaration::grid_auto_columns(value.auto_columns));
    },
    grid_area: GridArea => [GridRowStart, GridColumnStart, GridRowEnd, GridColumnEnd] |value, target| {
      target.push(StyleDeclaration::grid_row_start(value.row_start));
      target.push(StyleDeclaration::grid_column_start(value.column_start));
      target.push(StyleDeclaration::grid_row_end(value.row_end));
      target.push(StyleDeclaration::grid_column_end(value.column_end));
    },
    border_radius: BorderRadius => [BorderTopLeftRadius, BorderTopRightRadius, BorderBottomRightRadius, BorderBottomLeftRadius] |value, target| {
      push_four_side_declarations!(
        target,
        value.0.0,
        border_top_left_radius,
        border_top_right_radius,
        border_bottom_right_radius,
        border_bottom_left_radius
      );
    },
    corner_shape: Sides<Superellipse> => [CornerTopLeftShape, CornerTopRightShape, CornerBottomRightShape, CornerBottomLeftShape] |value, target| {
      push_four_side_declarations!(
        target,
        value.0,
        corner_top_left_shape,
        corner_top_right_shape,
        corner_bottom_right_shape,
        corner_bottom_left_shape
      );
    },
    border_width: Sides<LineWidth> => [BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth] |value, target| {
      push_four_side_declarations!(
        target,
        value.0,
        border_top_width,
        border_right_width,
        border_bottom_width,
        border_left_width
      );
    },
    border_inline_width: SpacePair<LineWidth> => [BorderInlineStartWidth, BorderInlineEndWidth] |value, target| {
      push_axis_declarations!(
        target,
        value,
        border_inline_start_width,
        border_inline_end_width
      );
    },
    border_inline_style: SpacePair<BorderStyle> => [BorderInlineStartStyle, BorderInlineEndStyle] |value, target| {
      push_axis_declarations!(
        target,
        value,
        border_inline_start_style,
        border_inline_end_style
      );
    },
    border_inline_color: SpacePair<ColorInput> => [BorderInlineStartColor, BorderInlineEndColor] |value, target| {
      push_axis_declarations!(
        target,
        value,
        border_inline_start_color,
        border_inline_end_color
      );
    },
    border_block_style: SpacePair<BorderStyle> => [BorderTopStyle, BorderBottomStyle] |value, target| {
      push_axis_declarations!(target, value, border_top_style, border_bottom_style);
    },
    border_block_color: SpacePair<ColorInput> => [BorderTopColor, BorderBottomColor] |value, target| {
      push_axis_declarations!(target, value, border_top_color, border_bottom_color);
    },
    border_block_start_width: LineWidth => [BorderTopWidth] |value, target| {
      target.push(StyleDeclaration::border_top_width(value));
    },
    border_block_end_width: LineWidth => [BorderBottomWidth] |value, target| {
      target.push(StyleDeclaration::border_bottom_width(value));
    },
    border_block_start_style: BorderStyle => [BorderTopStyle] |value, target| {
      target.push(StyleDeclaration::border_top_style(value));
    },
    border_block_end_style: BorderStyle => [BorderBottomStyle] |value, target| {
      target.push(StyleDeclaration::border_bottom_style(value));
    },
    border_block_start_color: ColorInput => [BorderTopColor] |value, target| {
      target.push(StyleDeclaration::border_top_color(value));
    },
    border_block_end_color: ColorInput => [BorderBottomColor] |value, target| {
      target.push(StyleDeclaration::border_bottom_color(value));
    },
    border_block_width: SpacePair<LineWidth> => [BorderTopWidth, BorderBottomWidth] |value, target| {
      push_axis_declarations!(
        target,
        value,
        border_top_width,
        border_bottom_width
      );
    },
    border: Border => [BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth, BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle, BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor] |value, target| {
      target.push(StyleDeclaration::border_top_width(value.width.clone()));
      target.push(StyleDeclaration::border_right_width(value.width.clone()));
      target.push(StyleDeclaration::border_bottom_width(value.width.clone()));
      target.push(StyleDeclaration::border_left_width(value.width));
      target.push(StyleDeclaration::border_top_style(value.style));
      target.push(StyleDeclaration::border_right_style(value.style));
      target.push(StyleDeclaration::border_bottom_style(value.style));
      target.push(StyleDeclaration::border_left_style(value.style));
      target.push(StyleDeclaration::border_top_color(value.color.clone()));
      target.push(StyleDeclaration::border_right_color(value.color.clone()));
      target.push(StyleDeclaration::border_bottom_color(value.color.clone()));
      target.push(StyleDeclaration::border_left_color(value.color));
    },
    border_top: Border => [BorderTopWidth, BorderTopStyle, BorderTopColor] |value, target| {
      target.push(StyleDeclaration::border_top_width(value.width));
      target.push(StyleDeclaration::border_top_style(value.style));
      target.push(StyleDeclaration::border_top_color(value.color));
    },
    border_right: Border => [BorderRightWidth, BorderRightStyle, BorderRightColor] |value, target| {
      target.push(StyleDeclaration::border_right_width(value.width));
      target.push(StyleDeclaration::border_right_style(value.style));
      target.push(StyleDeclaration::border_right_color(value.color));
    },
    border_bottom: Border => [BorderBottomWidth, BorderBottomStyle, BorderBottomColor] |value, target| {
      target.push(StyleDeclaration::border_bottom_width(value.width));
      target.push(StyleDeclaration::border_bottom_style(value.style));
      target.push(StyleDeclaration::border_bottom_color(value.color));
    },
    border_left: Border => [BorderLeftWidth, BorderLeftStyle, BorderLeftColor] |value, target| {
      target.push(StyleDeclaration::border_left_width(value.width));
      target.push(StyleDeclaration::border_left_style(value.style));
      target.push(StyleDeclaration::border_left_color(value.color));
    },
    border_inline: Border => [BorderInlineStartWidth, BorderInlineEndWidth, BorderInlineStartStyle, BorderInlineEndStyle, BorderInlineStartColor, BorderInlineEndColor] |value, target| {
      target.push(StyleDeclaration::border_inline_start_width(value.width.clone()));
      target.push(StyleDeclaration::border_inline_end_width(value.width));
      target.push(StyleDeclaration::border_inline_start_style(value.style));
      target.push(StyleDeclaration::border_inline_end_style(value.style));
      target.push(StyleDeclaration::border_inline_start_color(value.color.clone()));
      target.push(StyleDeclaration::border_inline_end_color(value.color));
    },
    border_inline_start: Border => [BorderInlineStartWidth, BorderInlineStartStyle, BorderInlineStartColor] |value, target| {
      target.push(StyleDeclaration::border_inline_start_width(value.width));
      target.push(StyleDeclaration::border_inline_start_style(value.style));
      target.push(StyleDeclaration::border_inline_start_color(value.color));
    },
    border_inline_end: Border => [BorderInlineEndWidth, BorderInlineEndStyle, BorderInlineEndColor] |value, target| {
      target.push(StyleDeclaration::border_inline_end_width(value.width));
      target.push(StyleDeclaration::border_inline_end_style(value.style));
      target.push(StyleDeclaration::border_inline_end_color(value.color));
    },
    border_block: Border => [BorderTopWidth, BorderBottomWidth, BorderTopStyle, BorderBottomStyle, BorderTopColor, BorderBottomColor] |value, target| {
      target.push(StyleDeclaration::border_top_width(value.width.clone()));
      target.push(StyleDeclaration::border_bottom_width(value.width));
      target.push(StyleDeclaration::border_top_style(value.style));
      target.push(StyleDeclaration::border_bottom_style(value.style));
      target.push(StyleDeclaration::border_top_color(value.color.clone()));
      target.push(StyleDeclaration::border_bottom_color(value.color));
    },
    border_block_start: Border => [BorderTopWidth, BorderTopStyle, BorderTopColor] |value, target| {
      target.push(StyleDeclaration::border_top_width(value.width));
      target.push(StyleDeclaration::border_top_style(value.style));
      target.push(StyleDeclaration::border_top_color(value.color));
    },
    border_block_end: Border => [BorderBottomWidth, BorderBottomStyle, BorderBottomColor] |value, target| {
      target.push(StyleDeclaration::border_bottom_width(value.width));
      target.push(StyleDeclaration::border_bottom_style(value.style));
      target.push(StyleDeclaration::border_bottom_color(value.color));
    },
    border_style: Sides<BorderStyle> => [BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle] |value, target| {
      push_four_side_declarations!(
        target,
        value.0,
        border_top_style,
        border_right_style,
        border_bottom_style,
        border_left_style
      );
    },
    border_color: Sides<ColorInput> => [BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor] |value, target| {
      push_four_side_declarations!(
        target,
        value.0,
        border_top_color,
        border_right_color,
        border_bottom_color,
        border_left_color
      );
    },
    outline: Border => [OutlineWidth, OutlineStyle, OutlineColor] |value, target| {
      target.push(StyleDeclaration::outline_width(value.width));
      target.push(StyleDeclaration::outline_style(value.style));
      target.push(StyleDeclaration::outline_color(value.color));
    },
    overflow: SpacePair<Overflow> => [OverflowX, OverflowY] |value, target| {
      push_axis_declarations!(target, value, overflow_x, overflow_y);
    },
    overflow_inline: Overflow => [OverflowX] |value, target| {
      target.push(StyleDeclaration::overflow_x(value));
    },
    overflow_block: Overflow => [OverflowY] |value, target| {
      target.push(StyleDeclaration::overflow_y(value));
    },
    background: Backgrounds => [BackgroundImage, BackgroundPosition, BackgroundSize, BackgroundRepeat, BackgroundColor, BackgroundClip, BackgroundOrigin] |value, target| {
      target.push(StyleDeclaration::background_position(
        value.iter().map(|background| background.position.clone()).collect(),
      ));
      target.push(StyleDeclaration::background_size(
        value.iter().map(|background| background.size.clone()).collect(),
      ));
      target.push(StyleDeclaration::background_repeat(
        value.iter().map(|background| background.repeat).collect(),
      ));
      target.push(StyleDeclaration::background_color(
        value
          .iter()
          .filter_map(|background| background.color.clone())
          .next_back()
          .unwrap_or(ColorInput::transparent()),
      ));
      target.push(StyleDeclaration::background_clip(
        value
          .last()
          .map(|background| background.clip)
          .unwrap_or_default(),
      ));
      target.push(StyleDeclaration::background_origin(
        value
          .last()
          .map(|background| background.origin)
          .unwrap_or_default(),
      ));
      target.push(StyleDeclaration::background_image(Some(
        value
          .into_iter()
          .map(|background| background.image)
          .collect(),
      )));
    },
    font_synthesis: FontSynthesis => [FontSynthesisWeight, FontSynthesisStyle, FontSynthesisSmallCaps] |value, target| {
      target.push(StyleDeclaration::font_synthesis_weight(value.weight));
      target.push(StyleDeclaration::font_synthesis_style(value.style));
      target.push(StyleDeclaration::font_synthesis_small_caps(value.small_caps));
    },
    font: FontShorthand => [FontStyle, FontVariantLigatures, FontVariantCaps, FontVariantNumeric, FontVariantEastAsian, FontVariantPosition, FontWeight, FontStretch, FontSize, LineHeight, FontFamily, FontOpticalSizing, FontKerning, FontFeatureSettings, FontVariationSettings, FontLanguageOverride] |value, target| {
      target.push(StyleDeclaration::font_style(value.style));
      target.push(StyleDeclaration::font_variant_ligatures(FontVariantLigatures::default()));
      target.push(StyleDeclaration::font_variant_caps(value.caps));
      target.push(StyleDeclaration::font_variant_numeric(FontVariantNumeric::default()));
      target.push(StyleDeclaration::font_variant_east_asian(FontVariantEastAsian::default()));
      target.push(StyleDeclaration::font_variant_position(FontVariantPosition::default()));
      target.push(StyleDeclaration::font_weight(value.weight));
      target.push(StyleDeclaration::font_stretch(value.stretch));
      target.push(StyleDeclaration::font_size(value.size));
      target.push(StyleDeclaration::line_height(value.line_height));
      target.push(StyleDeclaration::font_family(value.family));
      target.push(StyleDeclaration::font_optical_sizing(FontOpticalSizing::default()));
      target.push(StyleDeclaration::font_kerning(FontKerning::default()));
      target.push(StyleDeclaration::font_feature_settings(FontFeatureSettings::default()));
      target.push(StyleDeclaration::font_variation_settings(FontVariationSettings::default()));
      target.push(StyleDeclaration::font_language_override(FontLanguageOverride::default()));
    },
    font_variant: FontVariant => [FontVariantLigatures, FontVariantNumeric, FontVariantEastAsian, FontVariantCaps, FontVariantPosition] |value, target| {
      target.push(StyleDeclaration::font_variant_ligatures(value.ligatures));
      target.push(StyleDeclaration::font_variant_numeric(value.numeric));
      target.push(StyleDeclaration::font_variant_east_asian(value.east_asian));
      target.push(StyleDeclaration::font_variant_caps(value.caps));
      target.push(StyleDeclaration::font_variant_position(value.position));
    },
    webkit_text_stroke: Option<TextStroke> => [WebkitTextStrokeWidth, WebkitTextStrokeColor] |value, target| {
      target.push(StyleDeclaration::webkit_text_stroke_width(
        value.as_ref().map(|value| value.width.clone()),
      ));
      target.push(StyleDeclaration::webkit_text_stroke_color(
        value.and_then(|value| value.color),
      ));
    },
    text_decoration: TextDecoration => [TextDecorationLine, TextDecorationStyle, TextDecorationColor, TextDecorationThickness] |value, target| {
      target.push(StyleDeclaration::text_decoration_line(Some(value.line)));
      target.push(StyleDeclaration::text_decoration_style(value.style));
      target.push(StyleDeclaration::text_decoration_color(value.color));
      target.push(StyleDeclaration::text_decoration_thickness(value.thickness));
    },
    white_space: WhiteSpace => [TextWrapMode, WhiteSpaceCollapse] |value, target| {
      target.push(StyleDeclaration::text_wrap_mode(value.text_wrap_mode));
      target.push(StyleDeclaration::white_space_collapse(
        value.white_space_collapse,
      ));
    },
    text_wrap: TextWrap => [TextWrapMode, TextWrapStyle] |value, target| {
      target.push(StyleDeclaration::text_wrap_mode(value.mode));
      target.push(StyleDeclaration::text_wrap_style(value.style));
    },
    line_clamp: LineClamp => [MaxLines, BlockEllipsis, Continue] |value, target| {
      target.push(StyleDeclaration::max_lines(value.max_lines));
      target.push(StyleDeclaration::block_ellipsis(value.block_ellipsis));
      target.push(StyleDeclaration::r#continue(value.line_continue));
    },
    webkit_line_clamp: WebkitLineClamp => [MaxLines, BlockEllipsis, Continue] |value, target| {
      target.push(StyleDeclaration::max_lines(value.0.max_lines));
      target.push(StyleDeclaration::block_ellipsis(value.0.block_ellipsis));
      target.push(StyleDeclaration::r#continue(value.0.line_continue));
    },
  }
}

// Hand-written so that a `Length` still reaches the sizing longhands, which the
// CSS Sizing keywords moved off `Length`.
impl StyleDeclaration {
  /// Returns a declaration for this property.
  pub fn width(value: impl Into<Size>) -> Self {
    Self::Width(value.into())
  }

  /// Returns a declaration for this property.
  pub fn height(value: impl Into<Size>) -> Self {
    Self::Height(value.into())
  }

  /// Returns a declaration for this property.
  pub fn min_width(value: impl Into<Size>) -> Self {
    Self::MinWidth(value.into())
  }

  /// Returns a declaration for this property.
  pub fn min_height(value: impl Into<Size>) -> Self {
    Self::MinHeight(value.into())
  }
}

macro_rules! define_style {
  (@inherited inherited) => { true };
  (@inherited) => { false };
  (@missing $style:ident, current_color) => { &$style.inherited_data.color };
  (@missing $style:ident, ($initial:expr)) => { &$initial };
  (@priority First) => { 0 };
  (@priority Font) => { 1 };
  // Field default for `ComputedStyle`: explicit `= expr` when given, else the type's `Default`.
  (@default $default:expr) => { $default };
  (@default) => { ::core::default::Default::default() };
  (@opt_str $value:literal) => { Some($value) };
  (@opt_str) => { None };
  (@initial_css $ty:ty; [$initial:literal]; [$($missing:tt)?]; [$($default:expr)?]) => {
    String::from($initial)
  };
  (@initial_css $ty:ty; []; [current_color]; [$($default:expr)?]) => {
    String::from("currentcolor")
  };
  (@initial_css $ty:ty; []; [($missing:expr)]; [$($default:expr)?]) => {{
    let mut out = String::new();
    let _ = ToCss::to_css(&($missing), &mut out);
    out
  }};
  (@initial_css $ty:ty; []; []; [$($default:expr)?]) => {{
    let value: $ty = define_style!(@default $($default)?);
    let mut out = String::new();
    let _ = ToCss::to_css(&value, &mut out);
    out
  }};
  // `where builder = manual` keeps the generated constructor out of the way of a
  // hand-written one.
  // `where non_negative = true` parses the value in Blink's `kNonNegative` range.
  (@restrict $value:ident, true) => { NonNegative::restrict($value) };
  (@restrict $value:ident) => { true };
  (@clamp_interpolated $value:expr, true) => { NonNegative::clamp_interpolated(&mut $value) };
  (@clamp_interpolated $value:expr) => {};
  // `where parse = path` parses the property with `path` instead of its type's `FromCss`.
  (@parse $ty:ty, $input:expr, $parse:path) => { $parse($input) };
  (@parse $ty:ty, $input:expr) => { <$ty as FromCss>::from_css_in($input) };
  // `where mode = SvgAttribute` parses the property in that mode wherever it is written, as
  // Blink's `ParserModeOverridingScope`.
  (@mode $input:ident, $forced:ident) => { &mut ParseMode::$forced.parser($input) };
  (@mode $input:ident) => { $input };
  (@builder $(#[$cfg:meta])* $name:ident, $ty:ty, manual) => {};
  (@builder $(#[$cfg:meta])* $name:ident, $ty:ty) => {
    paste! {
      $(#[$cfg])*
      /// Returns a declaration for this property.
      pub fn $name(value: $ty) -> Self {
        Self::[<$name:camel>](value)
      }

    }
  };
  (@internal true) => { true };
  (@internal) => { false };
  (@style_builder $(#[$cfg:meta])* $name:ident, $ty:ty, true) => {};
  (@style_builder $(#[$cfg:meta])* $name:ident, $ty:ty) => {
    paste! {
      $(#[$cfg])*
      #[doc = concat!("Sets `", stringify!($name), "`.")]
      pub fn $name(self, value: impl Into<$ty>) -> Self {
        self.with(StyleDeclaration::[<$name:camel>](value.into()))
      }
    }
  };
  (@anon_group $initial:ident, $group:ident, [] => $($body:tt)*) => {
    Rc::clone(&$initial.$group)
  };
  (@anon_group $initial:ident, $group:ident, [$($any:literal)+] => $($body:tt)*) => {
    $($body)*
  };
  (@single_target [$only:ident]) => { Some(LonghandId::$only) };
  (@single_target $($other:tt)+) => { None };
  (@is_border [$w:ident, $s:ident, $c:ident]) => { true };
  (@is_border [$w1:ident, $w2:ident, $s1:ident, $s2:ident, $c1:ident, $c2:ident]) => { true };
  (@is_border [
    $wt:ident, $wr:ident, $wb:ident, $wl:ident,
    $st:ident, $sr:ident, $sb:ident, $sl:ident,
    $ct:ident, $cr:ident, $cb:ident, $cl:ident
  ]) => { true };
  (@is_border $($other:tt)+) => { false };
  (@push_border $push:ident, $border:ident, $target:ident, [$w:ident, $s:ident, $c:ident]) => {
    StyleDeclaration::$push($border, $target)
  };
  (@push_border $push:ident, $border:ident, $target:ident, [$w1:ident, $w2:ident, $s1:ident, $s2:ident, $c1:ident, $c2:ident]) => {
    StyleDeclaration::$push($border, $target)
  };
  (@push_border $push:ident, $border:ident, $target:ident, [
    $wt:ident, $wr:ident, $wb:ident, $wl:ident,
    $st:ident, $sr:ident, $sb:ident, $sl:ident,
    $ct:ident, $cr:ident, $cb:ident, $cl:ident
  ]) => {
    StyleDeclaration::$push($border, $target)
  };
  (@push_border $push:ident, $border:ident, $target:ident, $($other:tt)+) => {
    unreachable!()
  };
  (@parse_other_fn $push:ident, $ty:ty, [$($parse:path)?], [$only:ident]) => {
    |_, _| unreachable!()
  };
  (@parse_other_fn $push:ident, $ty:ty, [$($parse:path)?], [$w:ident, $s:ident, $c:ident]) => {
    |_, _| unreachable!()
  };
  (@parse_other_fn $push:ident, $ty:ty, [$($parse:path)?], [$w1:ident, $w2:ident, $s1:ident, $s2:ident, $c1:ident, $c2:ident]) => {
    |_, _| unreachable!()
  };
  (@parse_other_fn $push:ident, $ty:ty, [$($parse:path)?], [
    $wt:ident, $wr:ident, $wb:ident, $wl:ident,
    $st:ident, $sr:ident, $sb:ident, $sl:ident,
    $ct:ident, $cr:ident, $cb:ident, $cl:ident
  ]) => {
    |_, _| unreachable!()
  };
  (@parse_other_fn $push:ident, $ty:ty, [$($parse:path)?], $($other:tt)+) => {
    |input, target| {
      StyleDeclaration::$push(define_style!(@parse $ty, input $(, $parse)? )?, target);
      Ok(())
    }
  };
  (
    groups {
      $(
        $(#[doc = $group_doc:literal])*
        $group:ident: $group_ty:ident $([$inherit:ident])? {
          $(
            $(#[$longhand_cfg:meta])*
            $longhand:ident: $longhand_ty:ty
              $(where alias = $alias:literal)?
              $(where priority = $priority:ident)?
              $(where missing = $missing:tt)?
              $(where anonymous = $longhand_anonymous:literal)?
              $(where builder = $longhand_builder:ident)?
              $(where internal = $longhand_internal:literal)?
              $(where non_negative = $longhand_non_negative:literal)?
              $(where parse = $longhand_parse:path)?
              $(where mode = $longhand_mode:ident)?
              $(where initial = $longhand_initial:literal)?
              $(where note = $longhand_note:literal)?
              $(where example = $longhand_example:literal)?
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
        $(#[$shorthand_cfg:meta])*
        $shorthand:ident: $shorthand_ty:ty
          $(where alias = $shorthand_alias:literal)?
          $(where parse = $shorthand_parse:path)?
          => $(|$value:ident| $({ $($setup:tt)* })?)?
          [$($target:ident $(: $($field:tt).+)? $(= $argument:expr)?),+ $(,)?]
          $(where note = $shorthand_note:literal)?
          $(where example = $shorthand_example:literal)?,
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
          $(#[$longhand_cfg])*
          #[doc = concat!("The `", stringify!($longhand), "` longhand.")]
          [<$longhand:camel>],
        )*)*
        $(
          #[doc = concat!("The `", stringify!($transient), "` logical-axis longhand.")]
          [<$transient:camel>],
        )*
      }

      impl LonghandId {
        pub(crate) const COUNT: usize = [$($($(#[$longhand_cfg])* Self::[<$longhand:camel>],)*)* $(Self::[<$transient:camel>],)*].len();

        pub(in crate::style) const ALL: [Self; Self::COUNT] = [
          $($($(#[$longhand_cfg])* Self::[<$longhand:camel>],)*)*
          $(Self::[<$transient:camel>],)*
        ];

        pub(in crate::style) const SNAKE_NAMES: [&'static str; Self::COUNT] = [
          $($($(#[$longhand_cfg])* stringify!($longhand),)*)*
          $(stringify!($transient),)*
        ];

        /// Whether each longhand inherits, which decides what `unset` resets it to.
        pub(in crate::style) const INHERITED: [bool; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); $group_ty::INHERITED },)*)*
          $({ let _ = stringify!($transient); false },)*
        ];

        /// Whether each longhand is an internal backing field excluded from CSS name lookup and docs.
        pub(in crate::style) const INTERNAL: [bool; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); define_style!(@internal $($longhand_internal)?) },)*)*
          $({ let _ = stringify!($transient); false },)*
        ];

        const GROUP_OF: [Option<GroupId>; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); Some(GroupId::[<$group:camel>]) },)*)*
          $({ let _ = stringify!($transient); None },)*
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const GROUP_NAMES: [Option<&'static str>; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); Some(stringify!($group)) },)*)*
          $({ let _ = stringify!($transient); None },)*
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const NOTES: [Option<&'static str>; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); define_style!(@opt_str $($longhand_note)?) },)*)*
          $({ let _ = stringify!($transient); None },)*
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const EXAMPLES: [Option<&'static str>; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); define_style!(@opt_str $($longhand_example)?) },)*)*
          $({ let _ = stringify!($transient); None },)*
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const LOGICAL_LTR_RTL: [Option<(Self, Self)>; Self::COUNT] = [
          $($($(#[$longhand_cfg])* { let _ = stringify!($longhand); None },)*)*
          $({
            let _ = stringify!($transient);
            Some((Self::[<$transient_ltr:camel>], Self::[<$transient_rtl:camel>]))
          },)*
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) fn initial_css_value(self) -> String {
          match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>] => {
              define_style!(
                @initial_css $longhand_ty;
                [$($longhand_initial)?];
                [$($missing)?];
                [$($longhand_default)?]
              )
            })*)*
            $(Self::[<$transient:camel>] => Self::[<$transient_ltr:camel>].initial_css_value(),)*
          }
        }

        /// The two cascade phases that run before the remaining longhands.
        pub(crate) const HIGH_PRIORITY: [PropertyMask; 2] = {
          let mut phases = [PropertyMask::new(); 2];
          $($(
            $(#[$longhand_cfg])*
            {
              $(phases[define_style!(@priority $priority)].insert(LonghandId::[<$longhand:camel>]);)?
            }
          )*)*
          phases
        };

        /// Longhands that interpolate discretely (`from` before 0.5, `to` from 0.5 on).
        pub(in crate::style) const DISCRETE: PropertyMask = {
          let mut mask = PropertyMask::new();
          $($(
            $(#[$longhand_cfg])*
            if <$longhand_ty as ComputedValue>::IS_DISCRETE {
              mask.insert(LonghandId::[<$longhand:camel>]);
            }
          )*)*
          mask
        };

        /// The longhands `all` resets: every one but `direction`, `unicode-bidi`, and the logical-axis
        /// ones, which resolve onto the others.
        /// <https://drafts.csswg.org/css-cascade-4/#all-shorthand>
        pub(in crate::style) const fn affected_by_all() -> PropertyMask {
          const AFFECTED: PropertyMask = {
            let mut mask = PropertyMask::new();
            $($(
              $(#[$longhand_cfg])*
              if !matches!(
                LonghandId::[<$longhand:camel>],
                LonghandId::Direction | LonghandId::UnicodeBidi
              ) {
                mask.insert(LonghandId::[<$longhand:camel>]);
              }
            )*)*
            mask
          };

          AFFECTED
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

        /// Canonical longhand sharing the same concrete value type across logical-axis pairs.
        /// Generated from `define_style!` so it cannot diverge from the property table.
        #[inline(never)]
        fn type_group(self) -> Self {
          let mut id = self;
          $(
            let ltr = Self::[<$transient_ltr:camel>];
            let rtl = Self::[<$transient_rtl:camel>];
            if id == Self::[<$transient:camel>] || id == ltr || id == rtl {
              id = if (ltr as u16) < (rtl as u16) { ltr } else { rtl };
            }
          )*
          id
        }

        /// Whether `self` and `other` share the same concrete Rust value type in `define_style!`.
        #[inline]
        pub(in crate::style::declaration) fn shares_value_type(self, other: Self) -> bool {
          self == other || self.type_group() == other.type_group()
        }

        #[cfg(test)]
        pub(in crate::style::declaration) fn debug_expected_type_id(self) -> std::any::TypeId {
          match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>] => std::any::TypeId::of::<$longhand_ty>(),)*)*
            $(Self::[<$transient:camel>] => std::any::TypeId::of::<$transient_ty>(),)*
          }
        }

        #[cfg(test)]
        pub(in crate::style::declaration) fn default_declaration(self) -> StyleDeclaration {
          match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>] => {
              StyleDeclaration::[<$longhand:camel>](define_style!(@default $($longhand_default)?))
            })*)*
            $(Self::[<$transient:camel>] => {
              StyleDeclaration::[<$transient:camel>](Default::default())
            })*
          }
        }
      }

      /// Identifies a shorthand property that expands into longhands.
      #[repr(u8)]
      #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
      #[non_exhaustive]
      pub(crate) enum ShorthandId {
        $(
          $(#[$shorthand_cfg])*
          #[doc = concat!("The `", stringify!($shorthand), "` shorthand.")]
          [<$shorthand:camel>],
        )*
      }

      #[repr(u8)]
      #[derive(Clone, Copy)]
      #[allow(clippy::enum_variant_names)]
      enum GroupId {
        $([<$group:camel>],)*
      }

      impl LonghandId {
        #[inline(never)]
        pub(in crate::style) fn parse_value<'i>(
          self,
          input: &mut crate::style::ValueParser<'_, 'i>,
        ) -> ParseResult<'i, StyleDeclaration> {
          type Parse = for<'i> fn(&mut ValueParser<'_, 'i>) -> ParseResult<'i, StyleDeclaration>;
          const PARSERS: &[Parse] = &[
            $($(
              $(#[$longhand_cfg])*
              (|input| define_style!(
                @parse $longhand_ty,
                define_style!(@mode input $(, $longhand_mode)?)
                $(, $longhand_parse)?
              ).map(StyleDeclaration::[<$longhand:camel>])),
            )*)*
            $(
              |input| <$transient_ty as FromCss>::from_css_in(input)
                .map(StyleDeclaration::[<$transient:camel>]),
            )*
          ];
          PARSERS[self.index()](input)
        }

        pub(in crate::style) const EXPECT_INFO: [(CssExpectedMessage, &'static [&'static str]); Self::COUNT] = [
          $($($(#[$longhand_cfg])* (<$longhand_ty as FromCss>::EXPECT_MESSAGE, <$longhand_ty as FromCss>::VALID_TOKENS),)*)*
          $((<$transient_ty as FromCss>::EXPECT_MESSAGE, <$transient_ty as FromCss>::VALID_TOKENS),)*
        ];
      }

      impl ShorthandId {
        const SINGLE_TARGET: [Option<LonghandId>; Self::EXPECT_INFO.len()] = [
          $($(#[$shorthand_cfg])* define_style!(@single_target $(|$value|)? [$($target $(: $($field).+)? $(= $argument)?),+]),)*
        ];

        const IS_BORDER: [bool; Self::EXPECT_INFO.len()] = [
          $($(#[$shorthand_cfg])* define_style!(@is_border $(|$value|)? [$($target $(: $($field).+)? $(= $argument)?),+]),)*
        ];

        #[inline(never)]
        pub(in crate::style) fn parse_values<'i>(
          self,
          input: &mut crate::style::ValueParser<'_, 'i>,
        ) -> ParseResult<'i, ParsedDeclarations> {
          let mut target = ParsedDeclarations::new();
          if let Some(longhand) = Self::SINGLE_TARGET[self as usize] {
            push_decl(&mut target, longhand.parse_value(input)?);
            return Ok(target);
          }
          if Self::IS_BORDER[self as usize] {
            self.parse_border(input, &mut target)?;
            return Ok(target);
          }
          type Parse = for<'i> fn(&mut ValueParser<'_, 'i>, &mut ParsedDeclarations) -> ParseResult<'i, ()>;
          const PARSERS: &[Parse] = &[
            $(
              $(#[$shorthand_cfg])*
              define_style!(
                @parse_other_fn [<push_ $shorthand>], $shorthand_ty, [$($shorthand_parse)?],
                $(|$value|)? [$($target $(: $($field).+)? $(= $argument)?),+]
              ),
            )*
          ];
          PARSERS[self as usize](input, &mut target)?;
          Ok(target)
        }

        #[cfg_attr(target_arch = "wasm32", inline(never))]
        fn parse_border<'i>(
          self,
          input: &mut crate::style::ValueParser<'_, 'i>,
          target: &mut ParsedDeclarations,
        ) -> ParseResult<'i, ()> {
          let border = <Border as FromCss>::from_css_in(input)?;
          match self {
            $(
              $(#[$shorthand_cfg])*
              Self::[<$shorthand:camel>] => define_style!(
                @push_border [<push_ $shorthand>], border, target,
                $(|$value|)? [$($target $(: $($field).+)? $(= $argument)?),+]
              ),
            )*
          }
          Ok(())
        }

        pub(in crate::style) const EXPECT_INFO: [(CssExpectedMessage, &'static [&'static str]);
          [$($(#[$shorthand_cfg])* Self::[<$shorthand:camel>]),*].len()] = [
          $($(#[$shorthand_cfg])* (<$shorthand_ty as FromCss>::EXPECT_MESSAGE, <$shorthand_ty as FromCss>::VALID_TOKENS),)*
        ];

        pub(in crate::style) const SNAKE_NAMES: [&'static str; Self::EXPECT_INFO.len()] =
          [$($(#[$shorthand_cfg])* stringify!($shorthand),)*];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const NOTES: [Option<&'static str>; Self::EXPECT_INFO.len()] = [
          $($(#[$shorthand_cfg])* { let _ = stringify!($shorthand); define_style!(@opt_str $($shorthand_note)?) },)*
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const EXAMPLES: [Option<&'static str>; Self::EXPECT_INFO.len()] = [
          $($(#[$shorthand_cfg])* { let _ = stringify!($shorthand); define_style!(@opt_str $($shorthand_example)?) },)*
        ];

        /// The property's CSS name, e.g. `border-radius`.
        pub(crate) fn css_name(self) -> &'static str {
          static NAMES: OnceLock<Box<[Box<str>]>> = OnceLock::new();
          let names =
            NAMES.get_or_init(|| ShorthandId::SNAKE_NAMES.iter().map(snake_to_css_name).collect());

          &names[self as usize]
        }
      }

      impl PropertyId {
        pub(super) fn alias(name: &str) -> Option<Self> {
          match name {
            $($($($alias => Some(Self::Longhand(LonghandId::[<$longhand:camel>])),)?)*)*
            $($($shorthand_alias => Some(Self::Shorthand(ShorthandId::[<$shorthand:camel>])),)?)*
            _ => None,
          }
        }

        pub(in crate::style) const NAMED: &[Self] = &[
          $($($(#[$longhand_cfg])* Self::Longhand(LonghandId::[<$longhand:camel>]),)*)*
          $(Self::Longhand(LonghandId::[<$transient:camel>]),)*
          $($(#[$shorthand_cfg])* Self::Shorthand(ShorthandId::[<$shorthand:camel>]),)*
          Self::All,
        ];

        #[cfg(feature = "css-catalog")]
        pub(in crate::style) const ALIASES: &[(&'static str, Self)] = &[
          $($($(($alias, Self::Longhand(LonghandId::[<$longhand:camel>])),)?)*)*
          $($(($shorthand_alias, Self::Shorthand(ShorthandId::[<$shorthand:camel>])),)?)*
        ];

        /// Longhands this property expands into (shorthand-expansion targets; unrelated to `!important`).
        pub(crate) fn target_longhands(self) -> PropertyMask {
          match self {
            Self::Ignored | Self::Custom => PropertyMask::default(),
            Self::Longhand(property) => {
              #[cfg(feature = "native-motion")]
              match property {
                LonghandId::TransformOrigin => {
                  return PropertyMask::from_longhands(&[
                    LonghandId::TransformOrigin,
                    LonghandId::TransformOriginZ,
                  ]);
                }
                LonghandId::Translate => {
                  return PropertyMask::from_longhands(&[
                    LonghandId::Translate,
                    LonghandId::TranslateZ,
                  ]);
                }
                LonghandId::Rotate => {
                  return PropertyMask::from_longhands(&[
                    LonghandId::Rotate,
                    LonghandId::RotateAxis,
                  ]);
                }
                LonghandId::Scale => {
                  return PropertyMask::from_longhands(&[
                    LonghandId::Scale,
                    LonghandId::ScaleZ,
                  ]);
                }
                _ => {}
              }
              [property].into_iter().collect()
            }
            Self::Shorthand(property) => {
              const TARGETS: &[PropertyMask] = &[
                $($(#[$shorthand_cfg])* PropertyMask::from_longhands(&[$(LonghandId::$target),+]),)*
              ];
              TARGETS[property as usize]
            }
            Self::All => LonghandId::affected_by_all(),
          }
        }
      }

      impl Style {
        $($(
          define_style!(@style_builder $(#[$longhand_cfg])* $longhand, $longhand_ty $(, $longhand_internal)?);
        )*)*

        $(
          #[doc = concat!("Sets `", stringify!($transient), "`.")]
          pub fn $transient(self, value: impl Into<$transient_ty>) -> Self {
            self.with(StyleDeclaration::[<$transient:camel>](value.into()))
          }
        )*

        $(
          $(#[$shorthand_cfg])*
          #[doc = concat!("Sets `", stringify!($shorthand), "`, expanded and appended in source order.")]
          pub fn $shorthand(self, value: impl Into<$shorthand_ty>) -> Self {
            self.with_declarations(StyleDeclaration::[<expand_ $shorthand>](value.into()), false)
          }

          $(#[$shorthand_cfg])*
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
            $(#[$longhand_cfg])*
            #[doc = concat!("Computed `", stringify!($longhand), "` value.")]
            pub $longhand: $longhand_ty,
          )*
        }

        impl Default for $group_ty {
          fn default() -> Self {
            Self {
              $($(#[$longhand_cfg])* $longhand: define_style!(@default $($longhand_default)?),)*
            }
          }
        }

        impl $group_ty {
          /// Whether this group's fields inherit.
          const INHERITED: bool = define_style!(@inherited $($inherit)?);

          fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
            let mut total = 0;
            $(
              $(#[$longhand_cfg])*
              {
                total += self.$longhand.list_bytes(held);
              }
            )*
            total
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

        /// The bytes of the lists it has a copy of, those in the groups `parent` does not share.
        pub(crate) fn copied_list_bytes(&self, parent: &Self) -> usize {
          let held = &mut $crate::style::Holds::default();

          0 $(+ if Rc::ptr_eq(&self.$group, &parent.$group) {
            0
          } else {
            self.$group.list_bytes(held)
          })*
        }

        /// `property`'s value, `None` for a logical-axis longhand, which has no field of its own.
        pub(in crate::style) fn value(&self, property: LonghandId) -> Option<PropertyRef<'_>> {
          Some(match property {
            $($($(#[$longhand_cfg])* LonghandId::[<$longhand:camel>] => {
              // SAFETY: `self.$group.$longhand` is the field defined for this `LonghandId`.
              unsafe { PropertyRef::from_field(property, &self.$group.$longhand) }
            })*)*
            $(LonghandId::[<$transient:camel>] => return None,)*
          })
        }

        #[inline(never)]
        fn group_mut(&mut self, property: LonghandId, owned: bool) -> Option<PropertyMut<'_>> {
          let group = LonghandId::GROUP_OF[property.index()]?;
          Some(match group {
            $(
              GroupId::[<$group:camel>] => {
                let data = if owned {
                  Rc::get_mut(&mut self.$group)?
                } else {
                  self.[<$group _mut>]()
                };
                data.field_mut(property)
              }
            )*
          })
        }

        /// [`Self::value`] to change in place.
        pub(in crate::style) fn value_mut(&mut self, property: LonghandId) -> Option<PropertyMut<'_>> {
          self.group_mut(property, false)
        }

        /// Only properties whose missing endpoint differs from the type default need a separate arm.
        pub(in crate::style) fn interpolate_property(
          &mut self, property: LonghandId, from: &Self, to: &Self, at: &InterpolationContext<'_>,
        ) {
          match property {
            $($($(
              LonghandId::[<$longhand:camel>] => {
                self.[<$group _mut>]().$longhand = at.optional(
                  &from.$group.$longhand, &to.$group.$longhand,
                  define_style!(@missing from, $missing), define_style!(@missing to, $missing),
                );
              }
            )?)*)*
            #[cfg(feature = "animation")]
            LonghandId::Display => {
              self.base_data_mut().display =
                from.base_data.display.interpolate(to.base_data.display, at.progress);
            }
            #[cfg(feature = "native-motion")]
            LonghandId::Rotate => {
              let from_rot = from.misc3_data.rotate.map(|a| {
                (
                  from.misc4_data.rotate_axis.0.map(f64::from),
                  f64::from(*a),
                )
              });
              let to_rot = to.misc3_data.rotate.map(|a| {
                (
                  to.misc4_data.rotate_axis.0.map(f64::from),
                  f64::from(*a),
                )
              });
              match crate::style::interpolate_rotation(from_rot, to_rot, f64::from(at.progress)) {
                Some((axis, angle)) => {
                  self.misc3_data_mut().rotate = Some(crate::style::Angle::new(angle as f32));
                  self.misc4_data_mut().rotate_axis =
                    crate::style::RotateAxis([axis[0] as f32, axis[1] as f32, axis[2] as f32]);
                }
                None => {
                  self.misc3_data_mut().rotate = None;
                  self.misc4_data_mut().rotate_axis = crate::style::RotateAxis::default();
                }
              }
            }
            #[cfg(feature = "native-motion")]
            LonghandId::RotateAxis => {}
            _ if LonghandId::DISCRETE.contains(&property) => {
              let source = if at.progress >= 0.5 { to } else { from };
              self.copy_value(property, source.value(property));
            }
            _ => {
              if let (Some(mut value), Some(from), Some(to)) = (
                self.value_mut(property), from.value(property), to.value(property),
              ) {
                value.set_between(from, to, at);
              }
            }
          }
          self.clamp_interpolated(property);
        }

        /// Brings an interpolated value back into the range of `property`.
        pub(in crate::style) fn clamp_interpolated(&mut self, property: LonghandId) {
          match property {
            $($($(#[$longhand_cfg])* LonghandId::[<$longhand:camel>] => {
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

        /// [`Self::value`] to change in place, `None` in a group another style shares.
        pub(in crate::style) fn owned_value_mut(
          &mut self,
          property: LonghandId,
        ) -> Option<PropertyMut<'_>> {
          self.group_mut(property, true)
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

      $(
        impl $group_ty {
          #[inline(never)]
          fn field_mut(&mut self, property: LonghandId) -> PropertyMut<'_> {
            match property {
              $($(#[$longhand_cfg])* LonghandId::[<$longhand:camel>] => {
                // SAFETY: `self.$longhand` is the field defined for this `LonghandId`.
                unsafe { PropertyMut::from_field(property, &mut self.$longhand) }
              })*
              _ => unreachable!(),
            }
          }
        }
      )*

      /// A single specified declaration stored in a declaration block.
      #[allow(private_interfaces)]
      #[derive(Debug)]
      #[non_exhaustive]
      pub enum StyleDeclaration {
        $($(
          $(#[$longhand_cfg])*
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
        VarRef(Arc<TwVarRef>),
        /// A CSS-wide keyword targeting a longhand property.
        CssWideKeyword(LonghandId, CssWideKeyword),
        /// The `all` property, which sets every longhand but `direction` and `unicode-bidi`.
        All(CssWideKeyword),
      }

      impl Clone for StyleDeclaration {
        fn clone(&self) -> Self {
          match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>](value) => Self::[<$longhand:camel>](clone_value(value)),)*)*
            $(Self::[<$transient:camel>](value) => Self::[<$transient:camel>](clone_value(value)),)*
            Self::CustomProperty(name, value) => {
              Self::CustomProperty(clone_owned(name), clone_owned(value))
            }
            Self::Deferred(deferred) => Self::Deferred(clone_owned(deferred)),
            Self::VarRef(var_ref) => Self::VarRef(Arc::clone(var_ref)),
            Self::CssWideKeyword(id, keyword) => Self::CssWideKeyword(*id, *keyword),
            Self::All(keyword) => Self::All(*keyword),
          }
        }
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
              $group: if $group_ty::INHERITED {
                Rc::clone(&parent.$group)
              } else {
                define_style!(@anon_group initial, $group, [$($($longhand_anonymous)?)*] =>
                  share_group(
                    $group_ty {
                      $($($longhand: { let _ = $longhand_anonymous; parent.$group.$longhand.clone() },)?)*
                      ..(**initial.$group).clone()
                    },
                    &parent.$group,
                    &initial.$group,
                  )
                )
              },
            )*
          });

          // css 2.1 9.2.1.1: an anonymous box is a block container, and `display` starts
          // at its initial `inline`.
          style.base_data_mut().display.blockify();
          style.make_computed(sizing, &PropertyMask::new());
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
        /// Whether its value is of a type that can hold memory of its own.
        pub(super) fn owns_heap(&self) -> bool {
          match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>](_) => needs_drop::<$longhand_ty>(),)*)*
            $(Self::[<$transient:camel>](_) => needs_drop::<$transient_ty>(),)*
            _ => false,
          }
        }

        /// Applies the property's range to math functions and rejects out-of-range literals.
        pub(super) fn restrict_to_range(&mut self) -> bool {
          match self {
            $($(
              $(#[$longhand_cfg])*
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
          }
        }

        $($(
          define_style!(@builder $(#[$longhand_cfg])* $longhand, $longhand_ty $(, $longhand_builder)?);
        )*)*

        $(
          /// Returns a declaration for this property.
          pub fn $transient(value: $transient_ty) -> Self {
            Self::[<$transient:camel>](value)
          }
        )*

        $(
          $(#[$shorthand_cfg])*
          fn [<push_ $shorthand>](value: $shorthand_ty, target: &mut ParsedDeclarations) {
            $(let $value = value; $($($setup)*)?)?
            expand_shorthand!(value, target, [$($target $(: $($field).+)? $(= $argument)?),+]);
          }

          $(#[$shorthand_cfg])*
          /// The longhand declarations this shorthand value expands into.
          pub(crate) fn [<expand_ $shorthand>](value: $shorthand_ty) -> ParsedDeclarations {
            let mut target = ParsedDeclarations::new();
            Self::[<push_ $shorthand>](value, &mut target);
            target
          }
        )*

        /// The value it sets its longhand to, when it has one of the longhand's type.
        pub(in crate::style) fn value(&self) -> Option<PropertyRef<'_>> {
          Some(match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>](value) => {
              // SAFETY: `value` is the inner field of the declaration variant for this `LonghandId`.
              unsafe { PropertyRef::from_field(LonghandId::[<$longhand:camel>], value) }
            })*)*
            $(Self::[<$transient:camel>](value) => {
              // SAFETY: `value` is the inner field of the declaration variant for this `LonghandId`.
              unsafe { PropertyRef::from_field(LonghandId::[<$transient:camel>], value) }
            })*
            _ => return None,
          })
        }

        /// The longhand this declaration targets.
        pub(crate) fn longhand_id(&self) -> LonghandId {
          match self {
            $($($(#[$longhand_cfg])* Self::[<$longhand:camel>](..) => LonghandId::[<$longhand:camel>],)*)*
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

      const _: () = {
        fn check_transient_types(style: &ComputedStyle) {
          $(
            let _: &$transient_ty = &style.$ltr_group.$transient_ltr;
            let _: &$transient_ty = &style.$rtl_group.$transient_rtl;
          )*
        }
        let _ = check_transient_types;
      };

      impl ToCss for StyleDeclaration {
        fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
          match self {
            $($(
              $(#[$longhand_cfg])*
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

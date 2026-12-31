use std::fmt;

use cssparser::{BasicParseErrorKind, ParseError as CssParseError};
use typed_builder::TypedBuilder;

use crate::style::{
  Color, ColorInput, ComputedValue, FromCss, InterpolationContext, Length,
  ListInterpolationStrategy, NonNegative, ParseResult, SizingContext, ToCss, ValueError,
  ValueParser, discrete, impl_comma_list_from_css, next_is_comma,
};

/// Parses a `<length>` rejecting percentages, which are invalid for shadow blur/spread radii.
/// The offsets and the blur radius of Blink's `ParseSingleShadow`, the blur absent when it is not
/// a non-negative length.
fn parse_offsets_blur<'i>(
  input: &mut ValueParser<'_, 'i>,
) -> ParseResult<'i, (Length, Length, Option<Length>)> {
  let horizontal = Length::parse_fixed(input)?;
  let vertical = Length::parse_fixed(input)?;
  let blur = input
    .try_value(|input| {
      Length::parse_fixed(input)?
        .non_negative()
        .ok_or_else(|| ValueError::invalid("a negative blur radius is invalid"))
    })
    .ok();

  Ok((horizontal, vertical, blur))
}

/// Both shadows take a color and two offsets with an optional blur. Only a box can
/// take an inset flag and a spread after the blur.
macro_rules! shadow {
  ($name:ident, $write_current:literal $(, $inset:ident, $spread:ident)?) => {
    #[doc = concat!("A CSS shadow. Construct with [`", stringify!($name), "::builder`].")]
    #[derive(Debug, Clone, PartialEq, TypedBuilder)]
    #[builder(field_defaults(default))]
    #[non_exhaustive]
    pub struct $name {
      $(
        /// Whether the shadow falls inside the box.
        pub $inset: bool,
      )?
      /// Horizontal offset.
      #[builder(default = Length::zero())]
      pub offset_x: Length,
      /// Vertical offset.
      #[builder(default = Length::zero())]
      pub offset_y: Length,
      /// Blur radius.
      #[builder(default = Length::zero())]
      pub blur_radius: Length,
      $(
        /// How far the shadow expands before blurring.
        #[builder(default = Length::zero())]
        pub $spread: Length,
      )?
      /// Shadow color.
      pub color: ColorInput,
    }

    impl Default for $name {
      fn default() -> Self {
        Self::builder().build()
      }
    }

    impl<'i> FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = &[$(stringify!($inset),)? "<length>", "<color>"];

      fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
        let mut color = None;
        let mut lengths = None;
        $(let mut $inset = false;
          let mut $spread = Length::zero();)?

        while !input.is_exhausted() && !next_is_comma(input) {
          $(
            if !$inset && input.try_parse(|p| p.expect_ident_matching("inset")).is_ok() {
              $inset = true;
              continue;
            }
          )?
          if lengths.is_none()
            && let Ok(value) = input.try_value(parse_offsets_blur)
          {
            $(
              if value.2.is_some() {
                $spread = input.try_value(Length::parse_fixed)
                  .unwrap_or(Length::zero());
              }
            )?
            lengths = Some(value);
          } else if color.is_none() && let Ok(value) = input.try_parse(ColorInput::from_css) {
            color = Some(value);
          } else {
            break;
          }
        }

        let (offset_x, offset_y, blur) = lengths.ok_or(CssParseError::from_basic_kind(
          BasicParseErrorKind::QualifiedRuleInvalid,
        ))?;
        Ok(Self {
          $($inset, $spread,)?
          offset_x,
          offset_y,
          blur_radius: blur.unwrap_or(Length::zero()),
          color: color.unwrap_or(ColorInput::CurrentColor),
        })
      }
    }

    impl ComputedValue for $name {
      fn make_computed(&mut self, sizing: &SizingContext) {
        self.offset_x.make_computed(sizing);
        self.offset_y.make_computed(sizing);
        self.blur_radius.make_computed(sizing);
        $(self.$spread.make_computed(sizing);)?
        self.color.make_computed(sizing);
      }

      fn list_bytes(&self, held: &mut $crate::style::Holds) -> usize {
        self.offset_x.list_bytes(held)
          + self.offset_y.list_bytes(held)
          + self.blur_radius.list_bytes(held)
          + self.color.list_bytes(held)
          $(+ self.$spread.list_bytes(held))?
      }

      const LIST_INTERPOLATION: ListInterpolationStrategy = ListInterpolationStrategy::PadToLongestWithNeutral;

      fn neutral_value_like(_other: &Self) -> Option<Self> {
        Some(Self {
          $($inset: _other.$inset,)?
          color: Color::transparent().into(),
          ..Self::default()
        })
      }

      const IS_DISCRETE: bool = false;

      fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
        $(
          if from.$inset != to.$inset {
            return discrete(from, to, at.progress);
          }
        )?
        Self {
          $($inset: from.$inset, $spread: at.between(&from.$spread, &to.$spread),)?
          offset_x: at.between(&from.offset_x, &to.offset_x),
          offset_y: at.between(&from.offset_y, &to.offset_y),
          blur_radius: at.between(&from.blur_radius, &to.blur_radius),
          color: at.between(&from.color, &to.color),
        }
      }
    }

    impl ToCss for $name {
      fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        $(if self.$inset {
          dest.write_str("inset ")?;
        })?
        self.offset_x.to_css(dest)?;
        dest.write_char(' ')?;
        self.offset_y.to_css(dest)?;
        if self.blur_radius != Length::zero() $(|| self.$spread != Length::zero())? {
          dest.write_char(' ')?;
          self.blur_radius.to_css(dest)?;
        }
        $(if self.$spread != Length::zero() {
          dest.write_char(' ')?;
          self.$spread.to_css(dest)?;
        })?
        if self.color != ColorInput::CurrentColor || $write_current {
          dest.write_char(' ')?;
          self.color.to_css(dest)?;
        }
        Ok(())
      }
    }
  };
}

shadow!(BoxShadow, true, inset, spread_radius);
shadow!(TextShadow, false);

/// A comma-separated list of box shadows.
pub type BoxShadows = Box<[BoxShadow]>;
pub(crate) type TextShadows = Box<[TextShadow]>;
impl_comma_list_from_css!(BoxShadows, BoxShadow);
impl_comma_list_from_css!(TextShadows, TextShadow);

#[cfg(test)]
mod box_tests {
  use super::*;
  use crate::style::{
    Color, FromCssStr,
    Length::{self, Px},
  };

  fn red() -> ColorInput {
    ColorInput::named("red")
  }

  #[test]
  fn test_parse_box_shadow() {
    let cases: &[(&str, BoxShadow)] = &[
      (
        "2px 4px",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: ColorInput::CurrentColor,
          ..Default::default()
        },
      ),
      (
        "2px 4px 6px",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          blur_radius: Px(6.0),
          color: ColorInput::CurrentColor,
          ..Default::default()
        },
      ),
      (
        "2px 4px 6px 8px",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          blur_radius: Px(6.0),
          spread_radius: Px(8.0),
          color: ColorInput::CurrentColor,
          ..Default::default()
        },
      ),
      (
        "2px 4px red",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: red(),
          ..Default::default()
        },
      ),
      (
        "inset 2px 4px",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: ColorInput::CurrentColor,
          inset: true,
          ..Default::default()
        },
      ),
      (
        "red 2px 4px",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: red(),
          ..Default::default()
        },
      ),
      (
        "2px 4px inset red",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: red(),
          inset: true,
          ..Default::default()
        },
      ),
      (
        "2px 4px #ff0000",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: Color([255, 0, 0, 255]).into(),
          ..Default::default()
        },
      ),
      (
        "2px 4px rgba(255, 0, 0, 0.5)",
        BoxShadow {
          offset_x: Px(2.0),
          offset_y: Px(4.0),
          color: ColorInput::from(Color([255, 0, 0, 128])),
          ..Default::default()
        },
      ),
    ];

    for (css, expected) in cases {
      assert_eq!(
        BoxShadow::from_css_str(css),
        Ok(expected.clone()),
        "css: {css}"
      );
    }
  }

  #[test]
  fn test_parse_box_shadow_invalid() {
    assert!(BoxShadow::from_css_str("2px").is_err());
    assert!(BoxShadow::from_css_str("").is_err());
  }

  #[test]
  fn test_box_shadow_rejects_percentage_radii() {
    // Percentages are not valid <length> for blur/spread; loose parsing ignores
    // the trailing token rather than capturing it as a Percentage length.
    assert_eq!(
      BoxShadow::from_css_str("2px 4px 50%"),
      Ok(BoxShadow {
        offset_x: Px(2.0),
        offset_y: Px(4.0),
        color: ColorInput::CurrentColor,
        ..Default::default()
      })
    );
    assert_eq!(
      BoxShadow::from_css_str("2px 4px 6px 50%"),
      Ok(BoxShadow {
        offset_x: Px(2.0),
        offset_y: Px(4.0),
        blur_radius: Px(6.0),
        color: ColorInput::CurrentColor,
        ..Default::default()
      })
    );
  }

  #[test]
  fn test_parse_multiple_box_shadows_with_rgba() {
    assert_eq!(
      BoxShadows::from_css_str("2px 4px rgba(0, 0, 0, 0.5), 1px 2px 3px rgba(255, 0, 0, 0.25)"),
      Ok(
        [
          BoxShadow {
            offset_x: Px(2.0),
            offset_y: Px(4.0),
            blur_radius: Length::zero(),
            spread_radius: Length::zero(),
            color: ColorInput::from(Color([0, 0, 0, 128])),
            inset: false,
          },
          BoxShadow {
            offset_x: Px(1.0),
            offset_y: Px(2.0),
            blur_radius: Px(3.0),
            spread_radius: Length::zero(),
            color: ColorInput::from(Color([255, 0, 0, 64])),
            inset: false,
          }
        ]
        .into()
      )
    );
  }
}

#[cfg(test)]
mod text_tests {
  use super::*;
  use crate::style::{Color, FromCssStr, Length::Px};

  #[test]
  fn test_parse_text_shadow_no_blur_radius() {
    assert_eq!(
      TextShadows::from_css_str("5px 5px #558abb"),
      Ok(
        [TextShadow {
          offset_x: Px(5.0),
          offset_y: Px(5.0),
          blur_radius: Px(0.0),
          color: Color([85, 138, 187, 255]).into(),
        }]
        .into()
      )
    );
  }

  #[test]
  fn test_parse_text_shadow_multiple_values() {
    assert_eq!(
      TextShadows::from_css_str("5px 5px #558abb, 10px 10px #558abb"),
      Ok(
        [
          TextShadow {
            offset_x: Px(5.0),
            offset_y: Px(5.0),
            blur_radius: Px(0.0),
            color: Color([85, 138, 187, 255]).into(),
          },
          TextShadow {
            offset_x: Px(10.0),
            offset_y: Px(10.0),
            blur_radius: Px(0.0),
            color: Color([85, 138, 187, 255]).into(),
          }
        ]
        .into()
      )
    );
  }

  #[test]
  fn test_parse_text_shadow_multiple_rgba_values() {
    assert_eq!(
      TextShadows::from_css_str("5px 5px rgba(0, 0, 0, 0.5), 10px 10px rgba(255, 0, 0, 0.25)"),
      Ok(
        [
          TextShadow {
            offset_x: Px(5.0),
            offset_y: Px(5.0),
            blur_radius: Px(0.0),
            color: Color([0, 0, 0, 128]).into(),
          },
          TextShadow {
            offset_x: Px(10.0),
            offset_y: Px(10.0),
            blur_radius: Px(0.0),
            color: Color([255, 0, 0, 64]).into(),
          }
        ]
        .into()
      )
    );
  }
}

#[cfg(test)]
mod tests {
  use crate::style::{BoxShadow, FromCssStr, TextShadow};

  #[test]
  fn a_shadow_takes_no_percentage_and_no_auto() {
    for source in [
      "10% 1px red",
      "1px 10% red",
      "calc(10% + 1px) 1px",
      "auto 1px",
      "1px auto",
    ] {
      assert!(BoxShadow::from_css_str(source).is_err(), "{source}");
      assert!(TextShadow::from_css_str(source).is_err(), "{source}");
    }
    assert!(BoxShadow::from_css_str("1em 2vw 3px 4px red").is_ok());
  }
}

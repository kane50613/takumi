use cssparser::Parser;

use crate::style::{
  FromCss, FromCssStr, ParseMode, ParseResult, declare_box_alignment_enum_impl,
  tw::TailwindPropertyParser, unexpected_token,
};

/// Represents the `place-items` shorthand.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlaceItems {
  /// The alignment value for the block axis.
  pub align: AlignItems,
  /// The alignment value for the inline axis.
  pub justify: AlignItems,
}

impl<'i> FromCss<'i> for PlaceItems {
  const VALID_TOKENS: &'static [&'static str] = AlignItems::VALID_TOKENS;

  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    parse_pair(input).map(|(align, justify)| Self { align, justify })
  }
}

/// Represents the `place-content` shorthand.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlaceContent {
  /// The alignment value for the block axis.
  pub align: JustifyContent,
  /// The alignment value for the inline axis.
  pub justify: JustifyContent,
}

impl<'i> FromCss<'i> for PlaceContent {
  const VALID_TOKENS: &'static [&'static str] = JustifyContent::VALID_TOKENS;

  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    parse_pair(input).map(|(align, justify)| Self { align, justify })
  }
}

/// Represents the `place-self` shorthand.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlaceSelf {
  /// The alignment value for the block axis.
  pub align: AlignItems,
  /// The alignment value for the inline axis.
  pub justify: AlignItems,
}

impl<'i> FromCss<'i> for PlaceSelf {
  const VALID_TOKENS: &'static [&'static str] = AlignItems::VALID_TOKENS;

  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    parse_pair(input).map(|(align, justify)| Self { align, justify })
  }
}

fn parse_pair<'i, T>(input: &mut Parser<'i>) -> ParseResult<'i, (T, T)>
where
  T: FromCss<'i> + Copy,
{
  let first = T::from_css(input)?;
  let second = if input.is_exhausted() {
    first
  } else {
    T::from_css(input)?
  };

  if !input.is_exhausted() {
    return Err(unexpected_token!(T, input.next()?,));
  }

  Ok((first, second))
}

impl TailwindPropertyParser for AlignItems {
  fn parse_tw(token: &str) -> Option<Self> {
    parse_alignment(token)
  }
}

/// Reads an alignment keyword, whose `center-safe` is CSS's `safe center`.
fn parse_alignment<T: for<'i> FromCss<'i>>(token: &str) -> Option<T> {
  match token.strip_suffix("-safe") {
    Some(position) => T::from_css_str(&format!("safe {position}")).ok(),
    None => T::from_css_str(token).ok(),
  }
}

/// The `justify-content` property.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum JustifyContent {
  /// The items are distributed using the normal flow of the flex container.
  #[default]
  Normal,
  /// Items are packed toward the start of the line.
  Start,
  /// Items are packed toward the end of the line.
  End,
  /// `flex-start`, the end in a reversed flex direction.
  FlexStart,
  /// `flex-end`, the start in a reversed flex direction.
  FlexEnd,
  /// Items are packed toward the center of the line.
  Center,
  /// Items are stretched to fill the container (only applies to flex containers)
  Stretch,
  /// Items are evenly distributed in the line; first item is on the start line,
  /// last item on the end line.
  SpaceBetween,
  /// Items are evenly distributed in the line with equal space around them.
  SpaceEvenly,
  /// `space-around`.
  SpaceAround,
  /// `safe start`: like `Start`, falling back to start-edge alignment on overflow.
  SafeStart,
  /// `safe end`: like `End`, falling back to start-edge alignment on overflow.
  SafeEnd,
  /// `safe flex-start`: like `FlexStart`, falling back to start-edge alignment on overflow.
  SafeFlexStart,
  /// `safe flex-end`: like `FlexEnd`, falling back to start-edge alignment on overflow.
  SafeFlexEnd,
  /// `safe center`: like `Center`, falling back to start-edge alignment on overflow.
  SafeCenter,
  /// Items are packed toward the start of the flow: the main-start side in a flex container.
  FlowStart,
  /// Items are packed toward the end of the flow: the main-end side in a flex container.
  FlowEnd,
  /// `safe flow-start`.
  SafeFlowStart,
  /// `safe flow-end`.
  SafeFlowEnd,
  /// `unsafe start`.
  UnsafeStart,
  /// `unsafe end`: like `End`, overflowing past the start edge.
  UnsafeEnd,
  /// `unsafe flex-start`.
  UnsafeFlexStart,
  /// `unsafe flex-end`.
  UnsafeFlexEnd,
  /// `unsafe flow-start`.
  UnsafeFlowStart,
  /// `unsafe flow-end`.
  UnsafeFlowEnd,
  /// `unsafe center`: like `Center`, overflowing past both edges.
  UnsafeCenter,
}

declare_box_alignment_enum_impl!(
  JustifyContent,
  safe {
    "start" => Start / SafeStart / UnsafeStart,
    "end" => End / SafeEnd / UnsafeEnd,
    "flex-start" => FlexStart / SafeFlexStart / UnsafeFlexStart,
    "flex-end" => FlexEnd / SafeFlexEnd / UnsafeFlexEnd,
    "flow-start" => FlowStart / SafeFlowStart / UnsafeFlowStart,
    "flow-end" => FlowEnd / SafeFlowEnd / UnsafeFlowEnd,
    "center" => Center / SafeCenter / UnsafeCenter,
  },
  plain {
    "normal" => Normal,
    "stretch" => Stretch,
    "space-between" => SpaceBetween,
    "space-around" => SpaceAround,
    "space-evenly" => SpaceEvenly,
  }
);

impl TailwindPropertyParser for JustifyContent {
  fn parse_tw(token: &str) -> Option<Self> {
    match token {
      "between" => Some(JustifyContent::SpaceBetween),
      "around" => Some(JustifyContent::SpaceAround),
      "evenly" => Some(JustifyContent::SpaceEvenly),
      _ => parse_alignment(token),
    }
  }
}

/// The `align-items` property.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum AlignItems {
  /// The items are distributed using the normal flow of the flex container.
  #[default]
  Normal,
  /// Items are aligned to the start of the line in the cross axis
  Start,
  /// Items are aligned to the end of the line in the cross axis
  End,
  /// Items are aligned to the flex container's cross-start side
  FlexStart,
  /// Items are aligned to the flex container's cross-end side
  FlexEnd,
  /// Items are aligned to the start of their own writing mode's cross axis
  SelfStart,
  /// Items are aligned to the end of their own writing mode's cross axis
  SelfEnd,
  /// Items are centered in the cross axis
  Center,
  /// Items are aligned so that their baselines align
  Baseline,
  /// Items are stretched to fill the container in the cross axis
  Stretch,
  /// `safe start`: like `Start`, falling back to start-edge alignment on overflow.
  SafeStart,
  /// `safe end`: like `End`, falling back to start-edge alignment on overflow.
  SafeEnd,
  /// `safe flex-start`: like `FlexStart`, falling back to start-edge alignment on overflow.
  SafeFlexStart,
  /// `safe flex-end`: like `FlexEnd`, falling back to start-edge alignment on overflow.
  SafeFlexEnd,
  /// `safe self-start`: like `SelfStart`, falling back to start-edge alignment on overflow.
  SafeSelfStart,
  /// `safe self-end`: like `SelfEnd`, falling back to start-edge alignment on overflow.
  SafeSelfEnd,
  /// `safe center`: like `Center`, falling back to start-edge alignment on overflow.
  SafeCenter,
}

declare_box_alignment_enum_impl!(
  AlignItems,
  safe {
    "start" => Start / SafeStart,
    "end" => End / SafeEnd,
    "flex-start" => FlexStart / SafeFlexStart,
    "flex-end" => FlexEnd / SafeFlexEnd,
    "self-start" => SelfStart / SafeSelfStart,
    "self-end" => SelfEnd / SafeSelfEnd,
    "center" => Center / SafeCenter,
  },
  plain {
    "normal" => Normal,
    "baseline" => Baseline,
    "stretch" => Stretch,
  }
);

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::{FromCssStr, ToCss};

  #[test]
  fn test_parse_place_items() {
    for (css, expected) in [
      (
        "start end",
        PlaceItems {
          align: AlignItems::Start,
          justify: AlignItems::End,
        },
      ),
      (
        "center",
        PlaceItems {
          align: AlignItems::Center,
          justify: AlignItems::Center,
        },
      ),
      (
        "safe start",
        PlaceItems {
          align: AlignItems::SafeStart,
          justify: AlignItems::SafeStart,
        },
      ),
    ] {
      assert_eq!(
        PlaceItems::from_css_str(css),
        Ok(expected),
        "failed for {css}"
      );
    }
  }

  #[test]
  fn test_parse_place_content() {
    assert_eq!(
      PlaceContent::from_css_str("start end"),
      Ok(PlaceContent {
        align: JustifyContent::Start,
        justify: JustifyContent::End,
      })
    );
  }

  #[test]
  fn test_parse_place_items_invalid() {
    assert!(PlaceItems::from_css_str("bogus").is_err());
    assert!(PlaceItems::from_css_str("123").is_err());
  }

  #[test]
  fn alignment_overflow_prefixes_preserve_their_meaning() {
    let safe = AlignItems::from_css_str("SAFE CENTER").unwrap();
    let unsafe_value = AlignItems::from_css_str("unsafe center").unwrap();
    let repeated_prefixes = [
      "safe safe center",
      "unsafe unsafe center",
      "safe unsafe center",
      "UNSAFE safe center",
    ];

    assert_eq!(safe, AlignItems::SafeCenter);
    assert_eq!(safe.to_css_string(), "safe center");
    assert_eq!(unsafe_value, AlignItems::Center);
    assert_eq!(unsafe_value.to_css_string(), "center");
    for css in repeated_prefixes {
      assert!(AlignItems::from_css_str(css).is_err(), "{css}");
    }
    assert!(AlignItems::from_css_str("safe stretch").is_err());
  }

  #[test]
  fn self_positions_round_trip() {
    for (css, expected) in [
      ("self-start", AlignItems::SelfStart),
      ("self-end", AlignItems::SelfEnd),
      ("safe self-start", AlignItems::SafeSelfStart),
      ("safe self-end", AlignItems::SafeSelfEnd),
    ] {
      let parsed = AlignItems::from_css_str(css).unwrap();

      assert_eq!(parsed, expected, "{css}");
      assert_eq!(parsed.to_css_string(), css);
    }

    // Content distribution takes no self-position keyword.
    assert!(JustifyContent::from_css_str("self-start").is_err());
  }

  #[test]
  fn content_positions_round_trip() {
    for (css, expected) in [
      ("flow-start", JustifyContent::FlowStart),
      ("flow-end", JustifyContent::FlowEnd),
      ("safe flow-end", JustifyContent::SafeFlowEnd),
      ("unsafe center", JustifyContent::UnsafeCenter),
      ("unsafe flex-end", JustifyContent::UnsafeFlexEnd),
      ("unsafe flow-start", JustifyContent::UnsafeFlowStart),
    ] {
      let parsed = JustifyContent::from_css_str(css).unwrap();

      assert_eq!(parsed, expected, "{css}");
      assert_eq!(parsed.to_css_string(), css);
    }
  }
}

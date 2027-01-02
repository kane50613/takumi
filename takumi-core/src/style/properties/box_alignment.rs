use crate::style::{
  Direction, FromCss, ParseResult, ValueParser, declare_box_alignment_enum_impl, unexpected_token,
};

/// Alignment along the block and inline axes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place<T> {
  /// The alignment value for the block axis.
  pub align: T,
  /// The alignment value for the inline axis.
  pub justify: T,
}

/// The `place-items` shorthand.
pub type PlaceItems = Place<AlignItems>;
/// The `place-self` shorthand.
pub type PlaceSelf = Place<AlignItems>;
/// The `place-content` shorthand.
pub type PlaceContent = Place<JustifyContent>;

impl<'i, T: FromCss<'i> + Copy> FromCss<'i> for Place<T> {
  const VALID_TOKENS: &'static [&'static str] = T::VALID_TOKENS;

  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let align = T::from_css(input)?;
    let justify = if input.is_exhausted() {
      align
    } else {
      T::from_css(input)?
    };
    if !input.is_exhausted() {
      return Err(unexpected_token!(T, input.next()?,));
    }
    Ok(Self { align, justify })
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
  /// Items are packed toward the physical left edge of a horizontal container.
  Left,
  /// `safe left`.
  SafeLeft,
  /// `unsafe left`.
  UnsafeLeft,
  /// Items are packed toward the physical right edge of a horizontal container.
  Right,
  /// `safe right`.
  SafeRight,
  /// `unsafe right`.
  UnsafeRight,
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
    "left" => Left / SafeLeft / UnsafeLeft,
    "right" => Right / SafeRight / UnsafeRight,
  },
  plain {
    "normal" => Normal,
    "stretch" => Stretch,
    "space-between" => SpaceBetween,
    "space-around" => SpaceAround,
    "space-evenly" => SpaceEvenly,
  }
);

impl JustifyContent {
  /// Parses `align-content`, which rejects physical `left` and `right`.
  pub(crate) fn parse_align_content<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let value = Self::from_css_in(input)?;

    if matches!(value.split_overflow().0, Self::Left | Self::Right) {
      return Err(input.new_error_for_next_token());
    }

    Ok(value)
  }

  /// Resolves `left` and `right` to `start` or `end` for the axis and `direction`.
  pub(crate) fn resolve_physical(self, is_horizontal: bool, direction: Direction) -> Self {
    let (value, overflow) = self.split_overflow();
    let is_end = match value {
      Self::Left if is_horizontal => direction == Direction::Rtl,
      Self::Right if is_horizontal => direction != Direction::Rtl,
      Self::Left | Self::Right => false,
      _ => return self,
    };

    match (is_end, overflow) {
      (false, None) => Self::Start,
      (false, Some(true)) => Self::SafeStart,
      (false, Some(false)) => Self::UnsafeStart,
      (true, None) => Self::End,
      (true, Some(true)) => Self::SafeEnd,
      (true, Some(false)) => Self::UnsafeEnd,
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

impl AlignItems {
  /// Parses `align-self` and `justify-self`, where `auto` inherits from the parent container.
  pub(crate) fn parse_self<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    if input
      .try_parse(|input| input.expect_ident_matching("auto"))
      .is_ok()
    {
      return Ok(Self::Normal);
    }

    Self::from_css_in(input)
  }
}

impl<T: Copy> Place<T> {
  fn parse_pair<'i>(
    input: &mut ValueParser<'_, 'i>,
    first: fn(&mut ValueParser<'_, 'i>) -> ParseResult<'i, T>,
    second: fn(&mut ValueParser<'_, 'i>) -> ParseResult<'i, T>,
  ) -> ParseResult<'i, Self> {
    let align = first(input)?;
    let justify = if input.is_exhausted() {
      align
    } else {
      second(input)?
    };
    if !input.is_exhausted() {
      return Err(input.new_error_for_next_token());
    }
    Ok(Self { align, justify })
  }
}

impl PlaceSelf {
  /// Parses `place-self`, accepting `auto` on either axis.
  pub(crate) fn parse_self<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Self::parse_pair(input, AlignItems::parse_self, AlignItems::parse_self)
  }
}

impl PlaceContent {
  /// Parses `place-content`, rejecting `left` and `right` on the `align-content` axis.
  pub(crate) fn parse_place_content<'i>(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    Self::parse_pair(
      input,
      JustifyContent::parse_align_content,
      JustifyContent::from_css_in,
    )
  }
}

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
      ("left", JustifyContent::Left),
      ("right", JustifyContent::Right),
      ("safe left", JustifyContent::SafeLeft),
      ("unsafe right", JustifyContent::UnsafeRight),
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

  #[test]
  fn self_alignment_and_baseline_qualifiers() {
    assert_eq!(
      AlignItems::from_css_str("first baseline"),
      Ok(AlignItems::Baseline)
    );
    assert!(AlignItems::from_css_str("last baseline").is_err());
    assert!(AlignItems::from_css_str("auto").is_err());
    assert!(AlignItems::from_css_str("safe first baseline").is_err());
    assert!(AlignItems::from_css_str("first center").is_err());
  }
}

//! CSS Transitions properties (`transition-*` and `transition` shorthand).

use std::fmt;

use cssparser::{Token, match_ignore_ascii_case, serialize_identifier};

use crate::style::{
  AnimationDurations, AnimationTime, AnimationTimingFunction, AnimationTimingFunctions,
  ComputedValue, CssWideKeyword, FromCss, FromCssStr, Holds, LonghandId, NonNegative, ParseResult,
  PropertyId, PropertyMask, ShorthandId, ToCss, ValueParser, impl_comma_list_from_css,
  impl_css_enum, next_is_comma, unexpected_token,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TransitionPropertyKind {
  None,
  All,
  Longhand(LonghandId),
  Shorthand(ShorthandId),
  Unknown(Box<str>),
}

/// One entry in `transition-property`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionProperty(pub(crate) TransitionPropertyKind);

impl Default for TransitionProperty {
  fn default() -> Self {
    Self(TransitionPropertyKind::All)
  }
}

impl TransitionProperty {
  pub(crate) fn add_physical_targets(&self, rtl: bool, mask: &mut PropertyMask) {
    match &self.0 {
      TransitionPropertyKind::None | TransitionPropertyKind::Unknown(_) => {}
      TransitionPropertyKind::All => mask.union(&LonghandId::transitionable()),
      TransitionPropertyKind::Longhand(longhand) => {
        mask.insert(longhand.physical(rtl));
      }
      TransitionPropertyKind::Shorthand(shorthand) => {
        for longhand in PropertyId::Shorthand(*shorthand).target_longhands().iter() {
          mask.insert(longhand.physical(rtl));
        }
      }
    }
  }

  pub(crate) fn matches(&self, longhand: LonghandId, rtl: bool) -> bool {
    match &self.0 {
      TransitionPropertyKind::None | TransitionPropertyKind::Unknown(_) => false,
      TransitionPropertyKind::All => true,
      TransitionPropertyKind::Longhand(target) => target.physical(rtl) == longhand,
      TransitionPropertyKind::Shorthand(shorthand) => PropertyId::Shorthand(*shorthand)
        .target_longhands()
        .iter()
        .any(|target| target.physical(rtl) == longhand),
    }
  }

  pub(crate) const fn is_none(&self) -> bool {
    matches!(self.0, TransitionPropertyKind::None)
  }

  fn from_ident(ident: &str) -> Option<Self> {
    if CssWideKeyword::from_css_str(ident).is_ok() {
      return None;
    }
    Some(Self(match_ignore_ascii_case! { ident,
      "none" => TransitionPropertyKind::None,
      "all" => TransitionPropertyKind::All,
      _ => match PropertyId::from_kebab_case(ident) {
        PropertyId::All => TransitionPropertyKind::All,
        PropertyId::Longhand(l) => TransitionPropertyKind::Longhand(l),
        PropertyId::Shorthand(s) => TransitionPropertyKind::Shorthand(s),
        PropertyId::Custom | PropertyId::Ignored => TransitionPropertyKind::Unknown(ident.into()),
      },
    }))
  }
}

impl ComputedValue for TransitionProperty {
  fn list_bytes(&self, _: &mut Holds) -> usize {
    match &self.0 {
      TransitionPropertyKind::Unknown(name) => name.len(),
      _ => 0,
    }
  }
}

impl ToCss for TransitionProperty {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    match &self.0 {
      TransitionPropertyKind::None => dest.write_str("none"),
      TransitionPropertyKind::All => dest.write_str("all"),
      TransitionPropertyKind::Longhand(l) => dest.write_str(l.css_name()),
      TransitionPropertyKind::Shorthand(s) => dest.write_str(s.css_name()),
      TransitionPropertyKind::Unknown(name) => serialize_identifier(name, dest),
    }
  }
}

impl<'i> FromCss<'i> for TransitionProperty {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let token = input.next()?;
    if let Token::Ident(ident) = token
      && let Some(prop) = Self::from_ident(ident)
    {
      return Ok(prop);
    }
    Err(unexpected_token!(token))
  }

  const VALID_TOKENS: &'static [&'static str] = &["none", "all", "<custom-ident>"];
}

/// Parsed values for `transition-property`.
pub(crate) type TransitionProperties = Box<[TransitionProperty]>;

impl<'i> FromCss<'i> for TransitionProperties {
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let items: Self = input
      .comma_separated(TransitionProperty::from_css_in)?
      .into_boxed_slice();
    if items.len() > 1 && items.iter().any(TransitionProperty::is_none) {
      return Err(input.new_error_for_next_token());
    }
    Ok(items)
  }

  const VALID_TOKENS: &'static [&'static str] = &["none", "all", "<custom-ident>"];
}

impl_css_enum! {
  /// Controls whether discrete properties participate in transitions.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
  pub enum TransitionBehavior {
    /// Only non-discrete properties transition.
    #[default]
    Normal => "normal",
    /// Discrete properties participate in transitions.
    AllowDiscrete => "allow-discrete",
  }
}

/// Parsed values for `transition-behavior`.
pub(crate) type TransitionBehaviors = Box<[TransitionBehavior]>;

impl_comma_list_from_css!(TransitionBehaviors, TransitionBehavior);

/// Parsed layers for the `transition` shorthand.
#[derive(Debug, Clone, PartialEq)]
pub struct Transitions {
  pub(crate) property: TransitionProperties,
  pub(crate) duration: AnimationDurations,
  pub(crate) timing_function: AnimationTimingFunctions,
  pub(crate) delay: AnimationDurations,
  pub(crate) behavior: TransitionBehaviors,
}

impl<'i> FromCss<'i> for Transitions {
  #[inline(never)]
  fn from_css_in(input: &mut ValueParser<'_, 'i>) -> ParseResult<'i, Self> {
    let mut property = Vec::new();
    let mut duration = Vec::new();
    let mut timing_function = Vec::new();
    let mut delay = Vec::new();
    let mut behavior = Vec::new();

    loop {
      let mut prop = TransitionProperty::default();
      let mut dur = AnimationTime::default();
      let mut tf = AnimationTimingFunction::default();
      let mut del = AnimationTime::default();
      let mut beh = TransitionBehavior::default();
      let (mut has_prop, mut has_dur, mut has_tf, mut has_del, mut has_beh) =
        (false, false, false, false, false);

      while !input.is_exhausted() && !next_is_comma(input) {
        if (!has_dur || !has_del)
          && let Ok(mut value) = input.try_parse(AnimationTime::from_css)
        {
          if !has_dur && NonNegative::restrict(&mut value) {
            dur = value;
            has_dur = true;
          } else if !has_del {
            del = value;
            has_del = true;
          } else {
            return Err(input.new_error_for_next_token());
          }
          continue;
        }
        if !has_tf && let Ok(value) = input.try_parse(AnimationTimingFunction::from_css) {
          tf = value;
          has_tf = true;
          continue;
        }
        let token = input.next()?;
        if let Token::Ident(ident) = token {
          if !has_beh {
            let parsed_beh = match_ignore_ascii_case! { ident.as_ref(),
              "normal" => Some(TransitionBehavior::Normal),
              "allow-discrete" => Some(TransitionBehavior::AllowDiscrete),
              _ => None,
            };
            if let Some(value) = parsed_beh {
              beh = value;
              has_beh = true;
              continue;
            }
          }
          if !has_prop && let Some(value) = TransitionProperty::from_ident(ident) {
            prop = value;
            has_prop = true;
            continue;
          }
        }
        return Err(unexpected_token!(token));
      }

      if !(has_prop || has_dur || has_tf || has_del || has_beh) {
        let token = input.next()?;
        return Err(unexpected_token!(token));
      }

      property.push(prop);
      duration.push(dur);
      timing_function.push(tf);
      delay.push(del);
      behavior.push(beh);

      if input.is_exhausted() {
        break;
      }
      input.expect_comma()?;
    }

    if property.len() > 1 && property.iter().any(TransitionProperty::is_none) {
      return Err(input.new_error_for_next_token());
    }

    Ok(Self {
      property: property.into_boxed_slice(),
      duration: duration.into_boxed_slice(),
      timing_function: timing_function.into_boxed_slice(),
      delay: delay.into_boxed_slice(),
      behavior: behavior.into_boxed_slice(),
    })
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "<transition-property>",
    "<time>",
    "<easing-function>",
    "normal",
    "allow-discrete",
  ];
}

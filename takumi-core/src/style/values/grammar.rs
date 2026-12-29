use cssparser::{ParseError, Parser};

use crate::style::{ParseResult, ValueParser, keyword_index};

#[derive(Clone, Copy)]
pub(crate) enum Order {
  Any,
  Repeated,
}

/// The alternatives in each bracket of `[a | b] || c`, in serialization order.
pub(crate) fn keywords<'i>(
  input: &mut Parser<'i>,
  groups: &[&[&'static str]],
  selected: &mut [Option<usize>],
  order: Order,
) -> ParseResult<'i, ()> {
  let mut any = false;
  while let Ok(ident) = input.try_parse(Parser::expect_ident_cloned) {
    let Some((slot, choice)) = groups
      .iter()
      .zip(selected.iter_mut())
      .find_map(|(names, slot)| keyword_index(&ident, names).map(|choice| (slot, choice)))
    else {
      return Err(ParseError::unexpected_token());
    };
    if slot.replace(choice).is_some() && matches!(order, Order::Any) {
      return Err(ParseError::unexpected_token());
    }
    any = true;
  }
  let complete = match order {
    Order::Any => any,
    Order::Repeated => input.is_exhausted(),
  };
  if !complete {
    return Err(input.new_error_for_next_token());
  }
  Ok(())
}

pub(crate) type Leaf<T> = for<'i> fn(&mut ValueParser<'_, 'i>, &mut T) -> ParseResult<'i, ()>;

type ParseLeaf<'a, 'i> = dyn FnMut(usize, &mut ValueParser<'_, 'i>) -> ParseResult<'i, ()> + 'a;

/// Try alternatives in grammar order. A successful leaf consumes one component.
pub(crate) fn unordered<'i>(
  input: &mut ValueParser<'_, 'i>,
  order: Order,
  count: usize,
  parse: &mut ParseLeaf<'_, 'i>,
) {
  let mut seen = 0u32;
  while !input.is_exhausted() {
    let Some(index) = (0..count).find(|&i| {
      (seen & (1 << i) == 0 || matches!(order, Order::Repeated))
        && input.try_value(|input| parse(i, input)).is_ok()
    }) else {
      break;
    };
    seen |= 1 << index;
  }
}

macro_rules! css_value {
  (
    slash $(#[$attr:meta])* pub struct $name:ident {
      $(#[$first_doc:meta])* $first:ident: $ty:ty,
      $($(#[$doc:meta])* $field:ident: $next:ty = $fallback:expr,)+
    }
    $tokens:expr $(; $end:ident)?
  ) => {
    $(#[$attr])*
    pub struct $name {
      $(#[$first_doc])* pub $first: $ty,
      $($(#[$doc])* pub $field: $next,)+
    }

    impl<'i> $crate::style::FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = $tokens;

      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> $crate::style::ParseResult<'i, Self> {
        let $first = <$ty as $crate::style::FromCss>::from_css(input)?;
        $(let $field = if input.try_parse(|input| input.expect_delim('/')).is_ok() {
          <$next as $crate::style::FromCss>::from_css(input)?
        } else {
          $fallback
        };)+
        $(if !input.$end() {
          return Err($crate::style::unexpected_token!(input.next()?));
        })?
        Ok(Self { $first, $($field,)+ })
      }
    }
  };
  (@read $input:ident, $keyword:literal) => {{
    $input.expect_ident_matching($keyword)?;
    true
  }};
  (@read $input:ident, $parse:path) => { $parse($input)? };
  (unordered $name:ident $order:ident $tokens:expr, { $($field:ident $op:tt $($parse:tt)::+),+ $(,)? }) => {
    impl<'i> $crate::style::FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = $tokens;

      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> $crate::style::ParseResult<'i, Self> {
        const LEAVES: &[$crate::style::values::grammar::Leaf<$name>] = &[
          $(|input, value| { value.$field $op $crate::style::values::grammar::css_value!(@read input, $($parse)::+); Ok(()) },)+
        ];
        let mut result = Self::default();
        $crate::style::values::grammar::unordered(input, $crate::style::values::grammar::Order::$order, LEAVES.len(),
          &mut |index, input| LEAVES[index](input, &mut result));
        if !input.is_exhausted() {
          return Err($crate::style::unexpected_token!(input.next()?));
        }
        Ok(result)
      }
    }
  };
  (sequence $name:ident { $first:ident: $ty:ty => $token:literal, $($field:ident: $optional:ty => $key:literal),+ $(,)? }) => {
    impl<'i> $crate::style::FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = &[$token, $($key),+];
      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> $crate::style::ParseResult<'i, Self> {
        Ok(Self {
          $first: <$ty as $crate::style::FromCss>::from_css_in(input)?,
          $($field: input.try_parse(<$optional as $crate::style::FromCss>::from_css).ok(),)+
        })
      }
    }
  };
  (@parse $name:ident, $order:ident, [$($alias:literal => $preset:expr,)*],
    [$($token:expr,)*], $($field:ident => $keys:expr, $values:expr;)+
  ) => {
    impl<'i> $crate::style::FromCss<'i> for $name {
      const VALID_TOKENS: &'static [&'static str] = &[$($alias,)* $($token,)*];

      fn from_css_in(input: &mut $crate::style::ValueParser<'_, 'i>) -> $crate::style::ParseResult<'i, Self> {
        $(if input.try_parse(|input| input.expect_ident_matching($alias)).is_ok() {
          return Ok($preset);
        })*
        const GROUPS: &[&[&str]] = &[$($keys),+];
        let mut selected = [None; GROUPS.len()];
        $crate::style::values::grammar::keywords(input, GROUPS, &mut selected, $crate::style::values::grammar::Order::$order)?;
        let [$($field),+] = selected;
        Ok(Self {
          $($field: $field.map(|i| $values[i]).unwrap_or_default(),)+
        })
      }
    }
  };
  (
    $name:ident: $($alias:literal => $preset:expr,)* $order:ident {
      $($field:ident: $ty:ty => $token:literal),+ $(,)?
    }
  ) => {
    $crate::style::values::grammar::css_value!(@parse $name, $order, [$($alias => $preset,)*],
      [$($token,)+], $($field => <$ty as $crate::style::FromCss>::VALID_TOKENS, <$ty>::KEYWORD_VALUES;)+
    );
  };
  (
    $(#[$attr:meta])* pub struct $name:ident {
      $($(#[$doc:meta])* $field:ident: $ty:ty = [$($key:literal => $value:expr),+]),+ $(,)?
    }
    $($empty:literal |)? $order:ident
  ) => {
    $(#[$attr])*
    pub struct $name {
      $($(#[$doc])* pub $field: $ty,)+
    }

    impl $crate::style::ComputedValue for $name {}

    $crate::style::values::grammar::css_value!(@parse $name, $order, [$($empty => Self::default(),)?],
      [$($($key,)+)+], $($field => &[$($key),+], [$($value),+];)+
    );

    impl $crate::style::ToCss for $name {
      fn to_css<W: std::fmt::Write>(&self, dest: &mut W) -> std::fmt::Result {
        let parts = [$($((self.$field == $value).then_some($key),)+)+];
        $crate::style::write_keywords(dest, parts.into_iter().flatten(), concat!($($empty)?))
      }
    }
  };
}

pub(crate) use css_value;

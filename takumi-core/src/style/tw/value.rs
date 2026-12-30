//! The value in a utility's name, as `4` in `mt-4` or `[2rem]` in `mt-[2rem]`.

use std::borrow::Cow;

use super::{decode_arbitrary_value, is_ident_byte as is_ident, table::theme_variable};
use crate::style::values::number;

/// What a name stands for.
pub(super) enum Reading {
  /// CSS that holds everywhere.
  Known(String),
  /// The theme variable a document would have to define.
  Themed(String),
}

/// A value as the class spells it.
pub(super) enum Value<'c> {
  /// A name or number, as in `mt-4`.
  Named(&'c str),
  /// CSS in brackets, or a variable in parentheses, after the type `[length:…]` gives it.
  Arbitrary {
    data_type: Option<&'c str>,
    css: Cow<'c, str>,
  },
}

/// The kind of value [`length`] reads.
pub(super) const LENGTH: &str = "length-name";

/// The colour keywords every colour utility takes.
const COLOR_KEYWORDS: [(&str, &str); 3] = [
  ("current", "currentcolor"),
  ("inherit", "inherit"),
  ("transparent", "transparent"),
];

impl<'c> Value<'c> {
  pub(super) fn parse(text: &'c str) -> Option<Self> {
    let bracketed = text
      .strip_prefix('[')
      .and_then(|text| text.strip_suffix(']'));

    if let Some(inner) = bracketed {
      let (data_type, css) = split_data_type(inner);

      return (!css.trim_matches('_').is_empty()).then(|| Self::Arbitrary {
        data_type,
        css: decode_arbitrary_value(css),
      });
    }

    let Some(inner) = text
      .strip_prefix('(')
      .and_then(|text| text.strip_suffix(')'))
    else {
      return (!text.is_empty()).then_some(Self::Named(text));
    };
    let (data_type, variable) = split_data_type(inner);

    variable.starts_with("--").then(|| Self::Arbitrary {
      data_type,
      css: format!("var({})", decode_arbitrary_value(variable)).into(),
    })
  }

  /// The CSS a name stands for as `kind`.
  pub(super) fn named(&self, kind: &str) -> Option<Reading> {
    let Self::Named(name) = *self else {
      return None;
    };

    if !kind.starts_with("--") {
      return scaled(name, kind).map(Reading::Known);
    }
    if kind == "--color"
      && let Some((_, css)) = COLOR_KEYWORDS.iter().find(|(keyword, _)| name == *keyword)
    {
      return Some(Reading::Known((*css).to_owned()));
    }
    // Tailwind reads `.` in a key as `_`.
    if !name.bytes().all(|byte| is_ident(byte) || byte == b'.') {
      return None;
    }

    let variable = format!("{kind}-{}", name.replace('.', "_"));

    Some(match theme_variable(&variable) {
      Some(_) => Reading::Known(format!("var({variable})")),
      None => Reading::Themed(variable),
    })
  }

  /// The number in brackets with `unit`, which CSS would not take without one.
  pub(super) fn with_unit(&self, unit: &str) -> Option<String> {
    match self {
      Self::Arbitrary { css, .. } if number(css).is_some() => Some(format!("{css}{unit}")),
      _ => None,
    }
  }
}

fn scaled(name: &str, kind: &str) -> Option<String> {
  match kind {
    "s" => spacing(name).or_else(|| scaled(name, "f")),
    LENGTH => length(name),
    "f" => fraction(name).map(|(part, whole)| format!("calc({part} / {whole} * 100%)")),
    "r" => fraction(name).map(|_| name.to_owned()),
    "p" => number(name.strip_suffix('%')?).map(|_| name.to_owned()),
    _ => {
      let unit = kind.strip_prefix('#')?;

      number(name).map(|_| format!("{name}{unit}"))
    }
  }
}

/// The type `[length:…]` names, and the CSS after it.
fn split_data_type(text: &str) -> (Option<&str>, &str) {
  match text.split_once(':') {
    Some((name, css))
      if !name.is_empty()
        && !name.starts_with('-')
        && name
          .bytes()
          .all(|byte| byte.is_ascii_lowercase() || byte == b'-') =>
    {
      (Some(name), css)
    }
    _ => (None, text),
  }
}

/// `css` times -1.
pub(super) fn negated(css: &str) -> String {
  if css.starts_with(|first: char| first.is_ascii_digit())
    && css
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'%'))
  {
    format!("-{css}")
  } else {
    format!("calc({css} * -1)")
  }
}

/// A number written in digits alone.
fn number(text: &str) -> Option<f32> {
  text
    .bytes()
    .all(|byte| byte.is_ascii_digit() || byte == b'.')
    .then(|| number::parse(text))
    .flatten()
    .map(|number| number as f32)
    .filter(|number| number.is_finite())
}

fn fraction(text: &str) -> Option<(&str, &str)> {
  text.split_once('/').filter(|(part, whole)| {
    [part, whole]
      .into_iter()
      .all(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
  })
}

/// The names every utility that takes a multiple of `--spacing` takes besides.
fn length(name: &str) -> Option<String> {
  Some(match name {
    "full" => "100%".to_owned(),
    "auto" => name.to_owned(),
    "prose" => "65ch".to_owned(),
    "dvw" | "svw" | "lvw" | "cqw" | "cqi" | "vi" | "dvh" | "svh" | "lvh" | "cqh" | "cqb" | "vb"
    | "vmin" | "cqmin" | "vmax" | "cqmax" => format!("100{name}"),
    _ => theme_variable(&format!("--container-{name}"))?.into_owned(),
  })
}

/// A multiple of `--spacing`.
fn spacing(name: &str) -> Option<String> {
  if name == "px" {
    return Some("1px".to_owned());
  }

  Some(match number(name)? {
    0.0 => "0px".to_owned(),
    1.0 => "var(--spacing)".to_owned(),
    _ => format!("calc(var(--spacing) * {name})"),
  })
}

/// Each byte of `css` outside quotes with where it stands and how many brackets are open around it,
/// a closing one among those it closes. A bracket opened before `css` counts as none.
pub(super) fn unquoted(css: &str) -> impl Iterator<Item = (usize, u8, u32)> {
  let (mut depth, mut quote, mut escaped) = (0_u32, None, false);

  css.bytes().enumerate().filter_map(move |(at, byte)| {
    let around = depth;

    if escaped || byte == b'\\' {
      escaped = !escaped;
      return None;
    }
    match (quote, byte) {
      (Some(open), _) => {
        if byte == open {
          quote = None;
        }
        return None;
      }
      (None, b'"' | b'\'') => quote = Some(byte),
      (None, b'(' | b'[' | b'{') => depth += 1,
      (None, b')' | b']' | b'}') => depth = depth.saturating_sub(1),
      (None, _) => {}
    }
    Some((at, byte, around))
  })
}

/// Where `wanted`, an ASCII character, first stands in `css` outside brackets and quotes. A closing
/// bracket is found where it closes one opened before `css`.
pub(super) fn find_top_level(css: &str, wanted: char) -> Option<usize> {
  unquoted(css)
    .find(|&(_, byte, depth)| depth == 0 && char::from(byte) == wanted)
    .map(|(at, ..)| at)
}

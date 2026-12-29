//! The value in a utility's name, as `4` in `mt-4` or `[2rem]` in `mt-[2rem]`.

use std::borrow::Cow;

use super::{decode_arbitrary_value, is_ident_byte as is_ident, table::theme_variable};
use crate::style::{Color, FromCssStr};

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

/// The types an arbitrary value may have, in the order they are tried.
const DATA_TYPES: [&str; 16] = [
  "image",
  "color",
  "number",
  "family-name",
  "percentage",
  "position",
  "bg-size",
  "line-width",
  "length",
  "url",
  "absolute-size",
  "relative-size",
  "ratio",
  "integer",
  "angle",
  "vector",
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

  /// The kind among `kinds` an arbitrary value is read as.
  pub(super) fn arbitrary_kind<'k>(&self, kinds: &[&'k str]) -> Option<&'k str> {
    let Self::Arbitrary { data_type, css } = self else {
      return None;
    };
    let find = |wanted: &str| kinds.iter().copied().find(|kind| *kind == wanted);

    match data_type {
      Some(data_type) => find(data_type),
      None if css.starts_with("var(") => None,
      None => DATA_TYPES
        .iter()
        .filter_map(|data_type| find(data_type))
        .find(|data_type| has_type(css, data_type)),
    }
    .or_else(|| find("*"))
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
    .then(|| text.parse::<f32>().ok())
    .flatten()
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

/// Whether `css` is a `data_type`, as Tailwind's [`inferDataType`](https://github.com/tailwindlabs/tailwindcss/blob/main/packages/tailwindcss/src/utils/infer-data-type.ts)
/// reads one.
fn has_type(css: &str, data_type: &str) -> bool {
  let every = |separator, is: fn(&str) -> bool| {
    let mut found = false;

    segments(css, separator)
      .map(str::trim)
      .filter(|part| !part.starts_with("var("))
      .all(|part| {
        found = true;
        is(part)
      })
      && found
  };

  match data_type {
    "color" => css.starts_with('#') || Color::from_css_str(css).is_ok() || is_color_function(css),
    "url" => css.starts_with("url("),
    "image" => every(',', |part| {
      function(part).is_some_and(|name| {
        matches!(
          name,
          "url" | "element" | "image" | "cross-fade" | "image-set"
        ) || name.ends_with("-gradient")
      })
    }),
    "percentage" => is_percentage(css),
    "length" => is_length(css),
    "number" => is_dimension(css, str::is_empty),
    "integer" => css.bytes().all(|byte| byte.is_ascii_digit()),
    "ratio" => segments(css, '/').count() == 2 && every('/', |part| part.parse::<f64>().is_ok()),
    "angle" => {
      function(css).is_none()
        && is_dimension(css, |unit| matches!(unit, "deg" | "rad" | "grad" | "turn"))
    }
    "vector" => segments(css, ' ').count() == 3 && every(' ', |part| part.parse::<f64>().is_ok()),
    "line-width" => every(' ', |part| {
      is_length(part)
        || is_dimension(part, str::is_empty)
        || matches!(part, "thin" | "medium" | "thick")
    }),
    "position" => every(' ', |part| {
      matches!(part, "center" | "top" | "right" | "bottom" | "left")
        || is_length(part)
        || is_percentage(part)
    }),
    "bg-size" => every(',', |part| {
      matches!(part, "cover" | "contain")
        || (segments(part, ' ').count() <= 2
          && segments(part, ' ')
            .all(|part| part == "auto" || is_length(part) || is_percentage(part)))
    }),
    "absolute-size" => matches!(
      css,
      "xx-small" | "x-small" | "small" | "medium" | "large" | "x-large" | "xx-large" | "xxx-large"
    ),
    "relative-size" => matches!(css, "larger" | "smaller"),
    "family-name" => every(',', |part| {
      !part.starts_with(|character: char| character.is_ascii_digit())
    }),
    _ => false,
  }
}

/// The function `css` opens with.
pub(super) fn function(css: &str) -> Option<&str> {
  css.split_once('(').map(|(name, _)| name)
}

pub(super) fn is_math(css: &str) -> bool {
  matches!(
    function(css),
    Some(
      "calc"
        | "min"
        | "max"
        | "mod"
        | "rem"
        | "sin"
        | "cos"
        | "tan"
        | "asin"
        | "acos"
        | "atan"
        | "atan2"
        | "pow"
        | "sqrt"
        | "hypot"
        | "log"
        | "exp"
        | "round"
        | "abs"
        | "sign"
        | "clamp"
    )
  )
}

pub(super) fn is_color_function(css: &str) -> bool {
  matches!(
    function(css),
    Some(
      "color"
        | "color-mix"
        | "contrast-color"
        | "device-cmyk"
        | "hsl"
        | "hsla"
        | "hwb"
        | "lab"
        | "lch"
        | "light-dark"
        | "oklab"
        | "oklch"
        | "rgb"
        | "rgba"
        | "--alpha"
    )
  )
}

/// Whether `css` is a number whose unit `is_unit` takes, or a math function.
fn is_dimension(css: &str, is_unit: impl Fn(&str) -> bool) -> bool {
  let end = css
    .rfind(|character: char| character.is_ascii_digit())
    .map_or(0, |last| last + 1);
  let (number, unit) = css.split_at(end);

  is_math(css) || (number.parse::<f64>().is_ok() && is_unit(unit))
}

fn is_percentage(css: &str) -> bool {
  is_dimension(css, |unit| unit == "%")
}

fn is_length(css: &str) -> bool {
  css.starts_with("--spacing(")
    || is_dimension(css, |unit| {
      !matches!(
        unit,
        "" | "deg" | "rad" | "grad" | "turn" | "s" | "ms" | "fr"
      ) && unit.bytes().all(|byte| byte.is_ascii_alphabetic())
    })
}

/// `css` split at each `separator` outside brackets and quotes.
pub(super) fn segments(css: &str, separator: char) -> impl Iterator<Item = &str> {
  let mut rest = Some(css);

  std::iter::from_fn(move || {
    let text = rest?;

    match find_top_level(text, separator) {
      Some(at) => {
        rest = Some(&text[at + separator.len_utf8()..]);
        Some(&text[..at])
      }
      None => rest.take(),
    }
  })
}

/// Where `wanted`, an ASCII character, first stands in `css` outside brackets and quotes. A closing
/// bracket is found where it closes one opened before `css`.
pub(super) fn find_top_level(css: &str, wanted: char) -> Option<usize> {
  let mut depth = 0_u32;
  let mut quote = None;
  let mut escaped = false;

  css.bytes().position(|byte| {
    if escaped {
      escaped = false;
      return false;
    }
    match (quote, byte) {
      (_, b'\\') => escaped = true,
      (Some(open), _) if byte == open => quote = None,
      (Some(_), _) => {}
      (None, _) if depth == 0 && char::from(byte) == wanted => return true,
      (None, b'"' | b'\'') => quote = Some(byte),
      (None, b'(' | b'[' | b'{') => depth += 1,
      (None, b')' | b']' | b'}') => depth = depth.saturating_sub(1),
      (None, _) => {}
    }
    false
  })
}

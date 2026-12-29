//! Tailwind's utilities and variables as sorted tables, which `scripts/tailwind-table.mts` writes
//! by asking Tailwind's own compiler.

use std::borrow::Cow;

use super::is_ident_byte;
use crate::style::rules::selector::hash_ascii_case_insensitive;

/// A row for each utility: its name, the values it takes, its CSS, and what it sorts by where its
/// declarations do not tell.
static UTILITIES: Table = {
  const TEXT: &str = include_str!("utilities.txt");
  static SLOTS: [u16; count_slots(TEXT)] = index(TEXT);

  Table {
    text: TEXT,
    slots: &SLOTS,
  }
};
/// A row for each variable of the default theme with its value, the shades of a colour sharing one,
/// and for each property with its initial value where Tailwind registers it, where it sorts, and
/// the value many utilities give it, which `=filter` stands for.
static VARIABLES: Table = {
  const TEXT: &str = include_str!("variables.txt");
  static SLOTS: [u16; count_slots(TEXT)] = index(TEXT);

  Table {
    text: TEXT,
    slots: &SLOTS,
  }
};
/// How many shades a colour has.
const SHADES: usize = 11;
/// A row for each variant that selects or asks something of the page: its name, where it sorts, and
/// the condition, `{}` standing for its value.
static VARIANTS: Table = {
  const TEXT: &str = include_str!("variants.txt");
  static SLOTS: [u16; count_slots(TEXT)] = index(TEXT);

  Table {
    text: TEXT,
    slots: &SLOTS,
  }
};
/// What Tailwind's own variables start with, which both tables write `$`.
const REGISTERED_PREFIX: &str = "--tw-";

/// What a utility writes for the values it takes.
#[derive(Clone, Copy)]
pub(super) struct UtilityRow {
  /// The kinds of value it takes, split by spaces, or none for a name that stands alone.
  pub(super) values: &'static str,
  /// The declarations, `{}` standing for the value, after the selector they apply to, if any.
  pub(super) css: &'static str,
  /// Tailwind's declaration count followed by the property indices, where it writes more
  /// declarations than these.
  pub(super) sort: Option<&'static str>,
}

/// Where the variant `name` sorts, and its condition.
pub(super) fn variant(name: &str) -> Option<(u8, &'static str)> {
  let (rank, condition) = VARIANTS.rows(name).next()?.split_once('\t')?;

  Some((rank.parse().ok()?, condition))
}

/// The rows of the utility `name`.
pub(super) fn utility(name: &str) -> impl Iterator<Item = UtilityRow> + Clone {
  UTILITIES.rows(name).map(|row| {
    let mut columns = row.split('\t');

    UtilityRow {
      values: columns.next().unwrap_or_default(),
      css: columns.next().unwrap_or_default(),
      sort: columns.next(),
    }
  })
}

/// Where the property `name` sorts.
pub(super) fn property_order(name: &str) -> Option<u16> {
  let row = match name.strip_prefix(REGISTERED_PREFIX) {
    Some(rest) => VARIABLES.rows(&format!("${rest}")).next(),
    None => VARIABLES.rows(name).next(),
  };

  row?.split('\t').nth(1)?.parse().ok()
}

/// The default theme's value of `name`.
pub(super) fn theme_variable(name: &str) -> Option<Cow<'static, str>> {
  if !name.starts_with("--") {
    return None;
  }
  if let Some(value) = VARIABLES.rows(name).next() {
    return (value.len() != SHADES * 6 || !name.starts_with("--color-")).then_some(value.into());
  }

  if !name.starts_with("--color-") {
    return None;
  }

  let (color, shade) = name.rsplit_once('-')?;
  let shade = match shade {
    "50" => 0,
    "950" => 10,
    _ => shade
      .strip_suffix("00")
      .and_then(|hundreds| hundreds.parse::<usize>().ok())
      .filter(|hundreds| (1..10).contains(hundreds) && shade.len() == 3)?,
  };
  let shades = VARIABLES.rows(color).next()?;

  Some(format!("#{}", shades.get(shade * 6..shade * 6 + 6)?).into())
}

/// The name and value of the declaration `text`.
pub(super) fn declaration(text: &'static str) -> Option<(Cow<'static, str>, Cow<'static, str>)> {
  let (name, value) = match text.strip_prefix('=') {
    Some(name) => (name, VARIABLES.rows(name).next()?.split('\t').nth(2)?),
    None => text.split_once(':')?,
  };
  let name = match name.strip_prefix('$') {
    Some(rest) => format!("{REGISTERED_PREFIX}{rest}").into(),
    None => name.into(),
  };

  Some((name, written_out(value)))
}

/// `css` with each `$name` it holds as the variable or the `var()` it stands for.
fn written_out(css: &'static str) -> Cow<'static, str> {
  let mut parts = css.split('$');
  let mut out = String::from(parts.next().unwrap_or_default());

  if out.len() == css.len() {
    return css.into();
  }
  for part in parts {
    if out.ends_with("var(") {
      out.push_str(REGISTERED_PREFIX);
      out.push_str(part);
      continue;
    }

    let end = part
      .bytes()
      .position(|byte| !is_ident_byte(byte))
      .unwrap_or(part.len());

    for text in ["var(", REGISTERED_PREFIX, &part[..end], ")", &part[end..]] {
      out.push_str(text);
    }
  }
  out.into()
}

/// The names of the default theme's variables that start with `prefix`.
pub(super) fn theme_variables(prefix: &str) -> impl Iterator<Item = &'static str> + use<'_> {
  VARIABLES
    .text
    .lines()
    .filter(move |row| row.starts_with(prefix))
    .filter_map(|row| row.split('\t').next())
}

/// The initial value of a variable Tailwind registers with `@property`, none of which inherit,
/// empty when it has none.
pub(super) fn registered_variable(name: &str) -> Option<Cow<'static, str>> {
  let row = VARIABLES
    .rows(&format!("${}", name.strip_prefix(REGISTERED_PREFIX)?))
    .next()?;

  row.split('\t').next().map(written_out)
}

/// Rows of a name, a tab and what the name stands for, those of one name together.
struct Table {
  text: &'static str,
  /// Where the first row of each name starts, by the name's hash and then the next free slot.
  slots: &'static [u16],
}

/// A slot no name takes.
const EMPTY: u16 = u16::MAX;

/// The end of the name that starts at `at` in `text`.
const fn name_end(text: &[u8], mut at: usize) -> usize {
  while text[at] != b'\t' && text[at] != b'\n' {
    at += 1;
  }
  at
}

/// The start of the first row after `at` in `text` whose name is not the one at `at`.
const fn next_name(text: &[u8], at: usize) -> usize {
  let length = name_end(text, at) - at;
  let mut row = at;

  loop {
    while text[row] != b'\n' {
      row += 1;
    }
    row += 1;

    let mut same = 0;

    while row < text.len() && same < length && text[row + same] == text[at + same] {
      same += 1;
    }
    if row == text.len() || same < length || name_end(text, row) != row + length {
      return row;
    }
  }
}

/// How many slots the names of `text` take, at most four in five of them in use.
const fn count_slots(text: &str) -> usize {
  let (text, mut names, mut at) = (text.as_bytes(), 0_usize, 0);

  while at < text.len() {
    names += 1;
    at = next_name(text, at);
  }
  (names * 5 / 4).next_power_of_two()
}

const fn index<const SLOTS: usize>(text: &str) -> [u16; SLOTS] {
  assert!(text.len() < EMPTY as usize);

  let (bytes, mut slots, mut at) = (text.as_bytes(), [EMPTY; SLOTS], 0);

  while at < bytes.len() {
    let (_, name) = text.split_at(at);
    let (name, _) = name.split_at(name_end(bytes, at) - at);
    let mut slot = hash_ascii_case_insensitive(name) as usize % SLOTS;

    while slots[slot] != EMPTY {
      slot = (slot + 1) % SLOTS;
    }
    slots[slot] = at as u16;
    at = next_name(bytes, at);
  }
  slots
}

impl Table {
  /// What follows `name` in each of its rows.
  fn rows(&'static self, name: &str) -> impl Iterator<Item = &'static str> + Clone {
    let size = self.slots.len();
    let mut slot = hash_ascii_case_insensitive(name) as usize % size;
    let mut rest = "";

    while self.slots[slot] != EMPTY {
      let row = &self.text[usize::from(self.slots[slot])..];

      if after_name(row, name).is_some() {
        rest = row;
        break;
      }
      slot = (slot + 1) % size;
    }

    let length = name.len();
    let name = &rest[..length.min(rest.len())];

    std::iter::from_fn(move || {
      let row = after_name(rest, name).filter(|_| !rest.is_empty())?;
      let end = row.bytes().position(|byte| byte == b'\n')?;

      rest = &row[end + 1..];
      Some(&row[..end])
    })
  }
}

/// What follows `name` and its tab in `rows`, up to the end of the table, if they start with it.
fn after_name<'t>(rows: &'t str, name: &str) -> Option<&'t str> {
  let rest = rows.strip_prefix(name)?;

  rest
    .strip_prefix('\t')
    .or_else(|| rest.starts_with('\n').then_some(rest))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_row_is_found_by_its_name() {
    for table in [&UTILITIES, &VARIABLES, &VARIANTS] {
      assert!(table.text.is_ascii());
      for row in table.text.lines() {
        let (name, rest) = row.split_once('\t').unwrap_or((row, ""));

        assert!(table.rows(name).any(|found| found == rest), "{name}");
      }
      for name in ["", "nonsense", "~"] {
        assert!(table.rows(name).next().is_none(), "{name}");
      }
    }
  }

  #[test]
  fn a_dollar_stands_for_a_variable_of_tailwinds_own() {
    for (css, expected) in [
      ("$a-b $c", "var(--tw-a-b) var(--tw-c)"),
      ("calc(1px * $a)", "calc(1px * var(--tw-a))"),
      ("var($a, $b)", "var(--tw-a, var(--tw-b))"),
      ("none", "none"),
    ] {
      assert_eq!(written_out(css), expected);
    }
  }

  #[test]
  fn a_shade_is_read_from_the_row_of_its_colour() {
    for (name, value) in [
      ("--color-red-50", Some("#fef2f2")),
      ("--color-red-500", Some("#fb2c36")),
      ("--color-red-950", Some("#460809")),
      ("--color-black", Some("#000")),
      ("--color-red", None),
      ("--color-red-0500", None),
      ("--color-red-550", None),
      ("--color-red-1000", None),
      ("--color-brand-500", None),
    ] {
      assert_eq!(theme_variable(name).as_deref(), value, "{name}");
    }
  }
}

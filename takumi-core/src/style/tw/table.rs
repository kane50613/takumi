//! Tailwind's utilities and variables as sorted tables, which `scripts/tailwind-table.mts` writes
//! by asking Tailwind's own compiler.

use std::{borrow::Cow, cmp::Ordering, iter, ops::Range, sync::LazyLock};

use super::is_ident_byte;

/// A row for each utility: its name, the values it takes, its CSS, and what it sorts by where its
/// declarations do not tell.
static UTILITIES: LazyLock<Table> = LazyLock::new(|| Table::new(include_str!("utilities.txt")));
/// A row for each variable of the default theme with its value, the shades of a colour sharing one,
/// and for each property with its initial value where Tailwind registers it, where it sorts, and
/// the value many utilities give it, which `=filter` stands for.
static VARIABLES: LazyLock<Table> = LazyLock::new(|| Table::new(include_str!("variables.txt")));
/// A row for each variant that selects or asks something of the page: its name, where it sorts, and
/// the condition, `{}` standing for its value.
static VARIANTS: LazyLock<Table> = LazyLock::new(|| Table::new(include_str!("variants.txt")));
/// How many shades a colour has.
const SHADES: usize = 11;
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
  let (rank, condition) = VARIANTS.find(name)?.split_once('\t')?;

  Some((rank.parse().ok()?, condition))
}

/// The utilities whose name is `token`, or what it has before one of its dashes, the longest first:
/// the length of the name, and its rows.
pub(super) fn utilities(
  token: &str,
) -> impl Iterator<Item = (usize, impl Iterator<Item = UtilityRow> + Clone + use<>)> {
  UTILITIES.roots(token).map(|(length, rows)| {
    let rows = rows.map(move |row| {
      let mut columns = UTILITIES.after_name(row, length).split('\t');

      UtilityRow {
        values: columns.next().unwrap_or_default(),
        css: columns.next().unwrap_or_default(),
        sort: columns.next(),
      }
    });

    (length, rows)
  })
}

/// The columns of the property `name`, which a table may have written with `$`.
fn property(name: &str) -> Option<impl Iterator<Item = &'static str>> {
  let row = match name.strip_prefix(REGISTERED_PREFIX) {
    Some(rest) => VARIABLES.find(&format!("${rest}")),
    None => VARIABLES.find(name),
  };

  row.map(|row| row.split('\t'))
}

/// Where the property `name` sorts.
pub(super) fn property_order(name: &str) -> Option<u16> {
  property(name)?.nth(1)?.parse().ok()
}

/// The default theme's value of `name`.
pub(super) fn theme_variable(name: &str) -> Option<Cow<'static, str>> {
  if !name.starts_with("--") {
    return None;
  }

  let (length, mut rows) = VARIABLES.roots(name).next()?;
  let value = VARIABLES.after_name(rows.next()?, length);
  let is_palette = name.starts_with("--color-") && value.len() == SHADES * 6;

  if length == name.len() {
    return (!is_palette).then_some(value.into());
  }

  let shade = match &name[length + 1..] {
    "50" => 0,
    "950" => 10,
    shade => shade
      .strip_suffix("00")
      .filter(|hundreds| hundreds.len() == 1)
      .and_then(|hundreds| hundreds.parse::<usize>().ok())
      .filter(|&hundreds| hundreds > 0)?,
  };

  is_palette.then(|| format!("#{}", &value[shade * 6..shade * 6 + 6]).into())
}

/// The name and value of the declaration `text`.
pub(super) fn declaration(text: &'static str) -> Option<(Cow<'static, str>, Cow<'static, str>)> {
  let (name, value) = match text.strip_prefix('=') {
    Some(name) => (name, property(name)?.nth(2)?),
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
    .names()
    .filter(move |name| name.starts_with(prefix))
}

/// The initial value of a variable Tailwind registers with `@property`, none of which inherit,
/// empty when it has none.
pub(super) fn registered_variable(name: &str) -> Option<Cow<'static, str>> {
  let mut columns = name
    .starts_with(REGISTERED_PREFIX)
    .then(|| property(name))??;

  columns.next().map(written_out)
}

/// Rows of a name, a tab and what the name stands for, in the order of their names.
struct Table {
  text: &'static str,
  /// Where each row starts, and the end of the text.
  starts: Box<[u16]>,
}

impl Table {
  fn new(text: &'static str) -> Self {
    let ends = text.match_indices('\n').map(|(at, _)| at as u16 + 1);

    Self {
      text,
      starts: iter::once(0).chain(ends).collect(),
    }
  }

  fn len(&self) -> usize {
    self.starts.len() - 1
  }

  /// The row `index`.
  fn row(&self, index: usize) -> &'static str {
    &self.text[usize::from(self.starts[index])..usize::from(self.starts[index + 1]) - 1]
  }

  /// What the row `index` has after a name of `length`.
  fn after_name(&self, index: usize, length: usize) -> &'static str {
    self.row(index).get(length + 1..).unwrap_or_default()
  }

  /// The names of the rows.
  fn names(&self) -> impl Iterator<Item = &'static str> {
    (0..self.len()).filter_map(|index| self.row(index).split('\t').next())
  }

  /// What the first row of `name` stands for.
  fn find(&self, name: &str) -> Option<&'static str> {
    let (length, mut rows) = self.roots(name).next()?;

    (length == name.len())
      .then(|| rows.next())?
      .map(|row| self.after_name(row, length))
  }

  /// How many of the first `end` rows have a name that is not after `name`.
  fn count_to(&self, name: &str, end: usize) -> usize {
    let text = self.text.as_bytes();

    self.starts[..end].partition_point(|&start| {
      let row = &text[usize::from(start)..];
      let shared = name.len().min(row.len());

      match row[..shared].cmp(name.as_bytes()) {
        Ordering::Equal => matches!(row.get(shared), Some(b'\t' | b'\n')),
        order => order.is_lt(),
      }
    })
  }

  /// The names that are `token`, or what it has before one of its dashes, the longest first: the
  /// length of each, and its rows.
  fn roots(&self, token: &str) -> impl Iterator<Item = (usize, Range<usize>)> {
    let mut rest = token.len();
    let mut end = self.len();

    iter::from_fn(move || {
      while rest > 0 {
        end = self.count_to(&token[..rest], end);

        // Every name that `token` starts with stands before this one, and is in what they share.
        let row = self.row(end.checked_sub(1)?).as_bytes();
        let token = &token.as_bytes()[..rest];
        let shared = row.iter().zip(token).take_while(|(a, b)| a == b).count();
        let is_end = |row: &[u8]| row.get(shared).is_none_or(|&byte| byte == b'\t');
        let is_root = is_end(row) && token.get(shared).is_none_or(|&byte| byte == b'-');
        let searched = if is_root {
          shared
        } else {
          rest.min(shared + 1)
        };

        rest = token[..searched]
          .iter()
          .rposition(|&byte| byte == b'-')
          .unwrap_or(0);

        if is_root {
          let last = end;

          while end > 0
            && let other = self.row(end - 1).as_bytes()
            && other.starts_with(&row[..shared])
            && is_end(other)
          {
            end -= 1;
          }
          return Some((shared, end..last));
        }
      }
      None
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The names `token` starts with, found by asking for each.
  fn expected_roots(table: &Table, token: &str) -> Vec<usize> {
    let mut lengths: Vec<usize> = table
      .names()
      .filter(|name| {
        token
          .strip_prefix(name)
          .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
      })
      .map(str::len)
      .collect();

    lengths.dedup();
    lengths.reverse();
    lengths
  }

  #[test]
  fn every_row_is_found_by_its_name_and_by_a_longer_one() {
    for table in [&*UTILITIES, &*VARIABLES, &*VARIANTS] {
      assert!(table.text.is_ascii());
      assert!(table.names().is_sorted());
      for name in table.names() {
        for token in [name.to_owned(), format!("{name}-4"), format!("{name}x-a-b")] {
          let found: Vec<usize> = table.roots(&token).map(|(length, _)| length).collect();

          assert_eq!(found, expected_roots(table, &token), "{token}");
        }

        let (_, rows) = table.roots(name).next().unwrap();
        let count = table.names().filter(|other| *other == name).count();

        assert_eq!(rows.len(), count, "{name}");
        assert!(
          rows
            .into_iter()
            .all(|row| table.names().nth(row) == Some(name)),
          "{name}"
        );
      }
      for token in ["", "-", "~", "nonsense", "é-ü"] {
        assert!(table.roots(token).next().is_none(), "{token}");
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

mod cascade;
/// Structured CSS capability catalog derived from the property table.
#[cfg(feature = "css-catalog")]
pub mod css_catalog;
mod declaration;
mod deprecated;
mod lang;
pub(crate) mod properties;
pub(crate) mod rules;
pub(crate) mod tw;
pub(crate) mod values;

pub use cascade::*;
pub use declaration::*;
pub use deprecated::*;
pub use lang::*;
pub use properties::*;
#[cfg(feature = "fragmentation")]
pub use rules::page_rule;
pub use rules::*;
pub use tw::*;
pub use values::{math, number, *};

/// A string escaped for a quoted message. `str::escape_debug` also brings in Unicode tables.
pub(crate) struct Quoted<'a>(pub(crate) &'a str);

impl std::fmt::Display for Quoted<'_> {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    use std::fmt::Write as _;

    for ch in self.0.chars() {
      match ch {
        '\0' => formatter.write_str("\\0")?,
        '\t' => formatter.write_str("\\t")?,
        '\r' => formatter.write_str("\\r")?,
        '\n' => formatter.write_str("\\n")?,
        '\\' => formatter.write_str("\\\\")?,
        '"' => formatter.write_str("\\\"")?,
        '\'' => formatter.write_str("\\'")?,
        c if c.is_ascii_control() => write!(formatter, "\\u{{{:x}}}", u32::from(c))?,
        c => formatter.write_char(c)?,
      }
    }

    Ok(())
  }
}

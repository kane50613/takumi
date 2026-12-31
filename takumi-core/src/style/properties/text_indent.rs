use std::fmt;

use crate::style::{
  ComputedValue, Holds, InterpolationContext, Length, SizingContext, ToCss, discrete,
};

/// Controls indentation of the first line, or hanging/each-line variants.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextIndent {
  /// The indent amount.
  pub amount: Length,
  /// Apply the indent after every hard line break.
  pub each_line: bool,
  /// Indent continuation lines instead of the first line.
  pub hanging: bool,
}

impl Default for TextIndent {
  fn default() -> Self {
    Self::new(Length::zero())
  }
}

impl TextIndent {
  /// Creates a text indent with the given amount and default keyword options.
  pub const fn new(amount: Length) -> Self {
    Self {
      amount,
      each_line: false,
      hanging: false,
    }
  }

  /// Sets whether the indent also applies after explicit line breaks.
  pub const fn with_each_line(mut self, each_line: bool) -> Self {
    self.each_line = each_line;
    self
  }

  /// Sets whether continuation lines are indented instead of the first line.
  pub const fn with_hanging(mut self, hanging: bool) -> Self {
    self.hanging = hanging;
    self
  }
}

impl ComputedValue for TextIndent {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.amount.make_computed(sizing);
  }

  fn list_bytes(&self, held: &mut Holds) -> usize {
    self.amount.list_bytes(held)
  }

  const IS_DISCRETE: bool = false;

  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    Self {
      amount: at.between(&from.amount, &to.amount),
      each_line: discrete(&from.each_line, &to.each_line, at.progress),
      hanging: discrete(&from.hanging, &to.hanging, at.progress),
    }
  }
}

// <length-percentage> && hanging? && each-line?
crate::style::values::grammar::css_value! {
  unordered TextIndent Any &["<length>", "each-line", "hanging"], {
    amount = Length::parse_length_percentage,
    each_line = "each-line",
    hanging = "hanging",
  }
}

impl ToCss for TextIndent {
  fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
    self.amount.to_css(dest)?;
    if self.each_line {
      dest.write_str(" each-line")?;
    }
    if self.hanging {
      dest.write_str(" hanging")?;
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use crate::style::{FromCssStr, Length, TextIndent};

  #[test]
  fn parses_indent_keywords_in_any_order() {
    assert_eq!(
      TextIndent::from_css_str("hanging 2em each-line"),
      Ok(TextIndent {
        amount: Length::Em(2.0),
        each_line: true,
        hanging: true,
      })
    );
  }

  #[test]
  fn defaults_to_zero_indent() {
    assert_eq!(TextIndent::default().amount, Length::Px(0.0));
  }

  #[test]
  fn keyword_only_keeps_zero_amount() {
    assert_eq!(
      TextIndent::from_css_str("hanging"),
      Ok(TextIndent {
        amount: Length::Px(0.0),
        each_line: false,
        hanging: true,
      })
    );
  }
}

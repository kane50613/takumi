use crate::style::{
  ComputedValue, GridPlacement, GridPlacementSpan, SizingContext, values::grammar::css_value,
};

css_value! {
  slash
  /// A grid row or column: `<grid-line> [ / <grid-line> ]?`.
  #[derive(Debug, Clone, Default, PartialEq)]
  #[non_exhaustive]
  pub struct GridLine {
    /// The start line placement.
    start: GridPlacement,
    /// The end line placement.
    end: GridPlacement = start.omitted(),
  }
  &["span", "<number>", "<ident>"]
}

css_value! {
  slash
  /// `grid-area: <grid-line> [ / <grid-line> ]{0,3}`.
  #[derive(Debug, Clone, PartialEq, Default)]
  pub struct GridArea {
    /// The grid row start line.
    row_start: GridPlacement,
    /// The grid column start line.
    column_start: GridPlacement = row_start.omitted(),
    /// The grid row end line.
    row_end: GridPlacement = row_start.omitted(),
    /// The grid column end line.
    column_end: GridPlacement = column_start.omitted(),
  }
  &["auto", "span", "<ident>", "<number>"]; is_exhausted
}

impl ComputedValue for GridLine {
  fn make_computed(&mut self, sizing: &SizingContext) {
    self.start.make_computed(sizing);
    self.end.make_computed(sizing);
  }
}

impl GridLine {
  /// Create a grid line that spans the entire grid
  pub const fn full() -> Self {
    Self {
      start: GridPlacement::Line(1),
      end: GridPlacement::Line(-1),
    }
  }

  /// Create a grid line with a span placement
  pub const fn span(span: GridPlacementSpan) -> Self {
    Self {
      start: GridPlacement::Span(span),
      end: GridPlacement::Span(span),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::FromCssStr;

  #[test]
  fn test_parse_line() {
    assert_eq!(
      GridLine::from_css_str("span 2 / 3"),
      Ok(GridLine {
        start: GridPlacement::span(2),
        end: GridPlacement::Line(3),
      })
    );
  }
}

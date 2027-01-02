use crate::style::{ComputedValue, InterpolationContext, impl_css_enum};

impl_css_enum! {
  [custom_computed]
  /// The `visibility` property.
  #[derive(Debug, Clone, Copy, PartialEq, Default)]
  #[non_exhaustive]
  pub enum Visibility {
    /// The element is visible.
    #[default]
    Visible => "visible",
    /// The element is invisible (not rendered) but still takes up space.
    Hidden => "hidden",
    /// A table row, row group, column, or column group takes no space; anything else is `hidden`.
    Collapse => "collapse",
  }
}

impl ComputedValue for Visibility {
  const IS_DISCRETE: bool = false;

  /// Blink's `CSSVisibilityInterpolationType`: when either endpoint is `visible`, the open
  /// interval `(0, 1)` evaluates to `visible` while overshoot `<= 0` / `>= 1` keeps the endpoint.
  /// `hidden <-> collapse` falls back to discrete interpolation.
  fn between(from: &Self, to: &Self, at: &InterpolationContext<'_>) -> Self {
    if from == to {
      return *from;
    }
    if *from != Self::Visible && *to != Self::Visible {
      return at.discrete(from, to);
    }
    if at.progress <= 0.0 {
      *from
    } else if at.progress >= 1.0 {
      *to
    } else {
      Self::Visible
    }
  }
}

use std::sync::{Arc, OnceLock};

use crate::style::{Style, StyleDeclarationBlock};

/// A preset parsed once from `html.css`-style declarations.
pub(crate) struct Preset {
  css: &'static str,
  style: OnceLock<Arc<Style>>,
}

impl Preset {
  pub(crate) const fn new(css: &'static str) -> Self {
    Self {
      css,
      style: OnceLock::new(),
    }
  }

  pub(crate) fn style(&self) -> &Arc<Style> {
    self
      .style
      .get_or_init(|| Arc::new(Style::from(StyleDeclarationBlock::parse_loosy(self.css))))
  }
}

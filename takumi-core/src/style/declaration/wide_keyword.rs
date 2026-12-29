use cssparser::Parser;

use crate::style::{FromCss, enum_keyword, impl_css_enum};

impl_css_enum! {
  [ident keyword]
  /// CSS-wide keywords that can target any longhand declaration.
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub(crate) enum CssWideKeyword {
    /// Reset the targeted longhand to its initial value.
    Initial => "initial",
    /// Inherit the targeted longhand from the parent computed style.
    Inherit => "inherit",
    /// Apply CSS `unset` semantics to the targeted longhand.
    Unset => "unset",
    /// Roll back to the user-agent origin, which the cascade resolves, else `unset`.
    Revert => "revert",
    /// Roll back to the layer below, which the cascade resolves, else `unset`.
    RevertLayer => "revert-layer",
    /// Roll back to the rule below, which the cascade resolves, else `unset`.
    RevertRule => "revert-rule",
  }
}

impl CssWideKeyword {
  pub(crate) fn spells(ident: &str) -> bool {
    Self::from_keyword(ident).is_some()
  }

  pub(crate) fn name(self) -> &'static str {
    enum_keyword(&self, Self::KEYWORD_VALUES, Self::VALID_TOKENS)
  }

  /// A miss here is an ordinary property value. Leave diagnostics to its parser.
  pub(super) fn probe(input: &mut Parser<'_>) -> Option<Self> {
    Self::from_keyword(input.expect_ident().ok()?)
  }

  /// Whether the cascade rolls this back to a weaker declaration.
  pub(crate) fn reverts(self) -> bool {
    matches!(self, Self::Revert | Self::RevertLayer | Self::RevertRule)
  }
}

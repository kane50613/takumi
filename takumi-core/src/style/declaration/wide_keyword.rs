use cssparser::{Parser, Token, match_ignore_ascii_case};

use crate::style::{FromCss, ParseMode, ParseResult, unexpected_token};

/// CSS-wide keywords that can target any longhand declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CssWideKeyword {
  /// Reset the targeted longhand to its initial value.
  Initial,
  /// Inherit the targeted longhand from the parent computed style.
  Inherit,
  /// Apply CSS `unset` semantics to the targeted longhand.
  Unset,
  /// Roll back to the user-agent origin, which the cascade resolves, else `unset`.
  Revert,
  /// Roll back to the layer below, which the cascade resolves, else `unset`.
  RevertLayer,
  /// Roll back to the rule below, which the cascade resolves, else `unset`.
  RevertRule,
}

impl CssWideKeyword {
  /// Whether `ident` spells a CSS-wide keyword, which no name an author picks may be.
  /// <https://drafts.csswg.org/css-values-4/#common-keywords>
  pub(crate) fn spells(ident: &str) -> bool {
    Self::VALID_TOKENS
      .iter()
      .any(|keyword| ident.eq_ignore_ascii_case(keyword))
  }

  /// The keyword as CSS spells it.
  pub(crate) fn name(self) -> &'static str {
    match self {
      Self::Initial => "initial",
      Self::Inherit => "inherit",
      Self::Unset => "unset",
      Self::Revert => "revert",
      Self::RevertLayer => "revert-layer",
      Self::RevertRule => "revert-rule",
    }
  }

  /// Whether the cascade rolls this back to a weaker declaration.
  pub(crate) fn reverts(self) -> bool {
    matches!(self, Self::Revert | Self::RevertLayer | Self::RevertRule)
  }
}

impl<'i> FromCss<'i> for CssWideKeyword {
  fn from_css_in(input: &mut Parser<'i>, _mode: ParseMode) -> ParseResult<'i, Self> {
    let ident = input.expect_ident_cloned()?;

    match_ignore_ascii_case! { ident.as_ref(),
      "initial" => Ok(Self::Initial),
      "inherit" => Ok(Self::Inherit),
      "unset" => Ok(Self::Unset),
      "revert" => Ok(Self::Revert),
      "revert-layer" => Ok(Self::RevertLayer),
      "revert-rule" => Ok(Self::RevertRule),
      _ => Err(unexpected_token!(&Token::Ident(ident))),
    }
  }

  const VALID_TOKENS: &'static [&'static str] = &[
    "initial",
    "inherit",
    "unset",
    "revert",
    "revert-layer",
    "revert-rule",
  ];
}

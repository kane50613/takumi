use crate::style::CssWideKeyword;

/// A declaration's origin, ordered as Blink's `CascadeOrigin` with important ones inverted above.
/// The user agent sets nothing important here, and there is no user origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CascadeOrigin {
  UserAgent,
  PresentationalHint,
  Author,
  Animation,
  AuthorImportant,
}

impl CascadeOrigin {
  pub(in crate::style) fn is_important(self) -> bool {
    self == Self::AuthorImportant
  }

  /// The origin without its importance, which Blink's `ForLayerComparison` compares.
  fn without_importance(self) -> Self {
    match self {
      Self::AuthorImportant => Self::Author,
      origin => origin,
    }
  }
}

/// Where a declaration cascades from, as much of Blink's `CascadePriority` as the revert keywords
/// read: its origin, its layer there, and its rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CascadeSource {
  pub(crate) origin: CascadeOrigin,
  /// The layer in declaration order within the origin, an element's style attribute last.
  pub(crate) layer: usize,
  /// The rule, the same for the normal and important declarations of one rule.
  pub(crate) rule: usize,
}

impl CascadeSource {
  /// An author rule's declaration, where nothing says where it cascades from.
  pub(in crate::style) const AUTHOR: Self = Self {
    origin: CascadeOrigin::Author,
    layer: 0,
    rule: 0,
  };

  /// Whether `keyword` declared here rolls back to `earlier`, a weaker declaration of the same
  /// property, as Blink's `ResolveRevert`, `ResolveRevertLayer`, and `ResolveRevertRule` find it.
  /// Without a user origin, `revert` reaches the user agent's.
  pub(in crate::style) fn reverts_to(self, keyword: CssWideKeyword, earlier: Self) -> bool {
    match keyword {
      CssWideKeyword::Revert => {
        self.origin != CascadeOrigin::UserAgent && earlier.origin == CascadeOrigin::UserAgent
      }
      CssWideKeyword::RevertLayer => {
        (earlier.origin.without_importance(), earlier.layer)
          < (self.origin.without_importance(), self.layer)
      }
      CssWideKeyword::RevertRule => earlier.rule != self.rule,
      _ => false,
    }
  }
}

/// The index among `declarations` of what the one at `index` cascades to: itself, or for a revert
/// keyword the weaker declaration it rolls back to, `None` when there is none and it acts as
/// `unset`. `keyword` reads a declaration's revert keyword, and `same` whether it sets the same
/// property.
pub(in crate::style) fn revert_target<T>(
  declarations: &[T],
  mut index: usize,
  source: impl Fn(&T) -> CascadeSource,
  keyword: impl Fn(&T) -> Option<CssWideKeyword>,
  same: impl Fn(&T) -> bool,
) -> Option<usize> {
  while let Some(reverting) = keyword(&declarations[index]).filter(|keyword| keyword.reverts()) {
    let from = source(&declarations[index]);

    index = (0..index).rev().find(|&earlier| {
      same(&declarations[earlier]) && from.reverts_to(reverting, source(&declarations[earlier]))
    })?;
  }
  Some(index)
}

//! Fonts, fixtures, and page values the unit tests share.

#[path = "../tests/support/mod.rs"]
mod support;
pub(crate) use support::{fixture, fonts, load_fonts};

use takumi_core::style::{Direction, page_rule::PageKind};

use crate::page_kinds::PerPage;

/// `first`, `left`, and `right` for the first, left, and right pages of every name, in a
/// left-to-right document.
pub(crate) fn per_kind<T: Clone>(first: T, left: T, right: T) -> PerPage<T> {
  PerPage::of_names(Vec::new(), Direction::Ltr, |kind, _| match kind {
    PageKind::First => first.clone(),
    PageKind::Left => left.clone(),
    PageKind::Right => right.clone(),
  })
}

/// `value` for every page.
pub(crate) fn uniform_pages<T: Clone>(value: T) -> PerPage<T> {
  PerPage::of_names(Vec::new(), Direction::Ltr, |_, _| value.clone())
}

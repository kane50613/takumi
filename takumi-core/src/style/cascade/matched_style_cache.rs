//! Blink's `MatchedPropertiesCache`: boxes that match the same rules under parents with equal
//! inherited values share one resolved style, as the cells of one table column do.

use std::{rc::Rc, sync::Arc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::{
  context::ResolvedStyle,
  matching::{MatchedDeclarationsView, RuleId},
  style::{AbsoluteColor, AbsoluteColorKey, SizingContext, Style},
};

/// Past this many entries the cache starts over, as a tree whose boxes share nothing would fill it
/// with entries nothing reads again.
const MAX_ENTRIES: usize = 4096;

/// The rules a box matched and whether its tag isolates its bidi, with the parent's
/// `currentColor` and font size, which Blink's key also hashes to keep a key's entries few.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct MatchedStyleKey {
  rules: SmallVec<[(RuleId, bool); 8]>,
  isolate: bool,
  parent_color: AbsoluteColorKey,
  parent_font_size: u32,
}

impl MatchedStyleKey {
  /// The key of a box that matched `matched`, isolating when `isolate`, under a parent with
  /// `parent_sizing` and `parent_color`.
  pub(crate) fn new(
    matched: &MatchedDeclarationsView<'_>,
    isolate: bool,
    parent_sizing: &SizingContext,
    parent_color: AbsoluteColor,
  ) -> Self {
    Self {
      rules: matched.rules().collect(),
      isolate,
      parent_color: parent_color.key(),
      parent_font_size: parent_sizing.font_size.to_bits(),
    }
  }
}

/// A style resolved once, with the parent and preset it resolved against.
struct MatchedStyle {
  parent: Rc<ResolvedStyle>,
  preset: Option<Arc<Style>>,
  inherits_explicitly: bool,
  resolved: Rc<ResolvedStyle>,
}

impl MatchedStyle {
  /// Whether a box with `preset` resolves to this under `parent`, as Blink's
  /// `MatchedPropertiesCache::Find` decides.
  fn holds_for(&self, parent: &ResolvedStyle, preset: Option<&Style>) -> bool {
    self.preset.as_deref() == preset
      && self.parent.sizing.resolves_like(&parent.sizing)
      && self.parent.style.inherited_equal(&parent.style)
      && (!self.inherits_explicitly || self.parent.style.non_inherited_equal(&parent.style))
  }
}

/// The styles boxes resolved, by matched declarations.
#[derive(Default)]
pub(crate) struct MatchedStyleCache {
  by_key: FxHashMap<MatchedStyleKey, Vec<MatchedStyle>>,
  len: usize,
}

impl MatchedStyleCache {
  /// The style, sizing, and `currentColor` a box with `preset` resolved to under the key, when it
  /// resolves the same under `parent`.
  pub(crate) fn get(
    &self,
    key: &MatchedStyleKey,
    parent: &ResolvedStyle,
    preset: Option<&Style>,
  ) -> Option<Rc<ResolvedStyle>> {
    self
      .by_key
      .get(key)?
      .iter()
      .rev()
      .find(|entry| entry.holds_for(parent, preset))
      .map(|entry| Rc::clone(&entry.resolved))
  }

  /// Keeps what a box with `preset` resolved to under `parent`.
  pub(crate) fn insert(
    &mut self,
    key: MatchedStyleKey,
    parent: Rc<ResolvedStyle>,
    preset: Option<Arc<Style>>,
    inherits_explicitly: bool,
    resolved: Rc<ResolvedStyle>,
  ) {
    if self.len >= MAX_ENTRIES {
      self.by_key.clear();
      self.len = 0;
    }
    self.by_key.entry(key).or_default().push(MatchedStyle {
      parent,
      preset,
      inherits_explicitly,
      resolved,
    });
    self.len += 1;
  }
}

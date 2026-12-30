//! Blink's `MatchedPropertiesCache`: boxes that match the same rules under parents with equal
//! inherited values share one resolved style, as the cells of one table column do.

use std::{rc::Rc, sync::Arc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::{
  context::{BoxStyle, ResolvedStyle},
  layout::node::NodeStyleLayers,
  matching::{MatchedDeclarationsView, RuleId},
  style::{AbsoluteColorKey, Style},
};

/// Past this many entries the cache starts over, as a tree whose boxes share nothing would fill it
/// with entries nothing reads again.
const MAX_ENTRIES: usize = 4096;

/// How many styles of one key a box compares itself with, the latest first.
const MAX_COMPARED: usize = 16;

/// The rules and `style` attribute a box matched, with the parent's `currentColor` and font size,
/// which Blink's key also hashes to keep a key's entries few.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct MatchedStyleKey {
  rules: SmallVec<[(RuleId, bool); 8]>,
  /// Elements with the same `style` share one, which the entries keep alive.
  inline: Option<*const Style>,
  parent_color: AbsoluteColorKey,
  parent_font_size: u32,
}

impl MatchedStyleKey {
  /// The key of a box with `layers` that matched `matched` under `parent`.
  pub(crate) fn new(
    matched: &MatchedDeclarationsView<'_>,
    layers: &NodeStyleLayers,
    parent: &ResolvedStyle,
  ) -> Self {
    Self {
      rules: matched.rules().collect(),
      inline: layers.inline.as_ref().map(Arc::as_ptr),
      parent_color: parent.current_color().key(),
      parent_font_size: parent.cascade_sizing().font_size.to_bits(),
    }
  }
}

/// A style resolved once, with the parent and the element's own layers it resolved against.
pub(crate) struct MatchedStyle {
  pub(crate) parent: Rc<ResolvedStyle>,
  pub(crate) layers: NodeStyleLayers,
  pub(crate) inherits_explicitly: bool,
  pub(crate) resolved: Rc<ResolvedStyle>,
}

impl MatchedStyle {
  /// Whether a box with `layers` resolves to this under `parent`, as Blink's
  /// `MatchedPropertiesCache::Find` decides. The key compared `layers.inline`.
  fn holds_for(&self, parent: &Rc<ResolvedStyle>, layers: &NodeStyleLayers) -> bool {
    let same_preset = match (&self.layers.preset, &layers.preset) {
      (Some(preset), Some(other)) => Arc::ptr_eq(preset, other) || preset == other,
      (preset, other) => preset.is_none() && other.is_none(),
    };

    same_preset
      && self.layers.direction == layers.direction
      && self.layers.lang == layers.lang
      && self.layers.presentation == layers.presentation
      && (Rc::ptr_eq(&self.parent, parent)
        || self
          .parent
          .cascade_sizing()
          .resolves_like(parent.cascade_sizing())
          && self.parent.style.inherited_equal(&parent.style)
          && (!self.inherits_explicitly || self.parent.style.non_inherited_equal(&parent.style)))
  }
}

/// The styles boxes resolved, by matched declarations.
#[derive(Default)]
pub(crate) struct MatchedStyleCache {
  by_key: FxHashMap<MatchedStyleKey, SmallVec<[MatchedStyle; 1]>>,
  len: usize,
}

impl MatchedStyleCache {
  /// What a box with `layers` resolved to under the key, when it resolves the same under `parent`.
  pub(crate) fn get(
    &self,
    key: &MatchedStyleKey,
    parent: &BoxStyle,
    layers: &NodeStyleLayers,
  ) -> Option<Rc<ResolvedStyle>> {
    self
      .by_key
      .get(key)?
      .iter()
      .rev()
      .take(MAX_COMPARED)
      .find(|entry| entry.holds_for(&parent.resolved, layers))
      .map(|entry| Rc::clone(&entry.resolved))
  }

  /// Keeps `style` for the boxes with `key`.
  pub(crate) fn insert(&mut self, key: MatchedStyleKey, style: MatchedStyle) {
    if self.len >= MAX_ENTRIES {
      self.by_key.clear();
      self.len = 0;
    }
    self.by_key.entry(key).or_default().push(style);
    self.len += 1;
  }
}

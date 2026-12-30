//! What one document may spend, since nested `use` can grow its work exponentially.

use crate::layout::node::MAXIMUM_DOM_TREE_DEPTH;

/// How many element instances a document may lay out in total, nested SVG images included.
const MAXIMUM_INSTANCES: usize = 100_000;
/// How many ops and path commands a document may paint, which counts a resource again each time
/// something references it.
const MAXIMUM_PAINTED: usize = 4_000_000;
/// How many bytes of images a document may decode and parse.
const MAXIMUM_IMAGE_BYTES: usize = 32 << 20;
/// How many bytes of text a document may shape.
const MAXIMUM_TEXT_BYTES: usize = 1 << 18;

/// The limits of one document, shared with the SVG images inside it.
#[derive(Debug)]
pub(super) struct Budget {
  instances: usize,
  painted: usize,
  image_bytes: usize,
  text_bytes: usize,
  depth: usize,
  /// Whether something found too little left to paint, after which the document draws nothing.
  exhausted: bool,
}

impl Default for Budget {
  fn default() -> Self {
    Self {
      instances: MAXIMUM_INSTANCES,
      painted: MAXIMUM_PAINTED,
      image_bytes: MAXIMUM_IMAGE_BYTES,
      text_bytes: MAXIMUM_TEXT_BYTES,
      depth: 0,
      exhausted: false,
    }
  }
}

impl Budget {
  /// Takes one element instance, none once they are spent.
  #[must_use]
  pub(super) fn spend_instance(&mut self) -> Option<()> {
    if self.exhausted {
      return None;
    }

    Self::spend(&mut self.instances, 1)
  }

  /// Takes `amount` of painted ops and path commands, none from the first amount that finds too
  /// little left.
  #[must_use]
  pub(super) fn spend_painted(&mut self, amount: usize) -> Option<()> {
    let spent = self.left_painted()?.checked_sub(amount);

    self.exhausted = spent.is_none();
    self.painted = spent?;
    Some(())
  }

  pub(super) fn exhausted(&self) -> bool {
    self.exhausted
  }

  /// What is left of the painted ops and path commands, none once an amount found too little.
  pub(super) fn left_painted(&self) -> Option<usize> {
    (!self.exhausted).then_some(self.painted)
  }

  /// Takes `bytes` of image payload, none once they are spent.
  #[must_use]
  pub(super) fn spend_image_bytes(&mut self, bytes: usize) -> Option<()> {
    Self::spend(&mut self.image_bytes, bytes)
  }

  /// Takes `bytes` of text to shape, none once they are spent, which leaves nothing to paint.
  #[must_use]
  pub(super) fn spend_text_bytes(&mut self, bytes: usize) -> Option<()> {
    let spent = Self::spend(&mut self.text_bytes, bytes);

    self.exhausted |= spent.is_none();
    spent
  }

  /// Goes one level deeper, false at the depth a document may nest to. Each success needs a
  /// [`Self::leave`].
  pub(super) fn enter(&mut self) -> bool {
    if self.depth >= MAXIMUM_DOM_TREE_DEPTH {
      return false;
    }

    self.depth += 1;
    true
  }

  pub(super) fn leave(&mut self) {
    self.depth = self.depth.saturating_sub(1);
  }

  fn spend(remaining: &mut usize, amount: usize) -> Option<()> {
    let left = remaining.checked_sub(amount);

    *remaining = left.unwrap_or(0);
    left.map(|_| ())
  }
}

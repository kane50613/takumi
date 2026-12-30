//! Work shared by an SVG document and its nested images.

use crate::{
  budget::{Budget as Allowance, SVG_IMAGE_BYTES, SVG_INSTANCES, SVG_PAINTED, SVG_TEXT_BYTES},
  diagnostics::Warnings,
  input::Nesting,
  layout::node::MAXIMUM_DOM_TREE_DEPTH,
};

#[derive(Debug)]
pub(super) struct Budget {
  instances: Allowance,
  painted: Allowance,
  image_bytes: Allowance,
  text_bytes: Allowance,
  pub(super) depth: Nesting,
}

impl Default for Budget {
  fn default() -> Self {
    Self {
      instances: Allowance::new(SVG_INSTANCES),
      painted: Allowance::new(SVG_PAINTED),
      image_bytes: Allowance::new(SVG_IMAGE_BYTES),
      text_bytes: Allowance::new(SVG_TEXT_BYTES),
      depth: Nesting::new("SVG elements", MAXIMUM_DOM_TREE_DEPTH),
    }
  }
}

impl Budget {
  #[must_use]
  pub(super) fn spend_instance(&self) -> Option<()> {
    self.left_painted()?;
    self.instances.spend(1).ok()
  }

  #[must_use]
  pub(super) fn spend_painted(&self, amount: usize) -> Option<()> {
    self.text_bytes.remaining().ok()?;
    self.painted.spend(amount as u64).ok()
  }

  pub(super) fn report(&self, warnings: &Warnings) {
    for (budget, subject) in [
      (&self.instances, "SVG instances"),
      (&self.painted, "SVG paint commands"),
      (&self.image_bytes, "embedded image bytes in SVG"),
      (&self.text_bytes, "SVG text bytes"),
    ] {
      if let Err(limit) = budget.remaining() {
        limit.warn(warnings, subject);
      }
    }
  }

  /// A missing path or text run would leave the whole drawing incomplete.
  pub(super) fn exhausted(&self) -> bool {
    self.painted.exhausted() || self.text_bytes.exhausted()
  }

  pub(super) fn left_painted(&self) -> Option<usize> {
    self.text_bytes.remaining().ok()?;
    Some(self.painted.remaining().ok()? as usize)
  }

  #[must_use]
  pub(super) fn spend_image_bytes(&self, bytes: usize) -> Option<()> {
    self.image_bytes.spend(bytes as u64).ok()
  }

  #[must_use]
  pub(super) fn spend_text_bytes(&self, bytes: usize) -> Option<()> {
    self.text_bytes.spend(bytes as u64).ok()
  }
}

//! Destinations in a PDF document.
//!
//! In some cases, you might want to refer to other locations within the same document, for
//! example when defining the outline, or when link to a different section in the document
//! from a link. To achieve this, you can use destinations, which are associated with a page
//! and a specific location on that page.

use std::hash::{Hash, Hasher};

use pdf_writer::Ref;
use takumi_core::geometry::Point;

use crate::writer::{
  interchange::tagging::TagId, page::page_root_transform, serialize::SerializeContext,
};

#[derive(Debug)]
pub struct XyzDestination {
  page_index: usize,
  point: Point<f32>,
  /// The structure element the destination targets, if the caller tagged one.
  /// PDF/UA-2 requires an in-document destination to name a structure element
  /// rather than a page position.
  structure: Option<TagId>,
}

impl Hash for XyzDestination {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.page_index.hash(state);
    self.point.x.to_bits().hash(state);
    self.point.y.to_bits().hash(state);
    self.structure.hash(state);
  }
}

impl XyzDestination {
  pub fn new(page_index: usize, point: Point<f32>) -> Self {
    Self {
      page_index,
      point,
      structure: None,
    }
  }

  /// Targets the structure element carrying `id`, making this a structure
  /// destination. The tag tree must contain the id or export fails.
  pub fn with_structure(mut self, id: TagId) -> Self {
    self.structure = Some(id);
    self
  }

  pub(crate) fn serialize(&self, sc: &mut SerializeContext, root_ref: Ref) {
    // A destination past the last page points at the last page.
    let Some(page_info) = sc
      .page_infos()
      .get(self.page_index)
      .or_else(|| sc.page_infos().last())
    else {
      return;
    };

    let page_ref = page_info.reference;
    let (x, y) = page_root_transform(page_info.height).transform_point(self.point.x, self.point.y);

    let mut chunk = sc.new_chunk();
    let mut destination = chunk.destination(root_ref);

    match self.structure.as_ref().and_then(|id| sc.tag_ref(id)) {
      Some(struct_ref) => destination.item(struct_ref),
      None => destination.item(page_ref),
    };
    destination.xyz(x, y, None);
    sc.output.object(chunk);
  }
}

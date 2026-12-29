//! Link annotations, which make a region of a page go somewhere when clicked.

use pdf_writer::{Finish, Name, Ref, TextStr, types::AnnotationFlags};
use takumi_core::geometry::Rect;

use crate::writer::{
  chunk_container::ChunkContainer,
  configure::ValidationError,
  geom::pdf_rect,
  interactive::{action::LinkAction, destination::XyzDestination},
  page::page_root_transform,
  serialize::SerializeContext,
  surface::Location,
};

/// An annotation target.
pub enum Target {
  /// A destination within the document.
  Destination(XyzDestination),
  /// A link to open.
  Action(LinkAction),
}

/// A link annotation.
pub struct Annotation {
  rect: Rect<f32>,
  target: Target,
  alt: Option<String>,
  pub(crate) struct_parent: Option<i32>,
  location: Option<Location>,
}

impl Annotation {
  /// A link over `rect`. PDF/UA requires the alt text.
  pub fn new_link(rect: Rect<f32>, target: Target, alt: Option<String>) -> Self {
    Self {
      rect,
      target,
      alt,
      struct_parent: None,
      location: None,
    }
  }

  pub(crate) fn serialize(
    &self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    root_ref: Ref,
    page_height: f32,
  ) {
    let chunk = &mut chunk_container.non_stream.annotations;
    let mut annotation = chunk
      .indirect(root_ref)
      .start::<pdf_writer::writers::Annotation>();

    annotation.subtype(pdf_writer::types::AnnotationType::Link);

    let actual_rect = self
      .rect
      .transformed(page_root_transform(page_height))
      .unwrap_or(self.rect);
    annotation.rect(pdf_rect(actual_rect));
    annotation.border(0.0, 0.0, 0.0, None);

    match &self.target {
      Target::Destination(destination) => {
        destination.write_ref(sc, annotation.insert(Name(b"Dest")));
      }
      Target::Action(action) => action.serialize(annotation.action()),
    }

    annotation.flags(AnnotationFlags::PRINT);

    if let Some(struct_parent) = self.struct_parent {
      annotation.struct_parent(struct_parent);
    }

    if let Some(alt_text) = &self.alt {
      annotation.contents(TextStr(alt_text));
    }

    if self.alt.as_ref().is_none_or(String::is_empty) {
      sc.register_validation_error(ValidationError::MissingAnnotationAltText(self.location));
    }

    annotation.finish();
  }
}

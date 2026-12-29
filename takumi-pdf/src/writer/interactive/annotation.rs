//! Link annotations, which make a region of a page go somewhere when clicked.

use pdf_writer::{Finish, Name, Ref, TextStr, types::AnnotationFlags};
use takumi_core::geometry::Rect;

use crate::writer::{
  configure::ValidationError, geom::pdf_rect, interactive::destination::XyzDestination,
  page::page_root_transform, serialize::SerializeContext,
};

/// An annotation target.
pub enum Target<'a> {
  /// A destination within the document.
  Destination(XyzDestination),
  /// A link to open.
  Uri(&'a str),
}

/// A link annotation.
pub struct Annotation<'a> {
  rect: Rect<f32>,
  target: Target<'a>,
  alt: Option<&'a str>,
  pub(crate) struct_parent: Option<i32>,
}

impl<'a> Annotation<'a> {
  /// A link over `rect`. PDF/UA requires the alt text.
  pub fn new_link(rect: Rect<f32>, target: Target<'a>, alt: Option<&'a str>) -> Self {
    Self {
      rect,
      target,
      alt,
      struct_parent: None,
    }
  }

  pub(crate) fn serialize(self, sc: &mut SerializeContext, root_ref: Ref, page_height: f32) {
    let mut chunk = sc.new_chunk();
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

    match self.target {
      Target::Destination(destination) => {
        annotation.pair(Name(b"Dest"), sc.register_xyz_destination(destination));
      }
      Target::Uri(uri) => {
        annotation
          .action()
          .action_type(pdf_writer::types::ActionType::Uri)
          .uri(pdf_writer::Str(uri.as_bytes()));
      }
    }

    annotation.flags(AnnotationFlags::PRINT);

    if let Some(struct_parent) = self.struct_parent {
      annotation.struct_parent(struct_parent);
    }

    if let Some(alt_text) = self.alt {
      annotation.contents(TextStr(alt_text));
    }

    if self.alt.is_none_or(str::is_empty) {
      sc.register_validation_error(ValidationError::MissingAnnotationAltText);
    }

    annotation.finish();
    sc.output.object(chunk);
  }
}

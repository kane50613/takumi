//! Working with pages of a PDF document.

use pdf_writer::{Filter, Finish, Ref, types::TabOrder};
use takumi_core::{
  geometry::{Rect, Size},
  style::Affine,
};

use crate::PdfError;
use crate::writer::{
  geom::{UNIT_RECT, pdf_rect},
  interactive::annotation::Annotation,
  interchange::tagging::{ContentId, Identifier},
  serialize::SerializeContext,
  stream::Stream,
  surface::Surface,
};

/// Default A4 page size in points.
pub(crate) const A4_SIZE: Size<f32> = Size {
  width: 595.0,
  height: 842.0,
};

/// A page borrows the document until it writes its content and dictionary.
pub struct Page<'a, 'w> {
  sc: &'a mut SerializeContext<'w>,
  size: Size<f32>,
  page_index: usize,
  page_stream: Stream,
  num_mcids: i32,
  annotations: Vec<Ref>,
}

impl<'a, 'w> Page<'a, 'w> {
  pub(crate) fn new(sc: &'a mut SerializeContext<'w>, page_index: usize, size: Size<f32>) -> Self {
    Self {
      sc,
      size,
      page_index,
      num_mcids: 0,
      page_stream: Stream::default(),
      annotations: Vec::new(),
    }
  }

  /// Add an annotation to the page.
  pub fn add_annotation(&mut self, annotation: Annotation) {
    let id = self.sc.new_ref();
    self.write_annotation(id, annotation);
  }

  fn write_annotation(&mut self, id: Ref, annotation: Annotation) {
    annotation.serialize(self.sc, id, self.size.height);
    self.annotations.push(id);
  }

  /// Add a tagged annotation to the page.
  pub fn add_tagged_annotation(&mut self, mut annotation: Annotation) -> Identifier {
    let reference = self.sc.new_ref();
    let id = ContentId::Annotation {
      page_index: self.page_index,
      reference,
    };
    annotation.struct_parent = Some(self.sc.register_annotation_parent(id));
    self.write_annotation(reference, annotation);
    Some(id)
  }

  /// Get the surface of the page to draw on.
  pub(crate) fn surface(&mut self) -> Surface<'_, 'w> {
    self.num_mcids = 0;
    Surface::new(
      self.sc,
      page_root_transform(self.size.height),
      false,
      Some((self.page_index, &mut self.num_mcids)),
      &mut self.page_stream,
    )
  }

  /// Writes this page and reports any failed resource or page write.
  pub fn finish(self) -> Result<(), PdfError> {
    let struct_parent = self
      .sc
      .register_page_struct_parent(self.page_index, self.num_mcids);

    let sc = self.sc;

    let stream = self.page_stream;
    for validation_error in stream.validation_errors {
      sc.register_validation_error(validation_error)
    }

    let stream_ref = sc.new_ref();
    let mut chunk = sc.new_chunk();

    let mut content = chunk.stream(stream_ref, &[]);

    content.filter(Filter::FlateDecode);
    content.finish();

    sc.deflated(chunk, stream.content);
    let root_ref = sc.register_page(self.size.height);
    let mut chunk = sc.new_chunk();
    let mut page = chunk.page(root_ref);
    stream
      .resource_dictionary
      .to_pdf_resources(&mut page, sc, true);

    let media = Rect::from_xywh(0.0, 0.0, self.size.width, self.size.height).unwrap_or(UNIT_RECT);
    let media_box = media
      .transformed(page_root_transform(self.size.height))
      .unwrap_or(media);
    page.media_box(pdf_rect(media_box));

    if let Some(struct_parent) = struct_parent {
      page.struct_parents(struct_parent);
    }

    // Only required for PDF/UA, but might as well always set it if there
    // are annotations.
    //
    // Since the navigation order of annotations only has an effect if there
    // are annotations, we usually only set the key in that case. However,
    // the accessibility audit in Adobe Acrobat always [requires the key to
    // be set][1], even if there are no annotations (perhaps the rationale
    // is that the user can add some). Hence, we check if there is an
    // accessibility validator or one requiring tags to decide whether to
    // force the key.
    //
    // [1]: https://helpx.adobe.com/acrobat/using/create-verify-pdf-accessibility.html#TabOrder "Create and verify PDF accessibility (Acrobat Pro): Tab order"
    let validators = sc.serialize_settings().validators();

    if !self.annotations.is_empty() || validators.requires_tagging() {
      page.tab_order(TabOrder::StructureOrder);
    }

    page.parent(sc.page_tree_ref());
    page.contents(stream_ref);
    if !self.annotations.is_empty() {
      page.annotations(self.annotations);
    }

    page.finish();
    sc.output.object(chunk);
    sc.output.check().map_err(PdfError::Io)
  }
}

pub(crate) fn page_root_transform(height: f32) -> Affine {
  Affine {
    a: 1.0,
    b: 0.0,
    c: 0.0,
    d: -1.0,
    x: 0.0,
    y: height,
  }
}

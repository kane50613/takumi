//! Working with pages of a PDF document.

use pdf_writer::{Filter, Finish, Ref, types::TabOrder};
use takumi_core::{
  geometry::{Rect, Size},
  style::Affine,
};

use crate::PdfError;
use crate::writer::{
  content::ContentBuilder,
  geom::{UNIT_RECT, pdf_rect},
  interactive::annotation::Annotation,
  interchange::tagging::{AnnotationIdentifier, Identifier, PageTagIdentifier},
  serialize::SerializeContext,
  stream::Stream,
  surface::Surface,
};

/// The settings of a page.
#[derive(Clone, Debug)]
pub struct PageSettings {
  /// The size of the surface, which the media box spans.
  surface_size: Size<f32>,
}

impl PageSettings {
  /// Create new page settings and define the size of the page surface.
  pub fn new(size: Size<f32>) -> Self {
    Self { surface_size: size }
  }

  /// The visible area of the surface.
  fn media_box(&self) -> Rect<f32> {
    Rect::from_xywh(0.0, 0.0, self.surface_size.width, self.surface_size.height)
      .unwrap_or(UNIT_RECT)
  }

  /// The current surface size.
  pub(crate) fn surface_size(&self) -> Size<f32> {
    self.surface_size
  }
}

impl Default for PageSettings {
  /// An A4 page.
  #[expect(clippy::unwrap_used, reason = "A4 is a valid size")]
  fn default() -> Self {
    Self::new(Size::positive(595.0, 842.0).unwrap())
  }
}

/// A page borrows the document until it writes its content and dictionary.
pub struct Page<'a, 'w> {
  sc: &'a mut SerializeContext<'w>,
  page_settings: PageSettings,
  page_index: usize,
  page_stream: Stream,
  num_mcids: i32,
  annotations: Vec<Ref>,
}

impl<'a, 'w> Page<'a, 'w> {
  pub(crate) fn new(
    sc: &'a mut SerializeContext<'w>,
    page_index: usize,
    page_settings: PageSettings,
  ) -> Self {
    Self {
      sc,
      page_settings,
      page_index,
      num_mcids: 0,
      page_stream: Stream::empty(),
      annotations: vec![],
    }
  }

  pub(crate) fn root_transform(&self) -> Affine {
    page_root_transform(self.page_settings.surface_size().height)
  }

  /// Add an annotation to the page.
  pub fn add_annotation(&mut self, annotation: Annotation) {
    let id = self.sc.new_ref();
    self.write_annotation(id, annotation);
  }

  fn write_annotation(&mut self, id: Ref, annotation: Annotation) {
    annotation.serialize(self.sc, id, self.page_settings.surface_size().height);
    self.annotations.push(id);
  }

  /// Add a tagged annotation to the page.
  pub fn add_tagged_annotation(&mut self, mut annotation: Annotation) -> Identifier {
    let ai = AnnotationIdentifier {
      page_index: self.page_index,
      reference: self.sc.new_ref(),
    };
    annotation.struct_parent = Some(self.sc.register_annotation_parent(ai));
    self.write_annotation(ai.reference, annotation);
    ai.into()
  }

  /// Get the surface of the page to draw on. Calling this multiple times
  /// on the same page will reset any previous drawings.
  pub fn surface(&mut self) -> Surface<'_, 'w> {
    let root_builder = ContentBuilder::new(self.root_transform(), false, self.sc);

    let finish_fn = Box::new(|stream, num_mcids| {
      self.page_stream = stream;
      self.num_mcids = num_mcids;
    });

    let page_identifier = Some(PageTagIdentifier::new(self.page_index, 0));

    Surface::new(self.sc, root_builder, page_identifier, finish_fn)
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

    let page_stream = sc.compress(&stream.content);
    let mut content = chunk.stream(stream_ref, &[]);

    content.filter(Filter::FlateDecode);
    content.finish();

    sc.output.stream(chunk, &page_stream);
    let root_ref = sc.register_page(self.page_settings.surface_size().height);
    let mut chunk = sc.new_chunk();
    let mut page = chunk.page(root_ref);
    stream
      .resource_dictionary
      .to_pdf_resources(&mut page, sc, true);

    let transform_rect = |rect: Rect<f32>| {
      rect
        .transformed(page_root_transform(
          self.page_settings.surface_size().height,
        ))
        .unwrap_or(rect)
    };

    let media_box = transform_rect(self.page_settings.media_box());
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

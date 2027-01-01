//! Working with pages of a PDF document.

use pdf_writer::{Filter, Finish, Ref, types::TabOrder};
use takumi_core::{
  geometry::{Rect, Size},
  path::PathBuilder,
  style::{Affine, page_rule::PageMarks},
};

use crate::PdfError;
use crate::writer::{
  color::Color,
  geom::{UNIT_RECT, pdf_rect},
  interactive::annotation::Annotation,
  interchange::tagging::{ContentId, Identifier},
  num::NormalizedF32,
  paint::{Paint, Stroke},
  serialize::SerializeContext,
  stream::Stream,
  surface::Surface,
  tagging::ContentTag,
};

/// Default A4 page size in points.
pub(crate) const A4_SIZE: Size<f32> = Size {
  width: 595.0,
  height: 842.0,
};

/// Sheet geometry in PDF points. Callers draw from the trim corner.
#[derive(Clone, Copy)]
pub(crate) struct Sheet {
  pub(crate) trim: Size<f32>,
  pub(crate) bleed: f32,
  pub(crate) marks: PageMarks,
}
impl From<Size<f32>> for Sheet {
  fn from(trim: Size<f32>) -> Self {
    Self {
      trim,
      bleed: 0.0,
      marks: PageMarks::default(),
    }
  }
}
impl Sheet {
  const MARK_LENGTH: f32 = 24.0;

  fn outset(self) -> f32 {
    if self.marks == PageMarks::default() {
      self.bleed
    } else {
      self.bleed + Self::MARK_LENGTH
    }
  }

  pub(crate) fn draw_marks(self, surface: &mut Surface, tagged: bool) {
    if self.marks == PageMarks::default() {
      return;
    }
    let mut path = PathBuilder::new();
    let Size { width, height } = self.trim;
    for (vertical, span, depth) in [(false, width, height), (true, height, width)] {
      let mut line = |a: f32, b: f32, c: f32, d: f32| {
        let point = |x, y| if vertical { (y, x) } else { (x, y) };
        let (x, y) = point(a, b);
        path.move_to(x, y);
        let (x, y) = point(c, d);
        path.line_to(x, y);
      };
      for (edge, sign) in [(0.0, -1.0), (depth, 1.0)] {
        let near = edge + sign * self.bleed;
        let far = edge + sign * self.outset();
        if self.marks.crop {
          for x in [0.0, span] {
            line(x, near, x, far);
          }
        }
        if self.marks.cross {
          let x = span / 2.0;
          let y = (near + far) / 2.0;
          let radius = Self::MARK_LENGTH / 2.0;
          line(x, near, x, far);
          line(x - radius, y, x + radius, y);
        }
      }
    }
    if let Some(path) = path.finish() {
      if tagged {
        surface.start_tagged(ContentTag::Artifact);
      }
      surface.set_fill(None);
      surface.set_stroke(Some(Stroke::solid(
        Paint::Color(Color([0; 3])),
        NormalizedF32::ONE,
        0.25,
      )));
      surface.draw_path(&path);
      if tagged {
        surface.end_tagged();
      }
    }
  }

  fn rect(self, outset: f32) -> Rect<f32> {
    let origin = self.outset() - outset;
    Rect::from_xywh(
      origin,
      origin,
      self.trim.width + 2.0 * outset,
      self.trim.height + 2.0 * outset,
    )
    .unwrap_or(UNIT_RECT)
  }
  fn transform(self) -> Affine {
    Affine {
      a: 1.0,
      b: 0.0,
      c: 0.0,
      d: -1.0,
      x: self.outset(),
      y: self.trim.height + self.outset(),
    }
  }
}

/// A page borrows the document until it writes its content and dictionary.
pub struct Page<'a, 'w> {
  sc: &'a mut SerializeContext<'w>,
  sheet: Sheet,
  page_index: usize,
  page_stream: Stream,
  num_mcids: i32,
  annotations: Vec<Ref>,
}

impl<'a, 'w> Page<'a, 'w> {
  pub(crate) fn new(sc: &'a mut SerializeContext<'w>, page_index: usize, sheet: Sheet) -> Self {
    Self {
      sc,
      sheet,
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
    annotation.serialize(self.sc, id, self.sheet.transform());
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
      self.sheet.transform(),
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
    let root_ref = sc.register_page(self.sheet.transform());
    let mut chunk = sc.new_chunk();
    let mut page = chunk.page(root_ref);
    stream
      .resource_dictionary
      .to_pdf_resources(&mut page, sc, true);

    page.media_box(pdf_rect(self.sheet.rect(self.sheet.outset())));
    if self.sheet.outset() > 0.0 {
      page.trim_box(pdf_rect(self.sheet.rect(0.0)));
      page.bleed_box(pdf_rect(self.sheet.rect(self.sheet.bleed)));
    }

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

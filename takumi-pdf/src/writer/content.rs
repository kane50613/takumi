//! Drawing surfaces and PDF content streams.

mod operators;
mod path;
mod text;
use std::collections::HashSet;

use self::{
  operators::Operators,
  path::{PathOp, simplify_path},
};
use pdf_writer::{Name, TextStr, types::TextRenderingMode};
use takumi_core::{
  geometry::{Point, Rect, Size},
  path::{Path, PathVerb},
  style::{Affine, BlendMode, FillRule, LineCap, LineJoin, MaskType},
};

use crate::glyph::PdfGlyph;
#[cfg(feature = "images")]
use crate::writer::graphics::image::Image;
#[cfg(all(feature = "svg", feature = "images"))]
use crate::writer::graphics::xobject::Form;
use crate::writer::{
  configure::ValidationError,
  geom::{UNIT_RECT, expand},
  graphics::{
    color::{Color, ColorSpace},
    graphics_state::ExtGState,
    mask::{AlphaMask, Mask},
    paint::{Fill, PDF_MITER_LIMIT, Paint, Stroke, line_cap_style, line_join_style},
    shading::{Shading, ShadingPattern},
    tiling_pattern::TilingPattern,
    xobject::XObject,
  },
  interchange::tagging::{ContentId, ContentTag, Identifier},
  num::NormalizedF32,
  resource::{Resource, ResourceDictionaryBuilder, ResourceName},
  serialize::SerializeContext,
  stream::Stream,
  text::{Font, draw_glyph},
  util::calculate_stroke_bbox,
};

/// A page or nested content stream. Finish it after balancing all pushes.
#[must_use]
pub(crate) struct Surface<'a, 'w> {
  pub(crate) sc: &'a mut SerializeContext<'w>,
  fill: Option<Fill>,
  stroke: Option<Stroke>,
  stream: StreamState,
  parents: Vec<StreamState>,
  push_instructions: Vec<PushInstruction>,
  page_identifier: Option<(usize, &'a mut i32)>,
  target: &'a mut Stream,
}

pub(super) struct StreamState {
  rd_builder: ResourceDictionaryBuilder,
  content: Operators,
  validation_errors: HashSet<ValidationError>,
  root_transform: Affine,
  transform: Affine,
  blend: Option<pdf_writer::types::BlendMode>,
  bbox: Option<Rect<f32>>,
  uses_mask: bool,
  // Calculating the bbox of text is expensive, so we should avoid doing it if not needed.
  // The only time we really need it is if we are currently inside of an XObject, where we
  // need to provide a bbox of all its contents. If we are on the main page stream, we only
  // need it if automatic size detection is enabled.
  bbox_important: bool,
  /// A temporary buffer that's reused across the builder.
  scratch: Vec<u8>,
  active_marked_content: bool,
  in_artifact: bool,
  /// The matrix and graphics state of the `q` block left open for the next solid fill.
  open_block: Option<(Affine, ExtGState)>,
  /// What the innermost `q` block has already set.
  written: Written,
}

/// The fill and text state in force, so a solid fill does not set it twice.
struct Written {
  fill: Option<Color>,
  font: Option<(pdf_writer::Ref, f32)>,
  text_mode: TextRenderingMode,
}

impl Default for Written {
  fn default() -> Self {
    Self {
      fill: None,
      font: None,
      text_mode: TextRenderingMode::Fill,
    }
  }
}

enum PushInstruction {
  Transform(Affine),
  Opacity(NormalizedF32),
  ClipPath,
  BlendMode(Option<pdf_writer::types::BlendMode>),
  Mask(Box<Mask>),
  Isolated,
}

fn is_solid(fill: &Fill) -> bool {
  matches!(fill.paint, Paint::Color(_))
}

fn pdf_blend_mode(mode: BlendMode) -> pdf_writer::types::BlendMode {
  use pdf_writer::types::BlendMode as Pdf;
  match mode {
    BlendMode::Multiply => Pdf::Multiply,
    BlendMode::Screen => Pdf::Screen,
    BlendMode::Overlay => Pdf::Overlay,
    BlendMode::Darken => Pdf::Darken,
    BlendMode::Lighten => Pdf::Lighten,
    BlendMode::ColorDodge => Pdf::ColorDodge,
    BlendMode::ColorBurn => Pdf::ColorBurn,
    BlendMode::HardLight => Pdf::HardLight,
    BlendMode::SoftLight => Pdf::SoftLight,
    BlendMode::Difference => Pdf::Difference,
    BlendMode::Exclusion => Pdf::Exclusion,
    BlendMode::Hue => Pdf::Hue,
    BlendMode::Saturation => Pdf::Saturation,
    BlendMode::Color => Pdf::Color,
    BlendMode::Luminosity => Pdf::Luminosity,
    _ => Pdf::Normal,
  }
}

impl StreamState {
  fn new(root_transform: Affine, bbox_important: bool, sc: &SerializeContext) -> Self {
    Self {
      rd_builder: ResourceDictionaryBuilder::default(),
      validation_errors: HashSet::new(),
      content: Operators::new(sc.new_content()),
      root_transform,
      uses_mask: false,
      bbox_important,
      transform: Affine::IDENTITY,
      blend: None,
      bbox: None,
      scratch: Vec::new(),
      active_marked_content: false,
      in_artifact: false,
      open_block: None,
      written: Written::default(),
    }
  }

  fn record_validation_error(&mut self, error: ValidationError) {
    self.validation_errors.insert(error);
  }

  /// Ends the `q` block solid fills share, before anything that must not inherit its state.
  fn close_block(&mut self) {
    if self.open_block.take().is_some() {
      self.content.restore_state();
    }
  }

  fn save_state(&mut self) {
    self.content.save_state();
    self.written = Written::default();

    if self.content.state_nesting_depth() > 28 {
      self.record_validation_error(ValidationError::TooHighQNestingLevel);
    }
  }

  fn end(&mut self, shared: bool) {
    if !shared {
      self.content.restore_state();
    }
  }

  fn expand_bbox(&mut self, new_bbox: Rect<f32>) {
    let new_bbox = new_bbox.transformed(self.transform).unwrap_or(new_bbox);
    self.include(new_bbox);
  }

  fn include(&mut self, new_bbox: Rect<f32>) {
    if let Some(bbox) = &mut self.bbox {
      expand(bbox, &new_bbox);
    } else {
      self.bbox = Some(new_bbox);
    }
  }

  fn finish(mut self, sc: &mut SerializeContext) -> Stream {
    self.close_block();

    let buf = self.content.finish();
    sc.register_limits(buf.limits());

    Stream {
      content: buf.into_vec(),
      bbox: self.bbox.unwrap_or(UNIT_RECT),
      validation_errors: self.validation_errors.into_iter().collect(),
      resource_dictionary: self.rd_builder.finish(),
      uses_mask: self.uses_mask,
    }
  }
}

impl<'a, 'w> Surface<'a, 'w> {
  pub(crate) fn new(
    sc: &'a mut SerializeContext<'w>,
    root_transform: Affine,
    bbox_important: bool,
    page_identifier: Option<(usize, &'a mut i32)>,
    target: &'a mut Stream,
  ) -> Surface<'a, 'w> {
    let stream = StreamState::new(root_transform, bbox_important, sc);
    Self {
      sc,
      stream,
      parents: Vec::new(),
      page_identifier,
      fill: None,
      stroke: None,
      push_instructions: Vec::new(),
      target,
    }
  }

  /// Set the fill that should be used for the next drawing operation.
  pub(crate) fn set_fill(&mut self, fill: Option<Fill>) {
    self.fill = fill;
  }

  /// Set the stroke that should be used for drawing operations.
  pub(crate) fn set_stroke(&mut self, stroke: Option<Stroke>) {
    self.stroke = stroke;
  }

  /// Runs `draw` with a fresh fill and stroke, then restores the previous ones.
  pub(crate) fn with_saved_paint(&mut self, draw: impl FnOnce(&mut Self)) {
    let fill = self.fill.take();
    let stroke = self.stroke.take();
    draw(self);
    self.fill = fill;
    self.stroke = stroke;
  }

  pub(crate) fn fill_path(&mut self, path: &Path, fill: &Fill) {
    self.draw_path_with(path, Some(fill), None);
  }

  /// Draw a path using the currently active fill and/or stroke.
  pub(crate) fn draw_path(&mut self, path: &Path) {
    let split = self.separate_paints();
    let active_fill = self.fill.take();
    let active_stroke = self.stroke.take();
    let default_fill;
    let mut fill = active_fill.as_ref();
    let stroke = active_stroke.as_ref();
    if fill.is_none() && stroke.is_none() {
      default_fill = Fill::default();
      fill = Some(&default_fill);
    } else if split {
      self.draw_path_with(path, fill, None);
      fill = None;
    }
    self.draw_path_with(path, fill, stroke);
    self.fill = active_fill;
    self.stroke = active_stroke;
  }

  fn draw_path_with(&mut self, path: &Path, mut fill: Option<&Fill>, stroke: Option<&Stroke>) {
    if fill.is_none() && stroke.is_none() {
      return;
    }

    let bounds = path.bounds();

    // Zero-size geometry, don't draw.
    if bounds.width() == 0.0
      && bounds.height() == 0.0
      && stroke.is_none_or(|stroke| {
        stroke.outline.width == 0.0 || stroke.outline.line_cap != LineCap::Round
      })
    {
      return;
    }

    // Some viewers fill even a zero-area line.
    if bounds.width() == 0.0
      || bounds.height() == 0.0
      || matches!(path.verbs(), [PathVerb::Move, PathVerb::Line])
    {
      if stroke.is_none() {
        return;
      }
      fill = None;
    }

    let stroke_bounds = match stroke {
      Some(s) if self.stream.bbox_important || !matches!(s.paint, Paint::Color(_)) => {
        calculate_stroke_bbox(s, path).unwrap_or(bounds)
      }
      _ => bounds,
    };
    if fill.is_some() {
      self.stream.expand_bbox(bounds);
    }
    if stroke.is_some() {
      self.stream.expand_bbox(stroke_bounds);
    }
    let shared = self.begin_paint(fill, stroke, bounds, stroke_bounds, false);
    let operations = simplify_path(path.segments());
    if let ([PathOp::Rect(rect)], true, None) = (operations.as_slice(), fill.is_some(), stroke) {
      self.stream.content.fill_rect(*rect);
      self.stream.end(shared);
      return;
    }
    self.stream.draw_path_ops(operations);
    match (fill.map(|f| f.rule), stroke.is_some()) {
      (Some(FillRule::NonZero), false) => self.stream.content.fill_nonzero(),
      (Some(FillRule::EvenOdd), false) => self.stream.content.fill_even_odd(),
      (Some(FillRule::NonZero), true) => self.stream.content.fill_nonzero_and_stroke(),
      (Some(FillRule::EvenOdd), true) => self.stream.content.fill_even_odd_and_stroke(),
      (None, _) => self.stream.content.stroke(),
    };
    self.stream.end(shared);
  }

  /// Start a new tagged content section.
  pub(crate) fn start_tagged(&mut self, tag: ContentTag) -> Identifier {
    let Some((page_index, next_mcid)) = &mut self.page_identifier else {
      return None;
    };
    debug_assert!(
      !self.stream.active_marked_content,
      "marked content started twice"
    );
    self.stream.active_marked_content = true;
    match tag {
      ContentTag::Artifact => {
        self.stream.in_artifact = true;
        if !self.stream.content.resume_artifact() {
          self
            .stream
            .content
            .begin_marked_content(ContentTag::Artifact.name());
        }
        None
      }
      ContentTag::Span(_) | ContentTag::Other => {
        let mcid = **next_mcid;
        **next_mcid = mcid.saturating_add(1);
        let mut mc = self
          .stream
          .content
          .begin_marked_content_with_properties(tag.name());
        let mut properties = mc.properties();
        properties.pairs([(Name(b"MCID"), mcid)]);
        tag.write_properties(properties);
        Some(ContentId::Page {
          page_index: *page_index,
          mcid,
        })
      }
    }
  }

  /// End the current tagged section.
  pub(crate) fn end_tagged(&mut self) {
    if self.page_identifier.is_some() {
      if !self.stream.active_marked_content {
        debug_assert!(false, "marked content ended without a start");
        return;
      }
      self.stream.active_marked_content = false;
      if std::mem::take(&mut self.stream.in_artifact) {
        self.stream.content.end_artifact();
      } else {
        self.stream.content.end_marked_content();
      }
    }
  }

  /// Whether this stream has a tagged section or artifact open.
  pub(crate) fn in_marked_content(&self) -> bool {
    self.stream.active_marked_content
  }

  /// Opens a span that reads as `text` in place of what it draws.
  pub(crate) fn start_actual_text(&mut self, text: &str) {
    self
      .stream
      .content
      .begin_marked_content_with_properties(Name(b"Span"))
      .properties()
      .actual_text(TextStr(text));
  }

  /// Ends the span [`Self::start_actual_text`] opened.
  pub(crate) fn end_actual_text(&mut self) {
    self.stream.content.end_marked_content();
  }

  fn outline_glyphs(
    &mut self,
    glyphs: &[PdfGlyph],
    context_color: Color,
    start: Point<f32>,
    font: &Font,
    font_size: f32,
  ) {
    for glyph in glyphs {
      let base_transform = Affine::translation(
        start.x + glyph.x_offset * font_size,
        start.y - glyph.y_offset * font_size,
      ) * Affine::scale(
        font_size / font.units_per_em(),
        -font_size / font.units_per_em(),
      );
      draw_glyph(font, context_color, glyph.id, base_transform, self);
    }
  }

  /// Writes `glyphs` as invisible text carrying `text`.
  pub(crate) fn draw_invisible_glyphs(
    &mut self,
    start: Point<f32>,
    glyphs: &[PdfGlyph],
    font: &Font,
    text: &str,
    font_size: f32,
  ) {
    let context_color = self.context_color();
    self.draw_glyphs_with(
      start,
      None,
      None,
      context_color,
      glyphs,
      font,
      text,
      font_size,
    );
  }

  pub(crate) fn draw_glyphs(
    &mut self,
    start: Point<f32>,
    glyphs: &[PdfGlyph],
    font: &Font,
    text: &str,
    font_size: f32,
    outlined: bool,
  ) {
    let context_color = self.context_color();
    if outlined {
      self.outline_glyphs(glyphs, context_color, start, font, font_size);
      return;
    }
    let split = self.separate_paints();
    let active_fill = self.fill.take();
    let active_stroke = self.stroke.take();
    let default_fill;
    let fill = if active_fill.is_none() && active_stroke.is_none() {
      default_fill = Fill::default();
      Some(&default_fill)
    } else {
      active_fill.as_ref()
    };
    let stroke = if split { None } else { active_stroke.as_ref() };
    self.draw_glyphs_with(
      start,
      fill,
      stroke,
      context_color,
      glyphs,
      font,
      text,
      font_size,
    );
    self.fill = active_fill;
    self.stroke = active_stroke;
    // Only the fill should contribute searchable text.
    if split {
      self.outline_glyphs(glyphs, context_color, start, font, font_size);
    }
  }

  /// The size of the page being drawn, in points.
  pub(crate) fn page_size(&self) -> Size<f32> {
    self.sc.page_size
  }

  /// The current transformation matrix composed through every open group.
  pub(crate) fn page_transform(&self) -> Affine {
    self
      .parents
      .iter()
      .chain(std::iter::once(&self.stream))
      .map(|c| c.transform)
      .reduce(|outer, inner| outer * inner)
      .unwrap_or(Affine::IDENTITY)
  }

  fn begin_group(&mut self) {
    let child = StreamState::new(Affine::IDENTITY, true, self.sc);
    self
      .parents
      .push(std::mem::replace(&mut self.stream, child));
  }

  fn end_group(&mut self) -> Stream {
    let parent = self
      .parents
      .pop()
      .unwrap_or_else(|| StreamState::new(Affine::IDENTITY, true, self.sc));
    std::mem::replace(&mut self.stream, parent).finish(self.sc)
  }

  #[cfg(feature = "images")]
  pub(crate) fn image_sample_size(&self, size: Size<f32>) -> (u32, u32) {
    // Detached streams can be placed under a transform that is unknown here.
    if self.page_identifier.is_none() {
      return (u32::MAX, u32::MAX);
    }
    image_samples(size, self.page_transform())
  }

  /// Concatenate a new transform to the current transformation matrix.
  pub(crate) fn push_transform(&mut self, transform: &Affine) {
    self
      .push_instructions
      .push(PushInstruction::Transform(self.stream.transform));
    self.stream.transform = self.stream.transform * *transform;
  }

  /// Push a new blend mode.
  pub(crate) fn push_blend_mode(&mut self, blend_mode: BlendMode) {
    self
      .push_instructions
      .push(PushInstruction::BlendMode(self.stream.blend));
    let mode = pdf_blend_mode(blend_mode);
    if mode != pdf_writer::types::BlendMode::Normal {
      self.stream.blend = Some(mode);
    }
  }

  /// Push a new clip path.
  pub(crate) fn push_clip_path(&mut self, path: &Path, clip_rule: &FillRule) {
    self.push_instructions.push(PushInstruction::ClipPath);
    self.stream.close_block();
    self.stream.save_state();
    match path
      .clone()
      .transform(self.stream.root_transform * self.stream.transform)
    {
      Some(path) => self.stream.draw_path_ops(simplify_path(path.segments())),
      // A transform that overflows the path leaves nothing inside the clip.
      None => {
        self.stream.content.rect(0.0, 0.0, 0.0, 0.0);
      }
    }

    match clip_rule {
      FillRule::NonZero => self.stream.content.clip_nonzero(),
      FillRule::EvenOdd => self.stream.content.clip_even_odd(),
    };

    self.stream.content.end_path();
  }

  pub(crate) fn alpha_mask(&mut self, stream: Stream) -> AlphaMask {
    AlphaMask {
      bounds: stream.bbox,
      reference: self
        .sc
        .register_cacheable(Mask::new(stream, MaskType::Alpha)),
    }
  }

  pub(crate) fn fill_mask(&mut self, mask: AlphaMask, fill: &Fill) {
    let bounds = mask.bounds;
    self.stream.uses_mask = true;
    self.stream.expand_bbox(bounds);
    self.begin(
      self.stream.transform,
      ExtGState {
        mask: Some(mask.reference),
        non_stroking_alpha: Some(fill.opacity),
        ..Default::default()
      },
      false,
    );
    self.paint(&fill.paint, fill.opacity, bounds, false);
    self
      .stream
      .content
      .rect(bounds.left, bounds.top, bounds.width(), bounds.height());
    self.stream.content.fill_nonzero();
    self.stream.end(false);
  }

  /// Push a new mask.
  pub(crate) fn push_mask(&mut self, mask: Mask) {
    self
      .push_instructions
      .push(PushInstruction::Mask(Box::new(mask)));
    self.begin_group();
  }

  /// Push a new opacity.
  pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
    self
      .push_instructions
      .push(PushInstruction::Opacity(opacity));

    if opacity != NormalizedF32::ONE {
      self.begin_group();
    }
  }

  /// Push a new isolated layer.
  pub(crate) fn push_isolated(&mut self) {
    self.push_instructions.push(PushInstruction::Isolated);
    self.begin_group();
  }

  /// Pop the last `push` instruction. A `pop` without a `push` does nothing.
  pub(crate) fn pop(&mut self) {
    let Some(instruction) = self.push_instructions.pop() else {
      debug_assert!(false, "pop without a push");
      return;
    };

    match instruction {
      PushInstruction::Transform(previous) => self.stream.transform = previous,
      PushInstruction::BlendMode(previous) => self.stream.blend = previous,
      PushInstruction::ClipPath => {
        self.stream.close_block();
        self.stream.content.restore_state();
      }
      PushInstruction::Opacity(opacity) => {
        if opacity != NormalizedF32::ONE {
          let stream = self.end_group();
          self.draw_opacified_stream(opacity, &stream);
        }
      }
      PushInstruction::Mask(mask) => {
        let stream = self.end_group();
        let state = ExtGState {
          mask: Some(self.sc.register_cacheable(*mask)),
          ..Default::default()
        };
        self.stream.uses_mask = true;
        self.draw_xobject(XObject::new(&stream, false, true, None), state);
      }
      PushInstruction::Isolated => {
        let stream = self.end_group();
        self.draw_xobject(
          XObject::new(&stream, true, false, None),
          ExtGState::default(),
        );
      }
    }
  }

  #[cfg(feature = "images")]
  /// Draw a new bitmap image.
  pub(crate) fn draw_image(&mut self, image: Image, size: Size<f32>) {
    let upright = Affine::scale(size.width, size.height)
      * image.orientation().unit_transform()
      * Affine {
        d: -1.,
        y: 1.,
        ..Affine::IDENTITY
      };
    let local = self.stream.transform * upright;
    let bbox = UNIT_RECT.transformed(local).unwrap_or(UNIT_RECT);
    self.stream.include(bbox);
    self.begin(local, ExtGState::default(), false);
    let reference = self.sc.register_cacheable(image);
    self.invoke(reference);
  }

  #[cfg(all(feature = "svg", feature = "images"))]
  pub(crate) fn form(&mut self, stream: Stream) -> Form {
    let bbox = stream.bbox;
    let reference = self
      .sc
      .register_cacheable(XObject::new(&stream, false, false, None));
    Form { reference, bbox }
  }

  #[cfg(all(feature = "svg", feature = "images"))]
  pub(crate) fn draw_form(&mut self, form: Form) {
    self.stream.expand_bbox(form.bbox);
    self.begin(self.stream.transform, ExtGState::default(), false);
    self.invoke(form.reference);
  }

  pub(crate) fn draw_shading(&mut self, shading: Shading<'_>) {
    self.begin(self.stream.transform, ExtGState::default(), false);
    let name = self
      .stream
      .rd_builder
      .register(Resource::Shading, self.sc.register_cacheable(shading));
    self.stream.content.shading(name.to_pdf_name());
    self.stream.end(false);
  }

  pub(crate) fn finish(self) {
    debug_assert!(self.parents.is_empty());
    debug_assert!(self.push_instructions.is_empty());
    debug_assert!(!self.stream.active_marked_content);
    *self.target = self.stream.finish(self.sc);
  }

  pub(crate) fn draw_opacified_stream(&mut self, opacity: NormalizedF32, stream: &Stream) {
    self.draw_xobject(
      XObject::new(stream, true, false, None),
      ExtGState {
        stroking_alpha: Some(opacity),
        non_stroking_alpha: Some(opacity),
        ..Default::default()
      },
    );
  }

  fn draw_xobject(&mut self, object: XObject<'_>, state: ExtGState) {
    self.stream.expand_bbox(object.bbox());
    self.begin(self.stream.transform, state, false);
    let reference = self.sc.register_cacheable(object);
    self.invoke(reference);
  }

  fn invoke(&mut self, reference: pdf_writer::Ref) {
    let name = self
      .stream
      .rd_builder
      .register(Resource::XObject, reference);
    self.stream.content.x_object(name.to_pdf_name());
    self.stream.end(false);
  }

  fn parameters(&mut self, state: ExtGState) {
    let name = self
      .stream
      .rd_builder
      .register(Resource::ExtGState, self.sc.register_cacheable(state));
    self.stream.content.set_parameters(name.to_pdf_name());
  }

  /// Solid fills can share a q block. Other operations leave their changes inside a private block.
  fn begin(&mut self, local: Affine, mut state: ExtGState, shared: bool) {
    state.blend_mode = self.stream.blend;
    let matrix = self.stream.root_transform * local;
    if shared && self.stream.open_block == Some((matrix, state)) {
      return;
    }
    self.stream.close_block();
    self.stream.save_state();
    if matrix != Affine::IDENTITY {
      self.stream.content.transform(matrix.to_cols_array());
    }
    if state != ExtGState::default() {
      self.parameters(state);
    }
    self.stream.open_block = shared.then_some((matrix, state));
  }

  fn begin_paint(
    &mut self,
    fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    bounds: Rect<f32>,
    stroke_bounds: Rect<f32>,
    text: bool,
  ) -> bool {
    let shared = stroke.is_none() && fill.is_some_and(is_solid);
    let alpha = |paint: &Paint, a: NormalizedF32| {
      (!matches!(paint, Paint::Pattern(_)) && a != NormalizedF32::ONE).then_some(a)
    };
    let line = stroke.and_then(|s| alpha(&s.paint, s.opacity));
    let ink = fill.and_then(|f| alpha(&f.paint, f.opacity));
    self.begin(
      self.stream.transform,
      ExtGState {
        stroking_alpha: line,
        non_stroking_alpha: if text { line.or(ink) } else { ink },
        ..Default::default()
      },
      shared,
    );
    if let Some(f) = fill {
      let solid = f.paint.as_color();
      if solid.is_none() || solid != self.stream.written.fill {
        self.stream.written.fill = solid;
        self.paint(&f.paint, f.opacity, bounds, false);
      }
    }
    if let Some(s) = stroke {
      self.paint(&s.paint, s.opacity, stroke_bounds, true);
      self.outline(s);
    }
    shared
  }

  fn paint(&mut self, paint: &Paint, opacity: NormalizedF32, bounds: Rect<f32>, stroke: bool) {
    let matrix = self.stream.root_transform * self.stream.transform;
    let gradient = match paint {
      Paint::Color(c) => return self.solid(*c, stroke),
      Paint::Pattern(pattern) => {
        let opaque;
        let stream = if opacity == NormalizedF32::ONE {
          &pattern.stream
        } else {
          opaque = Stream::draw(self.sc, |surface| {
            surface.draw_opacified_stream(opacity, &pattern.stream)
          });
          &opaque
        };
        let tile = TilingPattern {
          stream,
          transform: matrix * pattern.transform,
          tile: Rect {
            left: 0.0,
            top: 0.0,
            right: pattern.width,
            bottom: pattern.height,
          },
        };
        let name = self
          .stream
          .rd_builder
          .register(Resource::Pattern, self.sc.register_cacheable(tile));
        return self.pattern(name, stroke);
      }
      Paint::Gradient(gradient) => gradient,
    };

    if let [stop] = gradient.stops.as_slice() {
      return self.solid(stop.color, stroke);
    }

    let (shading, transform) = Shading::new(gradient, bounds);
    let mask = gradient
      .has_opacity()
      .then(|| Mask::of_opacities(shading, &transform, bounds, self.sc));
    let pattern = ShadingPattern {
      shading,
      transform: matrix * transform,
    };
    let name = self
      .stream
      .rd_builder
      .register(Resource::Pattern, self.sc.register_cacheable(pattern));

    if let Some(mask) = mask {
      self.stream.uses_mask = true;

      let mask = self.sc.register_cacheable(mask);

      self.parameters(ExtGState {
        mask: Some(mask),
        ..Default::default()
      });
    }
    self.pattern(name, stroke);
  }

  fn pattern(&mut self, name: ResourceName, stroke: bool) {
    let space = pdf_writer::types::ColorSpaceOperand::Pattern;
    if stroke {
      self.stream.content.set_stroke_color_space(space);
      self
        .stream
        .content
        .set_stroke_pattern(None, name.to_pdf_name());
    } else {
      self.stream.content.set_fill_color_space(space);
      self
        .stream
        .content
        .set_fill_pattern(None, name.to_pdf_name());
    }
  }

  fn solid(&mut self, color: Color, stroke: bool) {
    let components @ [r, g, b] = color.components();

    match (self.sc.icc_space(ColorSpace::Rgb), stroke) {
      (None, true) => {
        self.stream.content.set_stroke_rgb(r, g, b);
      }
      (None, false) => {
        self.stream.content.set_fill_rgb(r, g, b);
      }
      (Some(space), stroke) => {
        let name = self.stream.rd_builder.register(Resource::ColorSpace, space);

        if stroke {
          self
            .stream
            .content
            .set_stroke_color_space(name.to_pdf_name());
          self.stream.content.set_stroke_color(components);
        } else {
          self.stream.content.set_fill_color_space(name.to_pdf_name());
          self.stream.content.set_fill_color(components);
        }
      }
    }
  }

  fn outline(&mut self, stroke: &Stroke) {
    if stroke.outline.width != 1.0 {
      self.stream.content.set_line_width(stroke.outline.width);
    }

    if stroke.outline.miter_limit != PDF_MITER_LIMIT {
      self
        .stream
        .content
        .set_miter_limit(stroke.outline.miter_limit);
    }

    if stroke.outline.line_cap != LineCap::Butt {
      self
        .stream
        .content
        .set_line_cap(line_cap_style(stroke.outline.line_cap));
    }

    if stroke.outline.line_join != LineJoin::Miter {
      self
        .stream
        .content
        .set_line_join(line_join_style(stroke.outline.line_join));
    }

    if let Some(dash) = &stroke.outline.dash {
      self
        .stream
        .content
        .set_dash_pattern(dash.intervals().iter().copied(), dash.phase());
    }
  }

  fn context_color(&self) -> Color {
    self
      .fill
      .as_ref()
      .and_then(|f| f.paint.as_color())
      .or_else(|| self.stroke.as_ref().and_then(|s| s.paint.as_color()))
      .unwrap_or_default()
  }

  fn separate_paints(&self) -> bool {
    let (Some(fill), Some(stroke)) = (&self.fill, &self.stroke) else {
      return false;
    };
    // A soft mask for either paint would affect both operations.
    stroke.opacity != NormalizedF32::ONE || stroke.paint.has_opacity() || fill.paint.has_opacity()
  }
}

#[cfg(feature = "images")]
fn image_samples(size: Size<f32>, transform: Affine) -> (u32, u32) {
  // PDF coordinates are 72 points per inch. Keep 300 samples per inch for print.
  const PRINT_SAMPLES_PER_POINT: f32 = 300.0 / 72.0;
  let samples =
    |extent: f32, scale: f32| (extent * scale * PRINT_SAMPLES_PER_POINT).ceil().max(1.0) as u32;
  (
    samples(size.width, transform.a.hypot(transform.b)),
    samples(size.height, transform.c.hypot(transform.d)),
  )
}

#[cfg(all(test, feature = "images"))]
mod sampling_tests {
  use super::{Affine, Size, image_samples};

  use takumi_core::style::{Filter, PercentageNumber};

  use crate::{filter::ColorFilter, paint::filter_size};

  #[test]
  fn a_photo_keeps_native_size_above_half_print_resolution() {
    let filters = [
      Filter::Brightness(PercentageNumber(1.1)),
      Filter::Contrast(PercentageNumber(1.1)),
    ];
    let filter = ColorFilter::compose(None, &filters);
    let size = Size {
      width: 600.0,
      height: 400.0,
    };
    let samples = image_samples(size, Affine::scale(0.75, 0.75));
    assert_eq!(
      filter_size((3000, 2000), samples, filter.as_ref()),
      (0, (3000, 2000))
    );
    let half_size = Size {
      width: 400.0,
      height: 300.0,
    };
    let samples = image_samples(half_size, Affine::scale(0.75, 0.75));
    assert_eq!(
      filter_size((3000, 2000), samples, filter.as_ref()),
      (1, (1500, 1000))
    );
  }

  #[test]
  fn print_sampling_follows_rotated_mirrored_and_nested_axes() {
    let size = Size {
      width: 600.0,
      height: 400.0,
    };
    let css = Affine::scale(0.75, 0.75);
    let rotation = Affine {
      a: 0.0,
      b: 1.0,
      c: -1.0,
      d: 0.0,
      x: 0.0,
      y: 0.0,
    };
    assert_eq!(image_samples(size, css), (1875, 1250));
    assert_eq!(image_samples(size, css * rotation), (1875, 1250));
    assert_eq!(
      image_samples(size, css * rotation * Affine::scale(-2.0, 0.5)),
      (3750, 625)
    );
  }
}

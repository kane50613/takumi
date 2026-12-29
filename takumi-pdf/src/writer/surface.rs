//! Drawing onto a surface.
//!
//! This module contains most core part of the writer: The [`Surface`] struct. A surface
//! represents a drawing area on which you can define the contents of your page. This includes
//! operations such as applying linear transformations, showing text or images and drawing paths.

use std::num::NonZeroU64;

#[cfg(feature = "images")]
use takumi_core::geometry::Size;
use takumi_core::{
  geometry::Point,
  path::Path,
  style::{Affine, BlendMode, FillRule},
};

#[cfg(feature = "images")]
use crate::writer::graphics::image::Image;
#[cfg(all(feature = "svg", feature = "images"))]
use crate::writer::graphics::{graphics_state::ExtGState, xobject::XObject};
use crate::writer::{
  color::rgb,
  content::ContentBuilder,
  graphics::{
    blend::pdf_blend_mode,
    mask::Mask,
    paint::{Fill, Stroke},
    shading_function::ShadingFunction,
  },
  interchange::tagging::{ContentTag, Identifier, PageTagIdentifier},
  num::NormalizedF32,
  paint::{InnerPaint, Paint},
  serialize::SerializeContext,
  stream::Stream,
  text::{Font, Glyph, draw_glyph},
};

/// Can be used to associate render operations with a unique identifier.
/// This is useful if you want to backtrack a validation error to a specific
/// identifier chosen by you.
pub type Location = NonZeroU64;

/// A page or nested content stream. Finish it after balancing all pushes.
#[must_use]
pub struct Surface<'a, 'w> {
  pub(crate) sc: &'a mut SerializeContext<'w>,
  fill: Option<Fill>,
  stroke: Option<Stroke>,
  content: ContentBuilder,
  parents: Vec<ContentBuilder>,
  push_instructions: Vec<PushInstruction>,
  page_identifier: Option<(PageTagIdentifier, &'a mut i32)>,
  target: &'a mut Stream,
}

impl<'a, 'w> Surface<'a, 'w> {
  pub(crate) fn new(
    sc: &'a mut SerializeContext<'w>,
    root_builder: ContentBuilder,
    page_identifier: Option<(PageTagIdentifier, &'a mut i32)>,
    target: &'a mut Stream,
  ) -> Surface<'a, 'w> {
    Self {
      sc,
      content: root_builder,
      parents: Vec::new(),
      page_identifier,
      fill: None,
      stroke: None,
      push_instructions: vec![],
      target,
    }
  }

  /// Set the fill that should be used for the next drawing operation.
  ///
  /// You can set it to `None` if you want to disable filling (though
  /// if there is no active stroke, than the writer will choose to fill
  /// with black by default).
  pub fn set_fill(&mut self, fill: Option<Fill>) {
    self.fill = fill;
  }

  /// Set the stroke that should be used for drawing operations.
  ///
  /// You can set it to `None` if you want to disable stroking.
  pub fn set_stroke(&mut self, stroke: Option<Stroke>) {
    self.stroke = stroke;
  }

  /// Get the currently active fill.
  pub fn get_fill(&mut self) -> Option<&Fill> {
    self.fill.as_ref()
  }

  /// Get the currently active stroke.
  pub fn get_stroke(&mut self) -> Option<&Stroke> {
    self.stroke.as_ref()
  }

  /// Draw a path using the currently active fill and/or stroke.
  pub fn draw_path(&mut self, path: &Path) {
    let default_fill;
    let mut fill = self.fill.as_ref();
    let stroke = self.stroke.as_ref();
    if fill.is_none() && stroke.is_none() {
      default_fill = Fill::default();
      fill = Some(&default_fill);
    } else if self.separate_paints() {
      self.content.draw_path(path, fill, None, self.sc);
      fill = None;
    }
    self.content.draw_path(path, fill, stroke, self.sc);
  }

  /// Start a new tagged content section.
  ///
  /// # Panics
  /// Panics if a tagged section has already been started.
  pub fn start_tagged(&mut self, tag: ContentTag) -> Identifier {
    if let Some((id, _)) = &mut self.page_identifier {
      match tag {
        // An artifact is actually not really part of tagged PDF and doesn't have
        // a marked content identifier, so we need to return a dummy one here. It's just
        // the API of the writer that conflates artifacts with tagged content,
        // for the sake of simplicity. But the user of the library does not need to know
        // about this.
        ContentTag::Artifact => {
          self.content.start_artifact();

          Identifier::dummy()
        }
        ContentTag::Span(_) | ContentTag::Other => {
          self
            .content
            .start_marked_content_with_properties(id.mcid, tag);
          id.bump().into()
        }
      }
    } else {
      Identifier::dummy()
    }
  }

  /// End the current tagged section.
  ///
  /// # Panics
  /// Panics if no tagged section has been started.
  pub fn end_tagged(&mut self) {
    if self.page_identifier.is_some() {
      self.content.end_marked_content();
    }
  }

  /// Whether this stream has a tagged section or artifact open.
  pub(crate) fn in_marked_content(&self) -> bool {
    self.content.in_marked_content()
  }

  /// Opens a span that reads as `text` in place of what it draws.
  pub(crate) fn start_actual_text(&mut self, text: &str) {
    self.content.start_actual_text(text);
  }

  /// Ends the span [`Self::start_actual_text`] opened.
  pub(crate) fn end_actual_text(&mut self) {
    self.content.end_actual_text();
  }

  fn outline_glyphs(
    &mut self,
    glyphs: &[impl Glyph],
    context_color: rgb::Color,
    start: Point<f32>,
    font: Font,
    font_size: f32,
  ) {
    let (mut cur_x, mut cur_y) = (start.x, start.y);

    for glyph in glyphs {
      let base_transform = Affine::translation(
        cur_x + glyph.x_offset(font_size),
        cur_y - glyph.y_offset(font_size),
      ) * Affine::scale(
        font_size / font.units_per_em(),
        -font_size / font.units_per_em(),
      );
      draw_glyph(&font, context_color, glyph.glyph_id(), base_transform, self);

      cur_x += glyph.x_advance(font_size);
      cur_y -= glyph.y_advance(font_size);
    }
  }

  /// Draw a sequence of glyphs using the currently active fill and/or stroke.
  ///
  /// This is a very low-level method, which gives you full control over how to place
  /// the glyphs that make up the text. This means that you must have your own text processing
  /// logic for dealing with bidirectional text, font fallback, text layouting, etc.
  /// Writes `glyphs` as invisible text carrying `text`.
  pub(crate) fn draw_invisible_glyphs(
    &mut self,
    start: Point<f32>,
    glyphs: &[impl Glyph],
    font: Font,
    text: &str,
    font_size: f32,
  ) {
    let context_color = self.context_color();

    self.content.draw_invisible_glyphs(
      start,
      self.sc,
      context_color,
      glyphs,
      font,
      text,
      font_size,
    );
  }

  pub fn draw_glyphs(
    &mut self,
    start: Point<f32>,
    glyphs: &[impl Glyph],
    font: Font,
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
    let default_fill;
    let fill = if self.fill.is_none() && self.stroke.is_none() {
      default_fill = Fill::default();
      Some(&default_fill)
    } else {
      self.fill.as_ref()
    };
    let stroke = if split { None } else { self.stroke.as_ref() };
    let outline = split.then(|| font.clone());
    self.content.draw_glyphs(
      start,
      self.sc,
      fill,
      stroke,
      context_color,
      glyphs,
      font,
      text,
      font_size,
    );
    // Only the fill should contribute searchable text.
    if let Some(font) = outline {
      self.outline_glyphs(glyphs, context_color, start, font, font_size);
    }
  }

  /// The current transformation matrix composed through every open group.
  pub(crate) fn page_transform(&self) -> Affine {
    self
      .parents
      .iter()
      .chain(std::iter::once(&self.content))
      .map(ContentBuilder::cur_transform)
      .reduce(|outer, inner| outer * inner)
      .unwrap_or(Affine::IDENTITY)
  }

  fn begin_group(&mut self) {
    let child = ContentBuilder::new(Affine::IDENTITY, true, self.sc);
    self
      .parents
      .push(std::mem::replace(&mut self.content, child));
  }

  fn end_group(&mut self) -> Stream {
    let parent = self
      .parents
      .pop()
      .unwrap_or_else(|| ContentBuilder::new(Affine::IDENTITY, true, self.sc));
    std::mem::replace(&mut self.content, parent).finish(self.sc)
  }

  /// Concatenate a new transform to the current transformation matrix.
  pub fn push_transform(&mut self, transform: &Affine) {
    self.push_instructions.push(PushInstruction::Transform);
    self.content.save_graphics_state();
    self.content.concat_transform(transform);
  }

  /// Push a new blend mode.
  pub fn push_blend_mode(&mut self, blend_mode: BlendMode) {
    self.push_instructions.push(PushInstruction::BlendMode);
    self.content.save_graphics_state();
    self.content.set_blend_mode(pdf_blend_mode(blend_mode));
  }

  /// Push a new clip path.
  pub fn push_clip_path(&mut self, path: &Path, clip_rule: &FillRule) {
    self.push_instructions.push(PushInstruction::ClipPath);
    self.content.push_clip_path(path, clip_rule);
  }

  /// Push a new mask.
  pub fn push_mask(&mut self, mask: Mask) {
    self
      .push_instructions
      .push(PushInstruction::Mask(Box::new(mask)));
    self.begin_group();
  }

  /// Push a new opacity, meaning that each subsequent graphics object will be
  /// rendered with a base opacity.
  ///
  /// This stacks, meaning that if you do `push_opacity(0.5)` twice, the resulting
  /// base opacity will be 0.25.
  pub fn push_opacity(&mut self, opacity: NormalizedF32) {
    self
      .push_instructions
      .push(PushInstruction::Opacity(opacity));

    if opacity != NormalizedF32::ONE {
      self.begin_group();
    }
  }

  /// Push a new isolated layer.
  pub fn push_isolated(&mut self) {
    self.push_instructions.push(PushInstruction::Isolated);
    self.begin_group();
  }

  /// Pop the last `push` instruction. A `pop` without a `push` does nothing.
  pub fn pop(&mut self) {
    let Some(instruction) = self.push_instructions.pop() else {
      debug_assert!(false, "pop without a push");
      return;
    };

    match instruction {
      PushInstruction::Transform | PushInstruction::BlendMode => {
        self.content.restore_graphics_state()
      }
      PushInstruction::ClipPath => self.content.pop_clip_path(),
      PushInstruction::Opacity(opacity) => {
        if opacity != NormalizedF32::ONE {
          let stream = self.end_group();
          self.content.draw_opacified(self.sc, opacity, stream);
        }
      }
      PushInstruction::Mask(mask) => {
        let stream = self.end_group();
        self.content.draw_masked(self.sc, *mask, stream);
      }
      PushInstruction::Isolated => {
        let stream = self.end_group();
        self.content.draw_isolated(self.sc, stream);
      }
    }
  }

  #[cfg(feature = "images")]
  /// Draw a new bitmap image.
  pub fn draw_image(&mut self, image: Image, size: Size<f32>) {
    self.content.draw_image(image, size, self.sc);
  }

  /// Invokes `x_object`, so a document that draws it again writes its content once.
  #[cfg(all(feature = "svg", feature = "images"))]
  pub(crate) fn draw_xobject(&mut self, x_object: XObject) {
    self
      .content
      .draw_xobject(self.sc, x_object, &ExtGState::new());
  }

  pub(crate) fn draw_shading(&mut self, shading: &ShadingFunction) {
    self.content.draw_shading(shading, self.sc);
  }

  pub fn finish(self) {
    debug_assert!(self.parents.is_empty());
    debug_assert!(self.push_instructions.is_empty());
    debug_assert!(!self.content.active_marked_content);
    if let Some((id, count)) = self.page_identifier {
      *count = id.mcid;
    }
    *self.target = self.content.finish(self.sc);
  }

  pub(crate) fn draw_opacified_stream(&mut self, opacity: NormalizedF32, stream: Stream) {
    self.content.draw_opacified(self.sc, opacity, stream)
  }

  fn context_color(&self) -> rgb::Color {
    self
      .fill
      .as_ref()
      .and_then(|f| f.paint.as_rgb())
      .or_else(|| self.stroke.as_ref().and_then(|s| s.paint.as_rgb()))
      .unwrap_or_default()
  }

  fn separate_paints(&self) -> bool {
    let (Some(fill), Some(stroke)) = (&self.fill, &self.stroke) else {
      return false;
    };
    // A soft mask for either paint would affect both operations.
    let check_paint = |paint: &Paint| match &paint.0 {
      InnerPaint::Color(_) => false,
      InnerPaint::LinearGradient(l) => l.stops.iter().any(|s| s.opacity != NormalizedF32::ONE),
      InnerPaint::RadialGradient(r) => r.stops.iter().any(|s| s.opacity != NormalizedF32::ONE),
      InnerPaint::SweepGradient(r) => r.stops.iter().any(|s| s.opacity != NormalizedF32::ONE),
      InnerPaint::Pattern(_) => false,
    };

    stroke.opacity != NormalizedF32::ONE || check_paint(&stroke.paint) || check_paint(&fill.paint)
  }
}

enum PushInstruction {
  Transform,
  Opacity(NormalizedF32),
  ClipPath,
  BlendMode,
  Mask(Box<Mask>),
  Isolated,
}

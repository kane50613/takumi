//! A low-level abstraction over a single content stream.

use std::{cell::RefCell, collections::HashSet, ops::Range, rc::Rc, slice, sync::Arc};

use pdf_writer::{Content, Finish, Name, Str, TextStr, types::TextRenderingMode};
use smallvec::SmallVec;
#[cfg(feature = "images")]
use takumi_core::geometry::Size;
use takumi_core::{
  geometry::{PathCommand, Point, Rect},
  path::{Path, PathVerb},
  style::{Affine, FillRule, LineCap, LineJoin},
};

#[cfg(feature = "images")]
use crate::writer::graphics::image::Image;
use crate::writer::{
  chunk_container::ChunkContainer,
  color::rgb,
  configure::ValidationError,
  geom::{UNIT_RECT, expand},
  graphics::{
    color::{Color, ColorSpace},
    graphics_state::{ExtGState, GraphicsStates},
    mask::Mask,
    paint::{Fill, InnerPaint, PDF_MITER_LIMIT, Paint, Stroke, line_cap_style, line_join_style},
    shading_function::{GradientProperties, GradientPropertiesExt, ShadingFunction},
    shading_pattern::ShadingPattern,
    tiling_pattern::TilingPattern,
    xobject::XObject,
  },
  interchange::tagging::ContentTag,
  num::NormalizedF32,
  resource::{self, Resource, ResourceDictionaryBuilder, ResourceName},
  serialize::{MaybeDeviceColorSpace, SerializeContext},
  stream::Stream,
  text::{
    Font, FontContainer, Glyph, GlyphId, PDF_UNITS_PER_EM, PDFGlyph, PdfFont,
    cid::Cid,
    group::{GlyphGroup, GlyphGrouper, GlyphSpan, GlyphSpanner, use_text_spanner},
    type3::ColoredGlyph,
  },
  util::{NameExt, calculate_stroke_bbox},
};

pub(crate) struct ContentBuilder {
  rd_builder: ResourceDictionaryBuilder,
  content: Content,
  validation_errors: HashSet<ValidationError>,
  root_transform: Affine,
  graphics_states: GraphicsStates,
  bbox: Option<Rect<f32>>,
  uses_mask: bool,
  // Calculating the bbox of text is expensive, so we should avoid doing it if not needed.
  // The only time we really need it is if we are currently inside of an XObject, where we
  // need to provide a bbox of all its contents. If we are on the main page stream, we only
  // need it if automatic size detection is enabled.
  bbox_important: bool,
  /// A temporary buffer that's reused across the builder.
  scratch: Vec<u8>,
  pub(crate) active_marked_content: bool,
  in_artifact: bool,
  /// Where the operator that ended the last artifact is.
  artifact_end: Option<Range<usize>>,
  /// The operators between two adjacent artifacts, left out so that the two are one.
  artifact_joins: Vec<Range<usize>>,
  /// The matrix and graphics state of the `q` block left open for the next solid fill.
  open_block: Option<(Affine, ExtGState)>,
  /// What the innermost `q` block has already set.
  written: Written,
}

/// The fill and text state in force, so a solid fill does not set it twice.
struct Written {
  fill: Option<Color>,
  font: Option<(ResourceName, f32)>,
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

/// Stores either a device-specific color space,
/// or the name of a different colorspace (e.g. ICCBased) stored in
/// the current resource dictionary
enum ContentColorSpace {
  Device,
  Named(ResourceName),
}

fn is_solid(fill: &Fill) -> bool {
  matches!(fill.paint.0, InnerPaint::Color(_))
}

/// `bytes` without the ascending, separate `ranges`.
fn without_ranges(bytes: Vec<u8>, ranges: &[Range<usize>]) -> Vec<u8> {
  if ranges.is_empty() {
    return bytes;
  }

  let mut kept = Vec::with_capacity(bytes.len());
  let mut from = 0;

  for range in ranges {
    kept.extend_from_slice(&bytes[from..range.start]);
    from = range.end;
  }

  kept.extend_from_slice(&bytes[from..]);
  kept
}

impl ContentBuilder {
  pub(crate) fn new(root_transform: Affine, bbox_important: bool, sc: &SerializeContext) -> Self {
    Self {
      rd_builder: ResourceDictionaryBuilder::new(),
      validation_errors: HashSet::new(),
      content: sc.new_content(),
      root_transform,
      uses_mask: false,
      bbox_important,
      graphics_states: GraphicsStates::new(),
      bbox: None,
      scratch: Vec::new(),
      active_marked_content: false,
      in_artifact: false,
      artifact_end: None,
      artifact_joins: Vec::new(),
      open_block: None,
      written: Written::default(),
    }
  }

  /// Ends the `q` block solid fills share, before anything that must not inherit its state.
  fn close_block(&mut self) {
    if self.open_block.take().is_some() {
      self.content.restore_state();
    }
  }

  fn content_save_state(&mut self) {
    self.content.save_state();
    self.written = Written::default();

    if self.content.state_nesting_depth() > 28 {
      self
        .validation_errors
        .insert(ValidationError::TooHighQNestingLevel);
    }
  }

  pub(crate) fn finish(mut self, sc: &mut SerializeContext) -> Stream {
    self.close_block();

    let buf = self.content.finish();
    sc.register_limits(buf.limits());

    Stream::new(
      without_ranges(buf.into_vec(), &self.artifact_joins),
      self.bbox.unwrap_or(UNIT_RECT),
      self.validation_errors.into_iter().collect(),
      self.rd_builder.finish(),
      self.uses_mask,
    )
  }

  #[track_caller]
  fn start_marked_content_prelude(&mut self) {
    debug_assert!(!self.active_marked_content, "marked content started twice");
    self.active_marked_content = true;
  }

  #[track_caller]
  pub(crate) fn start_artifact(&mut self) {
    self.start_marked_content_prelude();
    self.in_artifact = true;

    let start = self.content.len();

    self
      .content
      .begin_marked_content(ContentTag::Artifact.name());

    if let Some(end) = self.artifact_end.take().filter(|end| end.end == start) {
      self.artifact_joins.push(end.start..self.content.len());
    }
  }

  #[track_caller]
  pub(crate) fn start_marked_content_with_properties(&mut self, mcid: i32, tag: ContentTag) {
    self.start_marked_content_prelude();

    let mut mc = self
      .content
      .begin_marked_content_with_properties(tag.name());
    let mut properties = mc.properties();

    properties.pairs([(Name(b"MCID"), mcid)]);
    tag.write_properties(properties);
  }

  pub(crate) fn in_marked_content(&self) -> bool {
    self.active_marked_content
  }

  /// Opens a span that reads as `text` in place of its content, which may nest in marked content.
  pub(crate) fn start_actual_text(&mut self, text: &str) {
    self
      .content
      .begin_marked_content_with_properties(Name(b"Span"))
      .properties()
      .actual_text(TextStr(text));
  }

  pub(crate) fn end_actual_text(&mut self) {
    self.content.end_marked_content();
  }

  #[track_caller]
  pub(crate) fn end_marked_content(&mut self) {
    if !self.active_marked_content {
      debug_assert!(false, "marked content ended without a start");
      return;
    }

    let start = self.content.len();

    self.content.end_marked_content();
    self.active_marked_content = false;

    if std::mem::take(&mut self.in_artifact) {
      self.artifact_end = Some(start..self.content.len());
    }
  }

  pub(crate) fn concat_transform(&mut self, transform: &Affine) {
    self.graphics_states.transform(*transform);
  }

  fn cur_transform_with_root_transform(&self) -> Affine {
    self.root_transform * self.cur_transform()
  }

  pub(crate) fn cur_transform(&self) -> Affine {
    self.graphics_states.cur().transform()
  }

  pub(crate) fn save_graphics_state(&mut self) {
    self.graphics_states.save_state();
  }

  pub(crate) fn restore_graphics_state(&mut self) {
    self.graphics_states.restore_state();
  }

  pub(crate) fn set_blend_mode(&mut self, blend_mode: pdf_writer::types::BlendMode) {
    if blend_mode != pdf_writer::types::BlendMode::Normal {
      let state = ExtGState::new().blend_mode(blend_mode);
      self.graphics_states.combine(&state);
    }
  }

  fn expand_bbox(&mut self, new_bbox: Rect<f32>) {
    let new_bbox = self.graphics_states.transform_bbox(new_bbox);
    if let Some(bbox) = &mut self.bbox {
      expand(bbox, &new_bbox);
    } else {
      self.bbox = Some(new_bbox);
    }
  }

  pub(crate) fn draw_path(
    &mut self,
    path: &Path,
    mut fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) {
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

    // See issue 199.
    let is_line = matches!(path.verbs(), [PathVerb::Move, PathVerb::Line]);
    let dont_fill = bounds.width() == 0.0 || bounds.height() == 0.0 || is_line;

    if dont_fill {
      match stroke.is_some() {
        // Some PDF viewers have bugs where they slightly fill zero-sized lines, so
        // don't draw them in the first place.
        false => return,
        // Don't fill, but we still want to draw the stroke, so don't return.
        true => {
          fill = None;
        }
      }
    }

    let bbox_important = self.bbox_important;
    let calculate_bbox = |is_solid: bool| bbox_important || !is_solid;

    let stroke_bbox = |stroke: &Stroke| {
      if calculate_bbox(matches!(&stroke.paint.0, InnerPaint::Color(_))) {
        calculate_stroke_bbox(stroke, path).unwrap_or(bounds)
      } else {
        bounds
      }
    };

    let fill_prep = |sb: &mut ContentBuilder, fill: &Fill| {
      let has_pattern = matches!(fill.paint.0, InnerPaint::Pattern(_));
      let fill_opacity = fill.opacity;
      sb.expand_bbox(bounds);

      // PDF viewers don't show patterns with fill/stroke opacities consistently.
      // Because of this, the opacity is accounted for in the pattern itself.
      if !has_pattern {
        sb.set_fill_opacity(fill_opacity);
      }
    };

    let stroke_prep = |sb: &mut ContentBuilder, stroke: &Stroke, stroke_bbox: Rect<f32>| {
      let is_pattern = matches!(stroke.paint.0, InnerPaint::Pattern(_));
      let stroke_opacity = stroke.opacity;
      sb.expand_bbox(stroke_bbox);

      // See comment in `set_fill_properties`
      if !is_pattern {
        sb.set_stroke_opacity(stroke_opacity);
      }
    };

    let fill_op = |sb: &mut ContentBuilder,
                   sc: &mut SerializeContext,
                   chunk_container: &mut ChunkContainer,
                   fill: &Fill| {
      let fill_rule = fill.rule;
      sb.content_set_fill_properties(bounds, fill, sc, chunk_container);
      sb.content_draw_path(path.segments());

      match fill_rule {
        FillRule::NonZero => sb.content.fill_nonzero(),
        FillRule::EvenOdd => sb.content.fill_even_odd(),
      };
    };

    let stroke_op = |sb: &mut ContentBuilder,
                     sc: &mut SerializeContext,
                     chunk_container: &mut ChunkContainer,
                     stroke: &Stroke,
                     stroke_bbox: Rect<f32>| {
      sb.content_set_stroke_properties(stroke_bbox, stroke, sc, chunk_container);
      sb.content_draw_path(path.segments());
      sb.content.stroke();
    };

    let fill_stroke_op = |sb: &mut ContentBuilder,
                          sc: &mut SerializeContext,
                          chunk_container: &mut ChunkContainer,
                          fill: &Fill,
                          stroke: &Stroke,
                          stroke_bbox: Rect<f32>| {
      let fill_rule = fill.rule;
      sb.content_set_fill_properties(bounds, fill, sc, chunk_container);
      sb.content_set_stroke_properties(stroke_bbox, stroke, sc, chunk_container);
      sb.content_draw_path(path.segments());

      match fill_rule {
        FillRule::NonZero => sb.content.fill_nonzero_and_stroke(),
        FillRule::EvenOdd => sb.content.fill_even_odd_and_stroke(),
      };
    };

    match (fill, stroke) {
      (Some(fill), None) => {
        self.apply_isolated_op(
          is_solid(fill),
          |sb, _, _| {
            fill_prep(sb, fill);
          },
          |sb, sc, chunk_container| {
            fill_op(sb, sc, chunk_container, fill);
          },
          sc,
          chunk_container,
        );
      }
      (None, Some(stroke)) => {
        let stroke_bbox = stroke_bbox(stroke);

        self.apply_isolated_op(
          false,
          |sb, _, _| {
            stroke_prep(sb, stroke, stroke_bbox);
          },
          |sb, sc, chunk_container| {
            stroke_op(sb, sc, chunk_container, stroke, stroke_bbox);
          },
          sc,
          chunk_container,
        );
      }
      (Some(fill), Some(stroke)) => {
        let stroke_bbox = stroke_bbox(stroke);

        self.apply_isolated_op(
          false,
          |sb, _, _| {
            fill_prep(sb, fill);
            stroke_prep(sb, stroke, stroke_bbox);
          },
          |sb, sc, chunk_container| {
            fill_stroke_op(sb, sc, chunk_container, fill, stroke, stroke_bbox);
          },
          sc,
          chunk_container,
        );
      }
      (None, None) => {}
    }
  }

  pub(crate) fn push_clip_path(&mut self, path: &Path, clip_rule: &FillRule) {
    self.close_block();
    self.content_save_state();
    match path
      .clone()
      .transform(self.cur_transform_with_root_transform())
    {
      Some(path) => self.content_draw_path(path.segments()),
      // A transform that overflows the path leaves nothing inside the clip.
      None => {
        self.content.rect(0.0, 0.0, 0.0, 0.0);
      }
    }

    match clip_rule {
      FillRule::NonZero => self.content.clip_nonzero(),
      FillRule::EvenOdd => self.content.clip_even_odd(),
    };

    self.content.end_path();
  }

  pub(crate) fn pop_clip_path(&mut self) {
    self.close_block();
    self.content.restore_state();
  }

  /// Writes `glyphs` in the invisible text rendering mode, carrying `text`.
  #[allow(clippy::too_many_arguments)]
  pub(crate) fn draw_invisible_glyphs(
    &mut self,
    start: Point<f32>,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    context_color: rgb::Color,
    glyphs: &[impl Glyph],
    font: Font,
    text: &str,
    font_size: f32,
  ) {
    self.graphics_states.save_state();
    self.fill_stroke_glyph_run(
      start.x,
      start.y,
      sc,
      chunk_container,
      TextRenderingMode::Invisible,
      false,
      |_, _, _| {},
      glyphs,
      font,
      context_color,
      text,
      font_size,
    );
    self.graphics_states.restore_state();
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) fn draw_glyphs(
    &mut self,
    start: Point<f32>,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    context_color: rgb::Color,
    glyphs: &[impl Glyph],
    font: Font,
    text: &str,
    font_size: f32,
  ) {
    if fill.is_none() && stroke.is_none() {
      return;
    }

    let (x, y) = (start.x, start.y);
    self.graphics_states.save_state();

    // Calculating the glyphs bbox is very expensive but not always necessary, so omit
    // if not needed.
    let bbox_important = self.bbox_important;
    let calculate_bbox = |is_solid: bool| bbox_important || !is_solid;

    let fill_action = |sb: &mut ContentBuilder,
                       sc: &mut SerializeContext,
                       chunk_container: &mut ChunkContainer,
                       fill: &Fill| {
      let bbox = if calculate_bbox(matches!(&fill.paint.0, InnerPaint::Color(_))) {
        let bbox = get_glyphs_bbox(glyphs, x, y, font_size, font.clone());
        sb.expand_bbox(bbox);
        bbox
      } else {
        UNIT_RECT
      };

      sb.content_set_fill_properties(bbox, fill, sc, chunk_container)
    };

    let stroke_action = |sb: &mut ContentBuilder,
                         sc: &mut SerializeContext,
                         chunk_container: &mut ChunkContainer,
                         stroke: &Stroke| {
      let bbox = if calculate_bbox(matches!(&stroke.paint.0, InnerPaint::Color(_))) {
        // TODO: Bbox should also account for stroke.
        let bbox = get_glyphs_bbox(glyphs, x, y, font_size, font.clone());
        sb.expand_bbox(bbox);
        bbox
      } else {
        UNIT_RECT
      };

      sb.content_set_stroke_properties(bbox, stroke, sc, chunk_container);
    };

    let set_fill_opacity = |sb: &mut ContentBuilder, fill: &Fill| {
      // PDF viewers don't show patterns with fill/stroke opacities consistently.
      // Because of this, the opacity is accounted for in the pattern itself.
      if !matches!(&fill.paint.0, &InnerPaint::Pattern(_)) {
        sb.set_fill_opacity(fill.opacity);
      }
    };

    let set_stroke_opacity = |sb: &mut ContentBuilder, stroke: &Stroke| {
      // PDF viewers don't show patterns with fill/stroke opacities consistently.
      // Because of this, the opacity is accounted for in the pattern itself.
      if !matches!(&stroke.paint.0, &InnerPaint::Pattern(_)) {
        // PDF viewers don't show patterns with fill/stroke opacities consistently.
        // Because of this, the opacity is accounted for in the pattern itself.
        sb.set_stroke_opacity(stroke.opacity);

        // See the comment in `stroke-action` for why we also set the fill opacity.
        sb.set_fill_opacity(stroke.opacity);
      }
    };

    match (fill, stroke) {
      (Some(f), Some(s)) => {
        set_fill_opacity(self, f);
        set_stroke_opacity(self, s);

        self.fill_stroke_glyph_run(
          x,
          y,
          sc,
          chunk_container,
          TextRenderingMode::FillStroke,
          false,
          |sb, sc, chunk_container| {
            fill_action(sb, sc, chunk_container, f);
            stroke_action(sb, sc, chunk_container, s);
          },
          glyphs,
          font.clone(),
          context_color,
          text,
          font_size,
        );
      }
      (Some(f), None) => {
        set_fill_opacity(self, f);

        self.fill_stroke_glyph_run(
          x,
          y,
          sc,
          chunk_container,
          TextRenderingMode::Fill,
          is_solid(f),
          |sb, sc, chunk_container| {
            fill_action(sb, sc, chunk_container, f);
          },
          glyphs,
          font.clone(),
          context_color,
          text,
          font_size,
        );
      }
      (None, Some(s)) => {
        set_stroke_opacity(self, s);

        self.fill_stroke_glyph_run(
          x,
          y,
          sc,
          chunk_container,
          TextRenderingMode::Stroke,
          false,
          |sb, sc, chunk_container| {
            stroke_action(sb, sc, chunk_container, s);
          },
          glyphs,
          font.clone(),
          context_color,
          text,
          font_size,
        );
      }
      (None, None) => {}
    }

    self.graphics_states.restore_state();
  }

  /// Encode a successive sequence of glyphs that share the same properties and
  /// can be encoded with one text showing operator.
  #[allow(clippy::too_many_arguments)]
  #[inline(always)]
  fn encode_consecutive_glyph_run(
    &mut self,
    sc: &mut SerializeContext,
    cur_x: &mut f32,
    cur_y: f32,
    font_resource: crate::writer::resource::Font,
    pdf_font: &dyn PdfFont,
    size: f32,
    context_color: rgb::Color,
    glyphs: &[impl Glyph],
    aliases: &[Option<Cid>],
    text: &str,
  ) {
    let font_name = self.rd_builder.register_resource(font_resource);
    if self.written.font != Some((font_name, size)) {
      self.content.set_font(font_name.to_pdf_name(), size);
      self.written.font = Some((font_name, size));
    }
    self
      .content
      .set_text_matrix([1.0, 0.0, 0.0, -1.0, *cur_x, cur_y]);

    let is_last_resort = pdf_font.font().postscript_name() == Some("LastResort");
    for glyph in glyphs {
      if glyph.glyph_id() == GlyphId::new(0) || is_last_resort {
        sc.register_validation_error(ValidationError::ContainsNotDefGlyph(
          pdf_font.font().clone(),
          glyph.location(),
          text[glyph.text_range()].to_string(),
        ));
      }
    }

    // If it's just a single glyph and without an x_offset, there is no need for individual
    // positioning, so we can use `Tj` instead of `TJ`. The reason we're doing this is because
    // Acrobat's copy-paste is a bit buggy if `/ActualText` is used at the end of a line, but
    // only if `TJ` is used. With `Tj`, it's fine.
    if let [glyph] = glyphs {
      if glyph.x_offset(1.0).abs() <= 0.001 {
        let alias = aliases.first().copied().flatten();

        self.encode_single_glyph(cur_x, pdf_font, size, context_color, glyph, alias);
        return;
      }
    }

    self.encode_glyphs_with_individual_positioning(
      cur_x,
      pdf_font,
      size,
      context_color,
      glyphs,
      aliases,
    );
  }

  fn encode_single_glyph(
    &mut self,
    cur_x: &mut f32,
    pdf_font: &dyn PdfFont,
    size: f32,
    context_color: rgb::Color,
    glyph: &impl Glyph,
    alias: Option<Cid>,
  ) {
    let Some(pdf_glyph) = shown_glyph(pdf_font, glyph.glyph_id(), alias, context_color) else {
      return;
    };

    self.scratch.clear();
    let encoded = &mut self.scratch;
    pdf_glyph.encode_into(encoded);
    self.content.show(Str(encoded));
    *cur_x += glyph.x_advance(size);
  }

  fn encode_glyphs_with_individual_positioning(
    &mut self,
    cur_x: &mut f32,
    pdf_font: &dyn PdfFont,
    size: f32,
    context_color: rgb::Color,
    glyphs: &[impl Glyph],
    aliases: &[Option<Cid>],
  ) {
    self.scratch.clear();
    let encoded = &mut self.scratch;

    let mut adjustment = 0.0;
    let mut positioned = self.content.show_positioned();
    let mut items = positioned.items();
    let font = pdf_font.font();
    let pdf_upem = pdf_font.units_per_em();
    let font_upem = font.units_per_em();

    for (index, glyph) in glyphs.iter().enumerate() {
      let glyph_id = glyph.glyph_id();
      let alias = aliases.get(index).copied().flatten();

      let Some(pdf_glyph) = shown_glyph(pdf_font, glyph_id, alias, context_color) else {
        continue;
      };

      let x_advance = glyph.x_advance(1.0) * pdf_upem;
      let font_advance = font
        .advance_width(glyph_id)
        .map(|n| (n / font_upem) * pdf_upem);
      let x_offset = glyph.x_offset(1.0) * pdf_upem;

      adjustment += x_offset;

      // Make sure we don't write miniscule adjustments
      if adjustment.abs() > 0.001 {
        if !encoded.is_empty() {
          items.show(Str(encoded));
          encoded.clear();
        }

        // Adjustment is always in 1000 units, even for Type3 fonts.
        items.adjust(-(adjustment / pdf_upem * PDF_UNITS_PER_EM));
        adjustment = 0.0;
      }

      pdf_glyph.encode_into(encoded);

      if let Some(font_advance) = font_advance {
        adjustment += x_advance - font_advance;
      }

      adjustment -= x_offset;
      // cur_x/cur_y and glyph metrics are in user space units.
      *cur_x += glyph.x_advance(size);
    }

    if !encoded.is_empty() {
      items.show(Str(encoded));
    }

    items.finish();
    positioned.finish();
  }

  #[allow(clippy::too_many_arguments)]
  fn fill_stroke_glyph_run(
    &mut self,
    x: f32,
    ys: f32,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    fill_render_mode: TextRenderingMode,
    shared: bool,
    action: impl FnOnce(&mut ContentBuilder, &mut SerializeContext, &mut ChunkContainer),
    glyphs: &[impl Glyph],
    font: Font,
    context_color: rgb::Color,
    text: &str,
    font_size: f32,
  ) {
    if glyphs.is_empty() {
      return;
    }

    self.apply_isolated_op(
      shared,
      |_, _, _| {},
      |sb, sc, chunk_container| {
        let mut cur_x = x;
        let mut cur_y = ys;

        // https://skia.googlesource.com/skia/+/main/src/pdf/SkClusterator.cpp
        let reversed = matches!(glyphs, [first, .., last]
          if first.text_range().start != 0 && last.text_range().start == 0)
          && glyphs
            .iter()
            .map(|glyph| glyph.text_range().start)
            .is_sorted_by(|a, b| a >= b);

        action(sb, sc, chunk_container);
        sb.content.begin_text();
        if reversed {
          sb.content.begin_marked_content(Name(b"ReversedChars"));
        }

        let font_container = sc.register_font_container(font.clone());
        let do_text_span = reversed
          || use_text_spanner(
            glyphs,
            text,
            context_color,
            &mut font_container.borrow_mut(),
          );

        if do_text_span {
          // Separate into distinct glyph runs that either are encoded using actual text, or are
          // not.
          // Every glyph gets a codepoint, not just the first of a cluster. A
          // viewer without `/ActualText` support otherwise reads the subset
          // glyph index for the rest of the cluster.
          let spanned = GlyphSpanner::new(
            glyphs,
            text,
            reversed,
            true,
            context_color,
            font_container.clone(),
          );

          for fragment in spanned {
            sb.fill_stroke_glyph_span(
              &mut cur_x,
              &mut cur_y,
              fragment,
              sc,
              fill_render_mode,
              font_container.clone(),
              context_color,
              text,
              font_size,
            )
          }
        } else {
          let glyph_span = GlyphSpan::Unspanned(glyphs);

          sb.fill_stroke_glyph_span(
            &mut cur_x,
            &mut cur_y,
            glyph_span,
            sc,
            fill_render_mode,
            font_container.clone(),
            context_color,
            text,
            font_size,
          )
        }

        if reversed {
          sb.content.end_marked_content();
        }
        sb.content.end_text();
      },
      sc,
      chunk_container,
    )
  }

  #[allow(clippy::too_many_arguments)]
  fn fill_stroke_glyph_span(
    &mut self,
    cur_x: &mut f32,
    cur_y: &mut f32,
    fragment: GlyphSpan<'_, impl Glyph>,
    sc: &mut SerializeContext,
    fill_render_mode: TextRenderingMode,
    font_container: Rc<RefCell<FontContainer>>,
    context_color: rgb::Color,
    text: &str,
    font_size: f32,
  ) {
    if let Some(text) = fragment.actual_text() {
      let mut actual_text = self
        .content
        .begin_marked_content_with_properties(Name(b"Span"));
      actual_text.properties().actual_text(TextStr(text));
    }

    let closing = fragment.actual_text().and_then(|_| {
      closing_spacing(
        fragment.glyphs(),
        font_container.borrow().cid_font().font(),
        *cur_x,
        font_size,
      )
    });

    // Segment into glyph runs that can be encoded in one go using a PDF
    // text showing operator (i.e. no y shift, same Type3 font, etc.)
    let mut segmented = GlyphGrouper::new(
      font_container.clone(),
      context_color,
      fragment.glyphs(),
      fragment.aliases(),
    )
    .peekable();

    while let Some(glyph_group) = segmented.next() {
      let closing = closing.filter(|_| segmented.peek().is_none());

      self.fill_stroke_glyph_group(
        cur_x,
        cur_y,
        glyph_group,
        sc,
        fill_render_mode,
        font_container.clone(),
        context_color,
        text,
        font_size,
        closing,
      )
    }

    if fragment.actual_text().is_some() {
      self.content.end_marked_content();
    }
  }

  #[allow(clippy::too_many_arguments)]
  fn fill_stroke_glyph_group(
    &mut self,
    cur_x: &mut f32,
    cur_y: &mut f32,
    glyph_group: GlyphGroup<'_, impl Glyph>,
    sc: &mut SerializeContext,
    fill_render_mode: TextRenderingMode,
    font_container: Rc<RefCell<FontContainer>>,
    context_color: rgb::Color,
    text: &str,
    font_size: f32,
    closing: Option<f32>,
  ) {
    let font_resource = font_container
      .borrow_mut()
      .slot_resource(glyph_group.font_slot, sc);
    let borrowed = font_container.borrow();
    let Some(pdf_font) = borrowed.get_slot(glyph_group.font_slot) else {
      return;
    };

    let text_mode = if fill_render_mode == TextRenderingMode::Invisible {
      TextRenderingMode::Invisible
    } else if fill_render_mode == TextRenderingMode::Fill || pdf_font.force_fill() {
      TextRenderingMode::Fill
    } else if fill_render_mode == TextRenderingMode::FillStroke {
      TextRenderingMode::FillStroke
    } else {
      TextRenderingMode::Stroke
    };

    if text_mode != self.written.text_mode {
      self.content.set_text_rendering_mode(text_mode);
      self.written.text_mode = text_mode;
    }

    let y = *cur_y - glyph_group.y_offset * font_size;
    let (body, last) = match (closing, glyph_group.glyphs.split_last()) {
      (Some(spacing), Some((last, body))) => (body, Some((last, spacing))),
      _ => (glyph_group.glyphs, None),
    };

    let (body_aliases, last_aliases) = glyph_group
      .aliases
      .split_at(body.len().min(glyph_group.aliases.len()));

    if !body.is_empty() {
      self.encode_consecutive_glyph_run(
        sc,
        cur_x,
        y,
        font_resource,
        pdf_font,
        font_size,
        context_color,
        body,
        body_aliases,
        text,
      );
    }

    if let Some((last, spacing)) = last {
      self.content.set_char_spacing(spacing);
      self.encode_consecutive_glyph_run(
        sc,
        cur_x,
        y,
        font_resource,
        pdf_font,
        font_size,
        context_color,
        slice::from_ref(last),
        last_aliases,
        text,
      );
      self.content.set_char_spacing(0.0);
    }

    *cur_y -= glyph_group.y_advance * font_size;
  }

  pub(crate) fn draw_xobject(
    &mut self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    x_object: XObject,
    state: &ExtGState,
  ) {
    let bbox = x_object.bbox();
    self.apply_isolated_op(
      false,
      |sb, _, _| {
        sb.graphics_states.combine(state);
        sb.expand_bbox(bbox);
      },
      move |sb, sc, chunk_container| {
        let x_object_name = sb
          .rd_builder
          .register_resource(sc.register_resourceable(chunk_container, x_object));
        sb.content.x_object(x_object_name.to_pdf_name());
      },
      sc,
      chunk_container,
    );
  }

  pub(crate) fn draw_masked(
    &mut self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    mask: Mask,
    stream: Stream,
  ) {
    let state = ExtGState::new().mask(mask, sc, chunk_container);
    self.uses_mask = true;
    let x_object = XObject::new(stream, false, true, None);
    self.draw_xobject(sc, chunk_container, x_object, &state);
  }

  pub(crate) fn draw_opacified(
    &mut self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    opacity: NormalizedF32,
    stream: Stream,
  ) {
    let state = ExtGState::new()
      .stroking_alpha(opacity)
      .non_stroking_alpha(opacity);
    let x_object = XObject::new(stream, true, false, None);
    self.draw_xobject(sc, chunk_container, x_object, &state);
  }

  pub(crate) fn draw_isolated(
    &mut self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    stream: Stream,
  ) {
    let state = ExtGState::new();
    let x_object = XObject::new(stream, true, false, None);
    self.draw_xobject(sc, chunk_container, x_object, &state);
  }

  #[cfg(feature = "images")]
  pub(crate) fn draw_image(
    &mut self,
    image: Image,
    size: Size<f32>,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) {
    let orientation = image.orientation();
    self.apply_isolated_op(
      false,
      |sb, _, _| {
        // Scale the upright picture from 1x1 to the actual dimensions. The image's unit square
        // has its first row at the top, y = 1.
        let transform = Affine {
          a: size.width,
          d: size.height,
          ..Affine::IDENTITY
        } * orientation.unit_transform()
          * Affine {
            d: -1.0,
            y: 1.0,
            ..Affine::IDENTITY
          };
        sb.concat_transform(&transform);
        sb.expand_bbox(UNIT_RECT);
      },
      move |sb, sc, chunk_container| {
        let image_name = sb.rd_builder.register_resource(resource::XObject::new(
          sc.register_image(chunk_container, image),
        ));

        sb.content.x_object(image_name.to_pdf_name());
      },
      sc,
      chunk_container,
    );
  }

  pub(crate) fn draw_shading(
    &mut self,
    shading: &ShadingFunction,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) {
    self.apply_isolated_op(
      false,
      |_, _, _| {},
      move |sb, sc, chunk_container| {
        let sh = sb
          .rd_builder
          .register_resource(sc.register_resourceable(chunk_container, shading.clone()));
        sb.content.shading(sh.to_pdf_name());
      },
      sc,
      chunk_container,
    )
  }

  fn set_fill_opacity(&mut self, alpha: NormalizedF32) {
    if alpha.get() != 1.0 {
      let state = ExtGState::new().non_stroking_alpha(alpha);
      self.graphics_states.combine(&state);
    }
  }

  fn set_stroke_opacity(&mut self, alpha: NormalizedF32) {
    if alpha.get() != 1.0 {
      let state = ExtGState::new().stroking_alpha(alpha);
      self.graphics_states.combine(&state);
    }
  }

  /// Draws `op` inside `q`/`Q`. A `shared` op sets no state beyond its fill and font, so its block
  /// stays open and the next one under the same matrix and graphics state writes into it.
  fn apply_isolated_op(
    &mut self,
    shared: bool,
    prep: impl FnOnce(&mut Self, &mut SerializeContext, &mut ChunkContainer),
    op: impl FnOnce(&mut Self, &mut SerializeContext, &mut ChunkContainer),
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) {
    self.save_graphics_state();

    prep(self, sc, chunk_container);

    let transform = self.cur_transform_with_root_transform();
    let state = *self.graphics_states.cur().ext_g_state();

    if !shared || self.open_block != Some((transform, state)) {
      self.close_block();
      self.content_save_state();

      if transform != Affine::IDENTITY {
        self.content.transform(transform.to_cols_array());
      }

      if !state.empty() {
        let ext = self.rd_builder.register_resource::<resource::ExtGState>(
          sc.register_resourceable(chunk_container, state),
        );
        self.content.set_parameters(ext.to_pdf_name());
      }

      if shared {
        self.open_block = Some((transform, state));
      }
    }

    op(self, sc, chunk_container);

    if !shared {
      self.content.restore_state();
    }

    self.restore_graphics_state();
  }

  #[allow(clippy::too_many_arguments)]
  fn content_set_fill_stroke_properties(
    &mut self,
    bounds: Rect<f32>,
    paint: &Paint,
    opacity: NormalizedF32,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    mut set_pattern_fn: impl FnMut(&mut Content, ResourceName),
    mut set_solid_fn: impl FnMut(&mut Content, ContentColorSpace, &Color),
  ) {
    let pattern_transform =
      |transform: Affine| -> Affine { self.cur_transform_with_root_transform() * transform };

    let mut write_gradient = |gradient_props: GradientProperties,
                              sc: &mut SerializeContext,
                              chunk_container: &mut ChunkContainer,
                              transform: Affine,
                              content_builder: &mut ContentBuilder| {
      if let Some((color, opacity)) = gradient_props.single_stop_color() {
        // Write gradients with one stop as a solid color fill.
        content_builder.set_fill_opacity(opacity);
        let cs = color.color_space(sc);
        let color_space_resource = Self::cs_to_content_cs(content_builder, sc, chunk_container, cs);
        set_solid_fn(&mut content_builder.content, color_space_resource, color);
      } else {
        let shading_mask = Mask::new_from_shading(
          gradient_props.clone(),
          transform,
          bounds,
          sc,
          chunk_container,
        );

        let shading_pattern = ShadingPattern::new(
          gradient_props,
          content_builder.cur_transform_with_root_transform() * transform,
        );
        let color_space = content_builder
          .rd_builder
          .register_resource::<resource::Pattern>(
            sc.register_resourceable(chunk_container, shading_pattern),
          );

        if let Some(shading_mask) = shading_mask {
          let state = ExtGState::new().mask(shading_mask, sc, chunk_container);
          content_builder.uses_mask = true;

          let ext = content_builder
            .rd_builder
            .register_resource::<resource::ExtGState>(
              sc.register_resourceable(chunk_container, state),
            );
          content_builder.content.set_parameters(ext.to_pdf_name());
        }

        set_pattern_fn(&mut content_builder.content, color_space);
      }
    };

    match &paint.0 {
      InnerPaint::Color(c) => {
        let cs = c.color_space(sc);
        let color_space_resource = Self::cs_to_content_cs(self, sc, chunk_container, cs);
        set_solid_fn(&mut self.content, color_space_resource, c);
      }
      InnerPaint::LinearGradient(lg) => {
        let (gradient_props, transform) = lg.clone().gradient_properties(bounds);
        write_gradient(gradient_props, sc, chunk_container, transform, self);
      }
      InnerPaint::RadialGradient(rg) => {
        let (gradient_props, transform) = rg.clone().gradient_properties(bounds);
        write_gradient(gradient_props, sc, chunk_container, transform, self);
      }
      InnerPaint::SweepGradient(sg) => {
        let (gradient_props, transform) = sg.clone().gradient_properties(bounds);
        write_gradient(gradient_props, sc, chunk_container, transform, self);
      }
      InnerPaint::Pattern(pat) => {
        let mut pat = Arc::unwrap_or_clone(pat.clone());
        pat.transform = pattern_transform(pat.transform);

        let tiling_pattern = TilingPattern::new(
          pat.stream,
          pat.transform,
          opacity,
          pat.width,
          pat.height,
          sc,
          chunk_container,
        );

        let color_space = self.rd_builder.register_resource::<resource::Pattern>(
          sc.register_resourceable(chunk_container, tiling_pattern),
        );
        set_pattern_fn(&mut self.content, color_space);
      }
    }
  }

  fn cs_to_content_cs(
    content_builder: &mut ContentBuilder,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    cs: ColorSpace,
  ) -> ContentColorSpace {
    match sc.register_colorspace(chunk_container, cs) {
      MaybeDeviceColorSpace::ColorSpace(s) => {
        ContentColorSpace::Named(content_builder.rd_builder.register_resource(s))
      }
      MaybeDeviceColorSpace::DeviceGray => ContentColorSpace::Device,
      MaybeDeviceColorSpace::DeviceRgb => ContentColorSpace::Device,
      MaybeDeviceColorSpace::DeviceCMYK => ContentColorSpace::Device,
    }
  }

  fn content_set_fill_properties(
    &mut self,
    bounds: Rect<f32>,
    fill: &Fill,
    serializer_context: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) {
    fn set_pattern_fn(content: &mut Content, color_space: ResourceName) {
      content.set_fill_color_space(pdf_writer::types::ColorSpaceOperand::Pattern);
      content.set_fill_pattern(None, color_space.to_pdf_name());
    }

    fn set_solid_fn(content: &mut Content, color_space: ContentColorSpace, color: &Color) {
      match color_space {
        ContentColorSpace::Device => match color {
          Color::Rgb(r) => {
            let comps = r.to_pdf_color();
            content.set_fill_rgb(comps[0], comps[1], comps[2]);
          }
          Color::Luma(l) => {
            content.set_fill_gray(l.to_pdf_color());
          }
        },
        ContentColorSpace::Named(n) => {
          content.set_fill_color_space(n.to_pdf_name());
          content.set_fill_color(color.to_pdf_color());
        }
      }
    }

    let solid = match &fill.paint.0 {
      InnerPaint::Color(color) => Some(*color),
      _ => None,
    };

    if solid.is_some() && solid == self.written.fill {
      return;
    }

    self.written.fill = solid;
    self.content_set_fill_stroke_properties(
      bounds,
      &fill.paint,
      fill.opacity,
      serializer_context,
      chunk_container,
      set_pattern_fn,
      set_solid_fn,
    );
  }

  fn content_set_stroke_properties(
    &mut self,
    bounds: Rect<f32>,
    stroke: &Stroke,
    serializer_context: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
  ) {
    fn set_pattern_fn(content: &mut Content, color_space: ResourceName) {
      content.set_stroke_color_space(pdf_writer::types::ColorSpaceOperand::Pattern);
      content.set_stroke_pattern(None, color_space.to_pdf_name());
    }

    fn set_solid_fn(content: &mut Content, color_space: ContentColorSpace, color: &Color) {
      match color_space {
        ContentColorSpace::Device => match color {
          Color::Rgb(r) => {
            let comps = r.to_pdf_color();
            content.set_stroke_rgb(comps[0], comps[1], comps[2]);
          }
          Color::Luma(l) => {
            content.set_stroke_gray(l.to_pdf_color());
          }
        },
        ContentColorSpace::Named(n) => {
          content.set_stroke_color_space(n.to_pdf_name());
          content.set_stroke_color(color.to_pdf_color());
        }
      }
    }

    self.content_set_fill_stroke_properties(
      bounds,
      &stroke.paint,
      stroke.opacity,
      serializer_context,
      chunk_container,
      set_pattern_fn,
      set_solid_fn,
    );

    // Only write if they don't correspond to the default values as defined in the
    // PDF specification.
    if stroke.outline.width != 1.0 {
      self.content.set_line_width(stroke.outline.width);
    }

    if stroke.outline.miter_limit != PDF_MITER_LIMIT {
      self.content.set_miter_limit(stroke.outline.miter_limit);
    }

    if stroke.outline.line_cap != LineCap::Butt {
      self
        .content
        .set_line_cap(line_cap_style(stroke.outline.line_cap));
    }

    if stroke.outline.line_join != LineJoin::Miter {
      self
        .content
        .set_line_join(line_join_style(stroke.outline.line_join));
    }

    if let Some(dash) = &stroke.outline.dash {
      self
        .content
        .set_dash_pattern(dash.intervals().iter().copied(), dash.phase());
    }
  }

  fn content_draw_path(&mut self, path_data: impl Iterator<Item = PathCommand>) {
    // Taken from resvg
    fn calc(n1: f32, n2: f32) -> f32 {
      (n1 + n2 * 2.0) / 3.0
    }

    let mut p_prev = None;

    for operation in simplify_path(path_data) {
      let operation = match operation {
        PathOp::Rect { x, y, w, h } => {
          self.content.rect(x, y, w, h);
          continue;
        }
        PathOp::Segment(segment) => segment,
      };

      match operation {
        PathCommand::MoveTo(p) => {
          self.content.move_to(p.x, p.y);
          p_prev = Some(p);
        }
        PathCommand::LineTo(p) => {
          self.content.line_to(p.x, p.y);
          p_prev = Some(p);
        }
        PathCommand::QuadTo(p1, p2) => {
          // Since PDF doesn't support quad curves, we need to convert them into
          // cubic.
          let Some(prev) = p_prev else {
            continue;
          };
          self.content.cubic_to(
            calc(prev.x, p1.x),
            calc(prev.y, p1.y),
            calc(p2.x, p1.x),
            calc(p2.y, p1.y),
            p2.x,
            p2.y,
          );
          p_prev = Some(p2);
        }
        PathCommand::CubicTo(p1, p2, p3) => {
          self.content.cubic_to(p1.x, p1.y, p2.x, p2.y, p3.x, p3.y);
          p_prev = Some(p3);
        }
        PathCommand::Close => {
          self.content.close_path();
        }
      };
    }
  }
}

/// One drawing operation of a simplified path.
enum PathOp {
  Segment(PathCommand),
  /// An axis-aligned rectangle, which `re` writes in four numbers instead of
  /// four operators.
  Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
  },
}

/// Rewrites a path into the shortest operators that paint the same region.
///
/// Box decorations arrive from the shared geometry builder with every corner
/// point repeated, from the zero-radius arcs, and with the closing edge written
/// out before the close. Neither paints anything. What is left of a rectangle is
/// then four points, which `re` states in one operator.
fn simplify_path(path_data: impl Iterator<Item = PathCommand>) -> SmallVec<[PathOp; 8]> {
  let mut out = SmallVec::new();
  let mut subpath: SmallVec<[PathCommand; 8]> = SmallVec::new();

  let flush =
    |subpath: &mut SmallVec<[PathCommand; 8]>, out: &mut SmallVec<[PathOp; 8]>, closed: bool| {
      // `re` appends a closed subpath, so it stands in for the close as well.
      if closed && let Some(rect) = as_rect(subpath) {
        subpath.clear();
        out.push(rect);
        return;
      }

      out.extend(subpath.drain(..).map(PathOp::Segment));

      if closed {
        out.push(PathOp::Segment(PathCommand::Close));
      }
    };

  for segment in path_data {
    match segment {
      PathCommand::MoveTo(_) => {
        flush(&mut subpath, &mut out, false);
        subpath.push(segment);
      }
      // A segment that goes nowhere. One right after the move stays until another segment
      // draws, since a round-capped stroke paints `m` then `l` to the same point as a dot but
      // paints nothing for a bare `m`.
      PathCommand::LineTo(p)
        if subpath.len() > 1 && subpath.last().and_then(end_point) == Some(p) => {}
      PathCommand::Close => {
        // `h` draws the closing edge itself.
        if let (Some(PathCommand::MoveTo(start)), Some(PathCommand::LineTo(last))) =
          (subpath.first().copied(), subpath.last().copied())
          && start == last
        {
          subpath.pop();
        }

        flush(&mut subpath, &mut out, true);
      }
      _ => {
        if let [PathCommand::MoveTo(start), PathCommand::LineTo(end)] = subpath[..]
          && start == end
        {
          subpath.pop();
        }

        subpath.push(segment);
      }
    }
  }

  flush(&mut subpath, &mut out, false);
  out
}

fn end_point(segment: &PathCommand) -> Option<Point<f32>> {
  match *segment {
    PathCommand::MoveTo(p) | PathCommand::LineTo(p) => Some(p),
    PathCommand::QuadTo(_, p) | PathCommand::CubicTo(_, _, p) => Some(p),
    PathCommand::Close => None,
  }
}

/// Matches a subpath that `re` traces point for point: a horizontal edge, then a
/// vertical one, then a horizontal one back. Any other winding or start point
/// stays as it is, so the fill rule and the dash phase cannot shift.
fn as_rect(subpath: &[PathCommand]) -> Option<PathOp> {
  let [
    PathCommand::MoveTo(p0),
    PathCommand::LineTo(p1),
    PathCommand::LineTo(p2),
    PathCommand::LineTo(p3),
  ] = subpath
  else {
    return None;
  };

  (p0.y == p1.y && p1.x == p2.x && p2.y == p3.y && p3.x == p0.x).then_some(PathOp::Rect {
    x: p0.x,
    y: p0.y,
    w: p1.x - p0.x,
    h: p2.y - p1.y,
  })
}

/// The character spacing that carries the last glyph's advance to the end of the furthest glyph.
///
/// Poppler ends an `/ActualText` span at its last glyph's advance, so a cluster closing on a
/// positioned mark measures short and the gap after it reads as a word break:
/// <https://gitlab.freedesktop.org/poppler/poppler/-/blob/master/poppler/TextOutputDev.cc>
fn closing_spacing(glyphs: &[impl Glyph], font: &Font, x: f32, size: f32) -> Option<f32> {
  let mut pen = x;
  let mut furthest = f32::MIN;
  let mut last = x;

  for glyph in glyphs {
    let advance = font.advance_width(glyph.glyph_id()).unwrap_or_default() / font.units_per_em();

    last = pen + glyph.x_offset(size) + advance * size;
    furthest = furthest.max(last);
    pen += glyph.x_advance(size);
  }

  let spacing = furthest - last;

  (spacing > 0.001).then_some(spacing)
}

// The font's bounding box at every glyph's origin: it can overestimate, but it covers every glyph
// whatever the advances, which takumi's glyphs leave at zero and carry in their offsets instead.
fn get_glyphs_bbox(glyphs: &[impl Glyph], x: f32, y: f32, size: f32, font: Font) -> Rect<f32> {
  let (fl, ft, fr, fb) = font
    .bbox()
    .transformed(Affine::scale(
      size / font.units_per_em(),
      -size / font.units_per_em(),
    ))
    .map(|b| (b.left, b.top, b.right, b.bottom))
    .unwrap_or((0.0, 0.0, 1.0, 1.0));
  let (mut bl, mut bt, mut br, mut bb) = (x + fl, y + ft, x + fr, y + fb);
  let mut x = x;
  let mut y = y;

  for glyph in glyphs {
    let gx = x + glyph.x_offset(size);
    let gy = y - glyph.y_offset(size);

    bl = bl.min(gx + fl);
    br = br.max(gx + fr);
    bt = bt.min(gy + ft);
    bb = bb.max(gy + fb);
    x += glyph.x_advance(size);
    y -= glyph.y_advance(size);
  }

  Rect::from_ltrb(bl, bt, br, bb).unwrap_or(UNIT_RECT)
}

/// The glyph to show: its alias, or else the one `pdf_font` holds it under.
fn shown_glyph(
  pdf_font: &dyn PdfFont,
  glyph_id: GlyphId,
  alias: Option<Cid>,
  context_color: rgb::Color,
) -> Option<PDFGlyph> {
  alias
    .map(PDFGlyph::Cid)
    .or_else(|| pdf_font.get_gid(ColoredGlyph::new(glyph_id, context_color)))
}

#[cfg(test)]
mod tests {
  use super::{PathOp, simplify_path};

  use takumi_core::geometry::{PathCommand, Point};

  fn line(x: f32, y: f32) -> PathCommand {
    PathCommand::LineTo(Point::new(x, y))
  }

  fn start(x: f32, y: f32) -> PathCommand {
    PathCommand::MoveTo(Point::new(x, y))
  }

  fn describe(segments: Vec<PathCommand>) -> Vec<String> {
    simplify_path(segments.into_iter())
      .into_iter()
      .map(|op| match op {
        PathOp::Rect { x, y, w, h } => format!("re {x} {y} {w} {h}"),
        PathOp::Segment(PathCommand::MoveTo(p)) => format!("m {} {}", p.x, p.y),
        PathOp::Segment(PathCommand::LineTo(p)) => format!("l {} {}", p.x, p.y),
        PathOp::Segment(PathCommand::Close) => "h".to_string(),
        PathOp::Segment(_) => "curve".to_string(),
      })
      .collect()
  }

  #[test]
  fn a_rectangle_with_repeated_corners_collapses_to_one_operator() {
    let path = vec![
      start(36.0, 55.0),
      line(359.0, 55.0),
      line(359.0, 55.0),
      line(359.0, 57.0),
      line(359.0, 57.0),
      line(36.0, 57.0),
      line(36.0, 57.0),
      line(36.0, 55.0),
      PathCommand::Close,
    ];

    assert_eq!(describe(path), ["re 36 55 323 2"]);
  }

  #[test]
  fn a_rectangle_traced_the_other_way_stays_a_path() {
    let path = vec![
      start(0.0, 0.0),
      line(0.0, 10.0),
      line(20.0, 10.0),
      line(20.0, 0.0),
      PathCommand::Close,
    ];

    assert_eq!(
      describe(path),
      ["m 0 0", "l 0 10", "l 20 10", "l 20 0", "h"]
    );
  }

  #[test]
  fn an_open_path_keeps_its_closing_edge() {
    let path = vec![start(0.0, 0.0), line(10.0, 0.0), line(0.0, 0.0)];

    assert_eq!(describe(path), ["m 0 0", "l 10 0", "l 0 0"]);
  }
}

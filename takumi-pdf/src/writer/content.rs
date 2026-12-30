//! A low-level abstraction over a single content stream.

mod operators;
mod path;
mod text;
use std::collections::HashSet;

use self::{
  operators::Operators,
  path::{PathOp, simplify_path},
};
use pdf_writer::{Name, TextStr, types::TextRenderingMode};

#[cfg(feature = "images")]
use takumi_core::geometry::Size;
use takumi_core::{
  geometry::Rect,
  path::{Path, PathVerb},
  style::{Affine, FillRule, LineCap, LineJoin},
};

#[cfg(feature = "images")]
use crate::writer::graphics::image::Image;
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
  interchange::tagging::ContentTag,
  num::NormalizedF32,
  resource::{Resource, ResourceDictionaryBuilder, ResourceName},
  serialize::SerializeContext,
  stream::Stream,
  util::{NameExt, calculate_stroke_bbox},
};

pub(crate) struct ContentBuilder {
  rd_builder: ResourceDictionaryBuilder,
  content: Operators,
  validation_errors: HashSet<ValidationError>,
  root_transform: Affine,
  pub(super) transform: Affine,
  pub(super) blend: Option<pdf_writer::types::BlendMode>,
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

fn is_solid(fill: &Fill) -> bool {
  matches!(fill.paint, Paint::Color(_))
}

impl ContentBuilder {
  pub(crate) fn new(root_transform: Affine, bbox_important: bool, sc: &SerializeContext) -> Self {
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
      buf.into_vec(),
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

    if !self.content.resume_artifact() {
      self
        .content
        .begin_marked_content(ContentTag::Artifact.name());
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

    self.active_marked_content = false;

    if std::mem::take(&mut self.in_artifact) {
      self.content.end_artifact();
    } else {
      self.content.end_marked_content();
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

  pub(crate) fn draw_path(
    &mut self,
    path: &Path,
    mut fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    sc: &mut SerializeContext,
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
      Some(s) if self.bbox_important || !matches!(s.paint, Paint::Color(_)) => {
        calculate_stroke_bbox(s, path).unwrap_or(bounds)
      }
      _ => bounds,
    };
    if fill.is_some() {
      self.expand_bbox(bounds);
    }
    if stroke.is_some() {
      self.expand_bbox(stroke_bounds);
    }
    let shared = self.begin_paint(sc, fill, stroke, bounds, stroke_bounds, false);
    let operations = simplify_path(path.segments());
    if let ([PathOp::Rect(rect)], true, None) = (operations.as_slice(), fill.is_some(), stroke) {
      self.content.fill_rect(*rect);
      self.end(shared);
      return;
    }
    self.content_draw_path(operations);
    match (fill.map(|f| f.rule), stroke.is_some()) {
      (Some(FillRule::NonZero), false) => self.content.fill_nonzero(),
      (Some(FillRule::EvenOdd), false) => self.content.fill_even_odd(),
      (Some(FillRule::NonZero), true) => self.content.fill_nonzero_and_stroke(),
      (Some(FillRule::EvenOdd), true) => self.content.fill_even_odd_and_stroke(),
      (None, _) => self.content.stroke(),
    };
    self.end(shared);
  }
  pub(crate) fn push_clip_path(&mut self, path: &Path, clip_rule: &FillRule) {
    self.close_block();
    self.content_save_state();
    match path.clone().transform(self.root_transform * self.transform) {
      Some(path) => self.content_draw_path(simplify_path(path.segments())),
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

  fn parameters(&mut self, sc: &mut SerializeContext, state: ExtGState) {
    let name = self
      .rd_builder
      .register(Resource::ExtGState, sc.register_cacheable(state));
    self.content.set_parameters(name.to_pdf_name());
  }
  /// Solid fills can share a q block. Other operations leave their changes inside a private block.
  fn begin(
    &mut self,
    sc: &mut SerializeContext,
    local: Affine,
    mut state: ExtGState,
    shared: bool,
  ) {
    state.blend_mode = self.blend;
    let matrix = self.root_transform * local;
    if shared && self.open_block == Some((matrix, state)) {
      return;
    }
    self.close_block();
    self.content_save_state();
    if matrix != Affine::IDENTITY {
      self.content.transform(matrix.to_cols_array());
    }
    if state != ExtGState::default() {
      self.parameters(sc, state);
    }
    self.open_block = shared.then_some((matrix, state));
  }
  fn end(&mut self, shared: bool) {
    if !shared {
      self.content.restore_state();
    }
  }

  pub(crate) fn draw_xobject(
    &mut self,
    sc: &mut SerializeContext,
    object: XObject<'_>,
    state: ExtGState,
  ) {
    self.expand_bbox(object.bbox());
    self.begin(sc, self.transform, state, false);
    let reference = sc.register_cacheable(object);
    self.invoke(reference);
  }
  #[cfg(all(feature = "svg", feature = "images"))]
  pub(crate) fn draw_form(
    &mut self,
    sc: &mut SerializeContext,
    form: crate::writer::xobject::Form,
  ) {
    self.expand_bbox(form.bbox);
    self.begin(sc, self.transform, ExtGState::default(), false);
    self.invoke(form.reference);
  }
  fn invoke(&mut self, reference: pdf_writer::Ref) {
    let name = self.rd_builder.register(Resource::XObject, reference);
    self.content.x_object(name.to_pdf_name());
    self.end(false);
  }

  pub(crate) fn fill_mask(&mut self, sc: &mut SerializeContext, mask: AlphaMask, fill: &Fill) {
    let bounds = mask.bounds;
    self.uses_mask = true;
    self.expand_bbox(bounds);
    self.begin(
      sc,
      self.transform,
      ExtGState {
        mask: Some(mask.reference),
        non_stroking_alpha: Some(fill.opacity),
        ..Default::default()
      },
      false,
    );
    self.paint(sc, &fill.paint, fill.opacity, bounds, false);
    self
      .content
      .rect(bounds.left, bounds.top, bounds.width(), bounds.height());
    self.content.fill_nonzero();
    self.end(false);
  }

  pub(crate) fn draw_masked(&mut self, sc: &mut SerializeContext, mask: Mask, stream: Stream) {
    let state = ExtGState {
      mask: Some(sc.register_cacheable(mask)),
      ..Default::default()
    };
    self.uses_mask = true;
    self.draw_xobject(sc, XObject::new(&stream, false, true, None), state);
  }
  pub(crate) fn draw_opacified(
    &mut self,
    sc: &mut SerializeContext,
    opacity: NormalizedF32,
    stream: &Stream,
  ) {
    self.draw_xobject(
      sc,
      XObject::new(stream, true, false, None),
      ExtGState {
        stroking_alpha: Some(opacity),
        non_stroking_alpha: Some(opacity),
        ..Default::default()
      },
    );
  }
  pub(crate) fn draw_isolated(&mut self, sc: &mut SerializeContext, stream: Stream) {
    self.draw_xobject(
      sc,
      XObject::new(&stream, true, false, None),
      ExtGState::default(),
    );
  }
  #[cfg(feature = "images")]
  pub(crate) fn draw_image(&mut self, image: Image, size: Size<f32>, sc: &mut SerializeContext) {
    let upright = Affine::scale(size.width, size.height)
      * image.orientation().unit_transform()
      * Affine {
        d: -1.,
        y: 1.,
        ..Affine::IDENTITY
      };
    let local = self.transform * upright;
    let bbox = UNIT_RECT.transformed(local).unwrap_or(UNIT_RECT);
    self.include(bbox);
    self.begin(sc, local, ExtGState::default(), false);
    self.invoke(sc.register_cacheable(image));
  }
  pub(crate) fn draw_shading(&mut self, shading: Shading<'_>, sc: &mut SerializeContext) {
    self.begin(sc, self.transform, ExtGState::default(), false);
    let name = self
      .rd_builder
      .register(Resource::Shading, sc.register_cacheable(shading));
    self.content.shading(name.to_pdf_name());
    self.end(false);
  }
  fn begin_paint(
    &mut self,
    sc: &mut SerializeContext,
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
      sc,
      self.transform,
      ExtGState {
        stroking_alpha: line,
        non_stroking_alpha: if text { line.or(ink) } else { ink },
        ..Default::default()
      },
      shared,
    );
    if let Some(f) = fill {
      let solid = f.paint.as_color();
      if solid.is_none() || solid != self.written.fill {
        self.written.fill = solid;
        self.paint(sc, &f.paint, f.opacity, bounds, false);
      }
    }
    if let Some(s) = stroke {
      self.paint(sc, &s.paint, s.opacity, stroke_bounds, true);
      self.outline(s);
    }
    shared
  }
  fn paint(
    &mut self,
    sc: &mut SerializeContext,
    paint: &Paint,
    opacity: NormalizedF32,
    bounds: Rect<f32>,
    stroke: bool,
  ) {
    let matrix = self.root_transform * self.transform;
    let gradient = match paint {
      Paint::Color(c) => return self.solid(sc, *c, stroke),
      Paint::Pattern(pattern) => {
        let opaque;
        let stream = if opacity == NormalizedF32::ONE {
          &pattern.stream
        } else {
          opaque = Stream::draw(sc, |surface| {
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
          .rd_builder
          .register(Resource::Pattern, sc.register_cacheable(tile));
        return self.pattern(name, stroke);
      }
      Paint::Gradient(gradient) => gradient,
    };

    if let [stop] = gradient.stops.as_slice() {
      return self.solid(sc, stop.color, stroke);
    }

    let (shading, transform) = Shading::new(gradient, bounds);
    let mask = gradient
      .has_opacity()
      .then(|| Mask::of_opacities(shading, &transform, bounds, sc));
    let pattern = ShadingPattern {
      shading,
      transform: matrix * transform,
    };
    let name = self
      .rd_builder
      .register(Resource::Pattern, sc.register_cacheable(pattern));

    if let Some(mask) = mask {
      self.uses_mask = true;

      let mask = sc.register_cacheable(mask);

      self.parameters(
        sc,
        ExtGState {
          mask: Some(mask),
          ..Default::default()
        },
      );
    }
    self.pattern(name, stroke);
  }
  fn pattern(&mut self, name: ResourceName, stroke: bool) {
    let space = pdf_writer::types::ColorSpaceOperand::Pattern;
    if stroke {
      self.content.set_stroke_color_space(space);
      self.content.set_stroke_pattern(None, name.to_pdf_name());
    } else {
      self.content.set_fill_color_space(space);
      self.content.set_fill_pattern(None, name.to_pdf_name());
    }
  }
  fn solid(&mut self, sc: &mut SerializeContext, color: Color, stroke: bool) {
    let components @ [r, g, b] = color.components();

    match (sc.icc_space(ColorSpace::Rgb), stroke) {
      (None, true) => {
        self.content.set_stroke_rgb(r, g, b);
      }
      (None, false) => {
        self.content.set_fill_rgb(r, g, b);
      }
      (Some(space), stroke) => {
        let name = self.rd_builder.register(Resource::ColorSpace, space);

        if stroke {
          self.content.set_stroke_color_space(name.to_pdf_name());
          self.content.set_stroke_color(components);
        } else {
          self.content.set_fill_color_space(name.to_pdf_name());
          self.content.set_fill_color(components);
        }
      }
    }
  }

  fn outline(&mut self, stroke: &Stroke) {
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
}

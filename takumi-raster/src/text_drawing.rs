use std::sync::Arc;

use skrifa::color::ColorPalette;
use takumi_core::{
  geometry::{CoverageMask, PathCommand, Point, Rect},
  paint::SpreadMethod,
  path::{Path, Stroke},
};
use xxhash_rust::xxh3::Xxh3Default;

use crate::{
  Canvas, CanvasViewport, Result, SamplingOptions, SizedFontStyle, Style, checked_area, coverage,
  cull_bounds,
  mipmap::mipmap_level,
  pixmap::{Pixmap, PixmapRef},
  render_mask,
  resources::{
    glyph::{ResolvedBitmapGlyph, ResolvedColorLayer, ResolvedGlyph, ResolvedOutlineGlyph},
    glyph_cache::GlyphCache,
  },
  sampler::{ImageFilter, ImageShader},
  shader::Shader,
  style::{
    Affine, BlendMode, Color, FillRule, ImageScalingAlgorithm, PaintPhase, math::mul_div_255,
  },
};
#[cfg(feature = "svg")]
use crate::{
  alpha_mask,
  geometry::{Placement, Size},
  placement_overlap,
  resources::color_glyph::ColorGlyph,
  svg::draw as draw_ops,
};

/// A glyph transform split into the cached mask's transform and the whole pixels it is blitted at.
#[derive(Clone, Copy)]
struct GlyphBucket {
  mask_transform: Affine,
  offset: (i32, i32),
}

impl GlyphBucket {
  /// Snaps the origin to a quarter pixel along the baseline and a whole pixel across it, on the
  /// axis Skia's `computeAxisAlignmentForHText` picks.
  fn of(transform: Affine) -> Self {
    let (x_steps, y_steps) = if transform.b == 0.0 {
      (4, 1)
    } else if transform.a == 0.0 {
      (1, 4)
    } else {
      (4, 4)
    };
    let (int_x, x) = split_subpixel(transform.x, x_steps);
    let (int_y, y) = split_subpixel(transform.y, y_steps);

    Self {
      mask_transform: Affine { x, y, ..transform },
      offset: (int_x, int_y),
    }
  }

  /// `transform` with its origin snapped.
  fn snapped(self) -> Affine {
    Affine {
      x: self.mask_transform.x + self.offset.0 as f32,
      y: self.mask_transform.y + self.offset.1 as f32,
      ..self.mask_transform
    }
  }

  /// Identifies the mask by everything that changes its pixels: outline, transform, and stroke.
  fn mask_key(self, glyph_signature: u64, stroke: Option<&Stroke>) -> u64 {
    let Affine { a, b, c, d, x, y } = self.mask_transform;
    let mut hasher = Xxh3Default::new();
    hasher.update(&glyph_signature.to_le_bytes());

    for value in [a, b, c, d, x, y] {
      hasher.update(&value.to_bits().to_le_bytes());
    }

    match stroke {
      Some(stroke) => {
        hasher.update(&[1, stroke.line_join as u8, stroke.line_cap as u8]);
        hasher.update(&stroke.width.to_le_bytes());
      }
      None => hasher.update(&[0]),
    }

    hasher.digest()
  }

  fn render_mask(self, paths: &[PathCommand], stroke: Option<&Stroke>) -> CoverageMask {
    render_mask(
      paths,
      Some(self.mask_transform),
      stroke.cloned().map(Style::Stroke),
      None,
    )
  }
}

/// `value` rounded to `1 / steps` of a pixel, as whole pixels and the remaining fraction: Skia's
/// `SkGlyphPositionRoundingSpec` adds half a step (`kSubpixelRounding`, or half a pixel off the
/// subpixel axis) and floors, so halves round up.
fn split_subpixel(value: f32, steps: i64) -> (i32, f32) {
  let scaled = (value * steps as f32 + 0.5).floor() as i64;

  (
    scaled.div_euclid(steps) as i32,
    scaled.rem_euclid(steps) as f32 / steps as f32,
  )
}

/// Skia's `SkStrikeSpec::ShouldDrawAsPath`: a glyph whose em spans more than 256 device pixels
/// along either axis draws as a path rather than a cached mask, to limit memory use.
fn draws_as_path(font_size: f32, transform: Affine) -> bool {
  const MAX_SIZE_SQUARED: f32 = 256.0 * 256.0;

  let Affine { a, b, c, d, .. } = transform;
  let em_squared = font_size * font_size;

  (a * a + b * b) * em_squared > MAX_SIZE_SQUARED || (c * c + d * d) * em_squared > MAX_SIZE_SQUARED
}

/// Paints `paths`, resolved at `font_size`, through [`glyph_mask`], falling back to a direct
/// rasterization for a dashed stroke, which the cache does not key on.
fn draw_mask_with_cache(
  canvas: &mut Canvas,
  glyph_signature: u64,
  paths: &[PathCommand],
  font_size: f32,
  transform: Affine,
  stroke: Option<&Stroke>,
  color: Color,
) {
  let bucket = GlyphBucket::of(transform);

  if stroke.is_some_and(|stroke| stroke.dash.is_some()) {
    let mask = render_mask(
      paths,
      Some(bucket.snapped()),
      stroke.cloned().map(Style::Stroke),
      Some(canvas.viewport()),
    );
    canvas.draw_mask(&mask.alpha, mask.placement, color, BlendMode::Normal);
    return;
  }

  let mask = glyph_mask(
    canvas.glyphs(),
    glyph_signature,
    paths,
    font_size,
    transform,
    stroke,
    canvas.viewport(),
  );

  canvas.draw_mask(&mask.alpha, mask.placement, color, BlendMode::Normal);
}

/// The mask of `paths`, resolved at `font_size`, drawn under `transform` and placed where the
/// canvas draws it: the glyph cache's, or for a glyph that [`draws_as_path`], one drawn within
/// `cull` alone.
pub(crate) fn glyph_mask(
  glyphs: &GlyphCache,
  glyph_signature: u64,
  paths: &[PathCommand],
  font_size: f32,
  transform: Affine,
  stroke: Option<&Stroke>,
  cull: CanvasViewport,
) -> CoverageMask<Arc<Vec<u8>>> {
  if draws_as_path(font_size, transform) {
    let mask = render_mask(
      paths,
      Some(transform),
      stroke.cloned().map(Style::Stroke),
      Some(cull),
    );

    return CoverageMask {
      alpha: Arc::new(mask.alpha),
      placement: mask.placement,
    };
  }

  let bucket = GlyphBucket::of(transform);
  let mask = glyphs.glyph_mask(bucket.mask_key(glyph_signature, stroke), || {
    bucket.render_mask(paths, stroke)
  });

  CoverageMask {
    alpha: mask.alpha,
    placement: mask.placement.translate(bucket.offset.0, bucket.offset.1),
  }
}

struct GlyphPaintCtx<'a, 'b> {
  canvas: &'a mut Canvas,
  style: &'a SizedFontStyle<'a>,
  /// The run's own `-webkit-text-stroke`, which a span may set for itself.
  stroke: (f32, Color),
  transform: Affine,
  paths: &'b [PathCommand],
  glyph_signature: u64,
  font_size: f32,
}

impl<'a, 'b> GlyphPaintCtx<'a, 'b> {
  fn new(
    canvas: &'a mut Canvas,
    style: &'a SizedFontStyle<'a>,
    stroke: (f32, Color),
    font_size: f32,
    transform: Affine,
    outline: &'b ResolvedOutlineGlyph,
  ) -> Self {
    Self {
      canvas,
      style,
      stroke,
      transform,
      paths: outline.paths(),
      glyph_signature: outline.cache_signature(),
      font_size,
    }
  }

  /// A stroke of `width` joined the way the text's `stroke-linejoin` asks.
  fn stroke_of(&self, width: f32) -> Stroke {
    Stroke {
      width,
      line_join: self.style.parent.misc_inherited_data.stroke_linejoin,
      ..Stroke::default()
    }
  }

  /// The `-webkit-text-stroke`, in glyph space so transforms and `text-fit` scale it.
  fn text_stroke(&self) -> Stroke {
    self.stroke_of(self.stroke.0)
  }

  fn draw_text_stroke(&mut self) {
    if self.stroke.0 <= 0.0 {
      return;
    }

    self.draw_stroke(self.text_stroke(), self.stroke.1);
  }

  fn draw_embolden(&mut self, embolden: f32, color: Color) {
    if embolden <= 0.0 {
      return;
    }

    self.draw_stroke(self.stroke_of(embolden), color);
  }

  fn draw_stroke(&mut self, stroke: Stroke, color: Color) {
    draw_mask_with_cache(
      self.canvas,
      self.glyph_signature,
      self.paths,
      self.font_size,
      self.transform,
      Some(&stroke),
      color,
    );
  }
}

/// Draws `phase` of `glyph`, resolved at `font_size`: its fill, with any synthetic bold, or its
/// `-webkit-text-stroke`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_glyph(
  phase: PaintPhase,
  glyph: &ResolvedGlyph,
  canvas: &mut Canvas,
  style: &SizedFontStyle,
  stroke: (f32, Color),
  font_size: f32,
  mut transform: Affine,
  inline_offset: Point<f32>,
  color: Color,
  palette: Option<&ColorPalette>,
) -> Result<()> {
  transform *= Affine::translation(inline_offset.x, inline_offset.y);

  match (glyph, phase) {
    (ResolvedGlyph::Bitmap(bitmap), PaintPhase::Fill) => {
      draw_bitmap_glyph(canvas, bitmap, transform, ImageScalingAlgorithm::default())
    }
    #[cfg(feature = "svg")]
    (ResolvedGlyph::Drawing(drawing), PaintPhase::Fill) => {
      draw_color_glyph(canvas, drawing, transform, f32::from(color.0[3]) / 255.0)?;
    }
    (ResolvedGlyph::Outline(outline), PaintPhase::Fill) => {
      if let Some(color_layers) = outline.color_layers()
        && let Some(palette) = palette
      {
        draw_color_outline_image(canvas, color_layers, palette, color, font_size, transform);
      } else {
        draw_mask_with_cache(
          canvas,
          outline.cache_signature(),
          outline.paths(),
          font_size,
          transform,
          None,
          color,
        );
      }

      if let Some(embolden) = outline.embolden() {
        GlyphPaintCtx::new(canvas, style, stroke, font_size, transform, outline)
          .draw_embolden(embolden, color);
      }
    }
    (ResolvedGlyph::Outline(outline), PaintPhase::Stroke) => {
      GlyphPaintCtx::new(canvas, style, stroke, font_size, transform, outline).draw_text_stroke();
    }
    #[cfg(not(feature = "svg"))]
    (ResolvedGlyph::Drawing(_), PaintPhase::Fill) => {}
    (ResolvedGlyph::Bitmap(_) | ResolvedGlyph::Drawing(_), PaintPhase::Stroke)
    | (_, PaintPhase::Markers) => {}
  }

  Ok(())
}

fn draw_color_outline_image(
  canvas: &mut Canvas,
  color_layers: &[ResolvedColorLayer],
  palette: &ColorPalette,
  foreground_color: Color,
  font_size: f32,
  transform: Affine,
) {
  let foreground_opacity = foreground_color.0[3] as f32 / 255.0;
  if foreground_opacity <= 0.0 {
    return;
  }

  for layer in color_layers {
    if let Some(color) = layer.color(Some(palette), foreground_color) {
      draw_color_layer(canvas, layer, color, font_size, transform);
    }
  }
}

/// Paints a COLR `layer`, resolved at `font_size`, through the glyph mask cache as a glyph of its
/// own, keyed by its paths alone, since a glyph's signature covers its layers' paths run together
/// and cannot tell how they split.
fn draw_color_layer(
  canvas: &mut Canvas,
  layer: &ResolvedColorLayer,
  color: Color,
  font_size: f32,
  transform: Affine,
) {
  draw_mask_with_cache(
    canvas,
    layer.cache_signature,
    &layer.paths,
    font_size,
    transform,
    None,
    color,
  );
}

/// Draws a color glyph under `transform`, faded by the text's `opacity` as one group.
#[cfg(feature = "svg")]
fn draw_color_glyph(
  canvas: &mut Canvas,
  glyph: &ColorGlyph,
  transform: Affine,
  opacity: f32,
) -> Result<()> {
  let Some(placement) = device_box(glyph, transform)
    .and_then(|[left, top, right, bottom]| Placement::from_bounds(left, top, right, bottom))
    .and_then(|placement| placement_overlap(placement, canvas.viewport().placement()))
    .map(|overlap| overlap.placement)
  else {
    return Ok(());
  };
  let layer = canvas.begin_subcanvas(placement)?;

  canvas.with_pixmap(|pixmap| draw_ops_at(glyph, transform, placement, pixmap));
  canvas.composite_subcanvas(layer, BlendMode::Normal, opacity);

  Ok(())
}

/// The alpha coverage a color `glyph` leaves on the canvas drawn under `transform`, within `cull`.
#[cfg(feature = "svg")]
pub(crate) fn color_glyph_coverage(
  glyph: &ColorGlyph,
  transform: Affine,
  cull: CanvasViewport,
) -> Option<CoverageMask> {
  let placement = cull_bounds(device_box(glyph, transform)?, Some(cull))?;
  let mut pixmap = Pixmap::new(Size::new(placement.width, placement.height))?;

  draw_ops_at(glyph, transform, placement, &mut pixmap);

  Some(CoverageMask {
    alpha: alpha_mask(pixmap.data()),
    placement,
  })
}

/// Draws `glyph` under `transform` onto the `pixmap` that sits at `placement`.
#[cfg(feature = "svg")]
fn draw_ops_at(glyph: &ColorGlyph, transform: Affine, placement: Placement, pixmap: &mut Pixmap) {
  draw_ops(
    &glyph.ops,
    Affine::translation(-placement.left as f32, -placement.top as f32) * transform,
    &mut pixmap.as_mut(),
  );
}

/// The pixels `glyph` may draw on under `transform`, with room for antialiased edges.
#[cfg(feature = "svg")]
fn device_box(glyph: &ColorGlyph, transform: Affine) -> Option<[i32; 4]> {
  let bounds = glyph.bounds?.transformed(transform)?;

  Some([
    (bounds.left.floor() as i32).saturating_sub(1),
    (bounds.top.floor() as i32).saturating_sub(1),
    (bounds.right.ceil() as i32).saturating_add(1),
    (bounds.bottom.ceil() as i32).saturating_add(1),
  ])
}

/// Draws `bitmap`'s pixels at its placement under `transform`, sampled with `algorithm` from the
/// mipmap level nearest the size it lands at.
pub(crate) fn draw_bitmap_glyph(
  canvas: &mut Canvas,
  bitmap: &ResolvedBitmapGlyph,
  transform: Affine,
  algorithm: ImageScalingAlgorithm,
) {
  let Ok(source) = PixmapRef::try_from(&bitmap.image) else {
    return;
  };
  let transform = transform * bitmap.image_transform();
  // Pixelated sampling reads the original pixels, as an image's does.
  let level = (algorithm != ImageScalingAlgorithm::Pixelated)
    .then(|| mipmap_level(source, transform))
    .flatten();
  let (pixels, to_source) = level
    .as_ref()
    .map_or((source, Affine::IDENTITY), |(level, image_to_level)| {
      (level.as_ref(), *image_to_level)
    });

  canvas.overlay_sampled_pixmap(
    pixels,
    source.size(),
    Default::default(),
    transform,
    SamplingOptions {
      to_source,
      algorithm,
    },
    BlendMode::Normal,
  );
}

/// The alpha coverage `bitmap` leaves on the canvas drawn under `transform`, within `cull`.
pub(crate) fn bitmap_coverage(
  bitmap: &ResolvedBitmapGlyph,
  transform: Affine,
  cull: CanvasViewport,
) -> Option<CoverageMask> {
  let source = PixmapRef::try_from(&bitmap.image).ok()?;
  let transform = transform * bitmap.image_transform();
  let (width, height) = (source.width() as f32, source.height() as f32);
  let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
  let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);

  for (x, y) in [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)] {
    let (x, y) = transform.transform_point(x, y);

    min_x = min_x.min(x);
    min_y = min_y.min(y);
    max_x = max_x.max(x);
    max_y = max_y.max(y);
  }

  let placement = cull_bounds(
    [
      min_x.floor() as i32,
      min_y.floor() as i32,
      max_x.ceil() as i32,
      max_y.ceil() as i32,
    ],
    Some(cull),
  )?;

  checked_area(placement.width, placement.height, 4)?;

  // The source rect filled without antialiasing and sampled bilinearly.
  let local = Affine::translation(-placement.left as f32, -placement.top as f32) * transform;
  let size = Pixmap::checked_size(placement.width, placement.height)?;
  let outline = Path::from_rect(Rect::from_xywh(0.0, 0.0, width, height)?).transform(local)?;
  let mut alpha = coverage::fill_path_aliased(&outline, FillRule::NonZero, size);
  let level = mipmap_level(source, local);
  let (pixels, level_to_device) = match &level {
    Some((level, image_to_level)) => (level.as_ref(), local * image_to_level.skia_invert()?),
    None => (source, local),
  };
  let shader = Shader::Image(ImageShader::new(
    pixels,
    level_to_device,
    Some(outline.bounds()),
    SpreadMethod::Pad,
    ImageFilter::Linear,
    1.0,
  )?);
  let span = placement.width as usize;
  let mut row = vec![[0; 4]; span];

  for (y, alpha) in alpha.chunks_exact_mut(span).enumerate() {
    shader.shade_row(0, y as i32, &mut row);

    for (alpha, pixel) in alpha.iter_mut().zip(&row) {
      *alpha = mul_div_255(*alpha, pixel[3]);
    }
  }

  Some(CoverageMask { alpha, placement })
}

#[cfg(test)]
mod tests {
  use super::*;
  #[cfg(not(feature = "svg"))]
  use takumi_core::geometry::Size;

  fn layer(rects: &[(f32, f32)]) -> ResolvedColorLayer {
    let paths: Vec<PathCommand> = rects
      .iter()
      .flat_map(|&(left, right)| {
        [
          PathCommand::MoveTo(Point::new(left, 0.0)),
          PathCommand::LineTo(Point::new(right, 0.0)),
          PathCommand::LineTo(Point::new(right, 8.0)),
          PathCommand::LineTo(Point::new(left, 8.0)),
          PathCommand::Close,
        ]
      })
      .collect();

    ResolvedColorLayer {
      cache_signature: PathCommand::digest(&paths),
      paths,
      palette_index: 0xFFFF,
      alpha: 1.0,
    }
  }

  fn painted(layers: &[ResolvedColorLayer]) -> Vec<u8> {
    let mut canvas = Canvas::new(Size {
      width: 16,
      height: 8,
    });

    for layer in layers {
      draw_color_layer(
        &mut canvas,
        layer,
        Color([255, 0, 0, 255]),
        16.0,
        Affine::IDENTITY,
      );
    }

    canvas
      .into_inner()
      .expect("the canvas converts")
      .as_raw()
      .to_vec()
  }

  /// Two glyphs can share a signature by splitting the same paths into layers differently, so a
  /// layer's mask is keyed by its own paths, never by its glyph's signature and its index.
  #[test]
  fn a_color_layer_never_reuses_another_layers_mask() {
    let left = layer(&[(0.0, 8.0)]);
    let both = layer(&[(0.0, 8.0), (8.0, 16.0)]);

    assert_eq!(painted(&[left, both.clone()]), painted(&[both]));
  }

  #[test]
  fn a_glyph_whose_em_spans_over_256_device_pixels_draws_as_a_path() {
    assert!(!draws_as_path(256.0, Affine::IDENTITY));
    assert!(draws_as_path(257.0, Affine::IDENTITY));
    assert!(draws_as_path(100.0, Affine::scale(1.0, 3.0)));
    assert!(!draws_as_path(
      100.0,
      Affine {
        a: 0.6,
        b: 0.8,
        c: -0.8,
        d: 0.6,
        ..Affine::IDENTITY
      }
    ));
  }

  /// A cached mask is uncropped, so a glyph this large would exceed the coverage limit and vanish.
  #[test]
  fn a_glyph_drawn_as_a_path_covers_the_canvas_it_overflows() {
    let paths = [
      PathCommand::MoveTo(Point::new(0.0, 0.0)),
      PathCommand::LineTo(Point::new(30_000.0, 0.0)),
      PathCommand::LineTo(Point::new(30_000.0, 30_000.0)),
      PathCommand::LineTo(Point::new(0.0, 30_000.0)),
      PathCommand::Close,
    ];
    let canvas = Canvas::new(Size {
      width: 16,
      height: 16,
    });
    let mask = glyph_mask(
      canvas.glyphs(),
      PathCommand::digest(&paths),
      &paths,
      30_000.0,
      Affine::IDENTITY,
      None,
      canvas.viewport(),
    );

    assert!(
      GlyphBucket::of(Affine::IDENTITY)
        .render_mask(&paths, None)
        .alpha
        .is_empty()
    );
    assert!(mask.alpha.contains(&u8::MAX));
    assert!(canvas.viewport().overlaps(mask.placement));
  }

  #[test]
  fn subpixel_halves_round_up_as_skia_does() {
    assert_eq!(split_subpixel(-0.125, 4), (0, 0.0));
    assert_eq!(split_subpixel(-0.5, 1), (0, 0.0));
    assert_eq!(split_subpixel(0.125, 4), (0, 0.25));
    assert_eq!(split_subpixel(2.5, 1), (3, 0.0));
  }

  #[test]
  fn bucket_zero_mask_matches_untransformed_render() {
    let paths = vec![
      PathCommand::MoveTo(Point::new(1.5, 1.0)),
      PathCommand::LineTo(Point::new(9.0, 2.25)),
      PathCommand::QuadTo(Point::new(11.0, 7.0), Point::new(4.0, 10.5)),
      PathCommand::Close,
    ];

    assert_eq!(
      render_mask(&paths, None, None, None),
      GlyphBucket::of(Affine::IDENTITY).render_mask(&paths, None)
    );
  }

  #[test]
  fn a_bucket_snaps_the_origin_along_the_baseline() {
    let split = |transform: Affine| {
      let bucket = GlyphBucket::of(transform);

      (
        bucket.offset,
        (bucket.mask_transform.x, bucket.mask_transform.y),
      )
    };
    let rotated = Affine {
      a: 0.96,
      b: 0.26,
      c: -0.26,
      d: 0.96,
      x: -0.2,
      y: 5.6,
    };
    let vertical = Affine {
      a: 0.0,
      b: 1.0,
      c: -1.0,
      d: 0.0,
      x: 3.3,
      y: 7.3,
    };

    assert_eq!(
      split(Affine::translation(10.3, 5.6)),
      ((10, 6), (0.25, 0.0))
    );
    assert_eq!(split(rotated), ((-1, 5), (0.75, 0.5)));
    assert_eq!(split(vertical), ((3, 7), (0.0, 0.25)));
  }
}

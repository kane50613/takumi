use std::sync::Arc;

use skrifa::color::ColorPalette;
use takumi_core::{
  content_key::{ContentHasher, ContentKey},
  geometry::{CoverageMask, PathCommand, Placement, Point, Rect, Size},
  paint::SpreadMethod,
  path::{Path, Stroke},
};

use crate::{
  Canvas, CanvasViewport, MaskRegion, Result, SamplingOptions, SizedFontStyle, Style, checked_area,
  coverage, cull_bounds,
  matrix::resolution_scale,
  mipmap::glyph_level,
  pixel_budget::{PixelBudget, area},
  pixmap::{Pixmap, PixmapRef},
  placement_overlap, render_mask,
  resources::{
    glyph::{ResolvedBitmapGlyph, ResolvedColorLayer, ResolvedGlyph, ResolvedOutlineGlyph},
    glyph_cache::GlyphCache,
    image_buffer::ImageBuffer,
  },
  sampler::{ImageFilter, ImageShader},
  shader::Shader,
  style::{
    Affine, BlendMode, Color, FillRule, ImageScalingAlgorithm, PaintPhase, math::mul_div_255,
  },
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
  fn mask_key(self, glyph_signature: ContentKey, stroke: Option<&Stroke>) -> ContentKey {
    let Affine { a, b, c, d, x, y } = self.mask_transform;
    let mut hasher = ContentHasher::new();
    hasher.update(&glyph_signature.to_bytes());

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

    hasher.key()
  }

  fn render_stroke(
    self,
    paths: &[PathCommand],
    stroke: &Stroke,
    viewport: &GlyphViewport,
  ) -> Option<MaskRegion<Arc<Vec<u8>>>> {
    let transform = self.mask_transform;
    let path = PathCommand::build_path(paths)?
      .stroke(stroke, resolution_scale(transform), None)?
      .transform(transform)?;
    let bounds = path.compute_tight_bounds()?;
    let full = Placement::from_bounds(
      bounds.left.floor() as i32,
      bounds.top.floor() as i32,
      bounds.right.ceil() as i32,
      bounds.bottom.ceil() as i32,
    )?;
    checked_area(full.width, full.height, 1)?;
    let placed = full.translate(self.offset.0, self.offset.1);
    if !viewport.cull.overlaps(placed) {
      return None;
    }
    let overlap = placement_overlap(placed, viewport.window)?;
    let placement = overlap.placement;
    let region = Placement {
      left: overlap.lhs_offset.x as i32,
      top: overlap.lhs_offset.y as i32,
      ..placement
    };
    let local = path.transform(Affine::translation(-(full.left as f32), -(full.top as f32)))?;
    let alpha = coverage::fill_path_region(
      &local,
      FillRule::NonZero,
      Size::new(full.width, full.height),
      region,
    );
    Some(MaskRegion {
      coverage: CoverageMask { alpha, placement }.shared(),
      extent: placed,
    })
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

/// Skia's `SkStrikeSpec::ShouldDrawAsPath` limits the device-space em to 256 pixels
/// along each axis. A stroke extends the em by half its width on either side.
fn draws_as_path(span: f32, transform: Affine) -> bool {
  const MAX_SIZE_SQUARED: f32 = 256.0 * 256.0;

  let Affine { a, b, c, d, .. } = transform;
  let span_squared = span * span;

  (a * a + b * b).max(c * c + d * d) * span_squared > MAX_SIZE_SQUARED
}

/// Paints the same placed mask used for a glyph's shadow.
fn draw_mask_with_cache(
  canvas: &mut Canvas,
  glyph_signature: ContentKey,
  paths: &[PathCommand],
  font_size: f32,
  transform: Affine,
  stroke: Option<&Stroke>,
  color: Color,
) -> Placement {
  let mask = GlyphViewport::new(canvas.viewport(), 0.0)
    .glyph_mask(
      canvas.glyphs(),
      glyph_signature,
      paths,
      font_size,
      transform,
      stroke,
    )
    .coverage;

  canvas.paint_mask(
    &mask.alpha,
    mask.placement,
    crate::canvas::Paint::Glyph(color.premultiplied()),
  );
  mask.placement
}

pub(crate) struct GlyphViewport {
  /// Decides glyph visibility using the run's existing culling rules.
  pub(crate) cull: CanvasViewport,
  /// Stores the blur footprint even at negative coordinates, plus one pixel for coverage.
  window: Placement,
}

impl GlyphViewport {
  pub(crate) fn new(canvas: CanvasViewport, reach: f32) -> Self {
    let cull = if reach == 0.0 {
      canvas
    } else {
      canvas.inflate(reach, reach)
    };
    let window = canvas
      .placement()
      .inflate((reach.ceil() as i32).saturating_add(1))
      .unwrap_or(canvas.placement());
    Self {
      cull,
      window: CanvasViewport::covering(cull.bounds().union(CanvasViewport::from(window).bounds()))
        .unwrap_or(cull)
        .placement(),
    }
  }

  /// A placed glyph mask. Only complete masks can be shared across canvas positions.
  pub(crate) fn glyph_mask(
    &self,
    glyphs: &GlyphCache,
    glyph_signature: ContentKey,
    paths: &[PathCommand],
    font_size: f32,
    transform: Affine,
    stroke: Option<&Stroke>,
  ) -> MaskRegion<Arc<Vec<u8>>> {
    let bucket = GlyphBucket::of(transform);
    let span = font_size + stroke.map_or(0.0, |stroke| stroke.width);
    let dashed = stroke.is_some_and(|stroke| stroke.dash.is_some());

    // Dashes are not part of the cache key.
    if !dashed && !draws_as_path(span, transform) {
      let mask = glyphs.glyph_mask(bucket.mask_key(glyph_signature, stroke), || {
        bucket.render_mask(paths, stroke)
      });
      return CoverageMask {
        alpha: mask.alpha,
        placement: mask.placement.translate(bucket.offset.0, bucket.offset.1),
      }
      .into();
    }

    // Only the em determines the scan grid. A wide stroke on a small glyph
    // keeps the bucket's subpixel origin even when the mask cannot be cached.
    let transform = if dashed {
      bucket.snapped()
    } else if let Some(stroke) = stroke
      && !draws_as_path(font_size, transform)
    {
      return bucket
        .render_stroke(paths, stroke, self)
        .unwrap_or_default();
    } else {
      transform
    };
    render_mask(
      paths,
      Some(transform),
      stroke.cloned().map(Style::Stroke),
      Some(self.cull),
    )
    .shared()
    .into()
  }
}

struct GlyphPaintCtx<'a, 'b> {
  canvas: &'a mut Canvas,
  style: &'a SizedFontStyle<'a>,
  /// The run's own `-webkit-text-stroke`, which a span may set for itself.
  stroke: (f32, Color),
  transform: Affine,
  paths: &'b [PathCommand],
  glyph_signature: ContentKey,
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

/// Draws `phase` of `glyph`, resolved from the file `font` at `font_size`: its fill, with any synthetic bold, or its
/// `-webkit-text-stroke`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_glyph(
  phase: PaintPhase,
  glyph: &ResolvedGlyph,
  font: &[u8],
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
      draw_bitmap_glyph(
        canvas,
        bitmap,
        font,
        transform,
        ImageScalingAlgorithm::default(),
      )?;
    }
    (ResolvedGlyph::Outline(outline), PaintPhase::Fill) => {
      if let Some(color_layers) = outline.color_layers()
        && let Some(palette) = palette
      {
        draw_color_outline_image(canvas, color_layers, palette, color, font_size, transform)?;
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
    (ResolvedGlyph::Bitmap(_), PaintPhase::Stroke) | (_, PaintPhase::Markers) => {}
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
) -> Result<()> {
  let foreground_opacity = foreground_color.0[3] as f32 / 255.0;
  if foreground_opacity <= 0.0 {
    return Ok(());
  }

  for layer in color_layers {
    if let Some(color) = layer.color(Some(palette), foreground_color) {
      draw_color_layer(canvas, layer, color, font_size, transform)?;
    }
  }

  Ok(())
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
) -> Result<()> {
  let placement = draw_mask_with_cache(
    canvas,
    layer.cache_signature,
    &layer.paths,
    font_size,
    transform,
    None,
    color,
  );
  let drawn = area(Size {
    width: placement.width,
    height: placement.height,
  });

  Ok(canvas.budget.spend(drawn + layer.paths.len() as u64)?)
}

/// The pixels a draw of `bitmap` reads at `level` of its mipmap, and the map from the whole bitmap
/// onto them. A level that is not cached costs `budget` the decode.
fn bitmap_level(
  bitmap: &ResolvedBitmapGlyph,
  font: &[u8],
  level: u32,
  glyphs: &GlyphCache,
  budget: &PixelBudget,
) -> Result<Option<(Arc<ImageBuffer>, Affine)>> {
  let mut spent = Ok(());
  let pixels = bitmap.level(font, level, glyphs, |pixels| {
    spent = budget.spend(pixels);
    spent.is_ok()
  });

  spent?;
  Ok(pixels.map(|pixels| {
    let to_level = Affine::scale(
      pixels.width() as f32 / bitmap.size.width as f32,
      pixels.height() as f32 / bitmap.size.height as f32,
    );

    (pixels, to_level)
  }))
}

/// Draws the pixels of `bitmap`, a glyph of the file `font`, at its placement under `transform`,
/// sampled with `algorithm` from the mipmap level nearest the size it lands at.
pub(crate) fn draw_bitmap_glyph(
  canvas: &mut Canvas,
  bitmap: &ResolvedBitmapGlyph,
  font: &[u8],
  transform: Affine,
  algorithm: ImageScalingAlgorithm,
) -> Result<()> {
  let transform = transform * bitmap.image_transform();
  // Pixelated sampling reads the original pixels, as an image's does.
  let level = match algorithm {
    ImageScalingAlgorithm::Pixelated => 0,
    _ => glyph_level(bitmap.size, transform),
  };
  let Some((pixels, logical_to_source)) =
    bitmap_level(bitmap, font, level, canvas.glyphs(), &canvas.budget)?
  else {
    return Ok(());
  };
  let Ok(pixels) = PixmapRef::try_from(&*pixels) else {
    return Ok(());
  };

  canvas.overlay_sampled_pixmap(
    pixels,
    bitmap.size,
    Default::default(),
    transform,
    SamplingOptions {
      logical_to_source,
      algorithm,
    },
    BlendMode::Normal,
  );
  Ok(())
}

/// The alpha coverage `bitmap`, a glyph of the file `font`, leaves on a canvas with `glyphs` and
/// `budget` drawn under `transform`, within `cull`.
pub(crate) fn bitmap_coverage(
  bitmap: &ResolvedBitmapGlyph,
  font: &[u8],
  transform: Affine,
  cull: CanvasViewport,
  glyphs: &GlyphCache,
  budget: &PixelBudget,
) -> Result<Option<CoverageMask>> {
  let transform = transform * bitmap.image_transform();
  let Some(placement) = bitmap_placement(bitmap, transform, cull) else {
    return Ok(None);
  };
  let local = Affine::translation(-placement.left as f32, -placement.top as f32) * transform;
  let level = glyph_level(bitmap.size, local);

  Ok(
    bitmap_level(bitmap, font, level, glyphs, budget)?.and_then(|(pixels, to_level)| {
      sampled_coverage(bitmap.size, &pixels, to_level, local, placement)
    }),
  )
}

/// The pixels within `cull` that `bitmap` reaches with its own pixels under `transform`.
fn bitmap_placement(
  bitmap: &ResolvedBitmapGlyph,
  transform: Affine,
  cull: CanvasViewport,
) -> Option<Placement> {
  let (width, height) = (bitmap.size.width as f32, bitmap.size.height as f32);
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
  Some(placement)
}

/// A rect of `size` filled under `local` without antialiasing, at the alpha `pixels` holds, sampled
/// bilinearly. `to_level` maps the rect onto them.
fn sampled_coverage(
  size: Size<u32>,
  pixels: &ImageBuffer,
  to_level: Affine,
  local: Affine,
  placement: Placement,
) -> Option<CoverageMask> {
  let pixels = PixmapRef::try_from(pixels).ok()?;
  let rect = Rect::from_xywh(0.0, 0.0, size.width as f32, size.height as f32)?;
  let outline = Path::from_rect(rect).transform(local)?;
  let covered = Pixmap::checked_size(placement.width, placement.height)?;
  let mut alpha = coverage::fill_path_aliased(&outline, FillRule::NonZero, covered);
  let shader = Shader::Image(ImageShader::new(
    pixels,
    local * to_level.skia_invert()?,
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
  use crate::style::LineCap;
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
      paths: paths.into(),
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
      )
      .unwrap();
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
    let mask = GlyphViewport::new(canvas.viewport(), 0.0)
      .glyph_mask(
        canvas.glyphs(),
        PathCommand::digest(&paths),
        &paths,
        30_000.0,
        Affine::IDENTITY,
        None,
      )
      .coverage;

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
  fn a_wide_stroke_on_a_small_glyph_rasterizes_only_near_the_canvas() {
    let paths = [
      PathCommand::MoveTo(Point::new(0.0, 0.0)),
      PathCommand::LineTo(Point::new(10.0, 0.0)),
    ];
    let mut canvas = Canvas::new(Size::new(16, 16));
    let stroke = Stroke {
      width: 5000.0,
      line_cap: LineCap::Round,
      ..Stroke::default()
    };

    let placement = draw_mask_with_cache(
      &mut canvas,
      PathCommand::digest(&paths),
      &paths,
      16.0,
      Affine::IDENTITY,
      Some(&stroke),
      Color::black(),
    );
    assert_eq!(Some(placement), canvas.viewport().placement().inflate(1));
    assert!(
      canvas
        .into_inner()
        .unwrap()
        .pixels()
        .iter()
        .all(|pixel| pixel[3] == 255)
    );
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

use std::sync::Arc;

use skrifa::color::ColorPalette;
use takumi_core::{
  geometry::{CoverageMask, PathCommand, Point, Rect, Size},
  paint::SpreadMethod,
  path::{Path, Stroke},
};
use xxhash_rust::xxh3::xxh3_64;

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
  shader::{ImageFilter, ImageShader, Shader},
  style::{Affine, BlendMode, Color, FillRule, PaintPhase, math::mul_div_255},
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
    let mut buf = [0u8; 39];
    buf[0..8].copy_from_slice(&glyph_signature.to_le_bytes());
    buf[8..12].copy_from_slice(&a.to_bits().to_le_bytes());
    buf[12..16].copy_from_slice(&b.to_bits().to_le_bytes());
    buf[16..20].copy_from_slice(&c.to_bits().to_le_bytes());
    buf[20..24].copy_from_slice(&d.to_bits().to_le_bytes());
    buf[24..28].copy_from_slice(&x.to_bits().to_le_bytes());
    buf[28..32].copy_from_slice(&y.to_bits().to_le_bytes());

    match stroke {
      Some(stroke) => {
        buf[32] = 1;
        buf[33] = stroke.line_join as u8;
        buf[34] = stroke.line_cap as u8;
        buf[35..39].copy_from_slice(&stroke.width.to_le_bytes());
        xxh3_64(&buf)
      }
      None => {
        buf[32] = 0;
        xxh3_64(&buf[..33])
      }
    }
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

/// Paints `paths` through the mask cache, falling back to a direct rasterization
/// for a dashed stroke, which the cache does not key on.
fn draw_mask_with_cache(
  canvas: &mut Canvas,
  glyph_signature: u64,
  paths: &[PathCommand],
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

  canvas.draw_cached_mask(
    bucket.mask_key(glyph_signature, stroke),
    bucket.offset,
    color,
    BlendMode::Normal,
    || bucket.render_mask(paths, stroke),
  );
}

/// The glyph cache's mask of `paths` drawn under `transform`, placed where the canvas draws it.
pub(crate) fn cached_glyph_mask(
  glyphs: &GlyphCache,
  glyph_signature: u64,
  paths: &[PathCommand],
  transform: Affine,
  stroke: Option<&Stroke>,
) -> CoverageMask<Arc<Vec<u8>>> {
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
}

impl<'a, 'b> GlyphPaintCtx<'a, 'b> {
  fn new(
    canvas: &'a mut Canvas,
    style: &'a SizedFontStyle<'a>,
    stroke: (f32, Color),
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
      self.transform,
      Some(&stroke),
      color,
    );
  }
}

/// Draws `phase` of `glyph`: its fill, with any synthetic bold, or its `-webkit-text-stroke`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_glyph(
  phase: PaintPhase,
  glyph: &ResolvedGlyph,
  canvas: &mut Canvas,
  style: &SizedFontStyle,
  stroke: (f32, Color),
  mut transform: Affine,
  inline_offset: Point<f32>,
  color: Color,
  palette: Option<&ColorPalette>,
) -> Result<()> {
  transform *= Affine::translation(inline_offset.x, inline_offset.y);

  match (glyph, phase) {
    (ResolvedGlyph::Bitmap(bitmap), PaintPhase::Fill) => {
      let Ok(source) = PixmapRef::try_from(&bitmap.image) else {
        return Ok(());
      };
      transform *= bitmap.image_transform();

      let level = mipmap_level(source, transform);
      let (pixels, logical_to_source) = level
        .as_ref()
        .map_or((source, Affine::IDENTITY), |(level, image_to_level)| {
          (level.as_ref(), *image_to_level)
        });

      canvas.overlay_sampled_pixmap(
        pixels,
        Size {
          width: source.width(),
          height: source.height(),
        },
        Default::default(),
        transform,
        SamplingOptions {
          logical_to_source,
          algorithm: Default::default(),
        },
        BlendMode::Normal,
      );
    }
    (ResolvedGlyph::Outline(outline), PaintPhase::Fill) => {
      if let Some(color_layers) = outline.color_layers()
        && let Some(palette) = palette
      {
        draw_color_outline_image(
          canvas,
          outline.cache_signature(),
          color_layers,
          palette,
          color,
          transform,
        );
      } else {
        draw_mask_with_cache(
          canvas,
          outline.cache_signature(),
          outline.paths(),
          transform,
          None,
          color,
        );
      }

      if let Some(embolden) = outline.embolden() {
        GlyphPaintCtx::new(canvas, style, stroke, transform, outline)
          .draw_embolden(embolden, color);
      }
    }
    (ResolvedGlyph::Outline(outline), PaintPhase::Stroke) => {
      GlyphPaintCtx::new(canvas, style, stroke, transform, outline).draw_text_stroke();
    }
    (ResolvedGlyph::Bitmap(_), PaintPhase::Stroke) | (_, PaintPhase::Markers) => {}
  }

  Ok(())
}

fn draw_color_outline_image(
  canvas: &mut Canvas,
  glyph_signature: u64,
  color_layers: &[ResolvedColorLayer],
  palette: &ColorPalette,
  foreground_color: Color,
  transform: Affine,
) {
  let foreground_opacity = foreground_color.0[3] as f32 / 255.0;
  if foreground_opacity <= 0.0 {
    return;
  }

  let (local_transform, offset) = if transform.only_translation()
    && transform.x.abs() <= 16_777_216.0
    && transform.y.abs() <= 16_777_216.0
  {
    let ix = transform.x.floor() as i32;
    let iy = transform.y.floor() as i32;
    (
      Affine::translation(transform.x - ix as f32, transform.y - iy as f32),
      (ix, iy),
    )
  } else {
    (transform, (0, 0))
  };

  let mut key_buf = [0u8; 37];
  key_buf[0] = b'C';
  key_buf[1..9].copy_from_slice(&glyph_signature.to_le_bytes());
  key_buf[13..17].copy_from_slice(&local_transform.a.to_bits().to_le_bytes());
  key_buf[17..21].copy_from_slice(&local_transform.b.to_bits().to_le_bytes());
  key_buf[21..25].copy_from_slice(&local_transform.c.to_bits().to_le_bytes());
  key_buf[25..29].copy_from_slice(&local_transform.d.to_bits().to_le_bytes());
  key_buf[29..33].copy_from_slice(&local_transform.x.to_bits().to_le_bytes());
  key_buf[33..37].copy_from_slice(&local_transform.y.to_bits().to_le_bytes());

  for (layer_index, layer) in color_layers.iter().enumerate() {
    let Some(color) = layer.color(Some(palette), foreground_color) else {
      continue;
    };

    key_buf[9..13].copy_from_slice(&(layer_index as u32).to_le_bytes());
    let key = xxh3_64(&key_buf);
    canvas.draw_cached_mask(key, offset, color, BlendMode::Normal, || {
      render_mask(&layer.paths, Some(local_transform), None, None)
    });
  }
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

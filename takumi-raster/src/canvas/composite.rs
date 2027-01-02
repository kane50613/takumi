//! A shape on the destination grid. Paint supplies pixels, coverage and clip limit where they land.
use super::{
  GradientRows, MASK_RUN, MaskView, PaintSource, SamplingOptions,
  blit::{HighpBlend, RowBlend, active_span},
  paint_source::RowSource,
  whole_pixel_translation,
};
use crate::{
  Placement,
  int_rect::IntRect,
  mul_div_255,
  pixmap::{PixmapMut, PixmapRef},
  resources::image_buffer::premultiplied_or_transparent,
  sampler::{Bilerp, ScaledRows, interpolate},
  shader::{ShadedPixel, Shader},
  source_over::{
    composite_premultiplied_over, composite_premultiplied_over_color,
    composite_scaled_color_over_run, scale_premultiplied_pixel,
  },
  style::BlendMode,
};
use std::ops::Range;
use takumi_core::geometry::{Point, Rect};

pub(crate) enum Paint<'a> {
  Solid([u8; 4]),
  Glyph([u8; 4]),
  #[cfg(feature = "svg")]
  Shader(&'a Shader<'a>),
  Image(PaintSource<'a>, SamplingOptions),
  Layer(PixmapRef<'a>, u8),
  Tile(PaintSource<'a>, Option<IntRect>),
}

#[derive(Clone, Copy)]
pub(crate) struct Fill<'a> {
  pub placement: Placement,
  pub coverage: Option<&'a [u8]>,
  pub clip: Option<MaskView<'a>>,
  pub mode: BlendMode,
}

/// The slice of a canvas row inside the clip, indexed from the visible part of the shape.
struct Row<'a> {
  dst: &'a mut [[u8; 4]],
  offset: usize,
  shape: Option<&'a [u8]>,
  clip: Option<&'a [u8]>,
}

impl<'a> Fill<'a> {
  #[optimize(speed)]
  pub(crate) fn paint(self, target: &mut PixmapMut<'_>, paint: Paint<'_>) {
    let p = self.placement;
    let area = match &paint {
      Paint::Tile(_, Some(part)) => Placement {
        left: part.left,
        top: part.top,
        width: part.width(),
        height: part.height(),
      }
      .translate(p.left, p.top),
      _ => p,
    };
    let Some(bounds) = area.clamp_to(target.size()) else {
      return;
    };
    if self.coverage.is_some_and(<[u8]>::is_empty) {
      return;
    }
    let mode = self.mode;
    let glyph = matches!(paint, Paint::Glyph(_));
    let rows = match paint {
      Paint::Glyph(color)
      | Paint::Solid(color)
      | Paint::Tile(PaintSource::Color(color, _), _)
      | Paint::Image(PaintSource::Color(color, _), _) => {
        if color[3] == 0 {
          return;
        }
        if mode == BlendMode::Normal {
          return self.walk(target, bounds, |_, row| {
            if glyph {
              row.glyph(color);
            } else {
              row.solid(color);
            }
          });
        }
        RowSource::Constant(color)
      }
      Paint::Layer(image, alpha) => {
        return self.copy(target, bounds, image, -p.left, -p.top, alpha);
      }
      Paint::Tile(PaintSource::Pixmap(image), _) => {
        return self.copy(target, bounds, image, -p.left, -p.top, 255);
      }
      #[cfg(feature = "svg")]
      Paint::Shader(Shader::Solid(color)) if self.clip.is_none() => {
        return self.walk(target, bounds, |_, row| row.solid(*color));
      }
      #[cfg(feature = "svg")]
      Paint::Shader(shader) => {
        return self.shader(target, bounds, shader, Point::new(p.left, p.top));
      }
      Paint::Tile(PaintSource::Gradient(tile), None) if mode == BlendMode::Normal => {
        return self.shader(target, bounds, &tile.shader, tile.origin);
      }
      Paint::Tile(source, _) => {
        source.rows((bounds.left - self.placement.left) as u32, bounds.width)
      }
      Paint::Image(source, sampling) => {
        return self.paint_image(target, bounds, source, sampling);
      }
    };
    self.paint_rows(target, bounds, rows);
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn paint_rows(self, target: &mut PixmapMut<'_>, bounds: Placement, mut rows: RowSource<'_>) {
    let width = bounds.width as usize;
    let mode = self.mode;
    let mut buffer = vec![[0; 4]; width];
    let mut merged = Vec::new();
    self.walk(target, bounds, |y, row| {
      rows.fill((y - self.placement.top) as u32, &mut buffer);
      row.blend(&mode, &buffer, &mut merged);
    });
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  fn paint_image(
    self,
    target: &mut PixmapMut<'_>,
    bounds: Placement,
    source: PaintSource<'_>,
    sampling: SamplingOptions,
  ) {
    let p = self.placement;
    let width = bounds.width as usize;
    let mode = self.mode;
    let transform = sampling.logical_to_source;
    if mode == BlendMode::Normal
      && self.coverage.is_some()
      && let PaintSource::Pixmap(image) = source
      && let Some(offset) = whole_pixel_translation(transform)
    {
      let dx = offset.x as i32;
      let dy = offset.y as i32;
      let Some(visible) = Placement::from_bounds(
        bounds.left.max(dx.saturating_neg()),
        bounds.top.max(dy.saturating_neg()),
        bounds
          .right()
          .min((image.width() as i32).saturating_sub(dx)),
        bounds
          .bottom()
          .min((image.height() as i32).saturating_sub(dy)),
      ) else {
        return;
      };
      return self.copy(target, visible, image, dx, dy, 255);
    }
    let mut raster = None;
    let mut buffer = Vec::new();
    let mut merged = Vec::new();
    let source = source.resolve_for_sampling(
      || self.sampled_pixels(bounds),
      sampling.algorithm,
      &mut raster,
    );
    let local = self.coverage.is_none();
    let (left, top) = if local { (0, 0) } else { (p.left, p.top) };
    let bilerp = Bilerp::for_draw(
      Rect::from_xywh(left as f32, top as f32, p.width as f32, p.height as f32),
      transform,
    );
    let x = if local {
      (bounds.left - self.placement.left) as f32
    } else {
      bounds.left as f32
    } + 0.5;
    let mut scaled = ScaledRows::new(source, transform, sampling.algorithm, bilerp, x, width);
    buffer.resize(width, [0; 4]);
    self.walk(target, bounds, |y, row| {
      let y = if local { y - self.placement.top } else { y } as f32 + 0.5;
      if let Some(scaled) = &mut scaled {
        scaled.fill(y, &mut buffer);
      } else {
        let start = transform.transform_point(x, y);
        match source {
          PaintSource::Pixmap(image)
            if sampling.algorithm != crate::style::ImageScalingAlgorithm::Pixelated =>
          {
            row.sample(&mut buffer, transform, start, |u, v| {
              bilerp.sample(image.pixels(), image.width(), image.height(), u, v)
            });
          }
          _ => row.sample(&mut buffer, transform, start, |u, v| {
            interpolate(source, sampling.algorithm, bilerp, u, v).unwrap_or_default()
          }),
        }
      }
      row.sampled(mode, &mut buffer, &mut merged);
    });
  }

  fn copy(
    self,
    target: &mut PixmapMut<'_>,
    bounds: Placement,
    image: PixmapRef<'_>,
    dx: i32,
    dy: i32,
    alpha: u8,
  ) {
    let mut scaled = Vec::new();
    let mut merged = Vec::new();
    self.walk(target, bounds, |y, row| {
      let start = (y + dy) as usize * image.width() as usize + (bounds.left + dx) as usize;
      let mut src = &image.pixels()[start..][..bounds.width as usize];
      if alpha != 255 {
        scaled.clear();
        scaled.extend(
          src
            .iter()
            .map(|&pixel| scale_premultiplied_pixel(pixel, alpha)),
        );
        src = &scaled;
      }
      row.blend(&self.mode, src, &mut merged)
    });
  }

  fn shape(self, bounds: Placement, y: i32) -> Option<&'a [u8]> {
    let coverage = self.coverage?;
    let start = (y - self.placement.top) as usize * self.placement.width as usize
      + (bounds.left - self.placement.left) as usize;
    Some(&coverage[start..][..bounds.width as usize])
  }

  fn sampled_pixels(self, bounds: Placement) -> u64 {
    if self.coverage.is_none() {
      return u64::from(bounds.width) * u64::from(bounds.height);
    }
    (bounds.top..bounds.bottom())
      .map(|y| {
        self
          .shape(bounds, y)
          .map_or(0, |a| active_span(a).len() as u64)
      })
      .sum()
  }

  /// All paints address the same destination, shape and clip slices.
  #[inline]
  #[optimize(speed)]
  fn walk(self, target: &mut PixmapMut<'_>, bounds: Placement, mut draw: impl FnMut(i32, Row<'_>)) {
    let stride = target.width();
    let pixels = target.pixels_mut();
    let width = bounds.width as usize;
    for y in bounds.top..bounds.bottom() {
      let (offset, clip) = match self.clip {
        None => (0, None),
        Some(view) => {
          let (first, alpha) = view.covered(y, bounds.left, width);
          if alpha.is_empty() {
            continue;
          }
          (first, Some(alpha))
        }
      };
      let len = clip.map_or(width, <[u8]>::len);
      let start = y as usize * stride as usize + bounds.left as usize + offset;
      let shape = self.shape(bounds, y).map(|a| &a[offset..][..len]);
      // A fully covered row has exactly the same pixels as an unmasked fill.
      let full = |alpha: &[u8]| {
        let (runs, tail) = alpha.as_chunks::<MASK_RUN>();
        runs.iter().all(|run| u64::from_ne_bytes(*run) == u64::MAX)
          && tail.iter().all(|&a| a == 255)
      };
      let (shape, clip) = if len == width && shape.is_none_or(full) && clip.is_none_or(full) {
        (None, None)
      } else {
        (shape, clip)
      };
      draw(
        y,
        Row {
          dst: &mut pixels[start..][..len],
          offset,
          shape,
          clip,
        },
      );
    }
  }

  fn shader(
    self,
    target: &mut PixmapMut<'_>,
    bounds: Placement,
    shader: &Shader,
    mut origin: Point<i32>,
  ) {
    origin.x += bounds.left - self.placement.left;
    if self.mode == BlendMode::Normal
      && self.coverage.is_none()
      && self.clip.is_none()
      && shader.is_opaque()
    {
      let rows = GradientRows::new(shader, origin, bounds.width, bounds.height);
      return self.walk(target, bounds, |y, row| {
        rows.fill((y - self.placement.top) as u32, 0, row.dst)
      });
    }
    if shader.draws_in_highp(self.mode) {
      self.shade(
        target,
        bounds,
        shader,
        origin,
        HighpBlend {
          mode: self.mode,
          dithered: shader.dithers(),
        },
      );
    } else {
      self.shade(target, bounds, shader, origin, self.mode);
    }
  }

  #[optimize(speed)]
  fn shade<B: RowBlend>(
    self,
    target: &mut PixmapMut<'_>,
    bounds: Placement,
    shader: &Shader,
    origin: Point<i32>,
    blend: B,
  ) where
    B::Pixel: ShadedPixel,
  {
    let rows = GradientRows::<B::Pixel>::new(shader, origin, bounds.width, bounds.height);
    let mut buffer = vec![B::Pixel::default(); bounds.width as usize];
    let mut merged = Vec::new();
    self.walk(target, bounds, |y, row| {
      let y = (y - self.placement.top) as u32;
      if let Some(alpha) = row.shape.or(row.clip) {
        for span in covered_spans(alpha) {
          let start = row.offset + span.start;
          let pixels = rows.span(y, start..start + span.len(), &mut buffer);
          let coverage = row.coverage(alpha, span.start, span.end, &mut merged);
          blend.blend_row_masked(&mut row.dst[span], pixels, coverage);
        }
      } else {
        blend.blend_row(row.dst, rows.span(y, 0..bounds.width as usize, &mut buffer));
      }
    });
  }
}

impl Row<'_> {
  fn coverage<'b>(
    &self,
    alpha: &'b [u8],
    start: usize,
    end: usize,
    merged: &'b mut Vec<u8>,
  ) -> &'b [u8] {
    let alpha = &alpha[start..end];
    if self.shape.is_some()
      && let Some(clip) = self.clip
    {
      merged.clear();
      merged.extend(
        alpha
          .iter()
          .zip(&clip[start..end])
          .map(|(&a, &b)| mul_div_255(a, b)),
      );
      merged
    } else {
      alpha
    }
  }

  fn blend<B: RowBlend>(self, blend: &B, source: &[B::Pixel], merged: &mut Vec<u8>) {
    let src = &source[self.offset..][..self.dst.len()];
    if let Some(alpha) = self.shape.or(self.clip) {
      let alpha = self.coverage(alpha, 0, self.dst.len(), merged);
      blend.blend_row_masked(self.dst, src, alpha);
    } else {
      blend.blend_row(self.dst, src);
    }
  }

  #[optimize(speed)]
  fn sample(
    &self,
    buffer: &mut [[u8; 4]],
    transform: crate::style::Affine,
    (mut u, mut v): (f32, f32),
    at: impl Fn(f32, f32) -> [u8; 4],
  ) {
    let mask = self.shape.or(self.clip);
    let span = mask.map_or(0..self.dst.len(), active_span);
    // Walk past clear pixels too. Multiplication rounds differently.
    for _ in 0..self.offset + span.start {
      u += transform.a;
      v += transform.b;
    }

    for i in span {
      if mask.is_none_or(|a| a[i] != 0) {
        buffer[self.offset + i] = at(u, v);
      }
      u += transform.a;
      v += transform.b;
    }
  }

  fn sampled(mut self, mode: BlendMode, source: &mut [[u8; 4]], merged: &mut Vec<u8>) {
    // A sampled source-over scales by shape and clip separately, rounding after each.
    if mode == BlendMode::Normal
      && self.clip.is_some()
      && let Some(shape) = self.shape.take()
    {
      for (pixel, &a) in source[self.offset..].iter_mut().zip(shape) {
        *pixel = scale_premultiplied_pixel(*pixel, a);
      }
    }
    self.blend(&mode, source, merged);
  }

  #[optimize(speed)]
  fn glyph(self, color: [u8; 4]) {
    // Each byte has a spare byte above it for the product. Shifting by 24 puts
    // green and alpha above red and blue, with alpha in the highest lane.
    const CHANNELS: u64 = 0x00ff_00ff_00ff_00ff;
    fn widen(pixel: [u8; 4]) -> u64 {
      let bits = u64::from(u32::from_le_bytes(pixel));
      (bits | bits << 24) & CHANNELS
    }
    fn scale(channels: u64, alpha: u8) -> u64 {
      let v = channels * u64::from(alpha) + 0x0080_0080_0080_0080;
      ((v + ((v >> 8) & CHANNELS)) >> 8) & CHANNELS
    }
    #[inline(always)]
    fn blend_unclipped(dst: &mut [[u8; 4]], mask: &[u8], color: [u8; 4], ink: u64) {
      for (pixel, &alpha) in dst.iter_mut().zip(mask) {
        if alpha == 0 {
          continue;
        }
        if alpha == 255 && color[3] == 255 {
          *pixel = color;
          continue;
        }
        let source = scale(ink, alpha);
        let opacity = (source >> 48) as u8;
        if opacity != 0 {
          let below = if pixel[3] == 0 { 0 } else { widen(*pixel) };
          let result = source + scale(below, 255 - opacity);
          *pixel = ((result | result >> 24) as u32).to_le_bytes();
        }
      }
    }

    let ink = widen(color);
    let Some(mask) = self.shape.or(self.clip) else {
      return self.solid(color);
    };
    if let Some(clip) = self.clip.filter(|_| self.shape.is_some()) {
      for ((pixel, &alpha), &coverage) in self.dst.iter_mut().zip(mask).zip(clip) {
        if alpha == 0 || coverage == 0 {
          continue;
        }
        let source = scale(scale(ink, alpha), coverage);
        let opacity = (source >> 48) as u8;
        if opacity != 0 {
          let below = if pixel[3] == 0 { 0 } else { widen(*pixel) };
          let result = source + scale(below, 255 - opacity);
          *pixel = ((result | result >> 24) as u32).to_le_bytes();
        }
      }
    } else {
      let (dst, tail) = self.dst.as_chunks_mut::<MASK_RUN>();
      let (runs, rest) = mask.as_chunks::<MASK_RUN>();
      for (dst, mask) in dst.iter_mut().zip(runs) {
        match u64::from_ne_bytes(*mask) {
          0 => {}
          u64::MAX if color[3] == 255 => dst.fill(color),
          _ => blend_unclipped(dst, mask, color, ink),
        }
      }
      blend_unclipped(tail, rest, color, ink);
    }
  }

  #[optimize(speed)]
  fn solid(self, color: [u8; 4]) {
    let Some(mask) = self.shape.or(self.clip) else {
      return composite_premultiplied_over_color(self.dst, premultiplied_or_transparent(color));
    };
    let clip = self.clip.filter(|_| self.shape.is_some());
    let (dst, tail) = self.dst.as_chunks_mut::<MASK_RUN>();
    let (runs, rest) = mask.as_chunks::<MASK_RUN>();
    if let Some(clip) = clip {
      let blend = |dst: &mut [[u8; 4]], mask: &[u8], clip: &[u8]| {
        for ((pixel, &alpha), &coverage) in dst.iter_mut().zip(mask).zip(clip) {
          let source = scale_premultiplied_pixel(color, alpha);
          composite_premultiplied_over(pixel, scale_premultiplied_pixel(source, coverage));
        }
      };
      let (clips, last) = clip.as_chunks::<MASK_RUN>();
      for ((dst, mask), clip) in dst.iter_mut().zip(runs).zip(clips) {
        match (u64::from_ne_bytes(*mask), u64::from_ne_bytes(*clip)) {
          (0, _) | (_, 0) => {}
          (u64::MAX, u64::MAX) if color[3] == 255 => dst.fill(color),
          _ => blend(dst, mask, clip),
        }
      }
      blend(tail, rest, last);
    } else {
      for (dst, mask) in dst.iter_mut().zip(runs) {
        match u64::from_ne_bytes(*mask) {
          0 => {}
          u64::MAX if color[3] == 255 => dst.fill(color),
          _ => composite_scaled_color_over_run(dst, mask, color),
        }
      }
      for (pixel, &alpha) in tail.iter_mut().zip(rest) {
        composite_premultiplied_over(pixel, scale_premultiplied_pixel(color, alpha));
      }
    }
  }
}

/// The ranges of `alphas` that hold coverage, a [`MASK_RUN`] at a time, so a run that is clear
/// throughout drops out.
fn covered_spans(alphas: &[u8]) -> impl Iterator<Item = Range<usize>> + '_ {
  let runs = alphas.len().div_ceil(MASK_RUN);
  let clear = move |run: usize| {
    alphas[run * MASK_RUN..((run + 1) * MASK_RUN).min(alphas.len())]
      .iter()
      .all(|&alpha| alpha == 0)
  };
  let mut run = 0;

  std::iter::from_fn(move || {
    while run < runs && clear(run) {
      run += 1;
    }

    if run == runs {
      return None;
    }

    let first = run;

    while run < runs && !clear(run) {
      run += 1;
    }

    Some(first * MASK_RUN..(run * MASK_RUN).min(alphas.len()))
  })
}

#[cfg(test)]
mod scaled_rows_tests {
  use crate::pixmap::Pixmap;
  use takumi_core::geometry::Size;

  use super::*;
  use crate::style::{Affine, ImageScalingAlgorithm};

  fn source() -> Pixmap {
    let mut source = Pixmap::new(Size::new(7, 5)).unwrap();

    for (i, pixel) in source.pixels_mut().iter_mut().enumerate() {
      let alpha = [255u8, 200, 90, 0, 255][i % 5];
      let channel = |k: usize| ((i * 37 + k * 11) % 256) as u8;
      *pixel = [
        channel(1).min(alpha),
        channel(2).min(alpha),
        channel(3).min(alpha),
        alpha,
      ];
    }

    source
  }

  fn render(scaled: bool, transform: Affine, mode: BlendMode, sparse: bool) -> Vec<u8> {
    let source = source();
    let mut canvas = Pixmap::new(Size::new(40, 30)).unwrap();

    for (i, pixel) in canvas.pixels_mut().iter_mut().enumerate() {
      *pixel = [0, (i % 100) as u8, 20, 120];
    }

    let mask: Vec<u8> = (0usize..36 * 26)
      .map(|i| match i % 7 {
        _ if sparse && (i % 36).abs_diff(i / 36 * 4) > 2 => 0,
        0 => 0,
        1 => 128,
        2 => 17,
        _ => 255,
      })
      .collect();
    let placement = Placement {
      left: 2,
      top: 3,
      width: 36,
      height: 26,
    };

    let sampling = SamplingOptions {
      logical_to_source: transform,
      algorithm: ImageScalingAlgorithm::Auto,
    };
    if scaled {
      Fill {
        placement,
        coverage: Some(&mask),
        clip: None,
        mode,
      }
      .paint(
        &mut canvas.as_mut(),
        Paint::Image(source.as_ref().into(), sampling),
      );
    } else {
      let bilerp = Bilerp::for_draw(Rect::from_xywh(2.0, 3.0, 36.0, 26.0), transform);
      for (j, alphas) in mask.as_chunks::<36>().0.iter().enumerate() {
        let (mut u, mut v) = transform.transform_point(2.5, j as f32 + 3.5);
        for (i, &a) in alphas.iter().enumerate() {
          if let Some(src) = interpolate(source.as_ref().into(), sampling.algorithm, bilerp, u, v) {
            crate::blend::blend_premultiplied_pixel_covered(
              &mut canvas.pixels_mut()[(j + 3) * 40 + 2 + i],
              src,
              a,
              mode,
            );
          }
          u += transform.a;
          v += transform.b;
        }
      }
    }
    canvas.data().to_vec()
  }

  #[test]
  fn scaled_rows_match_per_pixel_sampling() {
    for (a, d, x, y) in [
      (0.19, 0.17, 0.0, 0.0),
      (0.5, 0.25, -0.3, 0.7),
      (1.0, 1.0, 0.5, 0.5),
      (0.999, 0.31, 3.2, -1.1),
      (0.0625, 0.9, 1.0, 1.0),
      (-0.5, 0.75, 6.0, 0.0),
      (0.4, -0.3, 0.0, 4.5),
    ] {
      let transform = Affine {
        a,
        b: 0.0,
        c: 0.0,
        d,
        x,
        y,
      };

      for mode in [BlendMode::Normal, BlendMode::Multiply] {
        for sparse in [false, true] {
          assert_eq!(
            render(true, transform, mode, sparse),
            render(false, transform, mode, sparse),
            "a={a} d={d} x={x} y={y} mode={mode:?} sparse={sparse}"
          );
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::pixmap::{Mask, Pixmap};
  use takumi_core::geometry::{Point, Size};

  use super::{Fill, MASK_RUN, MaskView, Paint, scale_premultiplied_pixel};
  use crate::{Placement, style::BlendMode, testing::noise};

  /// Coverage that runs empty or full, as glyph and clip masks do.
  fn coverage(index: usize, salt: u32) -> u8 {
    match noise(index / 16, salt) % 4 {
      0 => 0,
      1 => u8::MAX,
      _ => noise(index, salt + 1),
    }
  }

  #[test]
  fn a_sparse_mask_samples_only_around_its_coverage() {
    let placement = Placement {
      left: 0,
      top: 0,
      width: 64,
      height: 64,
    };
    let bounds = placement;
    let count = |mask: &[u8]| {
      Fill {
        placement,
        coverage: Some(mask),
        clip: None,
        mode: BlendMode::Normal,
      }
      .sampled_pixels(bounds)
    };
    let mut mask = vec![0; 64 * 64];

    assert_eq!(count(&mask), 0);
    mask[64 * 30 + 20] = 1;
    assert_eq!(count(&mask), MASK_RUN as u64);
    mask.fill(1);
    assert_eq!(count(&mask), 64 * 64);
  }

  #[test]
  fn constant_runs_match_the_pixel_path() {
    let canvas = Size::new(23, 17);
    let clip = Mask::from_vec(
      (0..20 * 15).map(|index| coverage(index, 7)).collect(),
      Pixmap::checked_size(20, 15).unwrap(),
    )
    .unwrap();

    for (case, (left, top)) in [(0, 0), (-3, 2), (5, -4), (9, 6)].into_iter().enumerate() {
      let placement = Placement {
        left,
        top,
        width: 16,
        height: 12,
      };

      let mask: Vec<u8> = (0..16 * 12).map(|index| coverage(index, 3)).collect();
      let alpha = if case % 2 == 0 { u8::MAX } else { 200 };
      let color = [noise(case, 1), noise(case, 2), 40, alpha].map(|channel| channel.min(alpha));
      let view = MaskView {
        mask: &clip,
        origin: Point { x: 2, y: 1 },
        canvas_origin: Point { x: 0, y: 0 },
      };
      let canvas_pixels = (canvas.width * canvas.height) as usize;
      // Every fifth pixel is transparent but keeps colour, which only an exact path leaves alone.
      let dst: Vec<[u8; 4]> = (0..canvas_pixels)
        .map(|index| {
          let [red, green, blue, alpha] = [0, 1, 2, 3].map(|lane| noise(index * 4 + lane, 5));

          [
            red,
            green,
            blue,
            if index.is_multiple_of(5) { 0 } else { alpha },
          ]
        })
        .collect();

      for clip in [None, Some(view)] {
        let mut expected = dst.clone();
        let mut actual = Pixmap::new(canvas).unwrap();
        actual.pixels_mut().copy_from_slice(&dst);
        let fill = Fill {
          placement,
          coverage: Some(&mask),
          clip,
          mode: BlendMode::Normal,
        };
        fill.paint(&mut actual.as_mut(), Paint::Solid(color));
        let mut glyph = Pixmap::new(canvas).unwrap();
        glyph.pixels_mut().copy_from_slice(&dst);
        fill.paint(&mut glyph.as_mut(), Paint::Glyph(color));
        assert_eq!(glyph.pixels(), actual.pixels(), "glyph {case}");
        for (i, pixel) in expected.iter_mut().enumerate() {
          let (x, y) = ((i % 23) as i32, (i / 23) as i32);
          if (left..left + 16).contains(&x) && (top..top + 12).contains(&y) {
            let a = mask[((y - top) * 16 + x - left) as usize];
            let b = clip.map_or(255, |clip| {
              clip.covered(y, x, 1).1.first().copied().unwrap_or(0)
            });
            let src = scale_premultiplied_pixel(scale_premultiplied_pixel(color, a), b);
            crate::source_over::composite_premultiplied_over(pixel, src);
          }
        }
        assert_eq!(actual.pixels(), expected, "case {case}");
      }
    }
  }
}

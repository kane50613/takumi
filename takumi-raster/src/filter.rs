use std::{iter::successors, sync::Arc};

use crate::pixmap::{Pixmap, PixmapMut, PixmapRef};
#[cfg(feature = "rayon")]
use rayon::prelude::*;
use smallvec::SmallVec;
#[cfg(feature = "svg")]
use takumi_core::{Error, style::FilterReference};
use takumi_core::{
  filter::{ColorMatrix, ColorMatrixChain},
  geometry::{CoverageMask, Point, Rect, Size},
  paint::compose_transfer_table,
};

#[cfg(feature = "svg")]
use crate::svg::apply_svg_filter;
use crate::{
  BlurType, BorderProperties, Canvas, MASK_RUN, PaintSource, Placement, RenderContext, Result,
  SizedShadow, apply_blur_rgba_bytes, blur_alpha_region_bytes, blur_rgba_mirrored_region_bytes,
  canvas::{
    blit_paint_source_translation, cull_bounds, render_cached_mask, render_mask, render_rect_mask,
  },
  checked_area,
  matrix::map_rect,
  mul_div_255,
  resources::image_buffer::{demultiply_pixel, premultiply_pixel},
  simd,
  style::{
    Affine, BlendMode, Color, Filter, FilterCategory, SizingContext, TransferChannel, TransferTable,
  },
};

/// Filter prepared for batch execution
enum PreparedFilter {
  Matrices(ColorMatrixChain),
  RgbLut(Box<TransferTable>),
  AlphaLut(Box<TransferTable>),
}

/// A plan fusing consecutive transfer tables into one lookup per channel.
fn prepare_pixel_filters(filters: &[&Filter]) -> SmallVec<[PreparedFilter; 4]> {
  let mut prepared: SmallVec<[PreparedFilter; 4]> = SmallVec::new();
  let mut pending_rgb: Option<TransferTable> = None;
  let mut pending_alpha: Option<TransferTable> = None;

  for &filter in filters {
    match filter.transfer_table() {
      Some(TransferChannel::Rgb(table)) => match &mut pending_rgb {
        Some(existing) => compose_transfer_table(existing, &table),
        slot @ None => *slot = Some(table),
      },
      Some(TransferChannel::Alpha(table)) => match &mut pending_alpha {
        Some(existing) => compose_transfer_table(existing, &table),
        slot @ None => *slot = Some(table),
      },
      None => {
        if let Some(table) = pending_rgb.take() {
          prepared.push(PreparedFilter::RgbLut(Box::new(table)));
        }
        if let Some(table) = pending_alpha.take() {
          prepared.push(PreparedFilter::AlphaLut(Box::new(table)));
        }
        if let Some(matrix) = ColorMatrix::from_filter(filter) {
          match prepared.last_mut() {
            Some(PreparedFilter::Matrices(chain)) => chain.push(matrix),
            _ => {
              let mut chain = ColorMatrixChain::default();

              chain.push(matrix);
              prepared.push(PreparedFilter::Matrices(chain));
            }
          }
        }
      }
    }
  }

  if let Some(table) = pending_rgb {
    prepared.push(PreparedFilter::RgbLut(Box::new(table)));
  }
  if let Some(table) = pending_alpha {
    prepared.push(PreparedFilter::AlphaLut(Box::new(table)));
  }

  prepared
}

/// Runs `prepared` pixel filters over a chunk of up to 64 straight-alpha pixels.
#[inline]
fn apply_prepared_straight(chunk: &mut [[u8; 4]], prepared: &[PreparedFilter]) {
  for p in prepared {
    match p {
      PreparedFilter::Matrices(chain) => chain.apply_rgba8_chunk(chunk),
      PreparedFilter::RgbLut(t) => {
        for pixel in chunk.iter_mut() {
          pixel[0] = t[pixel[0] as usize];
          pixel[1] = t[pixel[1] as usize];
          pixel[2] = t[pixel[2] as usize];
        }
      }
      PreparedFilter::AlphaLut(t) => {
        for pixel in chunk.iter_mut() {
          pixel[3] = t[pixel[3] as usize];
        }
      }
    }
  }
}

/// Applies `prepared` pixel filters over a slice of premultiplied RGBA pixels in 64-pixel chunks.
fn apply_prepared_slice(
  pixels: &mut [[u8; 4]],
  prepared: &[PreparedFilter],
  preserves_alpha: bool,
) {
  for chunk in pixels.chunks_mut(64) {
    let mut or_a = 0u8;
    let mut and_a = u8::MAX;
    for px in chunk.iter() {
      or_a |= px[3];
      and_a &= px[3];
    }

    if or_a == 0 {
      continue;
    }

    if and_a == u8::MAX {
      apply_prepared_straight(chunk, prepared);
      if !preserves_alpha {
        for px in chunk.iter_mut() {
          if px[3] != u8::MAX {
            *px = premultiply_pixel(*px);
          }
        }
      }
      continue;
    }

    // Mixed alpha chunk: track which lanes were originally transparent so we leave them untouched.
    let mut zero_mask = 0u64;
    let mut saved_zeros = [[0u8; 4]; 64];
    for (i, px) in chunk.iter_mut().enumerate() {
      let a = px[3];
      if a == 0 {
        zero_mask |= 1u64 << i;
        saved_zeros[i] = *px;
      } else if a != u8::MAX {
        demultiply_pixel(px);
      }
    }

    apply_prepared_straight(chunk, prepared);

    for (i, px) in chunk.iter_mut().enumerate() {
      if (zero_mask & (1u64 << i)) != 0 {
        *px = saved_zeros[i];
      } else if px[3] != u8::MAX {
        *px = premultiply_pixel(*px);
      }
    }
  }
}

/// Applies batched pixel filters in a single pass over the image
fn apply_batched_pixel_filters(data: &mut [u8], filters: &[&Filter]) {
  if filters.is_empty() {
    return;
  }

  let prepared = prepare_pixel_filters(filters);
  if prepared.is_empty() {
    return;
  }

  let preserves_alpha = prepared.iter().all(|p| match p {
    PreparedFilter::Matrices(chain) => chain.preserves_alpha(),
    PreparedFilter::RgbLut(_) => true,
    PreparedFilter::AlphaLut(_) => false,
  });

  let pixels = bytemuck::cast_slice_mut::<u8, [u8; 4]>(data);

  #[cfg(feature = "rayon")]
  if pixels.len() >= 65_536 {
    pixels.par_chunks_mut(16_384).for_each(|band| {
      apply_prepared_slice(band, &prepared, preserves_alpha);
    });
    return;
  }

  apply_prepared_slice(pixels, &prepared, preserves_alpha);
}

/// Draws the premultiplied `dst` over a shadow pixel of colour `under_rgb` and coverage
/// `under_alpha`, as source-over does.
#[inline(always)]
fn composite_pixel_under(dst: &mut [u8], under_rgb: [u8; 3], under_alpha: u8) {
  if under_alpha == 0 || dst[3] == 255 {
    return;
  }

  let uncovered = 255 - dst[3];

  for (channel, color) in dst.iter_mut().zip(under_rgb) {
    let under = mul_div_255(color, under_alpha);

    *channel = channel.saturating_add(mul_div_255(under, uncovered));
  }
  dst[3] = dst[3].saturating_add(mul_div_255(under_alpha, uncovered));
}

fn find_nonzero_rgba_bounds(pixels: &[[u8; 4]], width: u32, height: u32) -> Option<Placement> {
  let mut min_x = width;
  let mut min_y = height;
  let mut max_x = 0;
  let mut max_y = 0;

  for (y, row) in pixels
    .chunks_exact(width as usize)
    .take(height as usize)
    .enumerate()
  {
    let Some(first) = row.iter().position(|pixel| pixel[3] != 0) else {
      continue;
    };

    let last = row.iter().rposition(|pixel| pixel[3] != 0).unwrap_or(first);
    min_x = min_x.min(first as u32);
    max_x = max_x.max(last as u32);
    min_y = min_y.min(y as u32);
    max_y = y as u32;
  }

  (min_x < width).then(|| Placement {
    left: min_x as i32,
    top: min_y as i32,
    width: max_x - min_x + 1,
    height: max_y - min_y + 1,
  })
}

fn mask_bounds(mask: &[u8], width: u32, height: u32) -> Option<Placement> {
  let mut min_x = width;
  let mut min_y = height;
  let mut max_x = 0;
  let mut max_y = 0;

  for (y, row) in mask
    .chunks_exact(width as usize)
    .take(height as usize)
    .enumerate()
  {
    let (runs, tail) = row.as_chunks::<MASK_RUN>();
    let first = if let Some(run_idx) = runs.iter().position(|run| u64::from_ne_bytes(*run) != 0) {
      run_idx * MASK_RUN + runs[run_idx].iter().position(|&a| a != 0).unwrap_or(0)
    } else if let Some(tail_idx) = tail.iter().position(|&a| a != 0) {
      runs.len() * MASK_RUN + tail_idx
    } else {
      continue;
    };

    let last = if let Some(tail_idx) = tail.iter().rposition(|&a| a != 0) {
      runs.len() * MASK_RUN + tail_idx
    } else if let Some(run_idx) = runs.iter().rposition(|run| u64::from_ne_bytes(*run) != 0) {
      run_idx * MASK_RUN + runs[run_idx].iter().rposition(|&a| a != 0).unwrap_or(0)
    } else {
      first
    };

    min_x = min_x.min(first as u32);
    max_x = max_x.max(last as u32);
    min_y = min_y.min(y as u32);
    max_y = y as u32;
  }

  (min_x < width).then(|| Placement {
    left: min_x as i32,
    top: min_y as i32,
    width: max_x - min_x + 1,
    height: max_y - min_y + 1,
  })
}

fn backdrop_filter_padding(filters: &[Filter], sizing: &SizingContext) -> i32 {
  filters
    .iter()
    .filter(|filter| !filter.is_drop_shadow())
    .map(|filter| filter.reach(sizing).ceil() as i32)
    .max()
    .unwrap_or(0)
}

/// A backdrop grown by `padding` on every side with its own pixels mirrored across its edges, so
/// a filter reads nothing from outside the element, as Chrome's mirror edge mode does.
struct MirroredRegion {
  raw: Vec<u8>,
  width: u32,
  height: u32,
  padding: u32,
}

impl MirroredRegion {
  /// Halves `padding` until `region` grown by `padding` on every side fits the pixel budget.
  fn fit_padding(region: Placement, padding: u32) -> Option<(u32, u32, usize, u32)> {
    successors(Some(padding), |&padding| {
      (padding > 0).then_some(padding / 2)
    })
    .find_map(|padding| {
      let width = region.width.checked_add(padding.checked_mul(2)?)?;
      let height = region.height.checked_add(padding.checked_mul(2)?)?;

      Some((width, height, checked_area(width, height, 4)?, padding))
    })
  }

  /// Halves `padding` until the grown region fits the pixel budget, reading rows via `row_fn`.
  fn build<'a>(
    region: Placement,
    padding: u32,
    row_fn: impl Fn(usize) -> &'a [[u8; 4]],
  ) -> Option<Self> {
    let (width, height, capacity, padding) = Self::fit_padding(region, padding)?;
    let mirror = |index: u32, size: u32| {
      let period = size as i64 * 2;
      let offset = (index as i64 - padding as i64).rem_euclid(period);

      (if offset >= size as i64 {
        period - 1 - offset
      } else {
        offset
      }) as usize
    };
    let columns: Vec<usize> = (0..width).map(|x| mirror(x, region.width)).collect();
    // The columns a row copies straight across, without mirroring.
    let straight = padding.min(width) as usize..(padding + region.width).min(width) as usize;
    let mut padded = vec![[0; 4]; capacity / 4];

    for (y, row) in padded.chunks_exact_mut(width as usize).enumerate() {
      let source = row_fn(mirror(y as u32, region.height));

      let (left, rest) = row.split_at_mut(straight.start);
      let (middle, right) = rest.split_at_mut(straight.len());

      middle.copy_from_slice(&source[columns[straight.start]..][..straight.len()]);
      for (pixel, &column) in left
        .iter_mut()
        .zip(&columns)
        .chain(right.iter_mut().zip(&columns[straight.end..]))
      {
        *pixel = source[column];
      }
    }

    let padded = padded.into_flattened();

    Some(Self {
      raw: padded,
      width,
      height,
      padding,
    })
  }

  /// Mirrors `region` directly from `pixmap` without copying `region` into a temporary buffer.
  fn from_pixmap(pixmap: PixmapRef<'_>, region: Placement, padding: u32) -> Option<Self> {
    let canvas_pixels = pixmap.pixels();
    let canvas_width = pixmap.width() as usize;
    let left = region.left as usize;
    let top = region.top as usize;
    let row_len = region.width as usize;

    Self::build(region, padding, |src_y| {
      &canvas_pixels[(top + src_y) * canvas_width + left..][..row_len]
    })
  }

  /// The bytes of the original region's row `y`.
  fn inner_row(&self, y: u32) -> &[u8] {
    let start = ((y + self.padding) * self.width + self.padding) as usize * 4;

    &self.raw[start..start + (self.width - self.padding * 2) as usize * 4]
  }
}

fn mask_backdrop_row_in_place(pixels: &mut [[u8; 4]], mask_row: &[u8]) {
  let (pixel_runs, pixel_tail) = pixels.as_chunks_mut::<MASK_RUN>();
  let (alpha_runs, alpha_tail) = mask_row.as_chunks::<MASK_RUN>();

  for (run, alphas) in pixel_runs.iter_mut().zip(alpha_runs) {
    match u64::from_ne_bytes(*alphas) {
      u64::MAX => {}
      0 => run.fill([0; 4]),
      _ => simd::scale_pixels_by_alphas(run, alphas),
    }
  }
  simd::scale_pixels_by_alphas(pixel_tail, alpha_tail);
}

fn mask_backdrop_row(output_row: &mut [u8], backdrop_row: &[u8], mask_row: &[u8]) {
  let dst_pixels = output_row.as_chunks_mut::<4>().0;
  let src_pixels = backdrop_row.as_chunks::<4>().0;
  let (dst_runs, dst_tail) = dst_pixels.as_chunks_mut::<MASK_RUN>();
  let (src_runs, src_tail) = src_pixels.as_chunks::<MASK_RUN>();
  let (alpha_runs, alpha_tail) = mask_row.as_chunks::<MASK_RUN>();

  for ((dst, src), alphas) in dst_runs.iter_mut().zip(src_runs).zip(alpha_runs) {
    match u64::from_ne_bytes(*alphas) {
      0 => dst.fill([0; 4]),
      u64::MAX => dst.copy_from_slice(src),
      _ => {
        dst.copy_from_slice(src);
        simd::scale_pixels_by_alphas(dst, alphas);
      }
    }
  }
  dst_tail.copy_from_slice(src_tail);
  simd::scale_pixels_by_alphas(dst_tail, alpha_tail);
}

pub(crate) fn apply_filters_to_pixmap<'f, F: Iterator<Item = &'f Filter>>(
  pixmap: &mut PixmapMut<'_>,
  sizing: &SizingContext,
  current_color: Color,
  filters: F,
) -> Result<()> {
  let mut pending_pixel_filters: SmallVec<[&Filter; 8]> = SmallVec::new();

  for filter in filters {
    match filter.categorize() {
      FilterCategory::Pixel(f) => pending_pixel_filters.push(f),
      FilterCategory::Complex(f) => {
        apply_batched_pixel_filters(pixmap.data_mut(), &pending_pixel_filters);
        pending_pixel_filters.clear();

        match f {
          Filter::Blur(blur) => {
            let width = pixmap.width();
            let height = pixmap.height();
            apply_blur_rgba_bytes(
              pixmap.data_mut(),
              width,
              height,
              blur.to_px(sizing, 1.0),
              BlurType::Filter,
            )?;
          }
          Filter::DropShadow(drop_shadow) => {
            let size = Size {
              width: pixmap.width() as f32,
              height: pixmap.height() as f32,
            };
            let shadow = SizedShadow::from_text_shadow(drop_shadow, sizing, current_color, size);
            apply_drop_shadow_filter(pixmap, &shadow)?;
          }
          #[cfg(feature = "svg")]
          Filter::Reference(reference) => {
            let (width, height) = (pixmap.width(), pixmap.height());
            if width > 0 && height > 0 {
              apply_svg_filter(
                pixmap.data_mut(),
                width,
                height,
                &reference.markup,
                FilterReference::ID,
              )
              .map_err(Error::ImageResolveError)?;
            }
          }
          _ => {}
        }
      }
    }
  }

  apply_batched_pixel_filters(pixmap.data_mut(), &pending_pixel_filters);

  Ok(())
}

/// A filtered backdrop ready to paint inside its effect layer.
pub(crate) struct Backdrop {
  image: Pixmap,
  origin: Point<i32>,
}

enum BackdropMask {
  /// Whole-pixel axis-aligned rectangle where every pixel inside `region` has alpha 255.
  OpaqueRect,
  Owned(CoverageMask),
  Shared(CoverageMask<Arc<Vec<u8>>>),
}

impl BackdropMask {
  fn as_slice(&self) -> Option<(&[u8], Placement)> {
    match self {
      Self::OpaqueRect => None,
      Self::Owned(mask) => Some((&mask.alpha, mask.placement)),
      Self::Shared(mask) => Some((&mask.alpha, mask.placement)),
    }
  }
}

impl Backdrop {
  /// Filters the parent canvas through the element's border box.
  pub(crate) fn new(
    canvas: &Canvas,
    border: BorderProperties,
    layout_size: Size<f32>,
    transform: Affine,
    context: &RenderContext,
  ) -> Result<Option<Self>> {
    let active_filters: SmallVec<[&Filter; 8]> = context
      .style
      .misc1_data
      .backdrop_filter
      .iter()
      .filter(|filter| !filter.is_drop_shadow())
      .collect();

    if active_filters.is_empty() {
      return Ok(None);
    }

    let canvas_size = canvas.size();
    if canvas_size.width == 0 || canvas_size.height == 0 {
      return Ok(None);
    }

    let (backdrop_mask, region) = if border.is_zero()
      && let Some(rect) = map_rect(
        transform,
        Rect {
          left: 0.0,
          top: 0.0,
          right: layout_size.width,
          bottom: layout_size.height,
        },
      )
      && [rect.left, rect.top, rect.right, rect.bottom]
        .iter()
        .all(|v| v.abs() <= 32767.0)
      && rect.left == rect.left.floor()
      && rect.top == rect.top.floor()
      && rect.right == rect.right.ceil()
      && rect.bottom == rect.bottom.ceil()
      && rect.left < rect.right
      && rect.top < rect.bottom
    {
      let Some(placement) = cull_bounds(
        [
          rect.left as i32,
          rect.top as i32,
          rect.right as i32,
          rect.bottom as i32,
        ],
        Some(canvas.viewport()),
      ) else {
        return Ok(None);
      };
      let Some(region) = placement.clamp_to(canvas_size) else {
        return Ok(None);
      };
      (BackdropMask::OpaqueRect, region)
    } else if border.is_zero() {
      let mask =
        render_rect_mask(layout_size, transform, Some(canvas.viewport())).unwrap_or_else(|| {
          let mut paths = Vec::new();
          border.append_mask_commands(&mut paths, layout_size, Point::ZERO);
          render_mask(&paths, Some(transform), None, Some(canvas.viewport()))
        });
      if mask.placement.width == 0 || mask.placement.height == 0 {
        return Ok(None);
      }
      let Some(bounds) = mask_bounds(&mask.alpha, mask.placement.width, mask.placement.height)
      else {
        return Ok(None);
      };
      let Some(region) = bounds
        .translate(mask.placement.left, mask.placement.top)
        .clamp_to(canvas_size)
      else {
        return Ok(None);
      };
      (BackdropMask::Owned(mask), region)
    } else {
      let mut paths = Vec::new();
      border.append_mask_commands(&mut paths, layout_size, Point::ZERO);
      let mask = render_cached_mask(
        canvas.glyphs(),
        &paths,
        layout_size,
        transform,
        canvas.viewport(),
      );
      if mask.placement.width == 0 || mask.placement.height == 0 {
        return Ok(None);
      }
      let Some(bounds) = mask_bounds(&mask.alpha, mask.placement.width, mask.placement.height)
      else {
        return Ok(None);
      };
      let Some(region) = bounds
        .translate(mask.placement.left, mask.placement.top)
        .clamp_to(canvas_size)
      else {
        return Ok(None);
      };
      (BackdropMask::Shared(mask), region)
    };

    let Some(size) = Pixmap::checked_size(region.width, region.height) else {
      return Ok(None);
    };
    let Some(len) = checked_area(region.width, region.height, 4) else {
      return Ok(None);
    };

    // Fast path: pixel-only filters or a single blur surrounded by optional pixel filters.
    let mut complex_count = 0usize;
    let mut single_blur_index = None;
    for (idx, filter) in active_filters.iter().enumerate() {
      if matches!(filter.categorize(), FilterCategory::Complex(_)) {
        complex_count += 1;
        if matches!(filter, Filter::Blur(_)) {
          single_blur_index = Some(idx);
        }
      }
    }

    let raw = if complex_count == 0 {
      let mut raw = canvas.read_region(region);
      apply_batched_pixel_filters(&mut raw, &active_filters);
      Self::apply_mask_in_place(&mut raw, region, &backdrop_mask);
      raw
    } else if complex_count == 1
      && let Some(blur_idx) = single_blur_index
      && let Filter::Blur(blur) = active_filters[blur_idx]
    {
      let requested_padding =
        backdrop_filter_padding(&context.style.misc1_data.backdrop_filter, &context.sizing)
          .clamp(0, canvas_size.width.max(canvas_size.height) as i32) as u32;
      let Some((_, _, _, padding)) = MirroredRegion::fit_padding(region, requested_padding) else {
        return Ok(None);
      };
      let pre = &active_filters[..blur_idx];
      let post = &active_filters[blur_idx + 1..];
      let radius = blur.to_px(&context.sizing, 1.0);

      let mut raw = if pre.is_empty() {
        let pixmap = canvas.image_ref();
        blur_rgba_mirrored_region_bytes(
          pixmap.pixels(),
          pixmap.width() as usize,
          region,
          padding,
          radius,
          BlurType::Filter,
        )
      } else {
        let mut base = canvas.read_region(region);
        apply_batched_pixel_filters(&mut base, pre);
        blur_rgba_mirrored_region_bytes(
          base.as_chunks::<4>().0,
          region.width as usize,
          Placement {
            left: 0,
            top: 0,
            width: region.width,
            height: region.height,
          },
          padding,
          radius,
          BlurType::Filter,
        )
      };

      if !post.is_empty() {
        apply_batched_pixel_filters(&mut raw, post);
      }

      Self::apply_mask_in_place(&mut raw, region, &backdrop_mask);
      raw
    } else {
      // Padding past the canvas only mirrors the same pixels again, as reading past it used to stop.
      let padding =
        backdrop_filter_padding(&context.style.misc1_data.backdrop_filter, &context.sizing)
          .clamp(0, canvas_size.width.max(canvas_size.height) as i32) as u32;
      let Some(mut padded) = MirroredRegion::from_pixmap(canvas.image_ref(), region, padding)
      else {
        return Ok(None);
      };
      let Some(mut backdrop_pixmap) =
        PixmapMut::from_bytes(&mut padded.raw, Size::new(padded.width, padded.height))
      else {
        return Ok(None);
      };

      apply_filters_to_pixmap(
        &mut backdrop_pixmap,
        &context.sizing,
        context.current_color,
        active_filters.into_iter(),
      )?;

      let region_row_bytes = region.width as usize * 4;
      let mut raw = vec![0; len];
      match &backdrop_mask {
        BackdropMask::OpaqueRect => {
          for y in 0..region.height {
            let start = y as usize * region_row_bytes;
            raw[start..start + region_row_bytes].copy_from_slice(padded.inner_row(y));
          }
        }
        BackdropMask::Owned(mask) => {
          Self::copy_masked_rows(&mut raw, &padded, region, &mask.alpha, mask.placement);
        }
        BackdropMask::Shared(mask) => {
          Self::copy_masked_rows(&mut raw, &padded, region, &mask.alpha, mask.placement);
        }
      }
      raw
    };

    let Some(image) = Pixmap::from_vec(raw, size) else {
      return Ok(None);
    };
    let viewport = canvas.viewport();

    Ok(Some(Self {
      image,
      origin: Point {
        x: viewport.origin.x + region.left,
        y: viewport.origin.y + region.top,
      },
    }))
  }

  fn apply_mask_in_place(raw: &mut [u8], region: Placement, mask: &BackdropMask) {
    let Some((mask_data, placement)) = mask.as_slice() else {
      return;
    };
    let mask_offset_x = region.left - placement.left;
    let mask_offset_y = region.top - placement.top;
    let x_start = (-mask_offset_x).max(0) as usize;
    let x_end = (placement.width as i32 - mask_offset_x)
      .min(region.width as i32)
      .max(0) as usize;
    let visible_width = x_end.saturating_sub(x_start);
    let pixels = raw.as_chunks_mut::<4>().0;
    let row_len = region.width as usize;

    for (y, row) in pixels.chunks_exact_mut(row_len).enumerate() {
      let mask_y = mask_offset_y + y as i32;
      if mask_y < 0 || mask_y >= placement.height as i32 {
        row.fill([0; 4]);
        continue;
      }

      row[..x_start].fill([0; 4]);
      row[x_start + visible_width..].fill([0; 4]);

      let mask_row_start = mask_y as usize * placement.width as usize;
      let mask_start = mask_row_start + (mask_offset_x + x_start as i32) as usize;
      mask_backdrop_row_in_place(
        &mut row[x_start..x_start + visible_width],
        &mask_data[mask_start..mask_start + visible_width],
      );
    }
  }

  fn copy_masked_rows(
    raw: &mut [u8],
    padded: &MirroredRegion,
    region: Placement,
    mask_data: &[u8],
    placement: Placement,
  ) {
    let region_row_bytes = region.width as usize * 4;
    let mask_offset_x = region.left - placement.left;
    let mask_offset_y = region.top - placement.top;
    let x_start = (-mask_offset_x).max(0) as usize;
    let x_end = (placement.width as i32 - mask_offset_x)
      .min(region.width as i32)
      .max(0) as usize;
    let visible_width = x_end.saturating_sub(x_start);

    for y in 0..region.height {
      let mask_y = mask_offset_y + y as i32;
      if mask_y < 0 {
        continue;
      }
      if mask_y >= placement.height as i32 {
        break;
      }

      let start = y as usize * region_row_bytes;
      let output_row = &mut raw[start..start + region_row_bytes];
      let backdrop_row = padded.inner_row(y);
      let mask_row_start = mask_y as usize * placement.width as usize;
      let mask_start = mask_row_start + (mask_offset_x + x_start as i32) as usize;

      mask_backdrop_row(
        &mut output_row[x_start * 4..(x_start + visible_width) * 4],
        &backdrop_row[x_start * 4..(x_start + visible_width) * 4],
        &mask_data[mask_start..mask_start + visible_width],
      );
    }
  }

  /// Paints the filtered backdrop into its source layer.
  pub(crate) fn paint(self, canvas: &mut Canvas) {
    let viewport = canvas.viewport();

    canvas.with_pixmap(|pixmap| {
      blit_paint_source_translation(
        &mut pixmap.as_mut(),
        PaintSource::Pixmap(self.image.as_ref()),
        Point {
          x: (self.origin.x - viewport.origin.x) as f32,
          y: (self.origin.y - viewport.origin.y) as f32,
        },
        BlendMode::Normal,
        None,
      );
    });
  }
}

/// Applies `drop-shadow()`, its blur a standard deviation and its offset snapped as Chrome does.
fn apply_drop_shadow_filter(pixmap: &mut PixmapMut<'_>, shadow: &SizedShadow) -> Result<()> {
  let canvas_width = pixmap.width();
  let canvas_height = pixmap.height();
  if canvas_width == 0 || canvas_height == 0 {
    return Ok(());
  }

  let [sr, sg, sb, sa] = shadow.color.0;
  if sa == 0 {
    return Ok(());
  }

  let padding = BlurType::Filter.extent(shadow.blur_radius).ceil() as u32;
  let offset_x = shadow.offset_x.floor() as i32;
  let offset_y = shadow.offset_y.floor() as i32;
  let shadow_rgb = [sr, sg, sb];

  let source_pixels = pixmap.as_ref().pixels();
  let Some(source_bounds) = find_nonzero_rgba_bounds(source_pixels, canvas_width, canvas_height)
  else {
    return Ok(());
  };

  let shadow_width = source_bounds
    .width
    .saturating_add(padding.saturating_mul(2));
  let shadow_height = source_bounds
    .height
    .saturating_add(padding.saturating_mul(2));

  if checked_area(shadow_width, shadow_height, 1).is_none() {
    return Ok(());
  }

  let dest_left = source_bounds.left + offset_x - padding as i32;
  let dest_top = source_bounds.top + offset_y - padding as i32;
  let dest_right = dest_left + shadow_width as i32;
  let dest_bottom = dest_top + shadow_height as i32;

  let start_x = dest_left.max(0);
  let start_y = dest_top.max(0);
  let end_x = dest_right.min(canvas_width as i32);
  let end_y = dest_bottom.min(canvas_height as i32);
  if start_x >= end_x || start_y >= end_y {
    return Ok(());
  }

  let src_w = source_bounds.width as usize;
  let src_h = source_bounds.height as usize;
  let mut source_alpha = vec![0u8; src_w * src_h];
  let cw = canvas_width as usize;
  let left = source_bounds.left as usize;
  let top = source_bounds.top as usize;

  let raw_bytes = source_pixels.as_flattened();
  if sa == u8::MAX {
    for y in 0..src_h {
      let src_start = ((top + y) * cw + left) * 4;
      simd::extract_alpha_channel(
        &raw_bytes[src_start..src_start + src_w * 4],
        &mut source_alpha[y * src_w..(y + 1) * src_w],
      );
    }
  } else {
    for y in 0..src_h {
      let src_start = ((top + y) * cw + left) * 4;
      simd::extract_scaled_alpha_channel(
        &raw_bytes[src_start..src_start + src_w * 4],
        sa,
        &mut source_alpha[y * src_w..(y + 1) * src_w],
      );
    }
  }

  let visible_w = (end_x - start_x) as u32;
  let visible_h = (end_y - start_y) as u32;
  let shadow_alpha = blur_alpha_region_bytes(
    &source_alpha,
    Placement {
      left: padding as i32,
      top: padding as i32,
      width: source_bounds.width,
      height: source_bounds.height,
    },
    Size::new(shadow_width, shadow_height),
    Placement {
      left: start_x - dest_left,
      top: start_y - dest_top,
      width: visible_w,
      height: visible_h,
    },
    shadow.blur_radius,
    BlurType::Filter,
  );

  let canvas_pixels = pixmap.pixels_mut();
  let vis_w = visible_w as usize;
  for (row_idx, y) in (start_y..end_y).enumerate() {
    let dst_start = y as usize * cw + start_x as usize;
    let dst_row = &mut canvas_pixels[dst_start..dst_start + vis_w];
    let alpha_row = &shadow_alpha[row_idx * vis_w..(row_idx + 1) * vis_w];

    let (dst_runs, dst_tail) = dst_row.as_chunks_mut::<MASK_RUN>();
    let (alpha_runs, alpha_tail) = alpha_row.as_chunks::<MASK_RUN>();

    for (dst_run, alpha_run) in dst_runs.iter_mut().zip(alpha_runs) {
      if u64::from_ne_bytes(*alpha_run) == 0 {
        continue;
      }
      for (dst, &sa_px) in dst_run.iter_mut().zip(alpha_run) {
        if sa_px > 0 && dst[3] != u8::MAX {
          composite_pixel_under(dst, shadow_rgb, sa_px);
        }
      }
    }
    for (dst, &sa_px) in dst_tail.iter_mut().zip(alpha_tail) {
      if sa_px > 0 && dst[3] != u8::MAX {
        composite_pixel_under(dst, shadow_rgb, sa_px);
      }
    }
  }

  Ok(())
}

#[cfg(test)]
mod tests {
  use crate::{Bitmap, pixmap::PixmapMut};

  use super::*;
  use crate::{
    Fonts, RenderOptions,
    layout::node::Node,
    render,
    style::{Angle, PercentageNumber},
    viewport::Viewport,
  };

  #[test]
  fn a_shadow_under_a_clear_pixel_is_premultiplied() {
    let mut pixel = [0, 0, 0, 0];

    composite_pixel_under(&mut pixel, [255, 0, 0], 128);
    assert_eq!(pixel, [128, 0, 0, 128]);
  }

  #[test]
  fn a_shadow_fills_what_a_translucent_pixel_leaves_uncovered() {
    let mut full = [128, 128, 128, 128];
    let mut half = [128, 128, 128, 128];

    composite_pixel_under(&mut full, [255, 0, 0], 255);
    composite_pixel_under(&mut half, [255, 0, 0], 128);
    assert_eq!(full, [255, 128, 128, 255]);
    assert_eq!(half, [192, 128, 128, 192]);
  }

  #[test]
  fn a_shadow_leaves_an_opaque_pixel_alone() {
    let mut opaque = [10, 20, 30, 255];
    let mut clear = [10, 20, 30, 40];

    composite_pixel_under(&mut opaque, [255, 0, 0], 200);
    composite_pixel_under(&mut clear, [255, 0, 0], 0);
    assert_eq!(opaque, [10, 20, 30, 255]);
    assert_eq!(clear, [10, 20, 30, 40]);
  }

  #[test]
  fn a_huge_backdrop_blur_stays_within_the_canvas() {
    let node: Node = serde_json::from_str(
      r##"{"type": "container", "style": {"width": "100%", "height": "100%", "backgroundColor": "#ffffff"}, "children": [
        {"type": "container", "style": {"position": "absolute", "left": "10px", "top": "10px", "width": "40px", "height": "40px", "backdropFilter": "blur(20000px)"}, "children": []}
      ]}"##,
    )
    .unwrap();
    let fonts = Fonts::default();

    render(
      RenderOptions::builder()
        .viewport(Viewport::new((64, 64)))
        .node(node)
        .fonts(&fonts)
        .build(),
    )
    .unwrap();
  }

  #[test]
  fn mask_bounds_span_the_first_and_last_visible_pixels() {
    let bounds = |mask: &[u8]| mask_bounds(mask, 5, 3).map(|p| (p.left, p.top, p.width, p.height));
    assert_eq!(bounds(&[0; 15]), None);
    assert_eq!(bounds(&[255; 15]), Some((0, 0, 5, 3)));
    let mut single = [0u8; 15];
    single[7] = 1;
    assert_eq!(bounds(&single), Some((2, 1, 1, 1)));
    let mut corners = [0u8; 15];
    corners[0] = 9;
    corners[14] = 9;
    assert_eq!(bounds(&corners), Some((0, 0, 5, 3)));
    let mut middle_rows = [0u8; 15];
    middle_rows[6] = 3;
    middle_rows[8] = 3;
    assert_eq!(bounds(&middle_rows), Some((1, 1, 3, 1)));
  }

  #[test]
  fn test_apply_filters_lut_batching() -> Result<()> {
    let mut image = Bitmap::new(1, 1);
    image.put_pixel(0, 0, [100, 150, 200, 255]);

    let filters = [
      Filter::Brightness(PercentageNumber(1.2)),
      Filter::Invert(PercentageNumber(1.0)),
      Filter::Opacity(PercentageNumber(0.5)),
    ];

    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();
    let width = image.width();
    let height = image.height();
    let mut pixmap = PixmapMut::from_bytes(image.as_raw_mut(), Size::new(width, height)).unwrap();
    apply_filters_to_pixmap(&mut pixmap, &sizing, Color::black(), filters.iter())?;

    let pixel = image.get_pixel(0, 0);
    assert_eq!(*pixel, [68, 38, 8, 128]);

    Ok(())
  }

  #[test]
  fn invert_reads_a_semi_transparent_pixel_as_straight_alpha() {
    let mut pixel = [128, 128, 128, 128];

    apply_batched_pixel_filters(&mut pixel, &[&Filter::Invert(PercentageNumber(1.0))]);

    assert_eq!(pixel, [0, 0, 0, 128]);
  }

  #[test]
  fn brightness_keeps_a_semi_transparent_pixel_premultiplied() {
    let mut pixel = [64, 64, 64, 128];

    apply_batched_pixel_filters(&mut pixel, &[&Filter::Brightness(PercentageNumber(4.0))]);

    assert_eq!(pixel, [128, 128, 128, 128]);
  }

  #[test]
  fn hue_rotate_keeps_a_semi_transparent_pixel_premultiplied() {
    let mut pixel = [128, 0, 0, 128];

    apply_batched_pixel_filters(&mut pixel, &[&Filter::HueRotate(Angle::new(120.0))]);

    assert!(pixel[..3].iter().all(|channel| *channel <= pixel[3]));
    assert_eq!(pixel[3], 128);
  }

  #[test]
  fn drop_shadow_on_transparent_content_does_not_panic() -> Result<()> {
    let mut image = Bitmap::new(16, 16);
    let width = image.width();
    let height = image.height();
    let mut pixmap = PixmapMut::from_bytes(image.as_raw_mut(), Size::new(width, height)).unwrap();

    let shadow = SizedShadow {
      offset_x: 1.0,
      offset_y: 1.0,
      blur_radius: 1.0,
      spread_radius: 0.0,
      color: Color::black(),
    };

    apply_drop_shadow_filter(&mut pixmap, &shadow)
  }
}

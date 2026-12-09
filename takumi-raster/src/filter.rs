use std::{iter::successors, mem};

use crate::pixmap::{Pixmap, PixmapMut};
#[cfg(feature = "svg")]
use takumi_core::{Error, style::FilterReference};
use takumi_core::{
  blur::ImageBlur,
  filter::ColorMatrix,
  geometry::{CoverageMask, Point, Size},
};

#[cfg(feature = "svg")]
use crate::svg::apply_svg_filter;
use crate::{
  BorderProperties, Canvas, PaintSource, Placement, RenderContext, Result, SizedShadow,
  canvas::blit_paint_source_translation,
  checked_area,
  color_filter::ColorFilters,
  drop_shadow::DropShadow,
  mul_div_255, render_mask,
  style::{AbsoluteColor, Affine, BlendMode, Filter, SizingContext},
};

fn find_nonzero_bounds<T>(
  pixels: &[T],
  width: u32,
  height: u32,
  mut alpha_of: impl FnMut(&T) -> u8,
) -> Option<Placement> {
  let mut min_x = width;
  let mut min_y = height;
  let mut max_x = 0;
  let mut max_y = 0;

  for (y, row) in pixels
    .chunks_exact(width as usize)
    .take(height as usize)
    .enumerate()
  {
    let Some(first) = row.iter().position(|pixel| alpha_of(pixel) != 0) else {
      continue;
    };

    let last = row
      .iter()
      .rposition(|pixel| alpha_of(pixel) != 0)
      .unwrap_or(first);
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
  find_nonzero_bounds(mask, width, height, |alpha| *alpha)
}

/// How far past the backdrop its filters read, in device px under `transform`.
fn backdrop_filter_padding(filters: &[Filter], sizing: &SizingContext, transform: Affine) -> i32 {
  filters
    .iter()
    .filter(|filter| !filter.is_drop_shadow())
    .map(|filter| {
      let reach = filter.reach(sizing);
      let reach = transform.map_deviation(Point { x: reach, y: reach });

      reach.x.max(reach.y).ceil() as i32
    })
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
  /// Halves `padding` until the grown region fits the pixel budget.
  fn of(raw: &[u8], region: Placement, padding: u32) -> Option<Self> {
    let (width, height, capacity, padding) = successors(Some(padding), |&padding| {
      (padding > 0).then_some(padding / 2)
    })
    .find_map(|padding| {
      let width = region.width.checked_add(padding.checked_mul(2)?)?;
      let height = region.height.checked_add(padding.checked_mul(2)?)?;

      Some((width, height, checked_area(width, height, 4)?, padding))
    })?;
    let mirror = |index: u32, size: u32| {
      let period = size as i64 * 2;
      let offset = (index as i64 - padding as i64).rem_euclid(period);

      (if offset >= size as i64 {
        period - 1 - offset
      } else {
        offset
      }) as usize
    };
    let source_rows = raw.as_chunks::<4>().0;
    let columns: Vec<usize> = (0..width).map(|x| mirror(x, region.width)).collect();
    // The columns a row copies straight across, without mirroring.
    let straight = padding.min(width) as usize..(padding + region.width).min(width) as usize;
    let mut padded = vec![[0; 4]; capacity / 4];

    for (y, row) in padded.chunks_exact_mut(width as usize).enumerate() {
      let source = &source_rows[mirror(y as u32, region.height) * region.width as usize..]
        [..region.width as usize];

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

  /// The bytes of the original region's row `y`.
  fn inner_row(&self, y: u32) -> &[u8] {
    let start = ((y + self.padding) * self.width + self.padding) as usize * 4;

    &self.raw[start..start + (self.width - self.padding * 2) as usize * 4]
  }
}

fn mask_backdrop_row(output_row: &mut [u8], backdrop_row: &[u8], mask_row: &[u8]) {
  let pixels = output_row
    .as_chunks_mut::<4>()
    .0
    .iter_mut()
    .zip(backdrop_row.as_chunks::<4>().0)
    .zip(mask_row);

  for ((dst, src), &alpha) in pixels {
    *dst = (*src).map(|channel| mul_div_255(channel, alpha));
  }
}

/// Runs `filters` over `pixmap` in order, each color function the color filter Blink's
/// `FilterEffectBuilder` builds it as, a run of them stored once.
/// Runs `filters` over `pixmap`, whose pixels lie on the device axes of `transform`, the
/// transform from the filtered box's local px.
pub(crate) fn apply_filters_to_pixmap<'f, F: Iterator<Item = &'f Filter>>(
  pixmap: &mut PixmapMut<'_>,
  sizing: &SizingContext,
  transform: Affine,
  current_color: AbsoluteColor,
  filters: F,
) -> Result<()> {
  let mut color_filters = ColorFilters::default();

  for filter in filters {
    if let Some(tables) = filter.transfer_tables() {
      color_filters.push_tables(tables);
      continue;
    }
    if let Some(matrix) = ColorMatrix::from_filter(filter) {
      color_filters.push_matrix(matrix);
      continue;
    }
    if matches!(filter, Filter::Url(_)) {
      continue;
    }

    apply_color_filters(pixmap, &mut color_filters);

    match filter {
      Filter::Blur(blur) => {
        let sigma = blur.to_px(sizing, 1.0);

        if let Some(blur) = ImageBlur::new(transform.map_deviation(Point { x: sigma, y: sigma })) {
          let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);

          blur.blur(pixmap.pixels_mut(), width, height);
        }
      }
      Filter::DropShadow(drop_shadow) => {
        let size = Size {
          width: pixmap.width() as f32,
          height: pixmap.height() as f32,
        };
        let shadow = SizedShadow::from_text_shadow(drop_shadow, sizing, current_color, size);
        let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);

        drop_shadow_filter(&shadow, transform).apply(pixmap.pixels_mut(), width, height);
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

  apply_color_filters(pixmap, &mut color_filters);

  Ok(())
}

/// Runs the color filters `filters` holds over `pixmap`, leaving it empty.
fn apply_color_filters(pixmap: &mut PixmapMut<'_>, filters: &mut ColorFilters) {
  if !filters.is_empty() {
    mem::take(filters).apply(pixmap.data_mut().as_chunks_mut::<4>().0);
  }
}

/// A filtered backdrop ready to paint inside its effect layer.
pub(crate) struct Backdrop {
  image: Pixmap,
  origin: Point<i32>,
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
    let filters = &context.style.misc1_data.backdrop_filter;

    if filters.iter().all(Filter::is_drop_shadow) {
      return Ok(None);
    }

    let canvas_size = canvas.size();
    if canvas_size.width == 0 || canvas_size.height == 0 {
      return Ok(None);
    }

    let mut paths = Vec::new();
    border.append_mask_commands(&mut paths, layout_size, Point::ZERO);

    let CoverageMask {
      alpha: mask_data,
      placement,
    } = render_mask(&paths, Some(transform), None, Some(canvas.viewport()));

    if placement.width == 0 || placement.height == 0 {
      return Ok(None);
    }

    let Some(mask_bounds) = mask_bounds(&mask_data, placement.width, placement.height) else {
      return Ok(None);
    };

    let Some(region) = mask_bounds
      .translate(placement.left, placement.top)
      .clamp_to(canvas_size)
    else {
      return Ok(None);
    };

    let region_row_bytes = region.width as usize * 4;
    // Padding past the canvas only mirrors the same pixels again, as reading past it used to stop.
    let padding = backdrop_filter_padding(filters, &context.sizing, transform)
      .clamp(0, canvas_size.width.max(canvas_size.height) as i32) as u32;
    let Some(mut padded) = MirroredRegion::of(&canvas.read_region(region), region, padding) else {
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
      transform,
      context.current_color,
      filters.iter().filter(|filter| !filter.is_drop_shadow()),
    )?;

    let mask_offset_x = region.left - placement.left;
    let mask_offset_y = region.top - placement.top;
    let x_start = (-mask_offset_x).max(0) as usize;
    let x_end = (placement.width as i32 - mask_offset_x)
      .min(region.width as i32)
      .max(0) as usize;
    let visible_width = x_end.saturating_sub(x_start);

    let Some(size) = Pixmap::checked_size(region.width, region.height) else {
      return Ok(None);
    };
    let Some(len) = checked_area(region.width, region.height, 4) else {
      return Ok(None);
    };
    let mut raw = vec![0; len];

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

/// The image filter cc builds for `drop-shadow()` (`AppendDropShadowFilter` in Blink's
/// `FilterEffectBuilder`): its blur a standard deviation and its offset floored to whole local px,
/// both then mapped onto the device under `transform`, where the offset can land between pixels.
fn drop_shadow_filter(shadow: &SizedShadow, transform: Affine) -> DropShadow {
  let (x, y) = transform.transform_vector(shadow.offset_x.floor(), shadow.offset_y.floor());

  DropShadow::new(
    transform.map_deviation(Point {
      x: shadow.blur_radius,
      y: shadow.blur_radius,
    }),
    Point { x, y },
    shadow.color.0.map(|channel| f32::from(channel) / 255.0),
  )
}

#[cfg(test)]
mod tests {
  use crate::pixmap::PixmapMut;

  use super::*;
  use crate::{
    Fonts, RenderOptions,
    layout::node::Node,
    render,
    style::{Angle, Color, PercentageNumber},
    viewport::Viewport,
  };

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

  /// `pixel` once `filters` run over it.
  fn filtered(mut pixel: [u8; 4], filters: &[Filter]) -> [u8; 4] {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((1, 1)))
      .build();
    let mut pixmap = PixmapMut::from_bytes(&mut pixel, Size::new(1, 1)).unwrap();

    apply_filters_to_pixmap(
      &mut pixmap,
      &sizing,
      Affine::IDENTITY,
      AbsoluteColor::BLACK,
      filters.iter(),
    )
    .unwrap();
    pixel
  }

  #[test]
  fn color_functions_run_in_order() {
    let filters = [
      Filter::Brightness(PercentageNumber(1.2)),
      Filter::Invert(PercentageNumber(1.0)),
      Filter::Opacity(PercentageNumber(0.5)),
    ];

    assert_eq!(filtered([100, 150, 200, 255], &filters), [68, 38, 8, 128]);
  }

  #[test]
  fn invert_reads_a_semi_transparent_pixel_as_straight_alpha() {
    assert_eq!(
      filtered(
        [128, 128, 128, 128],
        &[Filter::Invert(PercentageNumber(1.0))]
      ),
      [0, 0, 0, 128]
    );
  }

  #[test]
  fn brightness_keeps_a_semi_transparent_pixel_premultiplied() {
    assert_eq!(
      filtered(
        [64, 64, 64, 128],
        &[Filter::Brightness(PercentageNumber(4.0))]
      ),
      [128, 128, 128, 128]
    );
  }

  #[test]
  fn hue_rotate_keeps_a_semi_transparent_pixel_premultiplied() {
    let pixel = filtered([128, 0, 0, 128], &[Filter::HueRotate(Angle::new(120.0))]);

    assert!(pixel[..3].iter().all(|channel| *channel <= pixel[3]));
    assert_eq!(pixel[3], 128);
  }

  #[test]
  fn a_drop_shadow_on_transparent_content_casts_nothing() {
    let mut pixels = vec![[0; 4]; 16 * 16];
    let shadow = SizedShadow {
      offset_x: 1.0,
      offset_y: 1.0,
      blur_radius: 1.0,
      spread_radius: 0.0,
      color: Color::black(),
    };

    drop_shadow_filter(&shadow, Affine::IDENTITY).apply(&mut pixels, 16, 16);

    assert!(pixels.iter().all(|pixel| *pixel == [0; 4]));
  }
}

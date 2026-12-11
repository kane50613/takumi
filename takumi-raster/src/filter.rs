use std::{iter::successors, mem};

use crate::pixmap::{Pixmap, PixmapMut, PixmapRef};
#[cfg(feature = "svg")]
use takumi_core::{Error, style::FilterReference};
use takumi_core::{
  filter::ColorMatrix,
  geometry::{CoverageMask, Point, Size},
  paint::SpreadMethod,
  scene::SceneBounds,
};

#[cfg(feature = "svg")]
use crate::svg::{apply_svg_filter, apply_to_layer};
use crate::{
  BlurType, BorderProperties, Canvas, CanvasViewport, PaintSource, Placement, RenderContext,
  Result, SizedShadow, apply_blur_alpha_bytes, apply_blur_rgba_bytes,
  canvas::blit_paint_source_translation,
  checked_area, clamp_to_max_texture_size,
  color_filter::ColorFilters,
  mul_div_255, render_mask,
  sampler::{ImageFilter, ImageShader},
  source_over::{composite_premultiplied_over, scale_premultiplied_pixel},
  style::{
    AbsoluteColor, Affine, BlendMode, Color, Filter, ImageScalingAlgorithm, MapDirection,
    SizingContext,
  },
};
#[cfg(feature = "svg")]
use takumi_core::resources::image::{ImageError, parse_svg_filter};

/// Draws the premultiplied `dst` over a shadow pixel of colour `under_rgb` and coverage
/// `under_alpha`, as source-over does.
#[inline(always)]
fn composite_pixel_under(dst: &mut [u8], under_rgb: [u8; 3], under_alpha: u8) {
  if under_alpha == 0 || dst[3] == 255 {
    return;
  }

  let [red, green, blue] = under_rgb;
  let mut under = scale_premultiplied_pixel([red, green, blue, u8::MAX], under_alpha);

  composite_premultiplied_over(&mut under, [dst[0], dst[1], dst[2], dst[3]]);
  dst.copy_from_slice(&under);
}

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

/// The widest a filter's padding gets: the side of the largest buffer `checked_area` allows.
const MAX_FILTER_PADDING: i32 = 1 << 14;

/// A filter's `reach` as whole pixels of padding, at most [`MAX_FILTER_PADDING`].
fn padding_of(reach: f32) -> i32 {
  (reach.ceil() as i32).clamp(0, MAX_FILTER_PADDING)
}

/// How far `filters`, run in turn in a layer drawn at `scale`, spread its pixels.
pub(crate) fn filter_padding(filters: &[Filter], sizing: &SizingContext, scale: Point<f32>) -> i32 {
  filters
    .iter()
    .map(|filter| padding_of(filter.reach(sizing, scale)))
    .fold(0, i32::saturating_add)
    .min(MAX_FILTER_PADDING)
}

fn backdrop_filter_padding(filters: &[Filter], sizing: &SizingContext, scale: Point<f32>) -> i32 {
  filters
    .iter()
    .filter(|filter| !filter.is_drop_shadow())
    .map(|filter| padding_of(filter.reach(sizing, scale)))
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
/// `FilterEffectBuilder` builds it as, a run of them stored once, over a layer drawn at `scale`,
/// as cc runs a filter in its render surface's scaled space.
pub(crate) fn apply_filters_to_pixmap<'f, F: Iterator<Item = &'f Filter>>(
  pixmap: &mut PixmapMut<'_>,
  sizing: &SizingContext,
  scale: Point<f32>,
  current_color: AbsoluteColor,
  filters: F,
) -> Result<()> {
  // A scale past `f32` spreads nothing it could bound.
  let scale = scale.map(|axis| if axis.is_finite() { axis } else { 0.0 });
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
        let width = pixmap.width();
        let height = pixmap.height();

        let radius = blur.to_px(sizing, 1.0);

        apply_blur_rgba_bytes(
          pixmap.data_mut(),
          width,
          height,
          Point {
            x: radius * scale.x,
            y: radius * scale.y,
          },
          BlurType::Filter,
        )?;
      }
      Filter::DropShadow(drop_shadow) => {
        let size = Size {
          width: pixmap.width() as f32,
          height: pixmap.height() as f32,
        };
        let shadow = SizedShadow::from_text_shadow(drop_shadow, sizing, current_color, size);

        apply_drop_shadow_filter(pixmap, &shadow, scale)?;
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

/// The backdrop `mask` keeps of an image of `size`, read through `read`, with `scale`'s backdrop
/// filters run over it mirrored past its edges, and where in the image it sits.
fn filtered_backdrop(
  mask: CoverageMask,
  size: Size<u32>,
  read: impl FnOnce(Placement) -> Vec<u8>,
  scale: Point<f32>,
  context: &RenderContext,
) -> Result<Option<(Pixmap, Placement)>> {
  let filters = &context.style.misc1_data.backdrop_filter;
  let CoverageMask {
    alpha: mask_data,
    placement,
  } = mask;

  if placement.width == 0 || placement.height == 0 {
    return Ok(None);
  }

  let Some(mask_bounds) = mask_bounds(&mask_data, placement.width, placement.height) else {
    return Ok(None);
  };
  let Some(region) = mask_bounds
    .translate(placement.left, placement.top)
    .clamp_to(size)
  else {
    return Ok(None);
  };

  let region_row_bytes = region.width as usize * 4;
  // Padding past the image only mirrors the same pixels again, as reading past it used to stop.
  let padding = backdrop_filter_padding(filters, &context.sizing, scale)
    .clamp(0, size.width.max(size.height) as i32) as u32;
  let Some(mut padded) = MirroredRegion::of(&read(region), region, padding) else {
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
    scale,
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

  let Some(pixmap_size) = Pixmap::checked_size(region.width, region.height) else {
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

  Ok(Pixmap::from_vec(raw, pixmap_size).map(|image| (image, region)))
}

impl CanvasViewport {
  /// A render surface drawn in an element's own space, as cc draws one: the part of the source
  /// `content` within `visible` grown by `reach` on every side and `margin` past `content`, all
  /// in the element's space, clamped to the max texture size. None only where nothing of
  /// `content` is visible.
  pub(crate) fn render_surface(
    visible: SceneBounds,
    reach: i32,
    content: SceneBounds,
    margin: i32,
  ) -> Option<Self> {
    let clip = CanvasViewport::covering(SceneBounds {
      left: visible.left.saturating_sub(reach),
      top: visible.top.saturating_sub(reach),
      right: visible.right.saturating_add(reach),
      bottom: visible.bottom.saturating_add(reach),
    })?;
    Some(Self::from(clamp_to_max_texture_size(
      clip.clamp_bounds(content, margin)?,
    )))
  }
}

/// The pixels of `layer`, in an element's upright space, sampled from `canvas` through
/// `to_upright`, from the canvas's space to the upright one, as a render surface reads what lies
/// under it. The backdrop is the canvas within `crop`, mirrored past its edges, as viz crops a
/// backdrop filter's input to the backdrop's bounds with `SkTileMode::kMirror`.
/// <https://source.chromium.org/chromium/chromium/src/+/main:components/viz/service/display/skia_renderer.cc>
fn read_through(
  canvas: &Canvas,
  to_upright: Affine,
  layer: CanvasViewport,
  crop: SceneBounds,
) -> Option<Pixmap> {
  let viewport = canvas.viewport();
  let size = layer.size;
  let to_pixels = Affine::translation(-layer.origin.x as f32, -layer.origin.y as f32) * to_upright;
  let source = viewport.clamp_bounds(crop, 0)?;
  let raw = canvas.read_region(viewport.to_local(source));
  let source_pixmap = Pixmap::from_vec(raw, Size::new(source.width, source.height))?;
  let shader = ImageShader::new(
    source_pixmap.as_ref(),
    to_pixels * Affine::translation(source.left as f32, source.top as f32),
    None,
    SpreadMethod::Reflect,
    ImageFilter::Linear,
    1.0,
  )?;
  let mut upright = Pixmap::new(size)?;

  for (y, row) in upright
    .pixels_mut()
    .chunks_exact_mut(size.width as usize)
    .enumerate()
  {
    shader.shade_row(0, y as i32, row);
  }

  Some(upright)
}

/// A filtered backdrop ready to paint inside its effect layer.
pub(crate) struct Backdrop {
  image: Pixmap,
  origin: Point<i32>,
  /// The image's pixels to the layer's space, when the element turns or skews, which its
  /// backdrop is filtered upright under.
  to_layer: Option<Affine>,
}

impl Backdrop {
  /// Filters the parent canvas through the element's border box, in the element's own layer
  /// space as cc filters a backdrop in its render surface: upright at the element's scale, read
  /// through the transform left over when the element turns or skews.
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

    let (scale, residual) = transform.decompose_layer();
    let mut paths = Vec::new();
    border.append_mask_commands(&mut paths, layout_size, Point::ZERO);

    if residual.is_translation() {
      let viewport = canvas.viewport();
      let mask = render_mask(&paths, Some(transform), None, Some(viewport));

      return Ok(
        filtered_backdrop(
          mask,
          canvas_size,
          |region| canvas.read_region(region),
          scale,
          context,
        )?
        .map(|(image, region)| Self {
          image,
          origin: Point {
            x: viewport.origin.x + region.left,
            y: viewport.origin.y + region.top,
          },
          to_layer: None,
        }),
      );
    }

    let Some(to_element) = transform.invert_layer_residual() else {
      return Ok(None);
    };
    let reach = backdrop_filter_padding(filters, &context.sizing, scale);
    let border_box = SceneBounds::enclosing(
      0.0,
      0.0,
      layout_size.width * scale.x,
      layout_size.height * scale.y,
    );
    let Some(layer) = canvas
      .viewport()
      .bounds()
      .mapped(to_element)
      .and_then(|visible| CanvasViewport::render_surface(visible, reach, border_box, 0))
    else {
      return Ok(None);
    };
    let Some(upright) = SceneBounds::of_rect(layout_size, transform)
      .and_then(|crop| read_through(canvas, to_element, layer, crop))
    else {
      return Ok(None);
    };
    let CoverageMask { alpha, placement } = render_mask(
      &paths,
      Some(Affine::scale(scale.x, scale.y)),
      None,
      Some(layer),
    );
    let mask = CoverageMask {
      alpha,
      placement: layer.to_local(placement),
    };

    Ok(
      filtered_backdrop(
        mask,
        layer.size,
        |region| upright.read_region(region),
        scale,
        context,
      )?
      .map(|(image, region)| Self {
        image,
        origin: Point { x: 0, y: 0 },
        to_layer: Some(
          residual
            * Affine::translation(
              (layer.origin.x + region.left) as f32,
              (layer.origin.y + region.top) as f32,
            ),
        ),
      }),
    )
  }

  /// Paints the filtered backdrop into its source layer.
  pub(crate) fn paint(self, canvas: &mut Canvas) {
    if let Some(to_layer) = self.to_layer {
      canvas.overlay_image(
        self.image.as_ref(),
        BorderProperties::default(),
        to_layer,
        ImageScalingAlgorithm::Auto,
        BlendMode::Normal,
      );
      return;
    }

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

/// A filter chain's working image: its pixels, and where they sit in the layer the chain runs in.
pub(crate) struct FilterImage {
  pub(crate) pixmap: Pixmap,
  pub(crate) origin: Point<i32>,
}

impl FilterImage {
  /// The pixels the image covers.
  pub(crate) fn bounds(&self) -> SceneBounds {
    SceneBounds {
      left: self.origin.x,
      top: self.origin.y,
      right: self.origin.x.saturating_add_unsigned(self.pixmap.width()),
      bottom: self.origin.y.saturating_add_unsigned(self.pixmap.height()),
    }
  }

  /// The image over the part of `bounds` it can keep, its own pixels where they overlap and
  /// transparent elsewhere, or none where `bounds` covers nothing.
  pub(crate) fn reframed(&self, bounds: SceneBounds) -> Option<Self> {
    let target = CanvasViewport::covering(bounds)?.clamp_bounds(bounds, 0)?;
    let target = clamp_to_max_texture_size(target);
    let mut pixmap = Pixmap::new(Size::new(target.width, target.height))?;
    let source = CanvasViewport::from(Placement {
      left: self.origin.x,
      top: self.origin.y,
      width: self.pixmap.width(),
      height: self.pixmap.height(),
    });

    if let Some(overlap) = CanvasViewport::from(target).clamp_bounds(source.bounds(), 0) {
      let (from, to) = (
        source.to_local(overlap),
        CanvasViewport::from(target).to_local(overlap),
      );
      let source_width = self.pixmap.width() as usize;
      let target_width = target.width as usize;
      let width = overlap.width as usize;
      let pixels = self.pixmap.as_ref().pixels();
      let target_pixels = pixmap.pixels_mut();

      for row in 0..overlap.height as usize {
        let from_start = (from.top as usize + row) * source_width + from.left as usize;
        let to_start = (to.top as usize + row) * target_width + to.left as usize;

        target_pixels[to_start..to_start + width]
          .copy_from_slice(&pixels[from_start..from_start + width]);
      }
    }

    Some(Self {
      pixmap,
      origin: Point {
        x: target.left,
        y: target.top,
      },
    })
  }
}

/// Runs `filters` over `image`, a layer drawn at `scale`, as Skia's `FilterResult` evaluates an
/// image filter graph: a filter that moves pixels writes a new image over what it reaches and
/// the filters after it read toward `desired`, so a source outside `desired` still casts what
/// lands inside it. A reference filter resolves its units against `reference_box`, Blink's
/// `FilterReferenceBox`, and paints its filter region. None where nothing reaches `desired`.
/// <https://github.com/google/skia/blob/main/src/core/SkImageFilterTypes.cpp>
#[allow(clippy::too_many_arguments)]
pub(crate) fn filter_image(
  mut image: FilterImage,
  filters: &[Filter],
  sizing: &SizingContext,
  scale: Point<f32>,
  current_color: AbsoluteColor,
  reference_box: SceneBounds,
  desired: SceneBounds,
) -> Result<Option<FilterImage>> {
  // A scale past `f32` spreads nothing it could bound.
  let scale = scale.map(|axis| if axis.is_finite() { axis } else { 0.0 });
  let mut color_filters = ColorFilters::default();
  #[cfg(not(feature = "svg"))]
  let _ = reference_box;

  for (index, filter) in filters.iter().enumerate() {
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

    apply_color_filters(&mut image.pixmap.as_mut(), &mut color_filters);

    // The pixels the filters after this one read to fill `desired`.
    let wanted = filters[index + 1..]
      .iter()
      .rev()
      .fold(desired, |bounds, later| {
        later.map_bounds(bounds, sizing, scale, MapDirection::Reverse)
      });

    match filter {
      Filter::Blur(blur) => {
        let radius = blur.to_px(sizing, 1.0);
        // The blur fills what it writes toward `wanted` from what lies within its reach of it.
        let reach = filter.map_bounds(wanted, sizing, scale, MapDirection::Reverse);
        let written = filter.map_bounds(image.bounds(), sizing, scale, MapDirection::Forward);
        let Some(next) = CanvasViewport::covering(reach)
          .and_then(|reach| reach.clamp_bounds(written, 0))
          .and_then(|bounds| image.reframed(CanvasViewport::from(bounds).bounds()))
        else {
          return Ok(None);
        };

        image = next;

        let (width, height) = (image.pixmap.width(), image.pixmap.height());

        apply_blur_rgba_bytes(
          image.pixmap.data_mut(),
          width,
          height,
          Point {
            x: radius * scale.x,
            y: radius * scale.y,
          },
          BlurType::Filter,
        )?;
      }
      Filter::DropShadow(drop_shadow) => {
        let size = Size {
          width: image.pixmap.width() as f32,
          height: image.pixmap.height() as f32,
        };
        let shadow = SizedShadow::from_text_shadow(drop_shadow, sizing, current_color, size);
        let Some(mask) = ShadowMask::of(image.pixmap.as_ref(), &shadow, scale)? else {
          continue;
        };
        let written = mask
          .bounds(image.origin)
          .map_or(image.bounds(), |shadow| shadow.union(image.bounds()));
        let Some(next) = CanvasViewport::covering(wanted)
          .and_then(|wanted| wanted.clamp_bounds(written, 0))
          .and_then(|bounds| image.reframed(CanvasViewport::from(bounds).bounds()))
        else {
          return Ok(None);
        };
        let at = (
          i64::from(image.origin.x) - i64::from(next.origin.x),
          i64::from(image.origin.y) - i64::from(next.origin.y),
        );

        image = next;
        mask.composite_under(&mut image.pixmap.as_mut(), at, shadow.color);
      }
      #[cfg(feature = "svg")]
      Filter::Reference(reference) => {
        let Some(svg) = parse_svg_filter(
          &reference.markup,
          FilterReference::ID,
          reference_box.right.abs_diff(reference_box.left),
          reference_box.bottom.abs_diff(reference_box.top),
        )
        .map_err(Error::ImageResolveError)?
        else {
          // An invalid filter reference hides the element.
          return Ok(None);
        };
        let (left, top) = (reference_box.left as f32, reference_box.top as f32);
        let region = SceneBounds::enclosing(
          svg.region.left + left,
          svg.region.top + top,
          svg.region.right + left,
          svg.region.bottom + top,
        );
        let Some(next) = CanvasViewport::covering(wanted)
          .and_then(|wanted| wanted.clamp_bounds(region, 0))
          .and_then(|bounds| image.reframed(CanvasViewport::from(bounds).bounds()))
        else {
          return Ok(None);
        };

        image = next;

        let (width, height) = (image.pixmap.width(), image.pixmap.height());
        let at = (
          reference_box.left - image.origin.x,
          reference_box.top - image.origin.y,
        );

        apply_to_layer(&svg, image.pixmap.data_mut(), width, height, at)
          .ok_or(Error::ImageResolveError(ImageError::InvalidPixmapSize))?;
      }
      _ => {}
    }
  }

  apply_color_filters(&mut image.pixmap.as_mut(), &mut color_filters);

  Ok(Some(image))
}

/// Applies `drop-shadow()` over a layer drawn at `scale`, its blur a standard deviation and its
/// offset snapped as Chrome does, within the layer.
fn apply_drop_shadow_filter(
  pixmap: &mut PixmapMut<'_>,
  shadow: &SizedShadow,
  scale: Point<f32>,
) -> Result<()> {
  if let Some(mask) = ShadowMask::of(pixmap.as_ref(), shadow, scale)? {
    mask.composite_under(pixmap, (0, 0), shadow.color);
  }

  Ok(())
}

/// The silhouette `drop-shadow()` casts: its source's alpha scaled by the shadow color's, blurred
/// and offset, placed from the source pixmap's top-left corner.
struct ShadowMask {
  alpha: Vec<u8>,
  left: i64,
  top: i64,
  width: u32,
  height: u32,
}

impl ShadowMask {
  /// The shadow `source`, a layer drawn at `scale`, casts, or none where it casts nothing.
  fn of(source: PixmapRef<'_>, shadow: &SizedShadow, scale: Point<f32>) -> Result<Option<Self>> {
    let (source_width, source_height) = (source.width(), source.height());
    let shadow_alpha = shadow.color.0[3];

    if source_width == 0 || source_height == 0 || shadow_alpha == 0 {
      return Ok(None);
    }

    let radius = Point {
      x: shadow.blur_radius * scale.x,
      y: shadow.blur_radius * scale.y,
    };
    // Each axis pads by its own blur, so a long blur along one axis leaves the other's narrow.
    let padding = radius.map(|radius| padding_of(BlurType::Filter.extent(radius)) as u32);
    // Wide enough that an offset past `i32` still lands, or misses, the layer exactly, and bounded
    // so the edges it moves cannot overflow.
    const MAX_OFFSET: i64 = 1 << 40;
    let offset = |offset: f32| (offset.floor() as i64).clamp(-MAX_OFFSET, MAX_OFFSET);
    let pixels = source.pixels();
    let Some(bounds) = find_nonzero_bounds(pixels, source_width, source_height, |pixel| pixel[3])
    else {
      return Ok(None);
    };
    let width = bounds.width.saturating_add(padding.x.saturating_mul(2));
    let height = bounds.height.saturating_add(padding.y.saturating_mul(2));
    let Some(area) = checked_area(width, height, 1) else {
      return Ok(None);
    };
    let mut alpha = vec![0; area];

    for y in 0..bounds.height {
      let src_row = (bounds.top as u32 + y) as usize * source_width as usize;
      let dst_row = (y + padding.y) as usize * width as usize + padding.x as usize;

      for x in 0..bounds.width {
        let source_alpha = pixels[src_row + (bounds.left as u32 + x) as usize][3];

        alpha[dst_row + x as usize] = mul_div_255(shadow_alpha, source_alpha);
      }
    }

    apply_blur_alpha_bytes(&mut alpha, width, height, radius, BlurType::Filter)?;

    Ok(Some(Self {
      alpha,
      left: i64::from(bounds.left) + offset(shadow.offset_x * scale.x) - i64::from(padding.x),
      top: i64::from(bounds.top) + offset(shadow.offset_y * scale.y) - i64::from(padding.y),
      width,
      height,
    }))
  }

  /// Draws the shadow in `color` under `target`'s pixels, its source's top-left corner at `at` in
  /// the target.
  fn composite_under(&self, target: &mut PixmapMut<'_>, at: (i64, i64), color: Color) {
    let (target_width, target_height) = (target.width(), target.height());
    let [red, green, blue, _] = color.0;
    let left = at.0 + self.left;
    let top = at.1 + self.top;
    let start_x = left.max(0);
    let start_y = top.max(0);
    let end_x = (left + i64::from(self.width)).min(i64::from(target_width));
    let end_y = (top + i64::from(self.height)).min(i64::from(target_height));

    if start_x >= end_x || start_y >= end_y {
      return;
    }

    let data = target.data_mut();

    for y in start_y..end_y {
      let mask_row = (y - top) as usize * self.width as usize;

      for x in start_x..end_x {
        let coverage = self.alpha[mask_row + (x - left) as usize];

        if coverage > 0 {
          let index = (y as usize * target_width as usize + x as usize) * 4;

          composite_pixel_under(&mut data[index..index + 4], [red, green, blue], coverage);
        }
      }
    }
  }

  /// The pixels the shadow covers, its source's top-left corner at `origin`, or none past `i32`.
  fn bounds(&self, origin: Point<i32>) -> Option<SceneBounds> {
    let left = i32::try_from(i64::from(origin.x) + self.left).ok()?;
    let top = i32::try_from(i64::from(origin.y) + self.top).ok()?;

    Some(SceneBounds {
      left,
      top,
      right: left.checked_add_unsigned(self.width)?,
      bottom: top.checked_add_unsigned(self.height)?,
    })
  }
}

#[cfg(test)]
mod tests {
  use crate::{Bitmap, pixmap::PixmapMut};

  use super::*;
  use crate::{
    Fonts, RenderOptions,
    layout::node::Node,
    render,
    style::{Angle, Color, Length, PercentageNumber},
    viewport::Viewport,
  };

  const UNSCALED: Point<f32> = Point { x: 1.0, y: 1.0 };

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

  /// `pixel` once `filters` run over it.
  fn filtered(mut pixel: [u8; 4], filters: &[Filter]) -> [u8; 4] {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((1, 1)))
      .build();
    let mut pixmap = PixmapMut::from_bytes(&mut pixel, Size::new(1, 1)).unwrap();

    apply_filters_to_pixmap(
      &mut pixmap,
      &sizing,
      UNSCALED,
      AbsoluteColor::BLACK,
      filters.iter(),
    )
    .unwrap();
    pixel
  }

  /// A square of red, `blur` run over it in a layer drawn at `scale`.
  fn blurred(blur: f32, scale: Point<f32>) -> Vec<u8> {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((64, 64)))
      .build();
    let mut pixels = vec![0u8; 64 * 64 * 4];

    for y in 24..40 {
      for x in 24..40 {
        pixels[(y * 64 + x) * 4..][..4].copy_from_slice(&[255, 0, 0, 255]);
      }
    }

    let mut pixmap = PixmapMut::from_bytes(&mut pixels, Size::new(64, 64)).unwrap();

    apply_filters_to_pixmap(
      &mut pixmap,
      &sizing,
      scale,
      AbsoluteColor::BLACK,
      [Filter::Blur(Length::Px(blur))].iter(),
    )
    .unwrap();
    pixels
  }

  /// A blur's radius is local px, so the layer's scale scales it on each axis.
  #[test]
  fn a_layer_scale_scales_a_blur_along_each_axis() {
    assert_eq!(
      blurred(16.0, Point { x: 0.5, y: 0.5 }),
      blurred(8.0, UNSCALED)
    );
    assert_ne!(
      blurred(4.0, Point { x: 3.0, y: 1.0 }),
      blurred(4.0, UNSCALED)
    );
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

    apply_drop_shadow_filter(&mut pixmap, &shadow, UNSCALED)
  }
}

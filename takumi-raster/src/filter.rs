use std::mem;

use crate::pixmap::{Pixmap, PixmapMut, PixmapRef};
use takumi_core::{
  Error,
  filter::ColorMatrix,
  geometry::{CoverageMask, Point, Size},
  paint::SpreadMethod,
  scene::SceneBounds,
};

#[cfg(feature = "svg")]
use crate::svg::apply_to_layer;
use crate::{
  BlurType, BorderProperties, Canvas, CanvasViewport, PaintSource, Placement, RenderContext,
  Result, SizedShadow, apply_blur_alpha_bytes, apply_blur_rgba_bytes,
  canvas::blit_paint_source_translation,
  checked_area, clamp_to_max_texture_size,
  color_filter::ColorFilters,
  fit_to_max_texture_size, mul_div_255, render_mask,
  sampler::{ImageFilter, ImageShader},
  source_over::{composite_premultiplied_over, scale_premultiplied_pixel},
  style::{
    AbsoluteColor, Affine, BlendMode, Color, Filter, ImageScalingAlgorithm, MapDirection,
    SizingContext, map_filter_bounds_in_layer,
  },
  within_pixmap_pixel_budget,
};
#[cfg(feature = "svg")]
use takumi_core::resources::image::ImageError;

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

/// The most pixels the filters of one render process, counting each pass over one, a resource
/// limit: a chain of filters or a nest of filtered elements multiplies the work of its pixels.
const MAX_FILTERED_PIXELS: u64 = 1 << 30;

/// The passes a backdrop's mask, upright copy, and composite cost, by their time next to a blur's.
const BACKDROP_PASSES: u64 = 8;

/// The passes over itself every page of a document may filter, whatever the pages before it spent.
#[cfg(feature = "pages")]
const PAGE_PASSES: u64 = 32;

/// The pixels the filters of a render may still process.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FilterBudget(u64);

impl Default for FilterBudget {
  fn default() -> Self {
    Self(MAX_FILTERED_PIXELS)
  }
}

impl FilterBudget {
  /// Counts a pass over `width` by `height` pixels. A pass that does not fit fails, as does every
  /// one after it.
  pub(crate) fn charge(&mut self, width: u32, height: u32) -> Result<()> {
    self.charge_passes(1, width, height)
  }

  /// Why an SVG filter that drew from this budget failed.
  #[cfg(feature = "svg")]
  fn svg_error(&self) -> Error {
    if self.0 == 0 {
      Error::TooMuchFiltering(MAX_FILTERED_PIXELS)
    } else {
      Error::ImageResolveError(ImageError::InvalidPixmapSize)
    }
  }

  /// This budget for the next page of `size`, with at least [`PAGE_PASSES`] passes over it, so a
  /// long document of filtered pages renders.
  #[cfg(feature = "pages")]
  pub(crate) fn for_page(self, size: Size<u32>) -> Self {
    Self(
      self
        .0
        .max(PAGE_PASSES * u64::from(size.width) * u64::from(size.height)),
    )
  }

  fn charge_passes(&mut self, passes: u64, width: u32, height: u32) -> Result<()> {
    match self
      .0
      .checked_sub(passes * u64::from(width) * u64::from(height))
    {
      Some(left) => {
        self.0 = left;
        Ok(())
      }
      None => {
        self.0 = 0;
        Err(Error::TooMuchFiltering(MAX_FILTERED_PIXELS))
      }
    }
  }
}

fn apply_color_filters(
  pixmap: &mut PixmapMut<'_>,
  filters: &mut ColorFilters,
  budget: &mut FilterBudget,
) -> Result<()> {
  if !filters.is_empty() {
    budget.charge(pixmap.width(), pixmap.height())?;
    mem::take(filters).apply(pixmap.data_mut().as_chunks_mut::<4>().0);
  }
  Ok(())
}

impl CanvasViewport {
  /// cc's `RenderSurfaceImpl::CalculateClippedAccumulatedContentRect`: the source `content`
  /// within `read`, what the surface's filters read to fill the part of it the clip shows
  /// (`CalculateExpandedClipForFilters`), clamped to the max texture size. None only where
  /// nothing of `content` is read.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:cc/layers/render_surface_impl.cc>
  pub(crate) fn render_surface(read: SceneBounds, content: SceneBounds) -> Option<Self> {
    CanvasViewport::covering(read)?
      .clamp_bounds(content)
      .map(|surface| Self::from(clamp_to_max_texture_size(surface)))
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
  let source = viewport.clamp_bounds(crop)?;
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
  /// Filters the parent canvas through the element's border box as viz filters a backdrop: read
  /// within the element's bounds on the canvas, mirrored past them as `SkImageFilters::Crop` with
  /// `SkTileMode::kMirror` does, and filtered in the element's own layer space, which is the
  /// canvas's when the element only scales and moves, and upright at its scale otherwise.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:components/viz/service/display/skia_renderer.cc>
  pub(crate) fn new(
    canvas: &mut Canvas,
    border: BorderProperties,
    layout_size: Size<f32>,
    transform: Affine,
    context: &RenderContext,
  ) -> Result<Option<Self>> {
    let filters: Vec<Filter> = context
      .style
      .misc1_data
      .backdrop_filter
      .iter()
      .filter(|filter| !filter.is_drop_shadow())
      .cloned()
      .collect();

    if filters.is_empty() {
      return Ok(None);
    }

    let (scale, residual) = transform.decompose_layer();
    // A layer whose residual only moves it shares the canvas's pixel grid, so its backdrop blits
    // without resampling.
    let (to_canvas, mask_transform) = if residual.is_translation() {
      (Affine::IDENTITY, transform)
    } else {
      (residual, Affine::scale(scale.x, scale.y))
    };
    let Some(to_layer) = to_canvas.invert() else {
      return Ok(None);
    };
    let Some(visible) = canvas
      .viewport()
      .bounds()
      .mapped(to_layer)
      .and_then(CanvasViewport::covering)
    else {
      return Ok(None);
    };
    canvas
      .filter_budget
      .charge_passes(BACKDROP_PASSES, visible.size.width, visible.size.height)?;

    let mut paths = Vec::new();

    border.append_mask_commands(&mut paths, layout_size, Point::ZERO);

    let mask = render_mask(&paths, Some(mask_transform), None, Some(visible));

    if mask.placement.width == 0 || mask.placement.height == 0 {
      return Ok(None);
    }

    let Some(shown) = mask_bounds(&mask.alpha, mask.placement.width, mask.placement.height)
      .map(|bounds| bounds.translate(mask.placement.left, mask.placement.top))
      .and_then(|bounds| visible.clamp_bounds(CanvasViewport::from(bounds).bounds()))
    else {
      return Ok(None);
    };
    let desired = CanvasViewport::from(shown).bounds();
    // Blink's `BackdropFilterReferenceBox`, the border box.
    let Some(reference_box) = SceneBounds::of_rect(layout_size, mask_transform) else {
      return Ok(None);
    };
    let read = map_filter_bounds_in_layer(
      &filters,
      desired,
      &context.sizing,
      scale,
      reference_box,
      MapDirection::Reverse,
    );
    let Some(layer) = CanvasViewport::covering(fit_to_max_texture_size(desired, read)) else {
      return Ok(None);
    };
    let Some(upright) = SceneBounds::of_rect(layout_size, transform)
      .and_then(|crop| read_through(canvas, to_layer, layer, crop))
    else {
      return Ok(None);
    };
    let Some(filtered) = filter_image(
      FilterImage {
        pixmap: upright,
        origin: layer.origin,
      },
      &filters,
      &context.sizing,
      scale,
      context.current_color,
      reference_box,
      desired,
      &mut canvas.filter_budget,
    )?
    else {
      return Ok(None);
    };
    let Some(image) = filtered.masked(&mask, shown) else {
      return Ok(None);
    };
    let origin = Point {
      x: shown.left,
      y: shown.top,
    };

    Ok(Some(if residual.is_translation() {
      Self {
        image,
        origin,
        to_layer: None,
      }
    } else {
      Self {
        image,
        origin: Point { x: 0, y: 0 },
        to_layer: Some(to_canvas * Affine::translation(origin.x as f32, origin.y as f32)),
      }
    }))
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
  /// The image within `region`, each pixel kept by `mask`'s coverage.
  fn masked(&self, mask: &CoverageMask, region: Placement) -> Option<Pixmap> {
    let mut out = Pixmap::new(Size::new(region.width, region.height))?;
    let width = region.width as usize;
    let mask_width = mask.placement.width as usize;

    // Edges near `i32`'s bounds subtract past it, so the offsets are `i64`.
    for (y, row) in out.pixels_mut().chunks_exact_mut(width).enumerate() {
      let y = i64::from(region.top) + y as i64;
      let image_y = y - i64::from(self.origin.y);
      let mask_y = y - i64::from(mask.placement.top);

      if !(0..i64::from(self.pixmap.height())).contains(&image_y)
        || !(0..i64::from(mask.placement.height)).contains(&mask_y)
      {
        continue;
      }

      for (x, pixel) in row.iter_mut().enumerate() {
        let x = i64::from(region.left) + x as i64;
        let image_x = x - i64::from(self.origin.x);
        let mask_x = x - i64::from(mask.placement.left);

        if !(0..i64::from(self.pixmap.width())).contains(&image_x)
          || !(0..mask_width as i64).contains(&mask_x)
        {
          continue;
        }

        let source = self.pixmap.as_ref().pixels()
          [image_y as usize * self.pixmap.width() as usize + image_x as usize];
        let alpha = mask.alpha[mask_y as usize * mask_width + mask_x as usize];

        *pixel = source.map(|channel| mul_div_255(channel, alpha));
      }
    }

    Some(out)
  }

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
  fn reframed(&self, bounds: SceneBounds) -> Option<Self> {
    let target = CanvasViewport::covering(bounds)?.clamp_bounds(bounds)?;
    // Bounds past the pixmap budget keep to the max texture size from their corner, as cc clamps a
    // render surface.
    let target = if within_pixmap_pixel_budget(Size::new(target.width, target.height)) {
      target
    } else {
      clamp_to_max_texture_size(target)
    };
    let mut pixmap = Pixmap::new(Size::new(target.width, target.height))?;
    let source = CanvasViewport::from(Placement {
      left: self.origin.x,
      top: self.origin.y,
      width: self.pixmap.width(),
      height: self.pixmap.height(),
    });

    if let Some(overlap) = CanvasViewport::from(target).clamp_bounds(source.bounds()) {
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
#[optimize(speed)]
pub(crate) fn filter_image(
  mut image: FilterImage,
  filters: &[Filter],
  sizing: &SizingContext,
  scale: Point<f32>,
  current_color: AbsoluteColor,
  reference_box: SceneBounds,
  desired: SceneBounds,
  budget: &mut FilterBudget,
) -> Result<Option<FilterImage>> {
  // A scale past `f32` spreads nothing it could bound.
  let scale = scale.map(|axis| if axis.is_finite() { axis } else { 0.0 });
  let mut color_filters = ColorFilters::default();
  #[cfg(not(feature = "svg"))]
  let _ = reference_box;

  // The pixels the filters after each one read to fill `desired`, mapped back once each, as a
  // reference filter parses its markup to map.
  let mut wanted_after = vec![desired; filters.len()];

  for index in (0..filters.len().saturating_sub(1)).rev() {
    wanted_after[index] = filters[index + 1].map_bounds(
      wanted_after[index + 1],
      sizing,
      scale,
      reference_box,
      MapDirection::Reverse,
    );
  }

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

    apply_color_filters(&mut image.pixmap.as_mut(), &mut color_filters, budget)?;

    let wanted = wanted_after[index];

    match filter {
      Filter::Blur(blur) => {
        let radius = blur.to_px(sizing, 1.0);
        // The blur fills what it writes toward `wanted` from what lies within its reach of it.
        let reach = filter.map_bounds(wanted, sizing, scale, reference_box, MapDirection::Reverse);
        let written = filter.map_bounds(
          image.bounds(),
          sizing,
          scale,
          reference_box,
          MapDirection::Forward,
        );
        let Some(next) = CanvasViewport::covering(fit_to_max_texture_size(wanted, reach))
          .and_then(|reach| reach.clamp_bounds(written))
          .and_then(|bounds| image.reframed(CanvasViewport::from(bounds).bounds()))
        else {
          return Ok(None);
        };

        image = next;

        let (width, height) = (image.pixmap.width(), image.pixmap.height());

        budget.charge(width, height)?;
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

        budget.charge(image.pixmap.width(), image.pixmap.height())?;

        let Some(mask) = ShadowMask::of(image.pixmap.as_ref(), &shadow, scale)? else {
          continue;
        };
        let written = mask
          .bounds(image.origin)
          .map_or(image.bounds(), |shadow| shadow.union(image.bounds()));
        let Some(next) = CanvasViewport::covering(wanted)
          .and_then(|wanted| wanted.clamp_bounds(written))
          .and_then(|bounds| image.reframed(CanvasViewport::from(bounds).bounds()))
        else {
          return Ok(None);
        };
        let at = (
          i64::from(image.origin.x) - i64::from(next.origin.x),
          i64::from(image.origin.y) - i64::from(next.origin.y),
        );

        image = next;
        budget.charge(image.pixmap.width(), image.pixmap.height())?;
        mask.composite_under(&mut image.pixmap.as_mut(), at, shadow.color);
      }
      #[cfg(feature = "svg")]
      Filter::Reference(reference) => {
        let Some(svg) = reference
          .filter(reference_box)
          .map_err(Error::ImageResolveError)?
        else {
          // An invalid filter reference hides the element.
          return Ok(None);
        };
        // The image covers what the filter paints of `wanted` and the source it reads for it.
        let Some(painted) = CanvasViewport::covering(wanted)
          .and_then(|wanted| wanted.clamp_bounds(svg.region_in(reference_box)))
          .map(|painted| CanvasViewport::from(painted).bounds())
        else {
          return Ok(None);
        };
        let read = svg
          .source_bounds_in(painted, reference_box)
          .map_or(painted, |read| read.union(painted));
        let Some(next) = image.reframed(fit_to_max_texture_size(painted, read)) else {
          return Ok(None);
        };

        image = next;

        let (width, height) = (image.pixmap.width(), image.pixmap.height());
        let at = (
          reference_box.left - image.origin.x,
          reference_box.top - image.origin.y,
        );

        apply_to_layer(
          &svg,
          image.pixmap.data_mut(),
          width,
          height,
          at,
          &mut budget.0,
        )
        .ok_or_else(|| budget.svg_error())?;
      }
      _ => {}
    }
  }

  apply_color_filters(&mut image.pixmap.as_mut(), &mut color_filters, budget)?;

  Ok(Some(image))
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
  use crate::Bitmap;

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
  fn filtered(pixel: [u8; 4], filters: &[Filter]) -> [u8; 4] {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((1, 1)))
      .build();
    let image = FilterImage {
      pixmap: Pixmap::from_vec(pixel.to_vec(), Size::new(1, 1)).unwrap(),
      origin: Point { x: 0, y: 0 },
    };
    let bounds = image.bounds();

    filter_image(
      image,
      filters,
      &sizing,
      UNSCALED,
      AbsoluteColor::BLACK,
      bounds,
      bounds,
      &mut FilterBudget::default(),
    )
    .unwrap()
    .map_or([0; 4], |image| image.pixmap.as_ref().pixels()[0])
  }

  #[test]
  fn filtering_stops_at_what_a_render_may_process() {
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((4, 4)))
      .build();
    // Room for two passes over the image, spent over two filtered elements.
    let mut budget = FilterBudget(40);
    let mut blur = || {
      let image = FilterImage {
        pixmap: Pixmap::new(Size::new(4, 4)).unwrap(),
        origin: Point { x: 0, y: 0 },
      };
      let bounds = image.bounds();

      filter_image(
        image,
        &[Filter::Blur(Length::Px(0.0))],
        &sizing,
        UNSCALED,
        AbsoluteColor::BLACK,
        bounds,
        bounds,
        &mut budget,
      )
      .map(|_| ())
    };

    assert!(blur().is_ok());
    assert!(blur().is_ok());
    assert!(matches!(blur(), Err(Error::TooMuchFiltering(_))));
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

    let image = FilterImage {
      pixmap: Pixmap::from_vec(pixels, Size::new(64, 64)).unwrap(),
      origin: Point { x: 0, y: 0 },
    };
    let bounds = image.bounds();
    let filtered = filter_image(
      image,
      &[Filter::Blur(Length::Px(blur))],
      &sizing,
      scale,
      AbsoluteColor::BLACK,
      bounds,
      bounds,
      &mut FilterBudget::default(),
    )
    .unwrap()
    .unwrap();

    filtered.reframed(bounds).unwrap().pixmap.take()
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

  /// A filter's alpha blur, as `drop-shadow()` casts, past Skia's `kMaxSigma` blurs as far as the
  /// cap, as its bounds do.
  #[test]
  fn a_filter_alpha_blur_caps_its_sigma() -> Result<()> {
    let blurred = |radius: f32| -> Result<Vec<u8>> {
      let mut alpha = vec![0u8; 1200 * 1200];

      for row in alpha
        .as_chunks_mut::<1200>()
        .0
        .iter_mut()
        .skip(300)
        .take(600)
      {
        row[300..900].fill(255);
      }
      apply_blur_alpha_bytes(
        &mut alpha,
        1200,
        1200,
        Point {
          x: radius,
          y: radius,
        },
        BlurType::Filter,
      )?;

      Ok(alpha)
    };

    assert_eq!(blurred(1000.0)?, blurred(532.0)?);
    assert_ne!(blurred(500.0)?, blurred(532.0)?);

    Ok(())
  }

  #[test]
  fn drop_shadow_on_transparent_content_does_not_panic() -> Result<()> {
    let image = Bitmap::new(16, 16);
    let shadow = SizedShadow {
      offset_x: 1.0,
      offset_y: 1.0,
      blur_radius: 1.0,
      spread_radius: 0.0,
      color: Color::black(),
    };

    ShadowMask::of(
      PixmapRef::from_bytes(image.as_raw(), Size::new(16, 16)).unwrap(),
      &shadow,
      UNSCALED,
    )?;

    Ok(())
  }
}

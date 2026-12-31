use std::mem;

use crate::{
  pixel_budget::{PixelBudget, area},
  pixmap::{Pixmap, PixmapMut},
};
use takumi_core::Error;
use takumi_core::{
  blur::{BandedBlur, MAX_DIRECT_SIGMA, blur_region, blur_rgba_axes},
  filter::ColorMatrix,
  geometry::{CoverageMask, Point, Size},
  resources::image::within_raster_pixel_budget,
  scene::SceneBounds,
};

use crate::{
  BlurType, BorderProperties, Canvas, CanvasViewport, Placement, Result, SizedShadow, checked_area,
  clamp_to_max_texture_size,
  color_filter::ColorFilters,
  context::ResolvedStyle,
  fit_to_max_texture_size, mul_div_255, render_mask,
  sampler::read_reflected,
  source_over::{composite_premultiplied_over, scale_premultiplied_pixel},
  style::{
    Affine, BlendMode, Color, Filter, ImageScalingAlgorithm, MapDirection,
    map_filter_bounds_in_layer_at,
  },
};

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

fn apply_color_filters(pixmap: &mut PixmapMut<'_>, filters: &ColorFilters) {
  if !filters.is_empty() {
    filters.apply(pixmap.data_mut().as_chunks_mut::<4>().0);
  }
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
#[inline(never)]
fn read_through(
  canvas: &Canvas,
  to_upright: Affine,
  layer: CanvasViewport,
  crop: SceneBounds,
) -> Option<Pixmap> {
  let viewport = canvas.viewport();
  let to_pixels = Affine::translation(-layer.origin.x as f32, -layer.origin.y as f32) * to_upright;
  let source = viewport.clamp_bounds(crop)?;

  read_reflected(
    canvas.pixmap(),
    viewport.to_local(source),
    to_pixels * Affine::translation(source.left as f32, source.top as f32),
    layer.size,
  )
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
    canvas: &Canvas,
    whole: CanvasViewport,
    border: BorderProperties,
    layout_size: Size<f32>,
    transform: Affine,
    context: &ResolvedStyle,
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
    let mut paths = Vec::new();

    border.append_mask_commands(&mut paths, layout_size, Point::ZERO);

    let mask = render_mask(&paths, Some(mask_transform), None, Some(visible));

    if mask.placement.width == 0 || mask.placement.height == 0 {
      return Ok(None);
    }

    let Some(unclipped_shown) =
      mask_bounds(&mask.alpha, mask.placement.width, mask.placement.height)
        .map(|bounds| bounds.translate(mask.placement.left, mask.placement.top))
        .and_then(|bounds| visible.clamp_bounds(CanvasViewport::from(bounds).bounds()))
    else {
      return Ok(None);
    };
    let unclipped_part = CanvasViewport::from(unclipped_shown).bounds();
    let shown = if residual.is_translation() {
      let Some(clamped) = canvas.clamp_to_clip(CanvasViewport::from(unclipped_shown)) else {
        return Ok(None);
      };
      clamped
    } else {
      unclipped_shown
    };
    let part = CanvasViewport::from(shown).bounds();
    // Blink's `BackdropFilterReferenceBox`, the border box.
    let Some(reference_box) = SceneBounds::of_rect(layout_size, mask_transform) else {
      return Ok(None);
    };
    let banded = whole.placement() != canvas.viewport().placement();
    let desired = if banded {
      whole
        .clamp_bounds(reference_box)
        .map_or(unclipped_part, |p| CanvasViewport::from(p).bounds())
    } else {
      unclipped_part
    };
    let read = map_filter_bounds_in_layer_at(
      &filters,
      desired,
      context.zoom(),
      scale,
      reference_box,
      MapDirection::Reverse,
    );
    let Some(layer) = CanvasViewport::covering(fit_to_max_texture_size(desired, read)) else {
      return Ok(None);
    };
    let Some(crop) = SceneBounds::of_rect(layout_size, transform) else {
      return Ok(None);
    };
    let filtered = if banded {
      // Mirror at the element's edges. The parent paints neighbouring rows for the
      // blur, whose pixel grid stays relative to the complete backdrop.
      let mut paint = |band: Placement| {
        let viewport = CanvasViewport::from(band);
        let pixmap =
          read_through(canvas, to_layer, viewport, crop).ok_or(Error::InvalidViewport)?;
        Ok(FilterImage {
          pixmap,
          origin: viewport.origin,
        })
      };
      canvas
        .budget
        .spend(LayerFilters::pixels(visible.size, &filters, context, scale))?;
      let Some(chain) = LayerFilters::new(
        &filters,
        context,
        scale,
        layer.placement(),
        desired,
        u32::MAX,
        &mut paint,
      )?
      else {
        return Ok(None);
      };
      chain.read(part, &mut paint)?
    } else {
      let Some(pixmap) = read_through(canvas, to_layer, layer, crop) else {
        return Ok(None);
      };
      filter_image_clipped(
        FilterImage {
          pixmap,
          origin: layer.origin,
        },
        &filters,
        context,
        scale,
        reference_box,
        desired,
        Some(part),
        &canvas.budget,
      )?
    };
    let Some(filtered) = filtered else {
      return Ok(None);
    };
    let Some(image) = filtered.into_masked(&mask, shown) else {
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

  /// Whether this backdrop is upright and already covers `placement` pixel for pixel.
  pub(crate) fn is_upright_for(&self, placement: Placement) -> bool {
    self.to_layer.is_none()
      && self.origin.x == placement.left
      && self.origin.y == placement.top
      && self.image.width() == placement.width
      && self.image.height() == placement.height
  }

  /// Takes ownership of the filtered backdrop buffer.
  pub(crate) fn into_pixmap(self) -> Pixmap {
    self.image
  }

  /// Paints the filtered backdrop into its source layer.
  pub(crate) fn paint(self, canvas: &mut Canvas) {
    let transform = match self.to_layer {
      Some(to_layer) => {
        #[cfg(feature = "rayon")]
        if canvas.paint_backdrop_transformed(self.image.as_ref(), to_layer) {
          return;
        }
        to_layer
      }
      None => {
        #[cfg(feature = "rayon")]
        {
          canvas.composite_filter_image(self.image.as_ref(), self.origin);
          return;
        }
        #[cfg(not(feature = "rayon"))]
        Affine::translation(self.origin.x as f32, self.origin.y as f32)
      }
    };

    canvas.overlay_image(
      self.image.as_ref(),
      BorderProperties::default(),
      transform,
      ImageScalingAlgorithm::Auto,
      BlendMode::Normal,
    );
  }
}

/// The pixels of a blurred layer held at once. A blur reads far past the canvas, so its layer can
/// hold many times the pixels the canvas does.
pub(crate) const BAND_PIXELS: u32 = 1 << 22;

/// A `blur()` over a layer read a band of rows at a time, of which only the halved pixels stay.
struct LayerBlur {
  blur: BandedBlur<4>,
  /// The pixels it blurs, the transparent ones around the layer included. The blur halves them in
  /// pairs from its corner.
  frame: CanvasViewport,
}

mod bands;
pub(crate) use bands::LayerFilters;

/// Whether `filter` maps the colour of each pixel alone.
pub(crate) fn is_color_filter(filter: &Filter) -> bool {
  filter.transfer_tables().is_some() || ColorMatrix::from_filter(filter).is_some()
}

impl ColorFilters {
  /// Adds `filter` when it is a colour filter, and returns whether it is.
  fn push_filter(&mut self, filter: &Filter) -> bool {
    if let Some(tables) = filter.transfer_tables() {
      self.push_tables(tables);
      return true;
    }

    let matrix = ColorMatrix::from_filter(filter);

    if let Some(matrix) = matrix {
      self.push_matrix(matrix);
    }
    matrix.is_some()
  }
}

impl LayerBlur {
  // A direct blur leaves the whole frame in place when a later spatial filter reads
  // past `wanted` or derives its grid origin from the frame's ink. Otherwise clamp
  // to `clamp_to`, keeping `frame` intact for identical halving grid parity.
  fn output(
    frame: CanvasViewport,
    wanted: SceneBounds,
    sigma: Point<f32>,
    clamp_to: Option<SceneBounds>,
  ) -> Option<CanvasViewport> {
    if let Some(bounds) = clamp_to {
      return frame.clamp_bounds(bounds).map(CanvasViewport::from);
    }
    if area(frame.size) > u64::from(BAND_PIXELS) && sigma.x.max(sigma.y) > MAX_DIRECT_SIGMA {
      return frame
        .clamp_bounds(sampled_bounds(wanted))
        .map(CanvasViewport::from);
    }
    Some(frame)
  }

  fn new(
    frame: CanvasViewport,
    source: Placement,
    output: CanvasViewport,
    sigma: Point<f32>,
    band_rows: u32,
  ) -> Option<Self> {
    let blur = BandedBlur::new(
      sigma,
      frame.size,
      frame.to_local(source),
      frame.to_local(output.placement()),
      band_rows,
    )?;

    Some(Self { blur, frame })
  }

  /// The bands of the layer it reads, top to bottom.
  fn bands(&self) -> Vec<Placement> {
    let frame = self.frame.origin;

    self
      .blur
      .bands()
      .into_iter()
      .map(|band| band.translate(frame.x, frame.y))
      .collect()
  }

  /// Reads band `band` of [`Self::bands`] from `image`.
  fn read(&mut self, band: usize, image: &FilterImage) {
    let at = self.frame.to_local(image.placement());

    self.blur.read(band, image.pixmap.as_ref().pixels(), at);
  }

  fn region(&self, written: Placement) -> Option<FilterImage> {
    let pixmap = Pixmap::from_vec(
      self.blur.region(self.frame.to_local(written)),
      Size::new(written.width, written.height),
    )?;

    Some(FilterImage {
      pixmap,
      origin: Point {
        x: written.left,
        y: written.top,
      },
    })
  }
}

/// `bounds` and the pixels past them that drawing an image there through a transform samples.
pub(crate) fn sampled_bounds(bounds: SceneBounds) -> SceneBounds {
  const REACH: i32 = 2;

  SceneBounds {
    left: bounds.left.saturating_sub(REACH),
    top: bounds.top.saturating_sub(REACH),
    right: bounds.right.saturating_add(REACH),
    bottom: bounds.bottom.saturating_add(REACH),
  }
}

/// The pixels a `blur()` works on to fill `wanted` from a layer at `source`: what it writes, and
/// what lies within its reach of `wanted`. None where they are none.
pub(crate) fn blur_frame(
  filter: &Filter,
  source: SceneBounds,
  wanted: SceneBounds,
  zoom: f32,
  scale: Point<f32>,
  reference_box: SceneBounds,
) -> Option<Placement> {
  let map = |bounds, direction| filter.map_bounds_at(bounds, zoom, scale, reference_box, direction);
  let reach = map(wanted, MapDirection::Reverse);
  let written = map(source, MapDirection::Forward);
  let frame =
    CanvasViewport::covering(fit_to_max_texture_size(wanted, reach))?.clamp_bounds(written)?;

  FilterImage::frame(CanvasViewport::from(frame).bounds())
}

/// A filter chain's working image: its pixels, and where they sit in the layer the chain runs in.
pub(crate) struct FilterImage {
  pub(crate) pixmap: Pixmap,
  pub(crate) origin: Point<i32>,
}

impl FilterImage {
  /// The image within `region`, each pixel kept by `mask`'s coverage, reusing `self`'s buffer
  /// when it matches `region`.
  #[inline(never)]
  fn into_masked(self, mask: &CoverageMask, region: Placement) -> Option<Pixmap> {
    let dst_w = region.width as usize;
    let dst_h = region.height as usize;
    if dst_w == 0 || dst_h == 0 {
      return Pixmap::new(Size::new(region.width, region.height));
    }
    let src_w = self.pixmap.width() as usize;
    let src_h = self.pixmap.height() as usize;
    let mask_w = mask.placement.width as usize;
    let mask_h = mask.placement.height as usize;

    // Edges near `i32`'s bounds subtract past it, so the overlap is computed in `i64`.
    let reg_left = i64::from(region.left);
    let reg_top = i64::from(region.top);
    let reg_right = reg_left + dst_w as i64;
    let reg_bottom = reg_top + dst_h as i64;

    let img_left = i64::from(self.origin.x);
    let img_top = i64::from(self.origin.y);
    let img_right = img_left + src_w as i64;
    let img_bottom = img_top + src_h as i64;

    let m_left = i64::from(mask.placement.left);
    let m_top = i64::from(mask.placement.top);
    let m_right = m_left + mask_w as i64;
    let m_bottom = m_top + mask_h as i64;

    let ov_left = reg_left.max(img_left).max(m_left);
    let ov_top = reg_top.max(img_top).max(m_top);
    let ov_right = reg_right.min(img_right).min(m_right);
    let ov_bottom = reg_bottom.min(img_bottom).min(m_bottom);

    let in_place = img_left == reg_left && img_top == reg_top && src_w == dst_w && src_h == dst_h;

    if ov_left >= ov_right || ov_top >= ov_bottom {
      if in_place {
        let mut pixmap = self.pixmap;
        pixmap.data_mut().fill(0);
        return Some(pixmap);
      }
      return Pixmap::new(Size::new(region.width, region.height));
    }

    let x0 = (ov_left - reg_left) as usize;
    let x1 = (ov_right - reg_left) as usize;
    let y0 = (ov_top - reg_top) as usize;
    let y1 = (ov_bottom - reg_top) as usize;
    let img_dx = (ov_left - img_left) as usize;
    let img_dy = (ov_top - img_top) as usize;
    let mask_dx = (ov_left - m_left) as usize;
    let mask_dy = (ov_top - m_top) as usize;
    let span_w = x1 - x0;

    if in_place {
      let mut pixmap = self.pixmap;
      let pixels = pixmap.pixels_mut();
      pixels[..y0 * dst_w].fill([0; 4]);
      pixels[y1 * dst_w..].fill([0; 4]);
      for row_i in 0..(y1 - y0) {
        let row = &mut pixels[(y0 + row_i) * dst_w..][..dst_w];
        row[..x0].fill([0; 4]);
        row[x1..].fill([0; 4]);
        let alphas = &mask.alpha[(mask_dy + row_i) * mask_w + mask_dx..][..span_w];
        mask_row_in_place(&mut row[x0..x1], alphas);
      }
      return Some(pixmap);
    }

    let mut out = Pixmap::new(Size::new(region.width, region.height))?;
    let src_pixels = self.pixmap.as_ref().pixels();
    let dst_pixels = out.pixels_mut();
    for row_i in 0..(y1 - y0) {
      let dst = &mut dst_pixels[(y0 + row_i) * dst_w + x0..][..span_w];
      let src = &src_pixels[(img_dy + row_i) * src_w + img_dx..][..span_w];
      let alphas = &mask.alpha[(mask_dy + row_i) * mask_w + mask_dx..][..span_w];
      dst.copy_from_slice(src);
      mask_row_in_place(dst, alphas);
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

  /// Draws the image, whose space `to_canvas` places on `canvas`.
  pub(crate) fn draw(&self, canvas: &mut Canvas, to_canvas: Affine) {
    #[cfg(feature = "rayon")]
    {
      const MAX_EXACT: f32 = (1 << 22) as f32;
      if to_canvas.only_translation()
        && to_canvas.x.fract() == 0.0
        && to_canvas.y.fract() == 0.0
        && to_canvas.x.abs() < MAX_EXACT
        && to_canvas.y.abs() < MAX_EXACT
      {
        canvas.composite_filter_image(
          self.pixmap.as_ref(),
          Point::new(
            self.origin.x.saturating_add(to_canvas.x as i32),
            self.origin.y.saturating_add(to_canvas.y as i32),
          ),
        );
        return;
      }
    }

    canvas.overlay_image(
      self.pixmap.as_ref(),
      BorderProperties::default(),
      to_canvas * Affine::translation(self.origin.x as f32, self.origin.y as f32),
      ImageScalingAlgorithm::Auto,
      BlendMode::Normal,
    );
  }

  /// Where the image sits.
  fn placement(&self) -> Placement {
    Placement {
      left: self.origin.x,
      top: self.origin.y,
      width: self.pixmap.width(),
      height: self.pixmap.height(),
    }
  }

  /// The part of `bounds` an image can keep, or none where they cover nothing. Bounds past the
  /// pixmap budget keep to the max texture size from their corner, as cc clamps a render surface.
  fn frame(bounds: SceneBounds) -> Option<Placement> {
    let frame = CanvasViewport::covering(bounds)?.clamp_bounds(bounds)?;

    Some(if within_raster_pixel_budget(frame.width, frame.height) {
      frame
    } else {
      clamp_to_max_texture_size(frame)
    })
  }

  /// Blur on the frame's grid. Release the source after halving it, before
  /// allocating the output, even when the caller requests only one band.
  fn blurred(
    self,
    viewport: CanvasViewport,
    output: CanvasViewport,
    sigma: Point<f32>,
  ) -> Option<Self> {
    if let Some(mut blur) = LayerBlur::new(viewport, self.placement(), output, sigma, u32::MAX) {
      for band in 0..blur.bands().len() {
        blur.read(band, &self);
      }
      drop(self);
      return blur.region(output.placement());
    }

    if output.placement() != viewport.placement() {
      let bytes = blur_region(
        self.pixmap.as_ref().pixels(),
        viewport.to_local(self.placement()),
        viewport.size,
        viewport.to_local(output.placement()),
        sigma,
      );
      return Some(Self {
        pixmap: Pixmap::from_vec(bytes, output.size)?,
        origin: output.origin,
      });
    }
    let frame = viewport.placement();
    let mut image = self.reframed(viewport.bounds())?;

    blur_rgba_axes(
      image.pixmap.data_mut().as_chunks_mut::<4>().0,
      frame.width as usize,
      frame.height as usize,
      sigma,
    );
    Some(image)
  }

  /// The image over the part of `bounds` it can keep, its own pixels where they overlap and
  /// transparent elsewhere, or none where `bounds` covers nothing.
  pub(crate) fn reframed(self, bounds: SceneBounds) -> Option<Self> {
    let target = CanvasViewport::from(Self::frame(bounds)?);
    let source = CanvasViewport::from(self.placement());
    if source.placement() == target.placement() {
      return Some(self);
    }

    let mut data = self.pixmap.take();
    let len = target.size.width as usize * target.size.height as usize * 4;
    if let Some(overlap) = target.clamp_bounds(source.bounds()) {
      let from = source.to_local(overlap);
      let to = target.to_local(overlap);
      let width = overlap.width as usize * 4;
      let height = overlap.height as usize;
      let start = |at: Placement, stride: u32, row: usize| {
        ((at.top as usize + row) * stride as usize + at.left as usize) * 4
      };

      // Pack toward the front before changing stride. Expanding from the back then leaves
      // every row in place until it has been read.
      for row in 0..height {
        let src = start(from, source.size.width, row);
        data.copy_within(src..src + width, row * width);
      }
      data.resize(len, 0);
      let mut end = len;
      for row in (0..height).rev() {
        let dst = start(to, target.size.width, row);
        data.copy_within(row * width..(row + 1) * width, dst);
        data[dst + width..end].fill(0);
        end = dst;
      }
      data[..end].fill(0);
    } else {
      data.clear();
      data.resize(len, 0);
    }
    Some(Self {
      pixmap: Pixmap::from_vec(data, target.size)?,
      origin: target.origin,
    })
  }
}

fn wanted_after(
  filters: &[Filter],
  desired: SceneBounds,
  zoom: f32,
  scale: Point<f32>,
  reference_box: SceneBounds,
) -> Vec<SceneBounds> {
  // The pixels the filters after each one read to fill `desired`, mapped back once each, as a
  // reference filter parses its markup to map.
  let mut wanted_after = vec![desired; filters.len()];

  for index in (0..filters.len().saturating_sub(1)).rev() {
    wanted_after[index] = filters[index + 1].map_bounds_at(
      wanted_after[index + 1],
      zoom,
      scale,
      reference_box,
      MapDirection::Reverse,
    );
  }

  wanted_after
}

/// Runs `filters` over `image`, a layer drawn at `scale`, as Skia's `FilterResult` evaluates an
/// image filter graph: a filter that moves pixels writes a new image over what it reaches and
/// the filters after it read toward `desired`, so a source outside `desired` still casts what
/// lands inside it. A reference filter resolves its units against `reference_box`, Blink's
/// `FilterReferenceBox`, and paints its filter region. None where nothing reaches `desired`.
/// <https://github.com/google/skia/blob/main/src/core/SkImageFilterTypes.cpp>
fn mask_row_in_place(dst: &mut [[u8; 4]], alphas: &[u8]) {
  const RUN: usize = size_of::<u64>();
  let (dst_runs, dst_tail) = dst.as_chunks_mut::<RUN>();
  let (alpha_runs, alpha_tail) = alphas.as_chunks::<RUN>();

  for (pixels, alphas) in dst_runs.iter_mut().zip(alpha_runs) {
    match u64::from_ne_bytes(*alphas) {
      u64::MAX => {}
      0 => pixels.fill([0; 4]),
      _ => {
        for (pixel, &alpha) in pixels.iter_mut().zip(alphas) {
          *pixel = scale_premultiplied_pixel(*pixel, alpha);
        }
      }
    }
  }
  for (pixel, &alpha) in dst_tail.iter_mut().zip(alpha_tail) {
    *pixel = scale_premultiplied_pixel(*pixel, alpha);
  }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn filter_image(
  image: FilterImage,
  filters: &[Filter],
  context: &ResolvedStyle,
  scale: Point<f32>,
  reference_box: SceneBounds,
  desired: SceneBounds,
  budget: &PixelBudget,
) -> Result<Option<FilterImage>> {
  filter_image_clipped(
    image,
    filters,
    context,
    scale,
    reference_box,
    desired,
    None,
    budget,
  )
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn filter_image_clipped(
  image: FilterImage,
  filters: &[Filter],
  context: &ResolvedStyle,
  scale: Point<f32>,
  reference_box: SceneBounds,
  desired: SceneBounds,
  output_clip: Option<SceneBounds>,
  budget: &PixelBudget,
) -> Result<Option<FilterImage>> {
  let source = image.placement();
  let mut resident = Some(image);
  let result = LayerFilters::run(
    filters,
    context,
    scale,
    source,
    desired,
    reference_box,
    bands::Input::Image {
      image: &mut resident,
      budget,
      output_clip,
    },
  )?;
  Ok(result.and(resident))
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
}

#[cfg(test)]
mod tests {
  use crate::style::FromCssStr;
  use takumi_core::blur::blur_alpha_region;

  use super::*;
  use crate::{
    Fonts, RenderOptions,
    layout::node::Node,
    render,
    style::{Angle, Length, PercentageNumber, SizingContext},
    viewport::Viewport,
  };

  const UNSCALED: Point<f32> = Point { x: 1.0, y: 1.0 };

  #[test]
  fn reframing_reuses_the_layer_across_changes_of_stride() {
    let pixels = (1..=12).flat_map(|v| [v; 4]).collect();
    let image = FilterImage {
      origin: Point::new(0, 0),
      pixmap: Pixmap::from_vec(pixels, Size::new(4, 3)).unwrap(),
    };
    let buffer = image.pixmap.data().as_ptr();
    let crop = image
      .reframed(SceneBounds {
        left: 1,
        top: 1,
        right: 4,
        bottom: 3,
      })
      .unwrap();
    let padded = crop
      .reframed(SceneBounds {
        left: 0,
        top: 0,
        right: 4,
        bottom: 3,
      })
      .unwrap();
    assert_eq!(buffer, padded.pixmap.data().as_ptr());
    assert_eq!(
      padded.pixmap.pixels(),
      &[0, 0, 0, 0, 0, 6, 7, 8, 0, 10, 11, 12].map(|v| [v; 4])
    );
  }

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

  /// The context of a box in a viewport `size` wide and high.
  fn context(size: u32) -> takumi_core::context::BoxStyle {
    takumi_core::context::BoxStyle::root(
      takumi_core::context::RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((size, size)))
        .build(),
    )
  }

  /// `pixel` once `filters` run over it.
  fn filtered(pixel: [u8; 4], filters: &[Filter]) -> [u8; 4] {
    let context = context(1);
    let image = FilterImage {
      pixmap: Pixmap::from_vec(pixel.to_vec(), Size::new(1, 1)).unwrap(),
      origin: Point { x: 0, y: 0 },
    };
    let bounds = image.bounds();

    filter_image(
      image,
      filters,
      &context,
      UNSCALED,
      bounds,
      bounds,
      &PixelBudget::default(),
    )
    .unwrap()
    .map_or([0; 4], |image| image.pixmap.as_ref().pixels()[0])
  }

  #[test]
  fn bands_count_the_blur_passes_of_the_scaled_layer() {
    let filters = [
      Filter::from_css_str("blur(2px)").unwrap(),
      Filter::from_css_str("drop-shadow(0 0 4px black)").unwrap(),
    ];
    let context = context(4);

    let size = Size::new(16, 16);
    // The halved plane includes a pixel of padding on either side.
    let direct = 16 * 16;
    let halved = 10 * 10 + 10 * 10 + direct;
    assert_eq!(
      LayerFilters::pixels(size, &filters, &context, UNSCALED),
      2 * direct + direct + halved
    );
    let wide = Point::new(2.0, 1.0);
    let horizontal = 10 * 16 + 10 * 16 + direct;
    let twice = 10 * 10 + 6 * 10 + 8 * 10 + 10 * 10 + direct;
    assert_eq!(
      LayerFilters::pixels(size, &filters, &context, wide),
      2 * direct + horizontal + twice
    );
  }

  #[test]
  fn a_shadow_spends_the_room_its_blur_needs() {
    let mut pixmap = Pixmap::new(Size::new(4, 4)).unwrap();

    pixmap.data_mut().fill(255);

    let shadow = Filter::from_css_str("drop-shadow(0 0 100px black)").unwrap();
    let image = FilterImage {
      pixmap,
      origin: Point::new(0, 0),
    };
    let bounds = image.bounds();
    assert!(
      filter_image(
        image,
        &[shadow],
        &context(4),
        UNSCALED,
        bounds,
        bounds,
        &PixelBudget::new(10_000)
      )
      .is_err()
    );
  }

  /// A square of red, `blur` run over it in a layer drawn at `scale`.
  fn blurred(blur: f32, scale: Point<f32>) -> Vec<u8> {
    let context = context(64);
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
      &context,
      scale,
      bounds,
      bounds,
      &PixelBudget::default(),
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
  fn a_filter_alpha_blur_caps_its_sigma() {
    let blurred = |radius: f32| {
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
      let target = Placement {
        left: 0,
        top: 0,
        width: 1200,
        height: 1200,
      };
      let sigma = BlurType::Filter.to_sigma(radius);
      blur_alpha_region(
        &alpha,
        target,
        Size::new(1200, 1200),
        target,
        Point::new(sigma, sigma),
      )
    };

    assert_eq!(blurred(1000.0), blurred(532.0));
    assert_ne!(blurred(500.0), blurred(532.0));
  }

  #[test]
  fn drop_shadow_on_transparent_content_does_not_panic() {
    let shadow = Filter::from_css_str("drop-shadow(1px 1px 1px black)").unwrap();
    assert_eq!(filtered([0; 4], &[shadow]), [0; 4]);
  }

  #[test]
  fn into_masked_matches_scalar_in_place_and_copy() {
    let make_image = |origin: Point<i32>, w: u32, h: u32| {
      let mut pixmap = Pixmap::new(Size::new(w, h)).unwrap();
      for (i, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
        *pixel = [
          ((i * 7) & 255) as u8,
          ((i * 11) & 255) as u8,
          ((i * 17) & 255) as u8,
          255,
        ];
      }
      FilterImage { pixmap, origin }
    };
    let make_mask = |placement: Placement| {
      let len = placement.width as usize * placement.height as usize;
      let alpha: Vec<u8> = (0..len)
        .map(|i| match (i / 8) % 3 {
          0 => 0,
          1 => 255,
          _ => ((i * 31) & 255) as u8,
        })
        .collect();
      CoverageMask { placement, alpha }
    };

    let cases = [
      // Exact match: takes in-place path
      (
        Point::new(10, 20),
        (25u32, 17u32),
        Placement {
          left: 10,
          top: 20,
          width: 25,
          height: 17,
        },
        Placement {
          left: 10,
          top: 20,
          width: 25,
          height: 17,
        },
      ),
      // Exact match with partial mask overlap: clears margins in place
      (
        Point::new(10, 20),
        (25u32, 17u32),
        Placement {
          left: 10,
          top: 20,
          width: 25,
          height: 17,
        },
        Placement {
          left: 13,
          top: 22,
          width: 15,
          height: 10,
        },
      ),
      // Disjoint mask: zeroes in place
      (
        Point::new(10, 20),
        (25u32, 17u32),
        Placement {
          left: 10,
          top: 20,
          width: 25,
          height: 17,
        },
        Placement {
          left: 100,
          top: 100,
          width: 10,
          height: 10,
        },
      ),
      // Offset/smaller region: takes copy path
      (
        Point::new(0, 0),
        (30u32, 24u32),
        Placement {
          left: 5,
          top: 4,
          width: 21,
          height: 15,
        },
        Placement {
          left: 3,
          top: 2,
          width: 25,
          height: 20,
        },
      ),
    ];

    for (origin, (w, h), region, mask_rect) in cases {
      let src = make_image(origin, w, h);
      let mask = make_mask(mask_rect);
      // Scalar reference
      let mut expected = Pixmap::new(Size::new(region.width, region.height)).unwrap();
      for y in 0..region.height as i64 {
        let wy = i64::from(region.top) + y;
        let iy = wy - i64::from(src.origin.y);
        let my = wy - i64::from(mask.placement.top);
        if !(0..i64::from(h)).contains(&iy) || !(0..i64::from(mask.placement.height)).contains(&my)
        {
          continue;
        }
        for x in 0..region.width as i64 {
          let wx = i64::from(region.left) + x;
          let ix = wx - i64::from(src.origin.x);
          let mx = wx - i64::from(mask.placement.left);
          if !(0..i64::from(w)).contains(&ix) || !(0..i64::from(mask.placement.width)).contains(&mx)
          {
            continue;
          }
          let p = src.pixmap.as_ref().pixels()[iy as usize * w as usize + ix as usize];
          let a = mask.alpha[my as usize * mask.placement.width as usize + mx as usize];
          expected.pixels_mut()[y as usize * region.width as usize + x as usize] =
            p.map(|c| mul_div_255(c, a));
        }
      }
      let actual = src.into_masked(&mask, region).unwrap();
      assert_eq!(actual.pixels(), expected.pixels());
    }
  }

  #[test]
  fn clamped_blur_output_matches_unclamped_frame() {
    let frame = CanvasViewport::from(Placement {
      left: -30,
      top: -20,
      width: 140,
      height: 110,
    });
    let wanted = SceneBounds {
      left: 0,
      top: 0,
      right: 60,
      bottom: 50,
    };
    let sigma = Point::new(12.0, 12.0);
    let mut pixmap = Pixmap::new(frame.size).unwrap();
    for (i, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
      *pixel = [
        ((i * 5) & 255) as u8,
        ((i * 9) & 255) as u8,
        ((i * 13) & 255) as u8,
        255,
      ];
    }
    let full = FilterImage {
      pixmap: pixmap.clone(),
      origin: frame.origin,
    }
    .blurred(frame, frame, sigma)
    .unwrap();
    let clamped_vp = LayerBlur::output(frame, wanted, sigma, Some(wanted)).unwrap();
    assert_eq!(clamped_vp.bounds(), wanted);
    let clamped = FilterImage {
      pixmap,
      origin: frame.origin,
    }
    .blurred(frame, clamped_vp, sigma)
    .unwrap();
    assert_eq!(
      clamped.pixmap.pixels(),
      full.reframed(wanted).unwrap().pixmap.pixels()
    );
  }
}

use std::sync::{Arc, OnceLock};

use crate::{
  int_rect::IntRect,
  mipmap::DecodedImage,
  pixel_budget::{PixelBudget, area},
  pixmap::{Mask, Pixmap, PixmapRef},
  style::FillRule,
};
use smallvec::SmallVec;
use takumi_core::{
  Cache,
  geometry::{Placement, Point, Rect, Size},
  layout::background_image_geometry::{BackgroundLayer, ImageTiling},
  painter::BoxBackground,
  path::Path,
};

#[cfg(feature = "svg")]
use crate::resources::image::{ImageSource, SvgRaster};
#[cfg(feature = "svg")]
use crate::svg::SvgPixmapRasterizer;
use crate::{
  Bilerp, BilinearAxis, BilinearColumns, BilinearRows, BorderProperties, BoxStyle, DrawTarget,
  GradientTile, MaskView, PaddedTile, PaintSource, Result, SamplingOptions, checked_area, coverage,
  interpolate,
  layout::node::resolve_image,
  resources::{image::RenderedImage, image_buffer::ImageBuffer},
  style::*,
};

/// One layer's rendered tile and where its copies land, relative to the border box.
pub(crate) struct TileLayer {
  pub blend_mode: BlendMode,
  pub tile: BackgroundTile,
  pub xs: SmallVec<[f32; 1]>,
  pub ys: SmallVec<[f32; 1]>,
  /// The whole-pixel rectangle the tiles show in, when it is less than the painted area.
  pub dest: Option<Rect<f32>>,
}

impl TileLayer {
  /// A layer of one `tile` at `at`, drawn at its own size and unclipped.
  pub(crate) fn whole(tile: BackgroundTile, at: Point<f32>, blend_mode: BlendMode) -> Self {
    Self {
      blend_mode,
      tile,
      xs: [at.x].into(),
      ys: [at.y].into(),
      dest: None,
    }
  }

  /// Non-overlapping copies can cover at most the part of the frame that is visible.
  pub(crate) fn pixels(&self, visible: Size<u32>) -> u64 {
    let (width, height) = self.tile.dimensions();
    let columns = (u64::from(width) * self.xs.len() as u64).min(u64::from(visible.width));
    let rows = (u64::from(height) * self.ys.len() as u64).min(u64::from(visible.height));
    columns * rows
  }

  /// Whether every tile draws unclipped on whole pixels under `transform`, so it can blit without
  /// antialiasing the edges where its copies meet.
  pub(crate) fn blits(&self, transform: Affine) -> bool {
    if self.dest.is_some() || !transform.only_translation() {
      return false;
    }
    if transform.a == 1.0 && transform.b == 0.0 && transform.c == 0.0 && transform.d == 1.0 {
      return self
        .xs
        .iter()
        .all(|&x| whole_pixel(transform.x + x).is_some())
        && self
          .ys
          .iter()
          .all(|&y| whole_pixel(transform.y + y).is_some());
    }
    self.ys.iter().all(|&y| {
      self.xs.iter().all(|&x| {
        let placed = transform * Affine::translation(x, y);

        whole_pixel(placed.x).is_some() && whole_pixel(placed.y).is_some()
      })
    })
  }

  /// The part of the tile at `(x, y)` inside `area`, in the tile's pixels, or `None` when no part is.
  pub(crate) fn visible_part(&self, x: f32, y: f32, area: Rect<f32>) -> Option<IntRect> {
    let (width, height) = self.tile.dimensions();

    IntRect::checked_from_edges(
      (area.left - x).max(0.0).round() as i32,
      (area.top - y).max(0.0).round() as i32,
      (area.right - x).min(width as f32).round() as i32,
      (area.bottom - y).min(height as f32).round() as i32,
    )
  }

  /// Where the tile at `(x, y)` draws under `transform`, a translation within float error of whole
  /// pixels landing on them.
  pub(crate) fn tile_transform(&self, transform: Affine, x: f32, y: f32) -> Affine {
    let mut placed = transform * Affine::translation(x, y);

    if placed.only_translation()
      && let (Some(x), Some(y)) = (whole_pixel(placed.x), whole_pixel(placed.y))
    {
      placed.x = x;
      placed.y = y;
    }

    placed
  }

  /// A mask over a `size` pixmap, `offset` from the border box, keeping only `dest`.
  fn dest_mask(&self, size: Size<u32>, offset: Point<f32>) -> Option<Mask> {
    let dest = self.dest?;
    let size = Pixmap::checked_size(size.width, size.height)?;
    let rect = Rect::from_ltrb(
      dest.left + offset.x,
      dest.top + offset.y,
      dest.right + offset.x,
      dest.bottom + offset.y,
    )?;
    let coverage = coverage::fill_path_aliased(&Path::from_rect(rect), FillRule::NonZero, size);

    Mask::from_vec(coverage, size)
  }
}

/// The whole pixel `value` lies on, within the float error of the sums that place a tile.
fn whole_pixel(value: f32) -> Option<f32> {
  let rounded = value.round();

  ((value - rounded).abs() < 1e-3).then_some(rounded)
}

/// The device pixel `transform` moves the origin onto, when it is a translation by whole pixels
/// that leaves a `size` tile there within `i32` device coordinates.
fn device_pixel(transform: Affine, size: Size<u32>) -> Option<Point<i32>> {
  if !transform.only_translation() {
    return None;
  }

  let axis = |offset: f32, extent: u32| {
    let start = whole_pixel(offset)?;
    let start = i32::try_from(start as i64).ok()?;

    start.checked_add(i32::try_from(extent).ok()?)?;
    Some(start)
  };

  Some(Point::new(
    axis(transform.x, size.width)?,
    axis(transform.y, size.height)?,
  ))
}

pub(crate) fn rasterize_layers(
  budget: &PixelBudget,
  mut layers: impl Iterator<Item = Result<TileLayer>>,
  size: Size<u32>,
  context: &BoxStyle,
  border: BorderProperties,
  transform: Affine,
) -> Result<Option<BackgroundTile>> {
  rasterize_layers_dyn(budget, &mut layers, size, context, border, transform)
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn rasterize_layers_dyn(
  budget: &PixelBudget,
  layers: &mut dyn Iterator<Item = Result<TileLayer>>,
  size: Size<u32>,
  context: &BoxStyle,
  border: BorderProperties,
  transform: Affine,
) -> Result<Option<BackgroundTile>> {
  let Some(first) = layers.next().transpose()? else {
    return Ok(None);
  };
  if size.width == 0 || size.height == 0 {
    return Ok(None);
  }

  if checked_area(size.width, size.height, 4).is_none() {
    return Ok(None);
  }
  budget.spend(area(size))?;
  let Some(mut composed) = Pixmap::new(size) else {
    return Ok(None);
  };

  for layer in [Ok(first)].into_iter().chain(layers) {
    let layer = layer?;
    budget.spend(if layer.dest.is_some() {
      area(size)
    } else {
      layer.pixels(size)
    })?;
    let dest_mask = layer.dest_mask(
      size,
      Point {
        x: transform.x,
        y: transform.y,
      },
    );
    let clip = dest_mask.as_ref().map(MaskView::local);
    for &x in &layer.xs {
      for &y in &layer.ys {
        let layer_transform = layer.tile_transform(transform, x, y);

        let source = PaintSource::from(&layer.tile);
        DrawTarget {
          pixmap: composed.as_mut(),
          clip,
          glyphs: context.resources.cache().glyphs(),
        }
        .overlay(
          source,
          source.size(),
          border,
          layer_transform,
          SamplingOptions {
            logical_to_source: Affine::IDENTITY,
            algorithm: context.style.misc_inherited_data.image_rendering,
          },
          layer.blend_mode,
        );
      }
    }
  }

  Ok(Some(BackgroundTile::Pixmap(composed)))
}

/// Pixel-independent state for sampling a bitmap background tile.
#[derive(Clone, Copy)]
pub(crate) struct SampledBitmapView<'a> {
  source: PixmapRef<'a>,
  algorithm: ImageScalingAlgorithm,
  /// The size the tile is drawn at.
  logical_size: Size<u32>,
  /// The bilinear stage the tile's draw at its logical size samples the source with.
  bilerp: Bilerp,
}

impl<'a> SampledBitmapView<'a> {
  fn new(source: PixmapRef<'a>, width: u32, height: u32, algorithm: ImageScalingAlgorithm) -> Self {
    let logical_size = Size { width, height };
    let Size { width, height } = logical_size.map(|side| side.max(1) as f32);

    Self {
      source,
      algorithm,
      logical_size,
      bilerp: Bilerp::for_draw(
        Rect::from_xywh(0.0, 0.0, width, height),
        Affine::scale(
          source.width() as f32 / width,
          source.height() as f32 / height,
        ),
      ),
    }
  }

  /// The size the tile is drawn at.
  pub(crate) fn size(&self) -> Size<u32> {
    self.logical_size
  }

  /// The source pixmap when the tile is drawn at exactly the source's size, so destination pixel
  /// `(x, y)` is source pixel `(x, y)`.
  pub(crate) fn identity_source(&self) -> Option<PixmapRef<'a>> {
    (self.source.size() == self.logical_size).then_some(self.source)
  }

  /// Keep the `(x + 0.5) * source / logical` form, casts included.
  #[inline]
  pub(crate) fn sample(&self, x: u32, y: u32) -> [u8; 4] {
    interpolate(
      self.source.into(),
      self.algorithm,
      self.bilerp,
      (x as f32 + 0.5) * self.source.width() as f32 / self.logical_size.width.max(1) as f32,
      (y as f32 + 0.5) * self.source.height() as f32 / self.logical_size.height.max(1) as f32,
    )
    .unwrap_or([0; 4])
  }

  /// Column lookups for bilinear sampling of destination columns `x_start..x_start + width`, or
  /// `None` when the tile samples nearest.
  pub(crate) fn bilinear_rows(&self, x_start: u32, width: u32) -> Option<BilinearRows<'a>> {
    if matches!(self.algorithm, ImageScalingAlgorithm::Pixelated) {
      return None;
    }

    let source_width = self.source.width();
    let bilerp = self.bilerp;
    let columns = (x_start..x_start.checked_add(width)?)
      .map(|x| {
        BilinearAxis::new(
          (x as f32 + 0.5) * source_width as f32 / self.logical_size.width.max(1) as f32,
          source_width,
          bilerp,
        )
      })
      .collect();

    Some(BilinearRows::new(
      self.logical_size.height,
      bilerp,
      BilinearColumns::new(self.source, columns),
    ))
  }
}

pub(crate) enum BackgroundTile {
  Gradient(GradientTile),
  Pixmap(Pixmap),
  SampledBitmap {
    source: Arc<ImageBuffer>,
    width: u32,
    height: u32,
    algo: ImageScalingAlgorithm,
    cache: Cache,
    /// What cc decodes `source` to for a draw at the tile's size. Approximate: the tile decodes
    /// the whole image at its own scale and draws under the box's transform afterwards, where
    /// Blink decodes at the device scale, and only the visible subset of a single tile.
    decoded: OnceLock<DecodedImage>,
  },
  Color([u8; 4], Size<u32>),
}

impl BackgroundTile {
  pub(crate) fn needs_sampling(&self) -> bool {
    matches!(self, Self::Gradient(_) | Self::SampledBitmap { .. })
  }

  pub(crate) fn rasterize(&self) -> Option<Pixmap> {
    let (width, height) = self.dimensions();

    checked_area(width, height, 4)?;
    self.cut(IntRect::from_size(0, 0, width, height))
  }

  fn into_raster(self) -> Self {
    match self.rasterize() {
      Some(pixmap) => Self::Pixmap(pixmap),
      None => self,
    }
  }

  pub(crate) fn width(&self) -> u32 {
    match self {
      Self::Gradient(t) => t.width(),
      Self::Pixmap(t) => t.width(),
      Self::SampledBitmap { width, .. } => *width,
      Self::Color(_, size) => size.width,
    }
  }

  pub(crate) fn height(&self) -> u32 {
    match self {
      Self::Gradient(t) => t.height(),
      Self::Pixmap(t) => t.height(),
      Self::SampledBitmap { height, .. } => *height,
      Self::Color(_, size) => size.height,
    }
  }

  pub(crate) fn dimensions(&self) -> (u32, u32) {
    (self.width(), self.height())
  }

  /// Hoisted sampling state for a [`Self::SampledBitmap`].
  pub(crate) fn sampled_bitmap_view(&self) -> Option<SampledBitmapView<'_>> {
    let Self::SampledBitmap {
      source,
      width,
      height,
      algo,
      cache,
      decoded,
    } = self
    else {
      return None;
    };
    let image = PixmapRef::try_from(source.as_ref()).ok()?;
    let decoded = decoded.get_or_init(|| {
      DecodedImage::decode(
        image,
        image.bounds(),
        Affine::scale(
          *width as f32 / image.width() as f32,
          *height as f32 / image.height() as f32,
        ),
        *algo,
        Some((cache, source)),
      )
    });

    Some(SampledBitmapView::new(
      decoded.pixmap(image)?,
      *width,
      *height,
      *algo,
    ))
  }

  /// The tile's pixels inside `part`.
  pub(crate) fn cut(&self, part: IntRect) -> Option<Pixmap> {
    if let Self::Pixmap(pixmap) = self {
      return pixmap.clone_rect(part);
    }

    let mut cut = Pixmap::new(part.size())?;
    PaintSource::from(self).fill(&mut cut, part.left as u32, part.top as u32);
    Some(cut)
  }
}

/// Builds one tile of a background layer over `tile_w` by `tile_h` pixels, of an image rendered at
/// `image_size`, with its top-left pixel on device pixel `origin`.
fn render_tile(
  image: &BackgroundImage,
  #[cfg_attr(not(feature = "svg"), allow(unused_variables))] image_size: Size<f32>,
  tile_w: u32,
  tile_h: u32,
  origin: Point<i32>,
  context: &BoxStyle,
) -> Result<Option<BackgroundTile>> {
  Ok(match image {
    BackgroundImage::None => None,
    BackgroundImage::Linear(_) | BackgroundImage::Radial(_) | BackgroundImage::Conic(_) => {
      GradientTile::new(
        image,
        Size::new(tile_w as f32, tile_h as f32),
        origin,
        context,
      )
      .map(BackgroundTile::Gradient)
    }
    BackgroundImage::Url(url) => {
      let Ok(source) = resolve_image(url, &context.resources) else {
        return Ok(None);
      };

      if !source.is_drawable_at(tile_w, tile_h) {
        return Ok(None);
      }

      match &source {
        // An SVG lays out at the tile size, Blink's container size, and fills the tile's pixels.
        #[cfg(feature = "svg")]
        ImageSource::Svg(svg) => {
          let buffer = svg.rasterize_cached(
            SvgRaster::whole(image_size, tile_w, tile_h),
            context.style.misc_inherited_data.image_rendering,
            context,
            &SvgPixmapRasterizer,
          )?;

          Pixmap::try_from(buffer.as_ref())
            .ok()
            .map(BackgroundTile::Pixmap)
        }
        _ => match source.render_in_context(tile_w, tile_h, context)? {
          RenderedImage::Sampled { source, .. } => Some(BackgroundTile::SampledBitmap {
            source,
            width: tile_w,
            height: tile_h,
            algo: context.style.misc_inherited_data.image_rendering,
            cache: context.resources.cache().clone(),
            decoded: OnceLock::new(),
          }),
          RenderedImage::Rasterized(..) => None,
        },
      }
    }
  })
}

/// Renders each layer's tile and places its copies over `paint`, a rectangle in border-box space,
/// where they meet `visible`.
pub(crate) fn tile_layers<'a>(
  layers: &'a [BackgroundLayer<'a>],
  paint: Rect<f32>,
  visible: Rect<f32>,
  context: &'a BoxStyle,
  transform: Affine,
) -> impl Iterator<Item = Result<TileLayer>> + 'a {
  // Bilinear taps at the edge of `visible` read one pixel past it.
  let sampled = Rect {
    left: visible.left - 1.0,
    top: visible.top - 1.0,
    right: visible.right + 1.0,
    bottom: visible.bottom + 1.0,
  };

  layers
    .iter()
    .filter_map(move |layer| tile_layer(layer, paint, sampled, context, transform).transpose())
}

fn copy_pixmap(src: &Pixmap, dst: &mut Pixmap, dst_x: u32, dst_y: u32) {
  let row_bytes = src.width() as usize * 4;
  let dst_stride = dst.width() as usize * 4;
  let dst_data = dst.data_mut();
  let src_data = src.data();

  for y in 0..src.height() as usize {
    let src_start = y * row_bytes;
    let dst_start = (dst_y as usize + y) * dst_stride + dst_x as usize * 4;
    dst_data[dst_start..dst_start + row_bytes]
      .copy_from_slice(&src_data[src_start..src_start + row_bytes]);
  }
}

#[cfg(feature = "svg")]
fn resolve_svg(
  image: &BackgroundImage,
  context: &BoxStyle,
) -> Option<Arc<crate::resources::image::SvgSource>> {
  let BackgroundImage::Url(url) = image else {
    return None;
  };
  match resolve_image(url, &context.resources).ok()? {
    ImageSource::Svg(svg) => Some(svg),
    _ => None,
  }
}

/// Whether `pixels` shows at most the corners of four tiles. A long, flat tile can be larger than
/// the area and still repeat many times in it, where one raster of the tile serves every repeat.
#[cfg(feature = "svg")]
fn is_cut_by_area(tiling: &ImageTiling, pixels: Placement) -> bool {
  let left = tiling.dest.left + pixels.left as f32;
  let top = tiling.dest.top + pixels.top as f32;
  let (xs, ys) = tiling.origins_within(Rect {
    left,
    top,
    right: left + pixels.width as f32,
    bottom: top + pixels.height as f32,
  });

  xs.len() <= 2 && ys.len() <= 2
}

/// Rasterizes only the visible part of a large SVG tile across its copies covering `pixels`.
#[cfg(feature = "svg")]
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn rasterize_visible_svg(
  svg: &crate::resources::image::SvgSource,
  tiling: &ImageTiling,
  pixels: Placement,
  context: &BoxStyle,
) -> Result<Option<Pixmap>> {
  let Some(size) = Pixmap::checked_size(pixels.width, pixels.height) else {
    return Ok(None);
  };
  let ox = tiling.dest.left + pixels.left as f32;
  let oy = tiling.dest.top + pixels.top as f32;
  let visible = Rect {
    left: ox,
    top: oy,
    right: ox + pixels.width as f32,
    bottom: oy + pixels.height as f32,
  };
  let (xs, ys) = tiling.origins_within(visible);
  if xs.is_empty() || ys.is_empty() {
    return Ok(None);
  }
  let sx = tiling.image_size.width / tiling.tile.width;
  let sy = tiling.image_size.height / tiling.tile.height;
  let mut composed: Option<Pixmap> = None;

  for &y in &ys {
    let out_t = (y - oy - 0.5).ceil().max(0.0) as i32;
    let out_b = (y + tiling.tile.height - oy - 0.5)
      .ceil()
      .min(pixels.height as f32) as i32;
    if out_b <= out_t {
      continue;
    }
    let ch = (out_b - out_t) as u32;
    for &x in &xs {
      let out_l = (x - ox - 0.5).ceil().max(0.0) as i32;
      let out_r = (x + tiling.tile.width - ox - 0.5)
        .ceil()
        .min(pixels.width as f32) as i32;
      if out_r <= out_l {
        continue;
      }
      let cw = (out_r - out_l) as u32;
      let buffer = svg.rasterize_cached(
        SvgRaster::cropped(
          tiling.image_size,
          Point::new((ox + out_l as f32 - x) * sx, (oy + out_t as f32 - y) * sy),
          Size::new(cw as f32 * sx, ch as f32 * sy),
          cw,
          ch,
        ),
        context.style.misc_inherited_data.image_rendering,
        context,
        &SvgPixmapRasterizer,
      )?;
      let Ok(piece) = Pixmap::try_from(buffer.as_ref()) else {
        continue;
      };
      if out_l == 0 && out_t == 0 && cw == pixels.width && ch == pixels.height {
        return Ok(Some(piece));
      }
      let target = match &mut composed {
        Some(target) => target,
        None => {
          let Some(pixmap) = Pixmap::new(size) else {
            return Ok(None);
          };
          composed.insert(pixmap)
        }
      };
      copy_pixmap(&piece, target, out_l as u32, out_t as u32);
    }
  }

  Ok(composed)
}

#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn tile_layer(
  layer: &BackgroundLayer<'_>,
  paint: Rect<f32>,
  sampled: Rect<f32>,
  context: &BoxStyle,
  transform: Affine,
) -> Result<Option<TileLayer>> {
  let tiling = layer.tiling;
  let Some(pixels) = visible_pixels(tiling.dest, sampled) else {
    return Ok(None);
  };

  if !lands_on_pixels(&tiling) {
    return Ok(
      rasterize_pattern::<true>(layer.image, &tiling, pixels, context)?.map(|pattern| {
        TileLayer::whole(
          BackgroundTile::Pixmap(pattern),
          Point {
            x: tiling.dest.left + pixels.left as f32,
            y: tiling.dest.top + pixels.top as f32,
          },
          layer.blend_mode,
        )
      }),
    );
  }

  let (mut xs, mut ys) = tiling.origins_within(sampled);
  if xs.is_empty() || ys.is_empty() {
    return Ok(None);
  }

  let tile_w = tiling.tile.width as u32;
  let tile_h = tiling.tile.height as u32;
  let tile_area = u64::from(tile_w) * u64::from(tile_h);
  let visible_area = u64::from(pixels.width) * u64::from(pixels.height);

  #[cfg(feature = "svg")]
  if tile_area > visible_area
    && is_cut_by_area(&tiling, pixels)
    && let Some(svg) = resolve_svg(layer.image, context)
  {
    return Ok(
      rasterize_visible_svg(&svg, &tiling, pixels, context)?.map(|pixmap| {
        TileLayer::whole(
          BackgroundTile::Pixmap(pixmap),
          Point {
            x: tiling.dest.left + pixels.left as f32,
            y: tiling.dest.top + pixels.top as f32,
          },
          layer.blend_mode,
        )
      }),
    );
  }

  let lone = tiling.lone_origin();
  // A tile drawn once shades on the device's pixels, and a repeated one on its own, as Skia's
  // picture shader rasterizes it.
  let origin = lone.and_then(|Point { x, y }| {
    device_pixel(
      transform * Affine::translation(x, y),
      Size::new(tile_w, tile_h),
    )
  });
  let Some(tile) = render_tile(
    layer.image,
    tiling.image_size,
    tile_w,
    tile_h,
    origin.unwrap_or_default(),
    context,
  )?
  else {
    return Ok(None);
  };
  let mut tile = if lone.is_none()
    && xs.len().saturating_mul(ys.len()) > 1
    && tile_area <= visible_area
    && tile.needs_sampling()
  {
    tile.into_raster()
  } else {
    tile
  };

  let spacing_w = tiling.spacing.width as u32;
  let spacing_h = tiling.spacing.height as u32;
  if xs.len().saturating_mul(ys.len()) > 256
    && ((spacing_w == 0 && spacing_h == 0) || layer.blend_mode == BlendMode::Normal)
  {
    let step_w = tile_w.saturating_add(spacing_w);
    let step_h = tile_h.saturating_add(spacing_h);
    if step_w > 0 && step_h > 0 && (step_w < 64 || step_h < 64) {
      let rx = (64 / step_w).max(1).min(xs.len() as u32) as usize;
      let ry = (64 / step_h).max(1).min(ys.len() as u32) as usize;
      if (rx > 1 || ry > 1)
        && let Some(src) = tile.rasterize()
        && let Some(mut super_tile) = Pixmap::new(Size::new(rx as u32 * step_w, ry as u32 * step_h))
      {
        for iy in 0..ry {
          for ix in 0..rx {
            copy_pixmap(
              &src,
              &mut super_tile,
              ix as u32 * step_w,
              iy as u32 * step_h,
            );
          }
        }
        tile = BackgroundTile::Pixmap(super_tile);
        xs = xs.into_iter().step_by(rx).collect();
        ys = ys.into_iter().step_by(ry).collect();
      }
    }
  }

  Ok(Some(TileLayer {
    tile,
    xs,
    ys,
    dest: (!tiling.covers(paint)).then_some(tiling.dest),
    blend_mode: layer.blend_mode,
  }))
}

/// The pixels of `dest`, counted on its own grid, that `paint` covers, as a shader filling `dest`
/// under the box's clip draws only those.
fn visible_pixels(dest: Rect<f32>, paint: Rect<f32>) -> Option<Placement> {
  // Whole pixels by which `outer` reaches past `inner`.
  let overhang = |outer: f32, inner: f32| (outer - inner).max(0.0).floor() as i32;
  let width = (dest.right - dest.left).round() as i32;
  let height = (dest.bottom - dest.top).round() as i32;

  Placement::from_bounds(
    overhang(paint.left, dest.left),
    overhang(paint.top, dest.top),
    width - overhang(dest.right, paint.right),
    height - overhang(dest.bottom, paint.bottom),
  )
}

/// Whether every tile of `tiling` covers whole pixels of its `dest`, so a tile rendered on its own
/// pixel grid blits.
fn lands_on_pixels(tiling: &ImageTiling) -> bool {
  let whole = |value: f32| whole_pixel(value).is_some();

  whole(tiling.tile.width)
    && whole(tiling.tile.height)
    && whole(tiling.spacing.width)
    && whole(tiling.spacing.height)
    && whole(tiling.phase.x - tiling.dest.left)
    && whole(tiling.phase.y - tiling.dest.top)
}

/// Paints `image` tiled over the `pixels` of `tiling`'s `dest` as Skia's shaders do, after Blink's
/// `GeneratedImage::DrawPattern`.
fn rasterize_pattern<const ROWS: bool>(
  image: &BackgroundImage,
  tiling: &ImageTiling,
  pixels: Placement,
  context: &BoxStyle,
) -> Result<Option<Pixmap>> {
  let dest = tiling.dest;
  let (width, height) = (pixels.width, pixels.height);
  let Some(size) = Pixmap::checked_size(width, height) else {
    return Ok(None);
  };
  let Some(len) = checked_area(width, height, 4) else {
    return Ok(None);
  };
  let visible_area = u64::from(width) * u64::from(height);
  let tile_w = tiling.tile.width.ceil() as u32;
  let tile_h = tiling.tile.height.ceil() as u32;
  let tile_area = u64::from(tile_w) * u64::from(tile_h);

  #[cfg(feature = "svg")]
  if tile_area > visible_area
    && is_cut_by_area(tiling, pixels)
    && let Some(svg) = resolve_svg(image, context)
  {
    return rasterize_visible_svg(&svg, tiling, pixels, context);
  }

  let content = match GradientTile::new(image, tiling.tile, Point::default(), context) {
    Some(gradient) => {
      let tile = BackgroundTile::Gradient(gradient);
      if u64::from(tile.width()) * u64::from(tile.height()) <= visible_area {
        tile.into_raster()
      } else {
        tile
      }
    }
    None => {
      let Some(tile) = render_tile(
        image,
        tiling.image_size,
        tile_w,
        tile_h,
        Point::default(),
        context,
      )?
      else {
        return Ok(None);
      };
      tile
    }
  };
  // Blink's `Image::DrawPattern` decodes a repeated bitmap for the pattern's scale, so a tile that
  // lands off whole pixels decodes here for its fractional size. Approximate: Blink decodes at the
  // device scale through the pattern shader, where this decodes at the tile's scale before the
  // box's transform applies.
  let decoded = match &content {
    BackgroundTile::SampledBitmap { source, algo, .. } => {
      PixmapRef::try_from(source.as_ref()).ok().map(|image| {
        let decoded = DecodedImage::decode(
          image,
          image.bounds(),
          Affine::scale(
            tiling.tile.width / image.width() as f32,
            tiling.tile.height / image.height() as f32,
          ),
          *algo,
          Some((context.resources.cache(), source)),
        );

        (image, decoded, *algo)
      })
    }
    _ => None,
  };
  let image_rendering = context.style.misc_inherited_data.image_rendering;
  let (source, algorithm) = match (&content, &decoded) {
    (_, Some((image, decoded, algorithm))) => {
      (decoded.pixmap(*image).map(PaintSource::Pixmap), *algorithm)
    }
    (BackgroundTile::Pixmap(pixmap), None) => (Some(PaintSource::from(pixmap)), image_rendering),
    (BackgroundTile::Gradient(_), None) => (Some(PaintSource::from(&content)), image_rendering),
    _ => (None, image_rendering),
  };
  let source_per_tile = source.map(|source| Size {
    width: source.size().width as f32 / tiling.tile.width,
    height: source.size().height as f32 / tiling.tile.height,
  });
  let padded = source.map(|source| PaddedTile::new(source, tiling.spacing));
  // A tile larger than the visible area is sampled directly where it shows instead of
  // materializing a full padded copy of the entire tile.
  let padded_pixmap = padded.and_then(|padded| {
    (u64::from(padded.width()) * u64::from(padded.height()) <= visible_area)
      .then(|| padded.to_pixmap::<ROWS>())
      .flatten()
  });
  let source = match &padded_pixmap {
    Some(pixmap) => Some(PaintSource::from(pixmap.as_ref())),
    None => padded.as_ref().map(PaintSource::Padded),
  };
  let step = tiling.step();
  let bilerp = source_per_tile.map_or(Bilerp::Lowp, |scale| {
    Bilerp::for_draw(
      Rect::from_xywh(0.0, 0.0, tiling.tile.width, tiling.tile.height),
      Affine::translation(1.0, 1.0) * Affine::scale(scale.width, scale.height),
    )
  });
  let column = |i| {
    (dest.left + (pixels.left as usize + i) as f32 + 0.5 - tiling.phase.x).rem_euclid(step.width)
  };
  let row = |j| {
    (dest.top + (pixels.top as usize + j) as f32 + 0.5 - tiling.phase.y).rem_euclid(step.height)
  };
  let mut data = vec![0; len];
  #[cfg(not(target_arch = "wasm32"))]
  if let (Some(PaintSource::Pixmap(source)), Some(scale), Bilerp::Lowp) =
    (source, source_per_tile, bilerp)
    && ROWS
    && !matches!(algorithm, ImageScalingAlgorithm::Pixelated)
    && let Some(columns) = (0..width as usize)
      .map(|i| {
        let u = column(i);
        (u < tiling.tile.width)
          .then(|| BilinearAxis::new(u * scale.width + 1.0, source.width(), bilerp))
      })
      .collect::<Option<Vec<_>>>()
  {
    let mut columns = BilinearColumns::new(source, columns);
    for (j, out) in data
      .as_chunks_mut::<4>()
      .0
      .chunks_exact_mut(width as usize)
      .enumerate()
    {
      let v = row(j);
      if v < tiling.tile.height {
        columns.fill(
          BilinearAxis::new(v * scale.height + 1.0, source.height(), bilerp),
          out,
        );
      }
    }
    return Ok(Pixmap::from_vec(data, size));
  }

  for (j, out) in data.chunks_exact_mut(width as usize * 4).enumerate() {
    let v = row(j);

    if v >= tiling.tile.height {
      continue;
    }
    for (i, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
      let u = column(i);

      if u >= tiling.tile.width {
        continue;
      }
      let color = match (source, source_per_tile) {
        (Some(source), Some(scale)) => interpolate(
          source,
          algorithm,
          bilerp,
          u * scale.width + 1.0,
          v * scale.height + 1.0,
        )
        .unwrap_or([0; 4]),
        _ => [0; 4],
      };

      *pixel = color;
    }
  }

  Ok(Pixmap::from_vec(data, size))
}

/// The layers that cover `visible`, drawn from bottom to top.
pub(crate) fn background_layers<'a>(
  background: &'a BoxBackground<'a>,
  visible: Rect<f32>,
  context: &'a BoxStyle,
  transform: Affine,
  include_color: bool,
) -> impl Iterator<Item = Result<TileLayer>> + 'a {
  let color = background.color.filter(|_| include_color).map(|color| {
    Ok(TileLayer::whole(
      BackgroundTile::Color(color.premultiplied(), background.size.map(|v| v as u32)),
      background.offset,
      BlendMode::Normal,
    ))
  });
  color.into_iter().chain(tile_layers(
    &background.layers,
    background.border_box(),
    visible,
    context,
    transform,
  ))
}

#[cfg(test)]
mod tests;

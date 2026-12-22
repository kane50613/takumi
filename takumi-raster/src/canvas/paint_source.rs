use takumi_core::geometry::Size;

use super::{blit::OverlayBounds, within_pixmap_pixel_budget};
use crate::{
  BackgroundTile, BilinearRows, ColorTile, GradientRows, SampledBitmapView,
  pixmap::{Pixmap, PixmapRef},
  style::ImageScalingAlgorithm,
};

#[derive(Clone, Copy)]
pub(crate) enum PaintSource<'a> {
  Pixmap(PixmapRef<'a>),
  BackgroundTile(&'a BackgroundTile),
  ColorTile(&'a ColorTile),
}

impl<'a> PaintSource<'a> {
  /// Shade the tile in rows if the sampler would read at least that many texels.
  pub(super) fn resolve_for_sampling(
    self,
    bounds: OverlayBounds,
    algorithm: ImageScalingAlgorithm,
    raster: &'a mut Option<Pixmap>,
  ) -> ResolvedSource<'a> {
    let resolved = self.resolve();
    let Self::BackgroundTile(tile) = self else {
      return resolved;
    };

    if !tile.needs_sampling() || matches!(resolved, ResolvedSource::Direct(Self::Pixmap(_))) {
      return resolved;
    }

    let taps = if matches!(algorithm, ImageScalingAlgorithm::Pixelated) {
      1
    } else {
      4
    };
    let samples = u64::from(bounds.width()) * (bounds.y_max - bounds.y_min) as u64;
    let size = Size::new(tile.width(), tile.height());

    if u64::from(size.width) * u64::from(size.height) <= samples * taps
      && within_pixmap_pixel_budget(size)
      && let Some(pixmap) = tile.rasterize()
    {
      return raster.insert(pixmap).as_ref().into();
    }

    resolved
  }

  pub(crate) fn width(self) -> u32 {
    match self {
      Self::Pixmap(pixmap) => pixmap.width(),
      Self::BackgroundTile(tile) => tile.width(),
      Self::ColorTile(tile) => tile.width(),
    }
  }

  pub(crate) fn height(self) -> u32 {
    match self {
      Self::Pixmap(pixmap) => pixmap.height(),
      Self::BackgroundTile(tile) => tile.height(),
      Self::ColorTile(tile) => tile.height(),
    }
  }

  pub(crate) fn get_pixel(self, x: u32, y: u32) -> [u8; 4] {
    match self {
      Self::Pixmap(pixmap) => {
        let width = pixmap.width();
        let height = pixmap.height();
        if x >= width || y >= height {
          return [0; 4];
        }
        let index = (y * width + x) as usize;
        pixmap.pixels()[index]
      }
      Self::BackgroundTile(tile) => tile.get_pixel(x, y),
      Self::ColorTile(tile) => tile.get_pixel(x, y),
    }
  }

  /// The form pixel loops sample from, resolved once. Loops reading more than one pixel resolve first.
  pub(crate) fn resolve(self) -> ResolvedSource<'a> {
    let Self::BackgroundTile(tile) = self else {
      return ResolvedSource::Direct(self);
    };

    match tile {
      BackgroundTile::Pixmap(source) => {
        ResolvedSource::Direct(Self::Pixmap(source.as_ref().as_ref()))
      }
      _ => match tile.sampled_bitmap_view() {
        Some(view) => match view.identity_source() {
          Some(source) => ResolvedSource::Direct(Self::Pixmap(source)),
          None => ResolvedSource::Bitmap(view),
        },
        None => ResolvedSource::Direct(self),
      },
    }
  }

  /// Rows for destination columns `x_start..x_start + width`, resolved once so
  /// every row fill reads pixels the cheapest way the source allows.
  pub(crate) fn rows(self, x_start: u32, width: u32) -> RowSource<'a> {
    if let Some(color) = self.premultiplied_constant() {
      return RowSource::Constant(color);
    }

    match self.resolve() {
      ResolvedSource::Direct(Self::Pixmap(source)) => RowSource::Copy { source, x_start },
      ResolvedSource::Direct(Self::BackgroundTile(BackgroundTile::Gradient(tile))) => {
        RowSource::Gradient(tile.rows(x_start, width))
      }
      ResolvedSource::Bitmap(view) => {
        if let Some(rows) = view.bilinear_rows(x_start, width) {
          return RowSource::Bilinear(rows);
        }
        RowSource::Sampled {
          source: ResolvedSource::Bitmap(view),
          x_start,
        }
      }
      source => RowSource::Sampled { source, x_start },
    }
  }

  pub(crate) fn as_pixmap_ref(self) -> Option<PixmapRef<'a>> {
    match self.resolve() {
      ResolvedSource::Direct(Self::Pixmap(source)) => Some(source),
      _ => None,
    }
  }

  pub(crate) fn premultiplied_constant(self) -> Option<[u8; 4]> {
    match self {
      Self::ColorTile(tile) => Some(tile.get_pixel(0, 0)),
      Self::BackgroundTile(BackgroundTile::Color(tile)) => Some(tile.get_pixel(0, 0)),
      _ => None,
    }
  }
}

/// A [`PaintSource`] after [`PaintSource::resolve`].
#[derive(Clone, Copy)]
pub(crate) enum ResolvedSource<'a> {
  Direct(PaintSource<'a>),
  Bitmap(SampledBitmapView<'a>),
  Padded(PaddedTile<'a>),
}

impl ResolvedSource<'_> {
  pub(crate) fn width(self) -> u32 {
    match self {
      Self::Direct(source) => source.width(),
      Self::Bitmap(view) => view.size().width,
      Self::Padded(tile) => tile.width(),
    }
  }

  pub(crate) fn height(self) -> u32 {
    match self {
      Self::Direct(source) => source.height(),
      Self::Bitmap(view) => view.size().height,
      Self::Padded(tile) => tile.height(),
    }
  }

  pub(crate) fn get_pixel(self, x: u32, y: u32) -> [u8; 4] {
    match self {
      Self::Direct(source) => source.get_pixel(x, y),
      Self::Bitmap(view) => view.sample(x, y),
      Self::Padded(tile) => tile.get_pixel(x, y),
    }
  }
}

/// `source` inside a one-pixel border: on an axis without spacing, the neighbouring tile's edge,
/// as Skia's repeat tiling filters across the seam, and transparent on one with spacing.
#[derive(Clone, Copy)]
pub(crate) struct PaddedTile<'a> {
  source: PaintSource<'a>,
  spacing: Size<f32>,
}

impl<'a> PaddedTile<'a> {
  pub(crate) fn new(source: PaintSource<'a>, spacing: Size<f32>) -> Self {
    Self { source, spacing }
  }

  pub(crate) fn width(self) -> u32 {
    self.source.width() + 2
  }

  pub(crate) fn height(self) -> u32 {
    self.source.height() + 2
  }

  pub(crate) fn get_pixel(self, x: u32, y: u32) -> [u8; 4] {
    let wrap = |index: u32, len: u32, gap: f32| match index {
      _ if len == 0 => None,
      0 if gap == 0.0 => Some(len - 1),
      0 => None,
      index if index == len + 1 && gap == 0.0 => Some(0),
      index if index > len => None,
      index => Some(index - 1),
    };
    let x = wrap(x, self.source.width(), self.spacing.width);
    let y = wrap(y, self.source.height(), self.spacing.height);

    match x.zip(y) {
      Some((x, y)) => self.source.get_pixel(x, y),
      None => [0; 4],
    }
  }

  /// The padded pixels, none where they are past the pixmap budget.
  pub(crate) fn to_pixmap(self) -> Option<Pixmap> {
    let width = self.width();
    let size = Size::new(width, self.height());

    if !within_pixmap_pixel_budget(size) {
      return None;
    }

    let mut padded = Pixmap::new(size)?;

    for (index, pixel) in padded.pixels_mut().iter_mut().enumerate() {
      *pixel = self.get_pixel(index as u32 % width, index as u32 / width);
    }

    Some(padded)
  }
}

/// A paint source read one destination row at a time.
pub(crate) enum RowSource<'a> {
  Copy {
    source: PixmapRef<'a>,
    x_start: u32,
  },
  Bilinear(BilinearRows<'a>),
  Constant([u8; 4]),
  Gradient(GradientRows<'a>),
  Sampled {
    source: ResolvedSource<'a>,
    x_start: u32,
  },
}

impl RowSource<'_> {
  /// Fills `dst` with source row `y`, one pixel per destination column.
  pub(crate) fn fill(&self, y: u32, dst: &mut [[u8; 4]]) {
    match self {
      Self::Copy { source, x_start } => {
        let start = y as usize * source.width() as usize + *x_start as usize;
        dst.copy_from_slice(&source.pixels()[start..start + dst.len()]);
      }
      Self::Bilinear(rows) => rows.fill(y, dst),
      Self::Constant(color) => dst.fill(*color),
      Self::Gradient(rows) => rows.fill(y, 0, dst),
      Self::Sampled { source, x_start } => {
        for (i, pixel) in dst.iter_mut().enumerate() {
          *pixel = source.get_pixel(x_start + i as u32, y);
        }
      }
    }
  }
}

impl<'a> From<PixmapRef<'a>> for ResolvedSource<'a> {
  fn from(value: PixmapRef<'a>) -> Self {
    Self::Direct(PaintSource::Pixmap(value))
  }
}

impl<'a> From<PixmapRef<'a>> for PaintSource<'a> {
  fn from(value: PixmapRef<'a>) -> Self {
    Self::Pixmap(value)
  }
}

impl<'a> From<&'a Pixmap> for PaintSource<'a> {
  fn from(value: &'a Pixmap) -> Self {
    Self::Pixmap(value.as_ref())
  }
}

impl<'a> From<&'a BackgroundTile> for PaintSource<'a> {
  fn from(value: &'a BackgroundTile) -> Self {
    Self::BackgroundTile(value)
  }
}

impl<'a> From<&'a ColorTile> for PaintSource<'a> {
  fn from(value: &'a ColorTile) -> Self {
    Self::ColorTile(value)
  }
}

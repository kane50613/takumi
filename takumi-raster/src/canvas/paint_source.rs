use takumi_core::{geometry::Size, resources::image::within_raster_pixel_budget};

use crate::{
  BackgroundTile, BilinearRows, GradientRows, GradientTile, SampledBitmapView,
  pixmap::{Pixmap, PixmapRef},
  style::ImageScalingAlgorithm,
};

#[derive(Clone, Copy)]
pub(crate) enum PaintSource<'a> {
  Pixmap(PixmapRef<'a>),
  Color([u8; 4], Size<u32>),
  Gradient(&'a GradientTile),
  Bitmap(SampledBitmapView<'a>),
  Padded(&'a PaddedTile<'a>),
}

impl<'a> PaintSource<'a> {
  /// Shades the tile in rows when `samples`, the pixels the sampler draws, read at least that many
  /// texels.
  pub(super) fn resolve_for_sampling(
    self,
    samples: impl FnOnce() -> u64,
    algorithm: ImageScalingAlgorithm,
    raster: &'a mut Option<Pixmap>,
  ) -> Self {
    if !matches!(self, Self::Gradient(_) | Self::Bitmap(_)) {
      return self;
    }
    let taps = if matches!(algorithm, ImageScalingAlgorithm::Pixelated) {
      1
    } else {
      4
    };
    let size = self.size();

    if u64::from(size.width) * u64::from(size.height) <= samples() * taps
      && within_raster_pixel_budget(size.width, size.height)
      && let Some(pixmap) = self.rasterize(size)
    {
      return raster.insert(pixmap).as_ref().into();
    }

    self
  }

  fn rasterize(self, size: Size<u32>) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(size)?;
    self.fill(&mut pixmap, 0, 0);
    Some(pixmap)
  }

  pub(crate) fn fill(self, pixmap: &mut Pixmap, left: u32, top: u32) {
    let width = pixmap.width();
    let mut rows = self.rows(left, width);
    for (y, row) in pixmap
      .pixels_mut()
      .chunks_exact_mut(width as usize)
      .enumerate()
    {
      rows.fill(top + y as u32, row);
    }
  }

  pub(crate) fn size(self) -> Size<u32> {
    match self {
      Self::Pixmap(p) => p.size(),
      Self::Color(_, size) => size,
      Self::Gradient(tile) => Size::new(tile.width(), tile.height()),
      Self::Bitmap(view) => view.size(),
      Self::Padded(tile) => Size::new(tile.width(), tile.height()),
    }
  }

  pub(crate) fn get_pixel(self, x: u32, y: u32) -> [u8; 4] {
    match self {
      Self::Pixmap(p) => p.pixels()[y as usize * p.width() as usize + x as usize],
      Self::Color(color, _) => color,
      Self::Gradient(tile) => tile.get_pixel(x, y),
      Self::Bitmap(view) => view.sample(x, y),
      Self::Padded(tile) => tile.get_pixel(x, y),
    }
  }

  pub(crate) fn rows(self, x_start: u32, width: u32) -> RowSource<'a> {
    match self {
      Self::Color(color, _) => RowSource::Constant(color),
      Self::Pixmap(source) => RowSource::Copy { source, x_start },
      Self::Gradient(tile) => RowSource::Gradient(tile.rows(x_start, width)),
      Self::Bitmap(view) if let Some(rows) = view.bilinear_rows(x_start, width) => {
        RowSource::Bilinear(rows)
      }
      source => RowSource::Sampled { source, x_start },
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
    self.source.size().width + 2
  }

  pub(crate) fn height(self) -> u32 {
    self.source.size().height + 2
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
    let x = wrap(x, self.source.size().width, self.spacing.width);
    let y = wrap(y, self.source.size().height, self.spacing.height);

    match x.zip(y) {
      Some((x, y)) => self.source.get_pixel(x, y),
      None => [0; 4],
    }
  }

  /// The padded pixels, none where they are past the pixmap budget.
  pub(crate) fn to_pixmap<const ROWS: bool>(self) -> Option<Pixmap> {
    let width = self.width();
    let size = Size::new(width, self.height());

    if !within_raster_pixel_budget(size.width, size.height) {
      return None;
    }

    let mut padded = Pixmap::new(size)?;

    #[cfg(not(target_arch = "wasm32"))]
    if ROWS && let PaintSource::Pixmap(source) = self.source {
      if source.width() == 0 || source.height() == 0 {
        return Some(padded);
      }
      let width = width as usize;
      let pixels = padded.pixels_mut();
      for (row, source) in pixels
        .chunks_exact_mut(width)
        .skip(1)
        .zip(source.pixels().chunks_exact(source.width() as usize))
      {
        row[1..width - 1].copy_from_slice(source);
        if self.spacing.width == 0.0 {
          row[0] = row[width - 2];
          row[width - 1] = row[1];
        }
      }
      if self.spacing.height == 0.0 {
        let last = source.height() as usize * width;
        pixels.copy_within(last..last + width, 0);
        pixels.copy_within(width..2 * width, last + width);
      }

      return Some(padded);
    }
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
    source: PaintSource<'a>,
    x_start: u32,
  },
}

impl RowSource<'_> {
  /// Fills `dst` with source row `y`, one pixel per destination column.
  pub(crate) fn fill(&mut self, y: u32, dst: &mut [[u8; 4]]) {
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
          *pixel = source.get_pixel(*x_start + i as u32, y);
        }
      }
    }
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
    match value {
      BackgroundTile::Color(color, size) => Self::Color(*color, *size),
      BackgroundTile::Gradient(tile) => Self::Gradient(tile),
      BackgroundTile::Pixmap(pixmap) => pixmap.into(),
      BackgroundTile::SampledBitmap { .. } => match value.sampled_bitmap_view() {
        Some(view) => view
          .identity_source()
          .map_or(Self::Bitmap(view), Self::Pixmap),
        None => Self::Color([0; 4], Size::new(value.width(), value.height())),
      },
    }
  }
}

use takumi_core::{Cache, geometry::Size};

use crate::{
  canvas::Canvas,
  pipeline::{LANES, Rgba},
  write::Bitmap,
};

/// Bytes from a fixed hash of `index`, so every test run sees the same noise.
pub(crate) fn noise(index: usize, salt: u32) -> u8 {
  ((index as u32 ^ salt).wrapping_mul(2_654_435_761) >> 13) as u8
}

impl Canvas {
  /// Test-only infallible constructor, falling back to 1x1 when `size` cannot be
  /// allocated. Production code uses [`Canvas::try_new`] and surfaces the error.
  pub(crate) fn new(size: Size<u32>) -> Self {
    Self::try_new(size, Cache::default()).unwrap_or_else(|| {
      Self::try_new(
        Size {
          width: 1,
          height: 1,
        },
        Cache::default(),
      )
      .expect("1x1 pixmap always allocates")
    })
  }
}

impl Rgba {
  /// `color` in every lane.
  pub(crate) fn splat([r, g, b, a]: [f32; 4]) -> Self {
    Self {
      r: [r; LANES],
      g: [g; LANES],
      b: [b; LANES],
      a: [a; LANES],
    }
  }
}

#[cfg(not(feature = "svg"))]
impl crate::pixmap::Pixmap {
  pub(crate) fn pixels(&self) -> &[[u8; 4]] {
    self.as_ref().pixels()
  }
}

impl Bitmap {
  /// A transparent black bitmap.
  pub(crate) fn new(width: u32, height: u32) -> Self {
    Self::from_pixel(width, height, [0; 4])
  }

  /// A bitmap filled with `pixel`.
  pub(crate) fn from_pixel(width: u32, height: u32, pixel: [u8; 4]) -> Self {
    let count = (width as usize)
      .checked_mul(height as usize)
      .expect("the bitmap fits in memory");

    Self::from_raw(width, height, pixel.repeat(count)).expect("the bitmap fits in memory")
  }

  /// A bitmap whose pixel at `(x, y)` is `pixel(x, y)`.
  pub(crate) fn from_fn(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Self {
    let data = (0..height)
      .flat_map(|y| (0..width).map(move |x| (x, y)))
      .flat_map(|(x, y)| pixel(x, y))
      .collect();

    Self::from_raw(width, height, data).expect("the bitmap fits in memory")
  }

  /// The pixels with their coordinates, row-major.
  pub(crate) fn enumerate_pixels(&self) -> impl Iterator<Item = (u32, u32, &[u8; 4])> {
    let width = self.width().max(1);

    self
      .pixels()
      .iter()
      .enumerate()
      .map(move |(index, pixel)| (index as u32 % width, index as u32 / width, pixel))
  }

  pub(crate) fn get_pixel(&self, x: u32, y: u32) -> &[u8; 4] {
    let index = y as usize * self.width() as usize + x as usize;

    &self.pixels()[index]
  }

  pub(crate) fn put_pixel(&mut self, x: u32, y: u32, pixel: [u8; 4]) {
    let index = y as usize * self.width() as usize + x as usize;

    self.pixels_mut()[index] = pixel;
  }
}

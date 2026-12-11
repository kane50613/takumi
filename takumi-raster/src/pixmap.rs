//! Premultiplied RGBA8 pixmaps and A8 coverage masks, owned and borrowed.

use crate::int_rect::IntRect;
use takumi_core::{
  geometry::{Placement, Size},
  resources::image_buffer::ImageBuffer,
};

/// The byte length of a `size` buffer of `bytes_per_pixel` pixels, none where a row's byte count
/// leaves `i32`, as Skia's `SkImageInfo::validRowBytes` requires.
fn byte_len(size: Size<u32>, bytes_per_pixel: usize) -> Option<usize> {
  let row = (size.width as usize).checked_mul(bytes_per_pixel)?;

  i32::try_from(row).ok()?;
  row.checked_mul(size.height as usize)
}

/// A premultiplied RGBA8 image.
#[derive(Clone, PartialEq)]
pub(crate) struct Pixmap {
  data: Vec<u8>,
  size: Size<u32>,
}

/// A borrowed [`Pixmap`].
#[derive(Clone, Copy)]
pub(crate) struct PixmapRef<'a> {
  data: &'a [u8],
  size: Size<u32>,
}

/// A mutably borrowed [`Pixmap`].
pub(crate) struct PixmapMut<'a> {
  data: &'a mut [u8],
  size: Size<u32>,
}

impl Pixmap {
  /// Copies the pixels under `region`, which must lie inside the pixmap.
  pub(crate) fn read_region(&self, region: Placement) -> Vec<u8> {
    let row_bytes = region.width as usize * 4;
    let width = self.width() as usize;
    let data = self.data();
    let mut raw = vec![0; row_bytes * region.height as usize];

    for (y, dest_row) in raw.chunks_exact_mut(row_bytes).enumerate() {
      let start = ((region.top as usize + y) * width + region.left as usize) * 4;
      dest_row.copy_from_slice(&data[start..start + row_bytes]);
    }

    raw
  }

  /// The size of a `width` by `height` pixmap or mask, none where either is zero.
  pub(crate) fn checked_size(width: u32, height: u32) -> Option<Size<u32>> {
    (width > 0 && height > 0).then_some(Size::new(width, height))
  }

  /// A transparent `size` pixmap, none where it is empty or too large.
  pub(crate) fn new(size: Size<u32>) -> Option<Self> {
    let size = Pixmap::checked_size(size.width, size.height)?;

    Some(Self {
      data: vec![0; byte_len(size, 4)?],
      size,
    })
  }

  /// A `size` pixmap over `data`, none where its length does not match.
  pub(crate) fn from_vec(data: Vec<u8>, size: Size<u32>) -> Option<Self> {
    (Some(data.len()) == byte_len(size, 4)).then_some(Self { data, size })
  }

  pub(crate) fn size(&self) -> Size<u32> {
    self.size
  }

  pub(crate) fn width(&self) -> u32 {
    self.size.width
  }

  pub(crate) fn height(&self) -> u32 {
    self.size.height
  }

  pub(crate) fn data(&self) -> &[u8] {
    &self.data
  }

  pub(crate) fn data_mut(&mut self) -> &mut [u8] {
    &mut self.data
  }

  #[cfg(feature = "svg")]
  pub(crate) fn pixels(&self) -> &[[u8; 4]] {
    self.data.as_chunks().0
  }

  pub(crate) fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
    self.data.as_chunks_mut().0
  }

  pub(crate) fn take(self) -> Vec<u8> {
    self.data
  }

  pub(crate) fn as_ref(&self) -> PixmapRef<'_> {
    PixmapRef {
      data: &self.data,
      size: self.size,
    }
  }

  pub(crate) fn as_mut(&mut self) -> PixmapMut<'_> {
    PixmapMut {
      data: &mut self.data,
      size: self.size,
    }
  }

  /// A copy of the pixels `rect` covers, clipped to the pixmap.
  pub(crate) fn clone_rect(&self, rect: IntRect) -> Option<Self> {
    self.as_ref().clone_rect(rect)
  }
}

impl<'a> PixmapRef<'a> {
  /// A `size` pixmap over `data`, none where its length does not match.
  pub(crate) fn from_bytes(data: &'a [u8], size: Size<u32>) -> Option<Self> {
    let size = Pixmap::checked_size(size.width, size.height)?;

    (Some(data.len()) == byte_len(size, 4)).then_some(Self { data, size })
  }

  pub(crate) fn size(self) -> Size<u32> {
    self.size
  }

  pub(crate) fn width(self) -> u32 {
    self.size.width
  }

  pub(crate) fn height(self) -> u32 {
    self.size.height
  }

  pub(crate) fn pixels(self) -> &'a [[u8; 4]] {
    self.data.as_chunks().0
  }

  /// The rect of every pixel.
  pub(crate) fn bounds(self) -> IntRect {
    IntRect::from_size(0, 0, self.width(), self.height())
  }

  pub(crate) fn to_owned(self) -> Pixmap {
    Pixmap {
      data: self.data.to_vec(),
      size: self.size,
    }
  }

  /// A copy of the pixels `rect` covers, clipped to the pixmap.
  pub(crate) fn clone_rect(self, rect: IntRect) -> Option<Pixmap> {
    let rect = self.bounds().intersection(&rect)?;
    let mut copy = Pixmap::new(rect.size())?;
    let row = rect.width() as usize * 4;

    for (y, target) in copy.data.chunks_exact_mut(row).enumerate() {
      let start = ((rect.top as usize + y) * self.width() as usize + rect.left as usize) * 4;

      target.copy_from_slice(&self.data[start..start + row]);
    }

    Some(copy)
  }
}

impl<'a> PixmapMut<'a> {
  /// A `size` pixmap over `data`, none where its length does not match.
  pub(crate) fn from_bytes(data: &'a mut [u8], size: Size<u32>) -> Option<Self> {
    let size = Pixmap::checked_size(size.width, size.height)?;

    (Some(data.len()) == byte_len(size, 4)).then_some(Self { data, size })
  }

  pub(crate) fn size(&self) -> Size<u32> {
    self.size
  }

  pub(crate) fn width(&self) -> u32 {
    self.size.width
  }

  pub(crate) fn height(&self) -> u32 {
    self.size.height
  }

  pub(crate) fn data_mut(&mut self) -> &mut [u8] {
    self.data
  }

  pub(crate) fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
    self.data.as_chunks_mut().0
  }

  #[cfg(feature = "svg")]
  pub(crate) fn as_ref(&self) -> PixmapRef<'_> {
    PixmapRef {
      data: self.data,
      size: self.size,
    }
  }
}

impl<'a> TryFrom<&'a ImageBuffer> for PixmapRef<'a> {
  type Error = ();

  fn try_from(buffer: &'a ImageBuffer) -> Result<Self, Self::Error> {
    PixmapRef::from_bytes(buffer.data(), Size::new(buffer.width(), buffer.height())).ok_or(())
  }
}

impl TryFrom<&ImageBuffer> for Pixmap {
  type Error = ();

  fn try_from(buffer: &ImageBuffer) -> Result<Self, Self::Error> {
    PixmapRef::try_from(buffer).map(PixmapRef::to_owned)
  }
}

/// An A8 coverage mask.
#[derive(Clone, PartialEq)]
pub(crate) struct Mask {
  data: Vec<u8>,
  size: Size<u32>,
}

impl Mask {
  /// An uncovered `size` mask, none where it is empty or too large.
  pub(crate) fn new(size: Size<u32>) -> Option<Self> {
    let size = Pixmap::checked_size(size.width, size.height)?;

    Some(Self {
      data: vec![0; byte_len(size, 1)?],
      size,
    })
  }

  /// A `size` mask over `data`, none where its length does not match.
  pub(crate) fn from_vec(data: Vec<u8>, size: Size<u32>) -> Option<Self> {
    (Some(data.len()) == byte_len(size, 1)).then_some(Self { data, size })
  }

  pub(crate) fn width(&self) -> u32 {
    self.size.width
  }

  pub(crate) fn height(&self) -> u32 {
    self.size.height
  }

  pub(crate) fn data(&self) -> &[u8] {
    &self.data
  }

  pub(crate) fn data_mut(&mut self) -> &mut [u8] {
    &mut self.data
  }
}

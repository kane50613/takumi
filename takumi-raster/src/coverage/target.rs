//! The A8 mask a fill writes, with the rules by which Skia's scan converter adds up partial
//! coverage: `SkA8_Coverage_Blitter` (`src/core/SkBlitter_A8.cpp`), and `MaskAdditiveBlitter` and
//! `RunBasedAdditiveBlitter` (`src/core/SkScan_AAAPath.cpp`).

use std::ops::Range;

use takumi_core::geometry::{Placement, Rect, Size};

/// An integer rect, `SkIRect`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct IntBounds {
  pub(super) left: i32,
  pub(super) top: i32,
  pub(super) right: i32,
  pub(super) bottom: i32,
}

impl IntBounds {
  /// The bounds of a `size` mask at the origin.
  pub(super) const fn of_size(size: Size<u32>) -> Self {
    Self {
      left: 0,
      top: 0,
      right: size.width as i32,
      bottom: size.height as i32,
    }
  }

  /// `safeRoundOut` in `SkScan_AntiPath.cpp`: `SkRect::roundOut`, pinned to the range a
  /// supersampled coordinate can hold.
  pub(super) fn round_out(rect: Rect<f32>) -> Self {
    const LIMIT: i32 = i32::MAX >> 2;

    let pin = |value: f32| (value as i32).clamp(-LIMIT, LIMIT);

    Self {
      left: pin(rect.left.floor()),
      top: pin(rect.top.floor()),
      right: pin(rect.right.ceil()),
      bottom: pin(rect.bottom.ceil()),
    }
  }

  /// The bounds as a float rect, none where they are inverted.
  pub(super) fn to_rect(self) -> Option<Rect<f32>> {
    Rect::from_ltrb(
      self.left as f32,
      self.top as f32,
      self.right as f32,
      self.bottom as f32,
    )
  }

  pub(super) const fn width(self) -> i32 {
    self.right.saturating_sub(self.left)
  }

  pub(super) const fn height(self) -> i32 {
    self.bottom.saturating_sub(self.top)
  }

  pub(super) const fn is_empty(self) -> bool {
    self.right <= self.left || self.bottom <= self.top
  }

  pub(super) const fn contains(self, other: Self) -> bool {
    self.left <= other.left
      && self.top <= other.top
      && self.right >= other.right
      && self.bottom >= other.bottom
  }

  pub(super) fn intersect(self, other: Self) -> Self {
    Self {
      left: self.left.max(other.left),
      top: self.top.max(other.top),
      right: self.right.min(other.right),
      bottom: self.bottom.min(other.bottom),
    }
  }

  pub(super) fn union(self, other: Self) -> Self {
    Self {
      left: self.left.min(other.left),
      top: self.top.min(other.top),
      right: self.right.max(other.right),
      bottom: self.bottom.max(other.bottom),
    }
  }
}

/// Snaps alphas within 8 of 0 or 255 to them, as `RunBasedAdditiveBlitter::snapAlpha` does.
pub(super) const fn snap_alpha(alpha: u8) -> u8 {
  match alpha {
    0..8 => 0,
    248.. => 0xFF,
    _ => alpha,
  }
}

/// A window into the scan's coordinate system. Writes outside it are dropped.
pub(super) struct Target {
  pub(super) mask: Vec<u8>,
  pub(super) origin: (i32, i32),
  pub(super) size: Size<i32>,
  /// Whether the path is small enough for `MaskAdditiveBlitter`, which adds to the mask itself.
  /// Otherwise a row is summed first, and its snapped alphas replace what the mask holds.
  pub(super) small: bool,
  /// The columns coverage may be added to, which edge drift can leave by a pixel.
  sides: (i32, i32),
  row: Vec<u8>,
  y: i32,
  dirty: Range<usize>,
}

impl Target {
  pub(super) fn new(region: Placement) -> Self {
    let size = Size::new(region.width, region.height);
    Self {
      origin: (region.left, region.top),
      mask: vec![0; size.width as usize * size.height as usize],
      size: size.map(|side| side as i32),
      small: true,
      sides: (0, size.width as i32),
      row: Vec::new(),
      y: -1,
      dirty: 0..0,
    }
  }

  /// Chooses how coverage adds up for a path with `bounds`, `MaskAdditiveBlitter::CanHandleRect`.
  pub(super) fn begin(&mut self, bounds: IntBounds) {
    let right = (bounds.right - self.origin.0).clamp(0, self.size.width);

    self.sides = ((bounds.left - self.origin.0).clamp(0, right), right);
    let stride = (i64::from(bounds.width()) + 3) & !3;

    self.small = bounds.width() <= 32 && stride * i64::from(bounds.height()) <= 1024;
    if !self.small {
      self.row = vec![0; self.size.width as usize];
    }
  }

  /// The columns of `x..x + len` between `left` and `right`, and how many lie before them.
  #[inline]
  fn columns(x: i32, len: i32, (left, right): (i32, i32)) -> (Range<usize>, usize) {
    let start = x.clamp(left, right);
    let end = (x + len).clamp(start, right);

    (start as usize..end as usize, (start - x).max(0) as usize)
  }

  #[inline]
  fn span(&mut self, y: i32, columns: Range<usize>) -> &mut [u8] {
    if !(0..self.size.height).contains(&y) {
      return &mut [];
    }

    let row = y as usize * self.size.width as usize;

    &mut self.mask[row + columns.start..row + columns.end]
  }

  /// Replaces the coverage of one pixel by `alpha`, or adds to it.
  #[inline]
  pub(super) fn pixel(&mut self, x: i32, y: i32, alpha: u8, replace: bool) {
    if alpha == 0 {
      return;
    }
    if !replace && !self.small {
      return self.add(x, y, 1, alpha);
    }

    let (left, right) = if replace {
      (0, self.size.width)
    } else {
      self.sides
    };

    if (left..right).contains(&x) && (0..self.size.height).contains(&y) {
      let pixel = &mut self.mask[y as usize * self.size.width as usize + x as usize];

      *pixel = if replace {
        alpha
      } else {
        pixel.saturating_add(alpha)
      };
    }
  }

  /// Replaces the coverage of `len` pixels by `alpha`.
  #[inline]
  pub(super) fn store(&mut self, x: i32, y: i32, len: i32, alpha: u8) {
    if alpha != 0 {
      let (columns, _) = Self::columns(x, len, (0, self.size.width));

      self.span(y, columns).fill(alpha);
    }
  }

  /// Replaces the coverage of each pixel that `alphas` covers.
  #[inline]
  pub(super) fn store_each(&mut self, x: i32, y: i32, alphas: &[u8]) {
    let (columns, skip) = Self::columns(x, alphas.len() as i32, (0, self.size.width));

    for (pixel, alpha) in self
      .span(y, columns)
      .iter_mut()
      .zip(alphas.iter().skip(skip))
    {
      if *alpha != 0 {
        *pixel = *alpha;
      }
    }
  }

  /// The pixels coverage is added to, and how many of `len` lie left of them.
  #[inline]
  fn sum(&mut self, x: i32, y: i32, len: i32) -> (&mut [u8], usize) {
    let (columns, skip) = Self::columns(x, len, self.sides);

    if self.small {
      return (self.span(y, columns), skip);
    }
    if y != self.y {
      self.flush();
      self.y = y;
    }
    if self.dirty.is_empty() {
      self.dirty = columns.clone();
    } else if !columns.is_empty() {
      self.dirty = self.dirty.start.min(columns.start)..self.dirty.end.max(columns.end);
    }

    (&mut self.row[columns], skip)
  }

  /// Adds `alpha` to the coverage of `len` pixels.
  #[inline]
  pub(super) fn add(&mut self, x: i32, y: i32, len: i32, alpha: u8) {
    for pixel in self.sum(x, y, len).0 {
      *pixel = pixel.saturating_add(alpha);
    }
  }

  /// Adds to the coverage of each pixel of `alphas`.
  #[inline]
  pub(super) fn add_each(&mut self, x: i32, y: i32, alphas: &[u8]) {
    let (pixels, skip) = self.sum(x, y, alphas.len() as i32);

    for (pixel, alpha) in pixels.iter_mut().zip(alphas.iter().skip(skip)) {
      *pixel = pixel.saturating_add(*alpha);
    }
  }

  /// `RunBasedAdditiveBlitter::flush`: stores the row's snapped alphas.
  pub(super) fn flush(&mut self) {
    let dirty = std::mem::take(&mut self.dirty);

    if (0..self.size.height).contains(&self.y) {
      let row = self.y as usize * self.size.width as usize;
      let pixels = &mut self.mask[row + dirty.start..row + dirty.end];

      for (pixel, alpha) in pixels.iter_mut().zip(&self.row[dirty.clone()]) {
        let alpha = snap_alpha(*alpha);

        if alpha != 0 {
          *pixel = alpha;
        }
      }
    }
    self.row[dirty].fill(0);
  }

  /// Fills an upright rect given as columns and rows, each a start and a length, with the alpha
  /// where they meet. The middle row is stored, the others are added or stored by `write`.
  pub(super) fn grid(
    &mut self,
    columns: [(i32, i32); 3],
    rows: [(i32, i32); 3],
    write: fn(&mut Self, i32, i32, i32, u8),
    alpha: impl Fn(usize, usize) -> u8,
  ) {
    let columns = columns.map(|(x, len)| (x - self.origin.0, len));
    for (row, (top, height)) in rows.into_iter().enumerate() {
      let write = if row == 1 { Self::store } else { write };

      let top = top - self.origin.1;
      for y in top.max(0)..(top + height).min(self.size.height) {
        for (column, (x, len)) in columns.into_iter().enumerate() {
          if len > 0 {
            write(self, x, y, len, alpha(column, row));
          }
        }
      }
    }
  }
}

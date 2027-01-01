//! The canvas of an animation, whose frames are disposed of immediately before the next is drawn.

#[cfg(any(feature = "gif", feature = "png"))]
use super::{Dispose, FrameInfo};

pub(crate) type Area = (u32, u32, u32, u32);

#[derive(Clone, Debug, Default)]
pub(crate) struct Canvas {
  pub(crate) pixels: Vec<[u8; 4]>,
  /// What the last frame clears before the next.
  pending: Option<Area>,
  /// The pixels from before the last frame, when they come back after it.
  before: Option<Vec<[u8; 4]>>,
  #[cfg(feature = "webp-reader")]
  blank: bool,
}

impl Canvas {
  #[cfg(feature = "webp-reader")]
  pub(crate) fn is_blank(&self) -> bool {
    self.pixels.is_empty() || self.blank
  }

  #[cfg(feature = "webp-reader")]
  pub(crate) fn replace(&mut self, pixels: Vec<[u8; 4]>, area: Area, clears: bool) {
    self.pixels = pixels;
    self.pending = clears.then_some(area);
    self.blank = clears;
  }

  #[cfg(feature = "webp-reader")]
  pub(crate) fn draw(
    &mut self,
    (width, height): (u32, u32),
    area: Area,
    clears: bool,
    mut draw: impl FnMut(usize, &mut [[u8; 4]], Option<Area>),
  ) {
    let blank = self.is_blank();
    let cleared = self.dispose((width, height));
    for (index, row) in self.rows(width, area).enumerate() {
      draw(index, row, cleared);
    }
    self.pending = clears.then_some(area);
    self.blank = clears && (blank || area == (0, 0, width, height));
  }

  /// Draws a frame, or when it is not `shown` only what it leaves for the frames after it.
  #[cfg(any(feature = "gif", feature = "png"))]
  pub(crate) fn draw_frame(
    &mut self,
    size: (u32, u32),
    frame: &FrameInfo,
    shown: bool,
    draw: impl FnOnce(&mut [[u8; 4]]),
  ) {
    if !shown && frame.dispose == Dispose::Previous {
      return;
    }
    self.dispose(size);
    if shown && frame.dispose == Dispose::Previous {
      self.before = Some(self.pixels.clone());
    }
    if shown || frame.dispose == Dispose::Keep {
      draw(&mut self.pixels);
    }
    self.pending = (frame.dispose == Dispose::Background).then_some(frame.rect);
  }

  /// Takes back the last frame if the pixels from before it return after it.
  #[cfg(any(feature = "gif", feature = "png", feature = "webp"))]
  pub(crate) fn undo(&mut self) -> bool {
    self
      .before
      .take()
      .map(|pixels| self.pixels = pixels)
      .is_some()
  }

  /// Clears what the last frame leaves to be cleared, and returns where.
  fn dispose(&mut self, (width, height): (u32, u32)) -> Option<Area> {
    self.pixels.resize(width as usize * height as usize, [0; 4]);
    let cleared = self.pending.take();
    if let Some(area) = cleared {
      for row in self.rows(width, area) {
        row.fill([0; 4]);
      }
    }
    cleared
  }

  fn rows(&mut self, width: u32, (x, y, w, h): Area) -> impl Iterator<Item = &mut [[u8; 4]]> {
    let start = x.min(width) as usize;
    let end = x.saturating_add(w).min(width) as usize;
    self
      .pixels
      .chunks_exact_mut(width as usize)
      .skip(y as usize)
      .take(if start == end { 0 } else { h as usize })
      .filter_map(move |row| row.get_mut(start..end))
  }
}

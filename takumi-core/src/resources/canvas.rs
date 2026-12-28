//! Straight-alpha animation frames, disposed immediately before the next frame is drawn.

use std::mem;

pub(super) type Area = (u32, u32, u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dispose {
  Keep,
  Background,
  Previous,
}

#[derive(Default)]
pub(super) struct Canvas {
  pub(super) pixels: Vec<[u8; 4]>,
  saved: Vec<[u8; 4]>,
  pending: Option<(Area, Dispose)>,
  blank: bool,
}

impl Canvas {
  pub(super) fn is_blank(&self) -> bool {
    self.pixels.is_empty() || self.blank
  }

  #[cfg(feature = "webp-reader")]
  pub(super) fn replace(&mut self, pixels: Vec<[u8; 4]>, area: Area, dispose: Dispose) {
    self.pixels = pixels;
    self.pending = Some((area, dispose));
    self.blank = dispose == Dispose::Background;
  }

  pub(super) fn draw(
    &mut self,
    (width, height): (u32, u32),
    area: Area,
    dispose: Dispose,
    mut draw: impl FnMut(usize, &mut [[u8; 4]], Option<Area>),
  ) {
    let blank = self.is_blank();
    self.pixels.resize(width as usize * height as usize, [0; 4]);
    let cleared = match self.pending.take() {
      Some((rect, Dispose::Background)) => {
        for row in self.rows(width, rect) {
          row.fill([0; 4]);
        }
        Some(rect)
      }
      Some((_, Dispose::Previous)) => {
        mem::swap(&mut self.pixels, &mut self.saved);
        None
      }
      _ => None,
    };
    if dispose == Dispose::Previous {
      self.saved.clone_from(&self.pixels);
    }
    for (index, row) in self.rows(width, area).enumerate() {
      draw(index, row, cleared);
    }
    self.pending = Some((area, dispose));
    self.blank = match dispose {
      Dispose::Keep => false,
      Dispose::Previous => blank,
      Dispose::Background => blank || area == (0, 0, width, height),
    };
  }

  fn rows(&mut self, width: u32, (x, y, w, h): Area) -> impl Iterator<Item = &mut [[u8; 4]]> {
    let start = x.min(width) as usize;
    let end = x.saturating_add(w).min(width) as usize;
    self
      .pixels
      .chunks_exact_mut(width as usize)
      .skip(y as usize)
      .take(if start == end { 0 } else { h as usize })
      .map(move |row| &mut row[start..end])
  }
}

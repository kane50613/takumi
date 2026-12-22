//! Indexed colors for PNG and GIF.

use color_quant::NeuQuant;
use gif::Frame as GifFrame;

use crate::{Bitmap, webp::has_any_alpha_pixel};

/// Most colors a palette holds.
const MAX_COLORS: usize = 256;

/// Rows between the ones checked before the whole image is, so most images with more colors stop
/// after a fraction of their pixels.
const SAMPLE_STRIDE: usize = 16;

/// An image's colors and the index of each pixel's.
pub(crate) struct Palette {
  /// One index per pixel into `colors`, row by row.
  pub(crate) indices: Vec<u8>,
  colors: Vec<[u8; 4]>,
}

impl Palette {
  /// The palette of `rgba`, or `None` when it holds more than 256 colors.
  pub(crate) fn of(rgba: &Bitmap) -> Option<Self> {
    let mut table = ColorTable::default();
    let mut colors = Vec::with_capacity(MAX_COLORS);
    if rgba.width() == 0 {
      return None;
    }

    for row in rgba.rows().step_by(SAMPLE_STRIDE) {
      for pixel in row.as_chunks::<4>().0 {
        table.index(*pixel, &mut colors)?;
      }
    }

    let mut indices = Vec::with_capacity(rgba.as_raw().len() / 4);
    let mut rest = rgba.pixels();

    // Flat art is mostly runs of one color, which fill their indices at once.
    while let Some(&pixel) = rest.first() {
      let run = rest
        .iter()
        .position(|other| *other != pixel)
        .unwrap_or(rest.len());

      indices.resize(indices.len() + run, table.index(pixel, &mut colors)?);
      rest = &rest[run..];
    }
    Some(Self { indices, colors })
  }

  /// The `PLTE` entries: each color's red, green and blue.
  pub(crate) fn rgb(&self) -> Vec<u8> {
    self
      .colors
      .iter()
      .flat_map(|color| [color[0], color[1], color[2]])
      .collect()
  }

  /// The `tRNS` entries, each color's alpha, or `None` when every color is opaque.
  pub(crate) fn alphas(&self) -> Option<Vec<u8>> {
    self
      .colors
      .iter()
      .any(|color| color[3] != u8::MAX)
      .then(|| self.colors.iter().map(|color| color[3]).collect())
  }

  /// GIF's exact palette orders colors by RGBA, including the transparent entry.
  fn sort_colors(&mut self) {
    let original = self.colors.clone();
    let mut indices = [0; MAX_COLORS];

    self.colors.sort_unstable();

    for (index, color) in original.iter().enumerate() {
      indices[index] = self.sorted_index(color);
    }

    for index in &mut self.indices {
      *index = indices[*index as usize];
    }
  }

  /// The color must already occur in the sorted palette.
  fn sorted_index(&self, color: &[u8; 4]) -> u8 {
    self.colors.partition_point(|entry| entry < color) as u8
  }
}

impl Bitmap {
  /// Matches `gif::Frame::from_rgba_speed` after the encoder has checked both dimensions.
  pub(crate) fn into_gif_frame(mut self) -> GifFrame<'static> {
    let mut transparent = None;

    if has_any_alpha_pixel(&self) {
      for pixel in self.pixels_mut() {
        if pixel[3] == 0 {
          *pixel = *transparent.get_or_insert(*pixel);
        } else {
          pixel[3] = u8::MAX;
        }
      }
    }

    let (colors, indices, transparent) = if let Some(mut palette) = Palette::of(&self) {
      palette.sort_colors();

      let transparent = transparent.map(|color| palette.sorted_index(&color));

      (palette.rgb(), palette.indices, transparent)
    } else {
      let quantizer = NeuQuant::new(28, MAX_COLORS, self.as_raw());
      let indices = self.quantized_indices(&quantizer);
      let transparent = transparent.map(|color| quantizer.index_of(&color) as u8);

      (quantizer.color_map_rgb(), indices, transparent)
    };

    GifFrame::from_palette_pixels(
      self.width() as u16,
      self.height() as u16,
      indices,
      colors,
      transparent,
    )
  }

  fn quantized_indices(&self, quantizer: &NeuQuant) -> Vec<u8> {
    const SLOTS: usize = 8192;

    // Every GIF pixel now has alpha 0 or 255, so alpha 1 marks an empty slot.
    let mut cache = vec![([0, 0, 0, 1], 0); SLOTS];

    self
      .pixels()
      .iter()
      .map(|pixel| {
        let slot = color_slot(u32::from_ne_bytes(*pixel), SLOTS);
        let entry = &mut cache[slot];

        if entry.0 != *pixel {
          *entry = (*pixel, quantizer.index_of(pixel) as u8);
        }

        entry.1
      })
      .collect()
  }
}

fn color_slot(key: u32, slots: usize) -> usize {
  debug_assert!(slots.is_power_of_two());

  (key.wrapping_mul(0x9E37_79B1) >> (32 - slots.trailing_zeros())) as usize
}

/// Slots in a [`ColorTable`]: four per color, so a probe rarely runs past one.
const SLOTS: usize = MAX_COLORS * 4;

/// The index given to each color seen so far, by open addressing.
struct ColorTable {
  keys: [u32; SLOTS],
  /// One past each slot's index; zero marks an empty slot.
  entries: [u16; SLOTS],
}

impl Default for ColorTable {
  fn default() -> Self {
    Self {
      keys: [0; SLOTS],
      entries: [0; SLOTS],
    }
  }
}

impl ColorTable {
  /// The index of `color`, appended to `colors` if new, or `None` once that would pass 256.
  fn index(&mut self, color: [u8; 4], colors: &mut Vec<[u8; 4]>) -> Option<u8> {
    let key = u32::from_ne_bytes(color);
    let mut slot = color_slot(key, SLOTS);

    loop {
      match self.entries[slot] {
        0 => {
          if colors.len() == MAX_COLORS {
            return None;
          }
          colors.push(color);
          self.keys[slot] = key;
          self.entries[slot] = colors.len() as u16;
          return Some((colors.len() - 1) as u8);
        }
        entry if self.keys[slot] == key => return Some((entry - 1) as u8),
        _ => slot = (slot + 1) % SLOTS,
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use gif::Frame as GifFrame;

  use crate::Bitmap;

  use super::Palette;

  #[test]
  fn gif_matches_the_encoder_across_the_palette_limit() {
    let compare = |bitmap: Bitmap| {
      let mut bytes = bitmap.as_raw().to_vec();
      let expected = GifFrame::from_rgba_speed(
        bitmap.width() as u16,
        bitmap.height() as u16,
        &mut bytes,
        28,
      );
      let actual = bitmap.clone().into_gif_frame();

      assert_eq!(actual.transparent, expected.transparent);
      assert_eq!(actual.palette, expected.palette);
      assert_eq!(actual.buffer, expected.buffer);
    };

    for width in [1, 2, 255, 256, 257] {
      compare(Bitmap::from_fn(width, 1, |x, _| {
        [(x * 97) as u8, (x >> 8) as u8, 3, 255]
      }));
    }
    for (width, height) in [(1, 1), (31, 9), (257, 67)] {
      compare(Bitmap::from_fn(width, height, |x, y| {
        [
          x as u8,
          y as u8,
          (x >> 8) as u8,
          [0, 1, 128, 255][((x + y) % 4) as usize],
        ]
      }));
    }
  }

  #[test]
  fn indices_map_back_to_every_pixel() {
    let rgba = Bitmap::from_fn(50, 40, |x, y| {
      [
        (x % 8 * 30) as u8,
        (y % 8 * 30) as u8,
        7,
        if x % 8 == 3 { 128 } else { 255 },
      ]
    });
    let palette = Palette::of(&rgba).unwrap();
    let rgb = palette.rgb();
    let alphas = palette.alphas().unwrap();

    for (pixel, &index) in rgba.pixels().iter().zip(&palette.indices) {
      let index = usize::from(index);

      assert_eq!(
        *pixel,
        [
          rgb[index * 3],
          rgb[index * 3 + 1],
          rgb[index * 3 + 2],
          alphas[index]
        ]
      );
    }
  }

  #[test]
  fn opaque_images_carry_no_alphas() {
    let rgba = Bitmap::from_pixel(8, 8, [1, 2, 3, 255]);

    assert!(Palette::of(&rgba).unwrap().alphas().is_none());
  }

  #[test]
  fn a_257th_color_rejects_the_image() {
    let rgba = Bitmap::from_fn(257, 1, |x, _| [x as u8, (x >> 8) as u8, 0, 255]);

    assert!(Palette::of(&rgba).is_none());
    assert!(Palette::of(&Bitmap::from_fn(256, 1, |x, _| [x as u8, 0, 0, 255])).is_some());
  }
}

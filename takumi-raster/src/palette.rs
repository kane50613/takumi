//! Images as one palette index per pixel, for PNG and GIF.

use std::ops::Range;

use crate::Bitmap;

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

  /// The palette closest to `rgba`, which holds more than 256 colors, each opaque or transparent.
  ///
  /// Colors gather in cells of 5, 6 and 5 bits. The box of cells whose colors differ most splits
  /// at their mean until the palette is full, and each box gives its mean color.
  pub(crate) fn reduce(rgba: &Bitmap) -> Self {
    let mut totals = vec![CellTotal::default(); 1 << 16];
    let mut transparent = false;

    for pixel in rgba.pixels() {
      if pixel[3] == 0 {
        transparent = true;
        continue;
      }

      let total = &mut totals[cell_of(pixel)];

      total.count += 1;
      for (sum, channel) in total.sums.iter_mut().zip(pixel) {
        *sum += u64::from(*channel);
      }
    }

    let mut cells: Vec<Cell> = totals
      .iter()
      .enumerate()
      .filter(|(_, total)| total.count > 0)
      .map(|(index, total)| Cell {
        index: index as u16,
        color: total.sums.map(|sum| sum as f32 / total.count as f32),
        weight: total.count as f32,
      })
      .collect();
    let boxes = split_boxes(&mut cells, MAX_COLORS - usize::from(transparent));
    let mut entries = vec![0_u8; 1 << 16];
    let mut colors = Vec::with_capacity(MAX_COLORS);

    for (entry, range) in boxes.into_iter().enumerate() {
      let [red, green, blue] = mean(&cells[range.clone()]).map(|channel| channel.round() as u8);

      colors.push([red, green, blue, u8::MAX]);
      for cell in &cells[range] {
        entries[usize::from(cell.index)] = entry as u8;
      }
    }
    if transparent {
      colors.push([0; 4]);
    }

    let clear = (colors.len() - 1) as u8;
    let indices = rgba
      .pixels()
      .iter()
      .map(|pixel| {
        if pixel[3] == 0 {
          clear
        } else {
          entries[cell_of(pixel)]
        }
      })
      .collect();

    Self { indices, colors }
  }

  /// The index of the transparent color.
  pub(crate) fn transparent(&self) -> Option<u8> {
    self
      .colors
      .iter()
      .position(|color| color[3] == 0)
      .map(|index| index as u8)
  }

  /// Bits an index takes, at least one.
  pub(crate) fn color_bits(&self) -> u32 {
    self
      .colors
      .len()
      .next_power_of_two()
      .trailing_zeros()
      .max(1)
  }
}

/// The colors [`Palette::reduce`] found in one cell.
#[derive(Clone, Copy, Default)]
struct CellTotal {
  count: u64,
  sums: [u64; 3],
}

/// The cell of `pixel`'s color: 5 bits of red, 6 of green and 5 of blue.
fn cell_of(pixel: &[u8; 4]) -> usize {
  usize::from(pixel[0] >> 3) << 11 | usize::from(pixel[1] >> 2) << 5 | usize::from(pixel[2] >> 3)
}

/// A cell's mean color and how many pixels have it.
struct Cell {
  index: u16,
  color: [f32; 3],
  weight: f32,
}

/// The mean color of `cells`.
fn mean(cells: &[Cell]) -> [f32; 3] {
  let mut sums = [0.0; 3];
  let mut weight = 0.0;

  for cell in cells {
    weight += cell.weight;
    for (sum, channel) in sums.iter_mut().zip(cell.color) {
      *sum += channel * cell.weight;
    }
  }
  sums.map(|sum| sum / weight)
}

/// The channel in which `cells` differ most, by how much, and its mean.
fn widest_channel(cells: &[Cell]) -> (usize, f32, f32) {
  let mean = mean(cells);
  let mut errors = [0.0; 3];

  for cell in cells {
    for ((error, channel), mean) in errors.iter_mut().zip(cell.color).zip(mean) {
      *error += (channel - mean) * (channel - mean) * cell.weight;
    }
  }

  let channel = (0..3)
    .max_by(|&a, &b| errors[a].total_cmp(&errors[b]))
    .unwrap_or_default();

  (channel, errors[channel], mean[channel])
}

/// `cells` ordered so that each of at most `count` ranges holds similar colors.
fn split_boxes(cells: &mut [Cell], count: usize) -> Vec<Range<usize>> {
  let mut boxes = vec![(0..cells.len(), widest_channel(cells))];

  while boxes.len() < count {
    let Some((range, (channel, error, mean))) = boxes
      .iter_mut()
      .max_by(|(_, a), (_, b)| a.1.total_cmp(&b.1))
    else {
      break;
    };

    if *error <= 0.0 {
      break;
    }

    let split = range.start + partition(&mut cells[range.clone()], *channel, *mean);

    // Rounding can put every cell on one side of their mean.
    if split == range.start || split == range.end {
      *error = 0.0;
      continue;
    }

    let upper = split..range.end;
    let split_off = (upper.clone(), widest_channel(&cells[upper]));

    range.end = split;

    let kept = widest_channel(&cells[range.clone()]);

    (*channel, *error, *mean) = kept;
    boxes.push(split_off);
  }
  boxes.into_iter().map(|(range, _)| range).collect()
}

/// Moves the cells at or below `limit` in `channel` to the front and counts them.
fn partition(cells: &mut [Cell], channel: usize, limit: f32) -> usize {
  let mut front = 0;

  for index in 0..cells.len() {
    if cells[index].color[channel] <= limit {
      cells.swap(front, index);
      front += 1;
    }
  }
  front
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
    let mut slot = (key.wrapping_mul(0x9E37_79B1) >> (32 - SLOTS.trailing_zeros())) as usize;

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
  use crate::Bitmap;

  use super::Palette;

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

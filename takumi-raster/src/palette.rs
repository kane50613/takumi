//! Images as one palette index per pixel, for PNG and GIF.

use std::{mem, ops::Range};

use takumi_core::content_key::ContentKey;
#[cfg(not(target_family = "wasm"))]
use takumi_core::resources::cache::WeakCache;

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
  #[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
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

    #[cfg(not(target_family = "wasm"))]
    let mut indices = match rgba.cache.as_ref().and_then(WeakCache::upgrade) {
      Some(cache) => cache.take_bytes(rgba.as_raw().len() / 4),
      None => Vec::with_capacity(rgba.as_raw().len() / 4),
    };
    #[cfg(target_family = "wasm")]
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
  /// The box of [`CellTable`] cells whose colors differ most splits at their mean until the palette
  /// is full, and each box gives its mean color.
  pub(crate) fn reduce(rgba: &Bitmap) -> Self {
    let runs = || rgba.pixels().chunk_by(|a, b| a == b);
    let mut table = CellTable::default();
    let mut transparent = false;

    for run in runs() {
      if run[0][3] == 0 {
        transparent = true;
      } else {
        table.add(CellTotal::of(run));
      }
    }

    let mut cells: Vec<Cell> = table
      .totals
      .iter()
      .enumerate()
      .filter(|(_, total)| total.count > 0)
      .map(|(slot, total)| Cell {
        slot: slot as u16,
        color: total.sums.map(|sum| sum as f32 / total.count as f32),
        weight: total.count as f32,
      })
      .collect();
    let boxes = split_boxes(&mut cells, MAX_COLORS - usize::from(transparent));
    let mut entries = [0_u8; CellTable::SLOTS];
    let mut colors = Vec::with_capacity(MAX_COLORS);

    for (entry, range) in boxes.into_iter().enumerate() {
      let [red, green, blue] = mean(&cells[range.clone()]).map(|channel| channel.round() as u8);

      colors.push([red, green, blue, u8::MAX]);
      for cell in &cells[range] {
        entries[usize::from(cell.slot)] = entry as u8;
      }
    }
    if transparent {
      colors.push([0; 4]);
    }

    let clear = (colors.len() - 1) as u8;
    let mut indices = Vec::with_capacity(rgba.pixels().len());

    for run in runs() {
      let index = if run[0][3] == 0 {
        clear
      } else {
        table
          .slot(cell_key(run[0]))
          .map_or(clear, |slot| entries[slot])
      };

      indices.resize(indices.len() + run.len(), index);
    }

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

/// The pixels in one cell.
#[derive(Clone, Copy, Default)]
struct CellTotal {
  /// The bits every color of the cell shares.
  key: u32,
  count: u64,
  sums: [u64; 3],
}

impl CellTotal {
  /// The cell of a run of one color.
  fn of(run: &[[u8; 4]]) -> Self {
    let [red, green, blue, _] = run[0];
    let count = run.len() as u64;

    Self {
      key: cell_key(run[0]),
      count,
      sums: [red, green, blue].map(|channel| u64::from(channel) * count),
    }
  }
}

/// The key of the cell that holds only `color`.
fn cell_key([red, green, blue, _]: [u8; 4]) -> u32 {
  u32::from_le_bytes([red, green, blue, 0])
}

/// An image's colors in cells, by open addressing. The cells start at one color each, and double
/// in width whenever there are too many of them, or too many in one place.
struct CellTable {
  totals: Vec<CellTotal>,
  filled: usize,
  /// The low bits a cell drops from each channel.
  shift: u32,
}

impl Default for CellTable {
  fn default() -> Self {
    Self {
      totals: vec![CellTotal::default(); Self::SLOTS],
      filled: 0,
      shift: 0,
    }
  }
}

impl CellTable {
  const MAX_CELLS: usize = 1 << 13;

  /// Four per cell, so a probe rarely runs past one.
  const SLOTS: usize = Self::MAX_CELLS * 4;

  /// How far a cell may lie from the slot its key hashes to.
  const MAX_PROBES: usize = 64;

  /// The bits of `key` that the colors of its cell share.
  fn narrow(&self, key: u32) -> u32 {
    (key >> self.shift) & ((0xFF >> self.shift) * 0x01_01_01)
  }

  /// The slot of the cell that takes the color with `key`, or the empty one it goes in.
  fn slot(&self, key: u32) -> Option<usize> {
    let key = self.narrow(key);
    let first = (key.wrapping_mul(0x9E37_79B1) >> (32 - Self::SLOTS.trailing_zeros())) as usize;

    (first..first + Self::MAX_PROBES)
      .map(|slot| slot % Self::SLOTS)
      .find(|&slot| self.totals[slot].count == 0 || self.totals[slot].key == key)
  }

  /// Adds the pixels of `added`, whose key has every bit.
  fn add(&mut self, added: CellTotal) {
    let slot = self
      .slot(added.key)
      .filter(|&slot| self.totals[slot].count > 0 || self.filled < Self::MAX_CELLS);
    let Some(slot) = slot else {
      self.widen();
      self.add(added);
      return;
    };
    let key = self.narrow(added.key);
    let total = &mut self.totals[slot];

    if total.count == 0 {
      self.filled += 1;
      total.key = key;
    }
    total.count += added.count;
    for (sum, added) in total.sums.iter_mut().zip(added.sums) {
      *sum += added;
    }
  }

  fn widen(&mut self) {
    let shift = self.shift;
    let totals = mem::replace(
      self,
      Self {
        shift: shift + 1,
        ..Self::default()
      },
    )
    .totals;

    for total in totals.into_iter().filter(|total| total.count > 0) {
      self.add(CellTotal {
        key: total.key << shift,
        ..total
      });
    }
  }
}

/// A cell's mean color and how many pixels have it.
struct Cell {
  slot: u16,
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

/// Palette entries stored as a color key followed by its one-based index.
struct ColorTable {
  slots: [u64; SLOTS],
  multipliers: [u64; 2],
}

impl Default for ColorTable {
  fn default() -> Self {
    let seed = ContentKey::of(b"raster palette").to_bytes();
    let (words, _) = seed.as_chunks::<8>();
    Self {
      slots: [0; SLOTS],
      multipliers: [words[0], words[1]].map(|word| u64::from_le_bytes(word) | 1),
    }
  }
}

impl ColorTable {
  fn slot(&self, key: u32) -> usize {
    let mixed = u64::from(key).wrapping_mul(self.multipliers[0]);
    let mixed = (mixed ^ (mixed >> 32)).wrapping_mul(self.multipliers[1]);
    (mixed >> (64 - SLOTS.trailing_zeros())) as usize
  }

  /// The index of `color`, appended to `colors` if new, or `None` once that would pass 256.
  fn index(&mut self, color: [u8; 4], colors: &mut Vec<[u8; 4]>) -> Option<u8> {
    let key = u32::from_ne_bytes(color);
    let mut slot = self.slot(key);
    loop {
      let entry = &mut self.slots[slot];
      if *entry == 0 {
        let index = u8::try_from(colors.len()).ok()?;
        colors.push(color);
        *entry = (u64::from(key) << 32) | (u64::from(index) + 1);
        return Some(index);
      }
      if (*entry >> 32) as u32 == key {
        return Some((*entry as u32 - 1) as u8);
      }
      slot = (slot + 1) % SLOTS;
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::Bitmap;

  use super::{CellTable, CellTotal, ColorTable, MAX_COLORS, Palette};

  #[test]
  fn colors_keep_their_insertion_indices() {
    let mut first = ColorTable {
      multipliers: [0x8123_4567_89AB_CDEF, 0xFEDC_BA98_7654_3211],
      ..ColorTable::default()
    };
    let mut second = ColorTable {
      multipliers: [0xFEDC_BA98_7654_3211, 0x8123_4567_89AB_CDEF],
      ..ColorTable::default()
    };
    let expected: Vec<_> = (0..MAX_COLORS as u32).map(u32::to_ne_bytes).collect();

    for table in [&mut first, &mut second] {
      let mut colors = Vec::new();
      for (index, &color) in expected.iter().enumerate() {
        assert_eq!(table.index(color, &mut colors), Some(index as u8));
      }
      assert_eq!(table.index([255; 4], &mut colors), None);
      for (index, &color) in expected.iter().enumerate().rev() {
        assert_eq!(table.index(color, &mut colors), Some(index as u8));
      }
      assert_eq!(colors, expected);
    }
    assert_ne!(first.slots, second.slots);
  }

  #[test]
  fn ramps_keep_short_probes_across_seeds() {
    let mut state = 0x6A09_E667_F3BC_C909u64;
    for _ in 0..512 {
      let multipliers = [(); 2].map(|()| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state | 1
      });
      for channel in 0..5 {
        let mut table = ColorTable {
          multipliers,
          ..ColorTable::default()
        };
        let mut colors = Vec::new();
        for value in 0..=255 {
          let mut color = [0, 0, 0, 255];
          if channel == 4 {
            color[..3].fill(value);
          } else {
            color[channel] = value;
          }
          assert_eq!(table.index(color, &mut colors), Some(value));
        }
        for (slot, &entry) in table
          .slots
          .iter()
          .enumerate()
          .filter(|&(_, entry)| *entry != 0)
        {
          let origin = table.slot((entry >> 32) as u32);
          assert!(slot.wrapping_sub(origin) % super::SLOTS < 32);
        }
      }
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

  /// Colors chosen to share a slot cost wider cells, not longer probes.
  #[test]
  fn colors_of_one_slot_widen_the_cells() {
    let mut table = CellTable::default();
    let slot = table.slot(0);
    let colors: Vec<_> = (0..1_u32 << 24)
      .filter(|&key| table.slot(key) == slot)
      .take(CellTable::MAX_PROBES + 1)
      .collect();

    for &key in &colors {
      let [red, green, blue, _] = key.to_le_bytes();

      table.add(CellTotal::of(&[[red, green, blue, u8::MAX]]));
    }

    assert_eq!(colors.len(), CellTable::MAX_PROBES + 1);
    assert!(table.shift > 0);
    assert!(colors.iter().all(|&key| {
      table
        .slot(key)
        .is_some_and(|slot| table.totals[slot].count > 0)
    }));
    assert_eq!(
      table.totals.iter().map(|total| total.count).sum::<u64>(),
      colors.len() as u64
    );
  }

  #[test]
  fn a_257th_color_rejects_the_image() {
    let rgba = Bitmap::from_fn(257, 1, |x, _| [x as u8, (x >> 8) as u8, 0, 255]);

    assert!(Palette::of(&rgba).is_none());
    assert!(Palette::of(&Bitmap::from_fn(256, 1, |x, _| [x as u8, 0, 0, 255])).is_some());
  }
}

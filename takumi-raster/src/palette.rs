//! Images as one palette index per pixel, for PNG and GIF.

use std::{
  collections::{BTreeMap, btree_map::Entry},
  mem,
  ops::Range,
};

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

/// Maximum linear probes before switching the palette to ordered lookup.
const MAX_PROBES: usize = 32;

/// The index given to each color seen so far, by open addressing.
struct ColorTable {
  keys: [u32; SLOTS],
  /// One past each slot's index; zero marks an empty slot.
  entries: [u16; SLOTS],
  ordered: Option<BTreeMap<u32, u8>>,
}

impl Default for ColorTable {
  fn default() -> Self {
    Self {
      keys: [0; SLOTS],
      entries: [0; SLOTS],
      ordered: None,
    }
  }
}

impl ColorTable {
  /// The index of `color`, appended to `colors` if new, or `None` once that would pass 256.
  fn index(&mut self, color: [u8; 4], colors: &mut Vec<[u8; 4]>) -> Option<u8> {
    let key = u32::from_ne_bytes(color);
    if let Some(ordered) = &mut self.ordered {
      return Self::index_ordered(ordered, key, color, colors);
    }

    let first = Self::slot(key);
    let mut slot = first;
    loop {
      match self.entries[slot] {
        0 => {
          if slot.wrapping_sub(first) % SLOTS >= MAX_PROBES {
            return self.switch_to_ordered(key, color, colors);
          }
          let index = Self::append(color, colors)?;
          self.keys[slot] = key;
          self.entries[slot] = u16::from(index) + 1;
          return Some(index);
        }
        entry if self.keys[slot] == key => return Some((entry - 1) as u8),
        _ => slot = (slot + 1) % SLOTS,
      }
    }
  }

  #[cold]
  fn switch_to_ordered(
    &mut self,
    key: u32,
    color: [u8; 4],
    colors: &mut Vec<[u8; 4]>,
  ) -> Option<u8> {
    let ordered = self.ordered.insert(
      colors
        .iter()
        .enumerate()
        .map(|(index, &color)| (u32::from_ne_bytes(color), index as u8))
        .collect(),
    );
    Self::index_ordered(ordered, key, color, colors)
  }

  fn slot(key: u32) -> usize {
    let mixed = key ^ (key >> 16);
    (mixed.wrapping_mul(0x9E37_79B1) >> (32 - SLOTS.trailing_zeros())) as usize
  }

  fn index_ordered(
    ordered: &mut BTreeMap<u32, u8>,
    key: u32,
    color: [u8; 4],
    colors: &mut Vec<[u8; 4]>,
  ) -> Option<u8> {
    match ordered.entry(key) {
      Entry::Occupied(entry) => Some(*entry.get()),
      Entry::Vacant(entry) => Some(*entry.insert(Self::append(color, colors)?)),
    }
  }

  fn append(color: [u8; 4], colors: &mut Vec<[u8; 4]>) -> Option<u8> {
    let index = u8::try_from(colors.len()).ok()?;
    colors.push(color);
    Some(index)
  }
}

#[cfg(test)]
mod tests {
  use crate::Bitmap;

  use super::{CellTable, CellTotal, ColorTable, MAX_PROBES, Palette};

  #[test]
  fn colors_keep_their_insertion_indices() {
    let mut table = ColorTable::default();
    let mut colors = Vec::new();
    let mut expected = Vec::new();

    for key in 0u32.. {
      if ColorTable::slot(key) != 0 {
        continue;
      }
      let color = key.to_ne_bytes();
      let index = expected.len() as u8;
      expected.push(color);
      assert_eq!(table.index(color, &mut colors), Some(index));

      if expected.len() > MAX_PROBES {
        break;
      }
    }

    assert!(table.ordered.is_some());
    for (index, &color) in expected.iter().enumerate().rev() {
      assert_eq!(table.index(color, &mut colors), Some(index as u8));
    }
    assert_eq!(colors, expected);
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

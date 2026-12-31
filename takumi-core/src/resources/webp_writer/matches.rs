//! Finds earlier pixels that repeat.

use std::{iter, ops::Range};

use super::{
  Pixel,
  tokens::{MAX_RUN, run_symbol},
};
use crate::resources::vp8l::NEAREST;

const MAX_DISTANCE: usize = (1 << 20) - 120;

/// The earlier strings starting with the same pixels, newest first.
pub(super) struct Matches {
  /// The newest string of each key, and the one before each string, both counted from 1.
  pub(super) newest: Vec<u32>,
  pub(super) earlier: Vec<u32>,
  /// The distance of a copy that reached the format's length limit.
  continuation: usize,
  /// The equal pixels around the string looked at last.
  pub(super) run: Range<usize>,
  pub(super) lookahead: Option<(usize, usize, usize)>,
}

impl Matches {
  /// Bounds the work spent indexing the interior of one copy.
  pub(super) const MAX_INSERTIONS: usize = 512;
  pub(super) const MAX_KEYS: usize = 1 << 16;
  pub(super) const PREFIX: usize = 3;
  /// Runs differ in their key by the pixels left in them, up to this many.
  pub(super) const RUN: usize = 256;
  /// How many earlier strings are compared with one.
  pub(super) const DEPTH: usize = 4;

  pub(super) fn new(length: usize) -> Self {
    Self {
      newest: vec![0; length.next_power_of_two().min(Self::MAX_KEYS)],
      earlier: vec![0; length],
      continuation: 0,
      run: 0..0,
      lookahead: None,
    }
  }

  /// Only positions with a complete prefix participate in either lookup or insertion. Inside a run
  /// the prefix says nothing, but the pixels left in it say where the next change comes.
  #[inline]
  pub(super) fn key(&mut self, pixels: &[Pixel], at: usize) -> Option<usize> {
    let &[first, second, third] = pixels[at..].first_chunk::<{ Self::PREFIX }>()?;
    let tail = if first == second && first == third {
      if !self.run.contains(&at) {
        self.run = at..at + 1 + common(pixels, at + 1, 1);
      }

      ((self.run.end - at).min(Self::RUN) as u32).wrapping_mul(0x85EB_CA77)
    } else {
      u32::from_le_bytes(second)
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add(u32::from_le_bytes(third).wrapping_mul(0xC2B2_AE3D))
        .rotate_left(13)
    };
    let hash = u32::from_le_bytes(first)
      .wrapping_mul(0x1E35_A7BD)
      .wrapping_add(tail)
      .wrapping_mul(0x9E37_79B1);

    Some((hash >> 16) as usize & (self.newest.len() - 1))
  }

  #[inline]
  pub(super) fn insert(&mut self, key: usize, at: usize) {
    self.earlier[at] = self.newest[key];
    self.newest[key] = at as u32 + 1;
  }

  /// The distances worth comparing, the neighbors first.
  #[inline(always)]
  pub(super) fn offsets(
    &self,
    at: usize,
    width: usize,
    key: Option<usize>,
  ) -> impl Iterator<Item = usize> {
    let mut next = key.map_or(0, |key| self.newest[key]) as usize;

    [width, 1, self.continuation, width + 1, width - 1]
      .into_iter()
      .chain(
        iter::from_fn(move || {
          let previous = next.checked_sub(1)?;

          next = self.earlier[previous] as usize;
          Some(at - previous)
        })
        .take(Self::DEPTH),
      )
  }

  /// Finds the longest copy, preferring a neighbor on ties.
  #[optimize(speed)]
  pub(super) fn longest(
    &self,
    pixels: &[Pixel],
    at: usize,
    width: usize,
    key: usize,
    mut best: usize,
  ) -> Option<(usize, usize)> {
    let mut distance = 0;
    let limit = (pixels.len() - at).min(MAX_RUN);

    for offset in self.offsets(at, width, Some(key)) {
      if best >= limit {
        break;
      }

      if offset == 0 || offset > at || pixels[at + best] != pixels[at + best - offset] {
        continue;
      }

      let length = common(pixels, at, offset);

      if length > best {
        best = length;
        distance = offset;
      }
    }

    (distance != 0).then_some((best, distance))
  }

  /// Indexes the inside of a copy.
  #[inline(always)]
  pub(super) fn insert_within(&mut self, pixels: &[Pixel], at: usize, length: usize) {
    if length >= Self::MAX_INSERTIONS {
      return;
    }

    let mut index = at + 1;

    while index < at + length
      && let Some(key) = self.key(pixels, index)
    {
      self.insert(key, index);
      // The long part of a run has one key.
      index = if self.run.contains(&index) {
        (index + 1).max(self.run.end.saturating_sub(Self::RUN - 1))
      } else {
        index + 1
      };
    }
  }

  /// Compares a copy with a literal and the next copy, allowing a bit per channel.
  #[optimize(speed)]
  pub(super) fn find(
    &mut self,
    pixels: &[Pixel],
    at: usize,
    width: usize,
  ) -> Option<(usize, usize)> {
    let lookahead = self.lookahead.take();

    let (key, found) = if let Some((key, length, distance)) = lookahead {
      (key, Some((length, distance)))
    } else {
      let key = self.key(pixels, at)?;

      (key, self.longest(pixels, at, width, key, Self::PREFIX - 1))
    };

    self.continuation = 0;
    self.insert(key, at);

    let (length, distance) = found?;

    if length < MAX_RUN
      && let Some(next) = self.key(pixels, at + 1)
      && let Some((longer, offset)) = self.longest(pixels, at + 1, width, next, length)
      && copy_cost(longer, offset, width)
        < copy_cost(length, distance, width) + (longer - length) * LITERAL_BITS
    {
      self.lookahead = Some((next, longer, offset));
      return None;
    }

    if distance != 1
      && distance != width
      && copy_cost(length, distance, width) >= length * LITERAL_BITS
    {
      return None;
    }

    if length == MAX_RUN {
      self.continuation = distance;
    }
    self.insert_within(pixels, at, length);
    Some((length, distance))
  }
}

/// How many pixels from `at` on repeat those `offset` earlier.
#[inline(always)]
pub(super) fn common(pixels: &[Pixel], at: usize, offset: usize) -> usize {
  if offset == 0 || offset > at || offset > MAX_DISTANCE {
    return 0;
  }

  let limit = (pixels.len() - at).min(MAX_RUN);
  let here = pixels[at..at + limit].as_flattened().as_chunks::<16>();
  let there = pixels[at - offset..at - offset + limit]
    .as_flattened()
    .as_chunks::<16>();

  for (index, (a, b)) in here.0.iter().zip(there.0).enumerate() {
    let change = u128::from_le_bytes(*a) ^ u128::from_le_bytes(*b);

    if change != 0 {
      return index * 4 + change.trailing_zeros() as usize / 32;
    }
  }

  let done = here.0.len() * 4;

  done
    + pixels[at + done..at + limit]
      .iter()
      .zip(&pixels[at + done - offset..])
      .take_while(|(a, b)| a == b)
      .count()
}

/// Extra bits plus the bits for a length and a distance from their alphabets.
pub(super) fn copy_cost(length: usize, distance: usize, width: usize) -> usize {
  let (length_symbol, length_bits, _) = run_symbol(length);
  let (distance_symbol, distance_bits, _) = run_symbol(distance_code(distance, width));

  (length_bits + distance_bits + (length_symbol + 1).ilog2() + (distance_symbol + 1).ilog2())
    as usize
}

/// The codes of the nearest pixels, by rows up in the high four bits and 8 less the columns to the
/// left in the low ones.
pub(super) const NEAREST_CODES: [u8; 128] = {
  let mut codes = [0; 128];
  let mut index = 0;

  while index < NEAREST.len() {
    codes[NEAREST[index] as usize] = index as u8 + 1;
    index += 1;
  }

  codes
};

/// The codes of the pixels above and to the left.
pub(super) const ABOVE_CODE: usize = 1;
pub(super) const LEFT_CODE: usize = 2;

/// Gives pixels nearby the short distances reserved for them.
pub(super) fn distance_code(distance: usize, width: usize) -> usize {
  if distance == width {
    return ABOVE_CODE;
  }
  if distance == 1 {
    return LEFT_CODE;
  }
  if distance < 8 * width {
    let rows = distance / width;
    let left = distance % width;

    if left <= 8 {
      return usize::from(NEAREST_CODES[(rows << 4) + 8 - left]);
    }

    if width - left < 8 && rows < 7 {
      return usize::from(NEAREST_CODES[((rows + 1) << 4) + 8 + width - left]);
    }
  }

  distance + NEAREST.len()
}

/// The copy estimate allows one bit for each channel of a literal.
pub(super) const LITERAL_BITS: usize = size_of::<Pixel>();

#[cfg(test)]
mod tests {
  use super::{MAX_RUN, Matches};

  #[test]
  fn continues_a_copy_beyond_the_length_limit() {
    let distance = 2 * MAX_RUN;
    let pixels = (0..distance as u32)
      .map(u32::to_le_bytes)
      .collect::<Vec<_>>()
      .repeat(2);
    let mut matches = Matches::new(pixels.len());
    let key = matches.key(&pixels, 0).unwrap();
    matches.insert(key, 0);
    for start in [distance, distance + MAX_RUN] {
      assert_eq!(matches.find(&pixels, start, 256), Some((MAX_RUN, distance)));
    }
  }
}

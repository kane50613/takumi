//! Finds earlier pixels that repeat.

use std::ops::Range;

use super::{
  Pixel,
  tokens::{MAX_RUN, run_symbol},
};
use crate::resources::vp8l::NEAREST;

pub(super) const MAX_DISTANCE: usize = (1 << 20) - 120;

/// The earlier strings starting with the same pixels, newest first.
pub(super) struct Matches {
  /// The newest string of each key, and the one before each string, both counted from 1.
  pub(super) newest: Vec<u32>,
  pub(super) earlier: Vec<u32>,
  /// Mask for `earlier` ring buffer when power-of-two, or `usize::MAX` for direct indexing.
  earlier_mask: usize,
  /// Global index of `earlier[0]` when not ring-buffered.
  #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
  base: usize,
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
  pub(super) const MAX_EARLIER: usize = 1 << 20;
  #[cfg(feature = "rayon")]
  pub(super) const CROSS_KEYS: usize = 1 << 14;
  pub(super) const PREFIX: usize = 3;
  /// Runs differ in their key by the pixels left in them, up to this many.
  pub(super) const RUN: usize = 256;
  /// How many earlier strings are compared with one.
  pub(super) const DEPTH: usize = 4;

  #[cfg(test)]
  pub(super) fn new(length: usize) -> Self {
    Self::new_in(length, 0, Self::MAX_KEYS)
  }

  pub(super) fn new_in(length: usize, base: usize, max_keys: usize) -> Self {
    #[cfg(all(target_arch = "wasm32", not(feature = "rayon")))]
    let _ = base;
    #[cfg(all(target_arch = "wasm32", not(feature = "rayon")))]
    let (earlier_len, earlier_mask) = {
      let len = length.max(1).next_power_of_two().min(Self::MAX_EARLIER);
      (len, len - 1)
    };
    #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
    let (earlier_len, earlier_mask) = if length > Self::MAX_EARLIER {
      (Self::MAX_EARLIER, Self::MAX_EARLIER - 1)
    } else {
      (length, usize::MAX)
    };
    Self {
      newest: vec![0; length.next_power_of_two().min(max_keys)],
      earlier: vec![0; earlier_len],
      earlier_mask,
      #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
      base,
      continuation: 0,
      run: 0..0,
      lookahead: None,
    }
  }

  #[inline(always)]
  fn hash_non_run(first: Pixel, second: Pixel, third: Pixel) -> u32 {
    let tail = u32::from_le_bytes(second)
      .wrapping_mul(0x9E37_79B9)
      .wrapping_add(u32::from_le_bytes(third).wrapping_mul(0xC2B2_AE3D))
      .rotate_left(13);
    u32::from_le_bytes(first)
      .wrapping_mul(0x1E35_A7BD)
      .wrapping_add(tail)
      .wrapping_mul(0x9E37_79B1)
  }

  /// Builds a compact two-slot latest-position table for non-run prefixes in `start..end`.
  #[cfg(feature = "rayon")]
  #[inline(never)]
  #[optimize(speed)]
  pub(super) fn build_cross_table(
    pixels: &[Pixel],
    start: usize,
    end: usize,
    width: usize,
  ) -> Vec<[u32; 4]> {
    let mut table = vec![[0_u32; 4]; Self::CROSS_KEYS];
    let mask = Self::CROSS_KEYS - 1;
    let limit = end.saturating_sub(Self::PREFIX - 1);
    let mut at = start;

    let push = |table: &mut [[u32; 4]], key: usize, pos: usize| {
      let slot = &mut table[key];
      if slot[1] != 0 {
        let prev1 = slot[1] as usize - 1;
        if pos - prev1 < width && pixels[prev1..prev1 + 3] == pixels[pos..pos + 3] {
          slot[0] = pos as u32 + 1;
          return;
        }
      }
      slot[3] = slot[2];
      slot[2] = slot[1];
      slot[1] = slot[0];
      slot[0] = pos as u32 + 1;
    };

    while at < limit {
      let first = pixels[at];
      let second = pixels[at + 1];
      let third = pixels[at + 2];

      if first == second && first == third {
        let mut run_end = at + 1 + common(pixels, at + 1, 1);
        while run_end < pixels.len() && pixels[run_end] == first {
          run_end += common(pixels, run_end, 1).max(1);
        }
        let capped = run_end.min(end);
        // Index run start and the last 16 positions before the run ends.
        let tail_start = run_end.saturating_sub(16).max(at);
        if tail_start > at {
          let tail = ((run_end - at).min(Self::RUN) as u32).wrapping_mul(0x85EB_CA77);
          let hash = u32::from_le_bytes(first)
            .wrapping_mul(0x1E35_A7BD)
            .wrapping_add(tail)
            .wrapping_mul(0x9E37_79B1);
          push(&mut table, (hash >> 16) as usize & mask, at);
        }
        let mut p = tail_start;
        let run_limit = capped.min(limit);
        while p < run_limit {
          if p + 2 < run_end {
            let tail = ((run_end - p).min(Self::RUN) as u32).wrapping_mul(0x85EB_CA77);
            let hash = u32::from_le_bytes(first)
              .wrapping_mul(0x1E35_A7BD)
              .wrapping_add(tail)
              .wrapping_mul(0x9E37_79B1);
            push(&mut table, (hash >> 16) as usize & mask, p);
          } else {
            let key =
              (Self::hash_non_run(pixels[p], pixels[p + 1], pixels[p + 2]) >> 16) as usize & mask;
            push(&mut table, key, p);
          }
          p += 1;
        }
        at = capped.max(at + 1);
        continue;
      }

      let key = (Self::hash_non_run(first, second, third) >> 16) as usize & mask;
      push(&mut table, key, at);
      at += 1;
    }

    table
  }

  /// Only positions with a complete prefix participate in either lookup or insertion. Inside a run
  /// the prefix says nothing, but the pixels left in it say where the next change comes.
  #[inline(always)]
  pub(super) fn key(&mut self, pixels: &[Pixel], at: usize) -> Option<usize> {
    let &[first, second, third] = pixels[at..].first_chunk::<{ Self::PREFIX }>()?;
    let hash = if first == second && first == third {
      if !self.run.contains(&at) {
        self.run = at..at + 1 + common(pixels, at + 1, 1);
      }

      let tail = ((self.run.end - at).min(Self::RUN) as u32).wrapping_mul(0x85EB_CA77);
      u32::from_le_bytes(first)
        .wrapping_mul(0x1E35_A7BD)
        .wrapping_add(tail)
        .wrapping_mul(0x9E37_79B1)
    } else {
      Self::hash_non_run(first, second, third)
    };

    Some((hash >> 16) as usize & (self.newest.len() - 1))
  }

  #[inline(always)]
  pub(super) fn insert(&mut self, key: usize, at: usize) {
    #[cfg(all(target_arch = "wasm32", not(feature = "rayon")))]
    let slot = at & self.earlier_mask;
    #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
    let slot = if self.earlier_mask == usize::MAX {
      at - self.base
    } else {
      at & self.earlier_mask
    };
    self.earlier[slot] = self.newest[key];
    self.newest[key] = at as u32 + 1;
  }

  /// Finds the longest copy, preferring a neighbor on ties.
  #[optimize(speed)]
  #[cfg_attr(target_arch = "wasm32", inline(never))]
  pub(super) fn longest_in(
    &self,
    pixels: &[Pixel],
    at: usize,
    width: usize,
    key: usize,
    mut best: usize,
    cross: &[Vec<[u32; 4]>],
  ) -> Option<(usize, usize)> {
    #[cfg(not(feature = "rayon"))]
    let _ = cross;
    let mut distance = 0;
    let limit = (pixels.len() - at).min(MAX_RUN);

    macro_rules! check_offset {
      ($offset:expr) => {{
        let offset: usize = $offset;
        if offset != 0
          && offset <= at
          && pixels[at] == pixels[at - offset]
          && pixels[at + best] == pixels[at + best - offset]
        {
          let length = common_limit(pixels, at, offset, limit);
          if length > best {
            best = length;
            distance = offset;
          }
        }
      }};
    }

    for offset in [width, 1, self.continuation, width + 1, width - 1] {
      if best >= limit {
        break;
      }
      check_offset!(offset);
    }

    #[cfg(feature = "rayon")]
    let mut local_probes = 0_usize;
    let mut next = self.newest[key] as usize;
    let mask = self.earlier_mask;
    for _ in 0..Self::DEPTH {
      let Some(previous) = next.checked_sub(1) else {
        break;
      };
      if best >= limit {
        break;
      }
      #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
      if mask == usize::MAX {
        next = self.earlier[previous - self.base] as usize;
      } else {
        if previous >= at {
          break;
        }
        next = if at - previous >= Self::MAX_EARLIER {
          0
        } else {
          let prev_next = self.earlier[previous & mask] as usize;
          if prev_next > previous { 0 } else { prev_next }
        };
      }
      #[cfg(all(target_arch = "wasm32", not(feature = "rayon")))]
      {
        if previous >= at {
          break;
        }
        next = if at - previous >= Self::MAX_EARLIER {
          0
        } else {
          let prev_next = self.earlier[previous & mask] as usize;
          if prev_next > previous { 0 } else { prev_next }
        };
      }
      #[cfg(feature = "rayon")]
      {
        local_probes += 1;
      }
      check_offset!(at - previous);
    }

    #[cfg(feature = "rayon")]
    if !cross.is_empty() && best < limit {
      let mut remaining = Self::DEPTH.saturating_sub(local_probes);
      let ckey = key & (Self::CROSS_KEYS - 1);
      'outer: for table in cross.iter().rev() {
        for &entry in &table[ckey] {
          let Some(previous) = (entry as usize).checked_sub(1) else {
            break;
          };
          let offset = at - previous;
          let need = if remaining > 0 {
            remaining -= 1;
            best
          } else {
            (best + 2).max(11)
          };
          if offset == 0
            || offset > MAX_DISTANCE
            || need >= limit
            || pixels[at] != pixels[previous]
            || pixels[at + need] != pixels[previous + need]
          {
            continue;
          }
          let length = common_limit(pixels, at, offset, limit);
          if length > need
            && (distance == 0
              || copy_cost(length, offset, width)
                < copy_cost(best, distance, width) + (length - best) * LITERAL_BITS)
          {
            best = length;
            distance = offset;
            if best >= limit {
              break 'outer;
            }
          }
        }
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
  #[cfg(test)]
  #[optimize(speed)]
  pub(super) fn find(
    &mut self,
    pixels: &[Pixel],
    at: usize,
    width: usize,
  ) -> Option<(usize, usize)> {
    self.find_in(pixels, at, pixels.len(), width, &[])
  }

  #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
  #[inline(always)]
  pub(super) fn clear_state(&mut self) {
    self.lookahead = None;
    self.continuation = 0;
  }

  #[cfg(any(not(target_arch = "wasm32"), feature = "rayon"))]
  #[optimize(speed)]
  pub(super) fn find_fast(
    &mut self,
    pixels: &[Pixel],
    at: usize,
    end: usize,
    width: usize,
  ) -> Option<(usize, usize)> {
    if at + Self::PREFIX > end {
      return None;
    }
    let limit = (end - at).min(MAX_RUN);
    let p = pixels[at];
    let mut best = Self::PREFIX - 1;
    let mut distance = 0_usize;

    // Neighbors first (1-2 bit distance codes).
    for offset in [
      width,
      1,
      self.continuation,
      width + 1,
      width.saturating_sub(1),
    ] {
      if offset == 0 || offset > at || best >= limit {
        continue;
      }
      if p == pixels[at - offset] && pixels[at + best] == pixels[at + best - offset] {
        let len = common_limit(&pixels[..end], at, offset, limit);
        if len > best {
          best = len;
          distance = offset;
        }
      }
    }

    let key = self.key(pixels, at)?;
    let mut need = if distance != 0 { best + 2 } else { 4 };
    if need < limit {
      let mut next = self.newest[key] as usize;
      let base = self.base;
      let mask = self.earlier_mask;
      for _ in 0..Self::DEPTH {
        let Some(previous) = next.checked_sub(1) else {
          break;
        };
        if mask == usize::MAX {
          next = self.earlier[previous - base] as usize;
        } else {
          if previous >= at {
            break;
          }
          if at - previous >= Self::MAX_EARLIER {
            next = 0;
          } else {
            next = self.earlier[previous & mask] as usize;
            if next > previous {
              next = 0;
            }
          }
        }
        let offset = at - previous;
        if offset == 0 || offset > MAX_DISTANCE {
          continue;
        }
        if p == pixels[previous] && pixels[at + need] == pixels[previous + need] {
          let len = common_limit(&pixels[..end], at, offset, limit);
          if len > need && copy_cost(len, offset, width) < len * LITERAL_BITS {
            best = len;
            distance = offset;
            need = best;
            if need >= limit {
              break;
            }
          }
        }
      }
    }

    self.continuation = 0;
    self.insert(key, at);
    if distance == 0 {
      return None;
    }
    if best == MAX_RUN {
      self.continuation = distance;
    }
    self.insert_within(pixels, at, best);
    Some((best, distance))
  }

  #[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
  pub(super) fn find_in(
    &mut self,
    pixels: &[Pixel],
    at: usize,
    end: usize,
    width: usize,
    cross: &[Vec<[u32; 4]>],
  ) -> Option<(usize, usize)> {
    let lookahead = self.lookahead.take();

    let (key, found) = if let Some((key, length, distance)) = lookahead {
      (key, Some((length, distance)))
    } else {
      if at + Self::PREFIX > end {
        return None;
      }
      let key = self.key(pixels, at)?;

      (
        key,
        self.longest_in(&pixels[..end], at, width, key, Self::PREFIX - 1, cross),
      )
    };

    self.continuation = 0;
    self.insert(key, at);

    let (length, distance) = found?;

    if length < MAX_RUN
      && at + 1 + Self::PREFIX <= end
      && let Some(next) = self.key(pixels, at + 1)
      && let Some((longer, offset)) =
        self.longest_in(&pixels[..end], at + 1, width, next, length, cross)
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
  common_limit(pixels, at, offset, (pixels.len() - at).min(MAX_RUN))
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
#[cfg_attr(target_arch = "wasm32", optimize(speed), inline(never))]
pub(super) fn common_limit(pixels: &[Pixel], at: usize, offset: usize, limit: usize) -> usize {
  if offset == 0 || offset > at || offset > MAX_DISTANCE {
    return 0;
  }

  let limit = limit.min(MAX_RUN);
  #[cfg(target_arch = "wasm32")]
  let mut done = {
    let here = pixels[at..at + limit].as_flattened().as_chunks::<8>();
    let there = pixels[at - offset..at - offset + limit]
      .as_flattened()
      .as_chunks::<8>();

    for (index, (a, b)) in here.0.iter().zip(there.0).enumerate() {
      let change = u64::from_le_bytes(*a) ^ u64::from_le_bytes(*b);

      if change != 0 {
        return index * 2 + change.trailing_zeros() as usize / 32;
      }
    }

    here.0.len() * 2
  };
  #[cfg(not(target_arch = "wasm32"))]
  let mut done = {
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

    here.0.len() * 4
  };

  while done < limit && pixels[at + done] == pixels[at + done - offset] {
    done += 1;
  }
  done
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

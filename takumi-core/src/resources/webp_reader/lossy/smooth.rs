//! The loop filter over one unit. Each direction loads the unit's samples into a tile once, in
//! which every edge is a run of rows, and stores them once.

use std::array;

use super::{Plane, vector};

/// The samples of one row of a tile: sixteen of luma, or eight of each chroma.
type Lanes = [u8; 16];

/// How the samples over an edge between blocks move toward each other.
#[derive(Clone, Copy)]
pub(super) struct Filter {
  pub(super) is_simple: bool,
  /// The greatest difference over the edge, and between its neighbors, that is smoothed.
  pub(super) outer: u8,
  pub(super) inner: u8,
  /// The difference beyond which only the samples at the edge move.
  pub(super) steep: u8,
}

/// What a unit needs: the filter of its outer edges, that of its inner ones, and which exist.
#[derive(Clone, Copy)]
pub(super) struct Edges {
  pub(super) unit: Filter,
  pub(super) block: Filter,
  pub(super) has_left: bool,
  pub(super) has_top: bool,
  pub(super) has_blocks: bool,
}

/// Which samples of a lane an edge changes, and whether only those next to it.
#[inline(always)]
fn masks(filter: &Filter, window: &[Lanes; 8]) -> (Lanes, Lanes) {
  let [p3, p2, p1, p0, q0, q1, q2, q3] = window;
  let mut enabled = [0; 16];
  let mut steep = [0; 16];
  // The simple filter looks no further than the edge.
  let always = mask(filter.is_simple);

  for i in 0..16 {
    let delta = p0[i].abs_diff(q0[i]);
    let outer = delta
      .saturating_add(delta)
      .saturating_add(p1[i].abs_diff(q1[i]) >> 1);
    let near = p1[i].abs_diff(p0[i]).max(q0[i].abs_diff(q1[i]));
    let inner = near
      .max(p3[i].abs_diff(p2[i]))
      .max(p2[i].abs_diff(p1[i]))
      .max(q1[i].abs_diff(q2[i]))
      .max(q2[i].abs_diff(q3[i]));

    enabled[i] = mask(outer <= filter.outer) & (mask(inner <= filter.inner) | always);
    steep[i] = mask(near > filter.steep) | always;
  }
  (enabled, steep)
}

#[inline(always)]
fn mask(is_set: bool) -> u8 {
  u8::from(is_set).wrapping_neg()
}

/// A sample around zero, and back.
#[inline(always)]
fn signed(sample: u8) -> i8 {
  (sample ^ 128).cast_signed()
}

#[inline(always)]
fn unsigned(sample: i8) -> u8 {
  sample.cast_unsigned() ^ 128
}

/// The difference over an edge, with the outer difference where `outer` is set.
#[inline(always)]
fn slope(p1: u8, p0: u8, q0: u8, q1: u8, outer: u8, enabled: u8) -> i8 {
  let step = signed(q0).saturating_sub(signed(p0));
  let extra = signed(p1).saturating_sub(signed(q1)) & outer.cast_signed();

  extra
    .saturating_add(step)
    .saturating_add(step)
    .saturating_add(step)
    & enabled.cast_signed()
}

/// Smooths an edge between the blocks of a unit.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn smooth_block(filter: &Filter, window: &mut [Lanes; 8]) {
  let (enabled, steep) = masks(filter, window);
  let [_, _, p1, p0, q0, q1, _, _] = window;

  for i in 0..16 {
    let slope = slope(p1[i], p0[i], q0[i], q1[i], steep[i], enabled[i]);
    let plus = slope.saturating_add(3) >> 3;
    let minus = slope.saturating_add(4) >> 3;
    let mid = ((minus + 1) >> 1) & !steep[i].cast_signed();

    p1[i] = unsigned(signed(p1[i]).saturating_add(mid));
    p0[i] = unsigned(signed(p0[i]).saturating_add(plus));
    q0[i] = unsigned(signed(q0[i]).saturating_sub(minus));
    q1[i] = unsigned(signed(q1[i]).saturating_sub(mid));
  }
}

/// Smooths an edge between units, where more samples move.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn smooth_unit(filter: &Filter, window: &mut [Lanes; 8]) {
  let (enabled, steep) = masks(filter, window);
  let [_, p2, p1, p0, q0, q1, q2, _] = window;
  let mut slopes = [0; 16];

  for i in 0..16 {
    slopes[i] = slope(p1[i], p0[i], q0[i], q1[i], 255, enabled[i]);
  }
  for i in 0..16 {
    let narrow = slopes[i] & steep[i].cast_signed();
    let plus = narrow.saturating_add(3) >> 3;
    let minus = narrow.saturating_add(4) >> 3;
    let wide = i16::from(slopes[i] & !steep[i].cast_signed());
    let near = ((wide * 27 + 63) >> 7) as i8;
    let middle = ((wide * 18 + 63) >> 7) as i8;
    let far = ((wide * 9 + 63) >> 7) as i8;

    p2[i] = unsigned(signed(p2[i]).saturating_add(far));
    p1[i] = unsigned(signed(p1[i]).saturating_add(middle));
    p0[i] = unsigned(signed(p0[i]).saturating_add(plus).saturating_add(near));
    q0[i] = unsigned(signed(q0[i]).saturating_sub(minus).saturating_sub(near));
    q1[i] = unsigned(signed(q1[i]).saturating_sub(middle));
    q2[i] = unsigned(signed(q2[i]).saturating_sub(far));
  }
}

/// Smooths the edges of a tile of `N` rows: the unit's own four rows in, and each block's after.
/// The simple filter moves only the samples at an edge, which `steep` holds for every lane.
#[inline(always)]
fn smooth_tile<const N: usize>(edges: &Edges, has_outer: bool, tile: &mut [Lanes; N]) {
  if has_outer && let Some(window) = tile.first_chunk_mut() {
    if edges.unit.is_simple {
      smooth_block(&edges.unit, window);
    } else {
      smooth_unit(&edges.unit, window);
    }
  }
  if edges.has_blocks {
    for first in (4..N - 4).step_by(4) {
      if let Some(window) = tile[first..].first_chunk_mut() {
        smooth_block(&edges.block, window);
      }
    }
  }
}

/// `W` samples of a plane from `at` on.
#[inline(always)]
fn load<const W: usize>(plane: &[u8], at: usize) -> [u8; W] {
  let mut samples = [0; W];

  samples.copy_from_slice(&plane[at..at + W]);
  samples
}

#[inline(always)]
fn store<const W: usize>(plane: &mut [u8], at: usize, samples: &[u8]) {
  plane[at..at + W].copy_from_slice(&samples[..W]);
}

/// The columns of sixteen rows from `origin` on, a group of eight at a time. `lower` is where the
/// second eight rows of a tile lie, from the first.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn load_columns<const W: usize>(
  upper: &[u8],
  lower: &[u8],
  (origin, stride): (usize, usize),
) -> [Lanes; 8] {
  let mut rows = [[0; 16]; 8];

  for (y, row) in rows.iter_mut().enumerate() {
    row[..W].copy_from_slice(&load::<W>(upper, origin + y * stride));
    row[8..8 + W].copy_from_slice(&load::<W>(lower, origin + y * stride));
  }
  vector::transpose(rows)
}

#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn store_columns<const W: usize>(
  plane: &mut [u8],
  origin: usize,
  stride: usize,
  rows: &[Lanes; 8],
  half: usize,
) {
  for (y, row) in rows.iter().enumerate() {
    store::<W>(plane, origin + y * stride, &row[half..]);
  }
}

/// Smooths the edges of the luma of the unit whose first sample is at `start`.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub(super) fn luma(edges: &Edges, plane: &mut Plane, start: usize) {
  let stride = plane.stride;
  let samples = &mut plane.samples[..];

  if edges.has_left || edges.has_blocks {
    let origin = start - 4;
    let below = 8 * stride;
    let mut tile = [[0; 16]; 24];
    let columns = load_columns::<8>(samples, &samples[below..], (origin, stride));
    tile[..8].copy_from_slice(&columns);
    if edges.has_blocks {
      let columns = load_columns::<8>(samples, &samples[below..], (origin + 8, stride));
      tile[8..16].copy_from_slice(&columns);
      let columns = load_columns::<4>(samples, &samples[below..], (origin + 16, stride));
      tile[16..].copy_from_slice(&columns);
    }
    if let Some(tile) = tile.first_chunk_mut::<20>() {
      smooth_tile(edges, edges.has_left, tile);
    }
    let [first, second, third] = tile.as_chunks::<8>().0 else {
      return;
    };
    let rows = vector::transpose(*first);
    store_columns::<8>(samples, origin, stride, &rows, 0);
    store_columns::<8>(samples, origin + below, stride, &rows, 8);
    if edges.has_blocks {
      let rows = vector::transpose(*second);
      store_columns::<8>(samples, origin + 8, stride, &rows, 0);
      store_columns::<8>(samples, origin + 8 + below, stride, &rows, 8);
      let rows = vector::transpose(*third);
      store_columns::<4>(samples, origin + 16, stride, &rows, 0);
      store_columns::<4>(samples, origin + 16 + below, stride, &rows, 8);
    }
  }

  let origin = start - 4 * stride;
  if edges.has_blocks {
    let mut tile: [Lanes; 20] = array::from_fn(|y| load(samples, origin + y * stride));

    smooth_tile(edges, edges.has_top, &mut tile);
    for (y, row) in tile.iter().enumerate().skip(1) {
      store::<16>(samples, origin + y * stride, row);
    }
  } else if edges.has_top {
    let mut tile: [Lanes; 8] = array::from_fn(|y| load(samples, origin + y * stride));

    smooth_tile(edges, true, &mut tile);
    for (y, row) in tile.iter().enumerate().take(7).skip(1) {
      store::<16>(samples, origin + y * stride, row);
    }
  }
}

/// Smooths the edges of both chroma of a unit, side by side.
#[cfg_attr(target_arch = "wasm32", inline(never), optimize(speed))]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
pub(super) fn chroma(edges: &Edges, [blue, red]: &mut [Plane; 2], start: usize) {
  let stride = blue.stride;
  let (blue, red) = (&mut blue.samples[..], &mut red.samples[..]);

  if edges.has_left || edges.has_blocks {
    let origin = start - 4;
    let mut tile = [[0; 16]; 16];
    let columns = load_columns::<8>(blue, red, (origin, stride));
    tile[..8].copy_from_slice(&columns);
    if edges.has_blocks {
      let columns = load_columns::<4>(blue, red, (origin + 8, stride));
      tile[8..].copy_from_slice(&columns);
    }
    if let Some(tile) = tile.first_chunk_mut::<12>() {
      smooth_tile(edges, edges.has_left, tile);
    }
    let [first, second] = tile.as_chunks::<8>().0 else {
      return;
    };
    let rows = vector::transpose(*first);
    store_columns::<8>(blue, origin, stride, &rows, 0);
    store_columns::<8>(red, origin, stride, &rows, 8);
    if edges.has_blocks {
      let rows = vector::transpose(*second);
      store_columns::<4>(blue, origin + 8, stride, &rows, 0);
      store_columns::<4>(red, origin + 8, stride, &rows, 8);
    }
  }

  if edges.has_blocks || edges.has_top {
    let origin = start - 4 * stride;
    let mut tile = [[0; 16]; 12];

    for (y, row) in tile.iter_mut().enumerate() {
      row[..8].copy_from_slice(&load::<8>(blue, origin + y * stride));
      row[8..].copy_from_slice(&load::<8>(red, origin + y * stride));
    }
    smooth_tile(edges, edges.has_top, &mut tile);
    for (y, row) in tile.iter().enumerate().skip(1) {
      store::<8>(blue, origin + y * stride, row);
      store::<8>(red, origin + y * stride, &row[8..]);
    }
  }
}

#[cfg(test)]
mod tests {
  use std::{array, mem};

  use super::{Edges, Filter, Plane, chroma, luma};
  #[cfg(target_arch = "x86_64")]
  use crate::cpu::at_each_level;
  use crate::cpu::dispatch;

  /// The filter of the specification over one line across an edge, `step` apart, at `at`.
  fn reference(samples: &mut [u8], at: usize, step: usize, filter: &Filter, is_wide: bool) {
    let of = |index: usize| i32::from(samples[at + index * step - 4 * step]);
    let [p3, p2, p1, p0, q0, q1, q2, q3] = array::from_fn(of);
    let inner = [p3 - p2, p2 - p1, p1 - p0, q0 - q1, q1 - q2, q2 - q3];

    if 2 * (p0 - q0).abs() + (p1 - q1).abs() / 2 > i32::from(filter.outer)
      || !filter.is_simple && inner.iter().any(|d| d.abs() > i32::from(filter.inner))
    {
      return;
    }

    let steep = (p1 - p0).abs().max((q1 - q0).abs()) > i32::from(filter.steep);
    let steep = filter.is_simple || steep;
    let is_wide = is_wide && !steep && !filter.is_simple;
    let limit = |x: i32| x.clamp(-128, 127);
    let outer = if steep || is_wide { limit(p1 - q1) } else { 0 };
    let slope = limit(outer + 3 * (q0 - p0));
    let mut set = |index: usize, value: i32| {
      samples[at + index * step - 4 * step] = value.clamp(0, 255) as u8;
    };

    if is_wide {
      for (near, far, weight, p, q) in [(3, 4, 27, p0, q0), (2, 5, 18, p1, q1), (1, 6, 9, p2, q2)] {
        let change = (slope * weight + 63) >> 7;

        set(near, p + change);
        set(far, q - change);
      }
      return;
    }

    let plus = limit(slope + 3) >> 3;
    let minus = limit(slope + 4) >> 3;

    set(3, p0 + plus);
    set(4, q0 - minus);
    if !steep {
      set(2, p1 + ((minus + 1) >> 1));
      set(5, q1 - ((minus + 1) >> 1));
    }
  }

  fn reference_unit(plane: &mut Plane, start: usize, size: usize, edges: &Edges) {
    let stride = plane.stride;

    for (has_outer, across, along) in [(edges.has_left, 1, stride), (edges.has_top, stride, 1)] {
      for edge in (0..size).step_by(4) {
        let (filter, is_wide) = if edge == 0 {
          (&edges.unit, true)
        } else {
          (&edges.block, false)
        };

        if (edge == 0 && has_outer) || (edge > 0 && edges.has_blocks) {
          for line in 0..size {
            let at = start + edge * across + line * along;
            reference(&mut plane.samples, at, across, filter, is_wide);
          }
        }
      }
    }
  }

  #[test]
  fn matches_scalar() {
    #[cfg(target_arch = "x86_64")]
    at_each_level(compare);
    #[cfg(not(target_arch = "x86_64"))]
    compare();
  }

  fn compare() {
    let mut seed = 123u32;
    let mut sample = move || {
      seed ^= seed << 13;
      seed ^= seed >> 17;
      seed ^= seed << 5;
      seed as u8
    };

    for case in 0..4096 {
      let level = (case % 63 + 1) as u8;
      let block = Filter {
        is_simple: case % 5 == 0,
        outer: level * 3,
        inner: level,
        steep: (case % 3) as u8,
      };
      let edges = Edges {
        unit: Filter {
          outer: block.outer + 4,
          ..block
        },
        block,
        has_left: case & 8 != 0,
        has_top: case & 16 != 0,
        has_blocks: case & 32 != 0,
      };

      for size in [16, 8] {
        let mut planes = [Plane::new(3, size), Plane::new(3, size)];

        for plane in &mut planes {
          let smoothness = case / 64 % 8;

          for value in &mut plane.samples {
            *value = (sample() >> smoothness).wrapping_add(96);
          }
        }

        let start = planes[0].at(usize::from(edges.has_left) * size, 0);
        let mut expected = [planes[0].samples.clone(), planes[1].samples.clone()];

        for (plane, expected) in planes.iter_mut().zip(&mut expected) {
          mem::swap(&mut plane.samples, expected);
          reference_unit(plane, start, size, &edges);
          mem::swap(&mut plane.samples, expected);
        }
        dispatch(
          #[inline(always)]
          || {
            if size == 16 {
              luma(&edges, &mut planes[0], start);
              assert_eq!(planes[0].samples, expected[0], "case {case}");
            } else {
              chroma(&edges, &mut planes, start);
              assert_eq!(planes[0].samples, expected[0], "case {case}");
              assert_eq!(planes[1].samples, expected[1], "case {case}");
            }
          },
        );
      }
    }
  }
}

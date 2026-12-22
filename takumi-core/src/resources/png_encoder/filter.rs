//! [PNG scanline filters](https://www.w3.org/TR/png-3/#9Filters) and their scores.

/// Sum of the absolute values of the row's signed bytes.
#[cfg(any(test, not(feature = "zlib")))]
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
pub(super) fn score(row: &[u8]) -> u64 {
  let mut total = 0;

  for block in row.chunks(SCORE_BLOCK) {
    let mut sum = 0u16;

    for &byte in block {
      sum += magnitude(byte);
    }
    total += u64::from(sum);
  }
  total
}

/// A PNG filter type other than None.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum RowFilter {
  /// The byte to the left.
  Sub = 1,
  /// The byte above.
  Up = 2,
  /// The mean of the left and upper bytes, rounded down.
  Average = 3,
  /// The neighbor closest to the linear prediction.
  Paeth = 4,
}

impl RowFilter {
  /// Filters equal-length rows into `out`, stopping when the score exceeds `limit`.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  pub(super) fn apply(
    self,
    bpp: usize,
    previous: &[u8],
    current: &[u8],
    out: &mut [u8],
    limit: u64,
  ) -> Option<u64> {
    assert_eq!(current.len(), previous.len());
    assert_eq!(current.len(), out.len());

    match self {
      Self::Sub => filter_row(bpp, previous, current, out, limit, |left, _, _| left),
      Self::Up => filter_row(bpp, previous, current, out, limit, |_, up, _| up),
      Self::Average => filter_row(bpp, previous, current, out, limit, |left, up, _| {
        ((u16::from(left) + u16::from(up)) >> 1) as u8
      }),
      Self::Paeth => filter_row(bpp, previous, current, out, limit, paeth),
    }
  }
}

/// Bytes filtered between checks of the running magnitude against the limit, few enough for their
/// magnitudes to sum in 16 bits.
const SCORE_BLOCK: usize = 256;

/// Whether equal-length rows match, by vectors where WebAssembly's `memcmp` compares single bytes.
#[cfg(any(test, not(feature = "zlib")))]
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
pub(super) fn same_row(a: &[u8], b: &[u8]) -> bool {
  a.chunks(SCORE_BLOCK)
    .zip(b.chunks(SCORE_BLOCK))
    .all(|(a, b)| {
      a.iter()
        .zip(b)
        .fold(0, |difference, (a, b)| difference | (a ^ b))
        == 0
    })
}

#[inline(always)]
fn filter_row(
  bpp: usize,
  previous: &[u8],
  current: &[u8],
  out: &mut [u8],
  limit: u64,
  predict: impl Fn(u8, u8, u8) -> u8,
) -> Option<u64> {
  let head = bpp.min(current.len());
  let mut cost = 0;

  // The first pixel has no left neighbors, which PNG reads as zero.
  for ((out, &value), &up) in out[..head]
    .iter_mut()
    .zip(&current[..head])
    .zip(&previous[..head])
  {
    *out = value.wrapping_sub(predict(0, up, 0));
    cost += u64::from(magnitude(*out));
  }

  let blocks = out[head..]
    .chunks_mut(SCORE_BLOCK)
    .zip(current[head..].chunks(SCORE_BLOCK))
    .zip(current.chunks(SCORE_BLOCK))
    .zip(previous[head..].chunks(SCORE_BLOCK))
    .zip(previous.chunks(SCORE_BLOCK));

  for ((((out, value), left), up), upper_left) in blocks {
    let mut block_cost = 0u16;

    for ((((out, &value), &left), &up), &upper_left) in
      out.iter_mut().zip(value).zip(left).zip(up).zip(upper_left)
    {
      *out = value.wrapping_sub(predict(left, up, upper_left));
      block_cost += magnitude(*out);
    }
    cost += u64::from(block_cost);
    if cost > limit {
      return None;
    }
  }
  (cost <= limit).then_some(cost)
}

/// A filtered byte's distance from zero, read as signed.
fn magnitude(byte: u8) -> u16 {
  u16::from((byte as i8).unsigned_abs())
}

/// Returns the neighbor closest to the linear prediction, breaking ties in PNG order.
fn paeth(left: u8, up: u8, upper_left: u8) -> u8 {
  let (left16, up16, upper_left16) = (i16::from(left), i16::from(up), i16::from(upper_left));
  let to_left = (up16 - upper_left16).abs();
  let to_up = (left16 - upper_left16).abs();
  let to_upper_left = (left16 + up16 - 2 * upper_left16).abs();

  if to_left <= to_up.min(to_upper_left) {
    left
  } else if to_up <= to_upper_left {
    up
  } else {
    upper_left
  }
}

#[cfg(test)]
mod tests {
  use std::array;

  use super::{RowFilter, SCORE_BLOCK, paeth, same_row, score};

  fn reference(filter: RowFilter, left: u8, up: u8, diagonal: u8) -> u8 {
    match filter {
      RowFilter::Sub => left,
      RowFilter::Up => up,
      RowFilter::Average => ((u16::from(left) + u16::from(up)) / 2) as u8,
      RowFilter::Paeth => {
        let p = i32::from(left) + i32::from(up) - i32::from(diagonal);
        let a = (p - i32::from(left)).abs();
        let b = (p - i32::from(up)).abs();
        let c = (p - i32::from(diagonal)).abs();

        if a <= b && a <= c {
          left
        } else if b <= c {
          up
        } else {
          diagonal
        }
      }
    }
  }

  #[test]
  fn a_full_block_of_the_largest_magnitudes_scores_exactly() {
    assert_eq!(
      score(&[0x80; SCORE_BLOCK + 1]),
      (SCORE_BLOCK as u64 + 1) * 128
    );
  }

  #[test]
  fn same_row_sees_a_change_in_any_byte() {
    let row = [7; SCORE_BLOCK + 20];

    assert!(same_row(&row, &row));
    for index in 0..row.len() {
      let mut changed = row;

      changed[index] ^= 1;
      assert!(!same_row(&row, &changed), "byte {index}");
    }
  }

  #[test]
  fn average_rounds_down_for_every_pair() {
    let current: [u8; 257] = array::from_fn(|i| i as u8);
    let mut out = [0; 257];

    for up in 0..=255 {
      RowFilter::Average.apply(1, &[up; 257], &current, &mut out, u64::MAX);
      for left in 0..=255 {
        let i = usize::from(left) + 1;

        assert_eq!(
          out[i],
          current[i].wrapping_sub(reference(RowFilter::Average, left, up, 0))
        );
      }
    }
  }

  #[test]
  fn paeth_matches_the_spec_for_every_neighborhood() {
    for left in 0..=255 {
      for up in 0..=255 {
        for diagonal in 0..=255 {
          assert_eq!(
            paeth(left, up, diagonal),
            reference(RowFilter::Paeth, left, up, diagonal)
          );
        }
      }
    }
  }

  #[test]
  fn filters_match_bytewise_predictions_and_stop_at_block_boundaries() {
    let row: [u8; 528] = array::from_fn(|i| (i * 193 + i / 7) as u8);
    let above: [u8; 528] = array::from_fn(|i| (i * 97 + i / 3) as u8);

    for len in 0..=row.len() {
      for bpp in [1, 3, 4] {
        for filter in [
          RowFilter::Sub,
          RowFilter::Up,
          RowFilter::Average,
          RowFilter::Paeth,
        ] {
          let mut expected = [0; 528];
          let mut cost = 0;

          for i in 0..len {
            let (left, diagonal) = if i < bpp {
              (0, 0)
            } else {
              (row[i - bpp], above[i - bpp])
            };

            expected[i] = row[i].wrapping_sub(reference(filter, left, above[i], diagonal));
            cost += u64::from((expected[i] as i8).unsigned_abs());
          }
          assert_eq!(score(&expected[..len]), cost);
          for limit in [cost, cost.saturating_sub(1), 0] {
            let mut out = [0xa5; 528];
            let result = filter.apply(bpp, &above[..len], &row[..len], &mut out[..len], limit);
            let mut end = (bpp + SCORE_BLOCK).min(len);

            while end < len && score(&expected[..end]) <= limit {
              end = (end + SCORE_BLOCK).min(len);
            }
            assert_eq!(result, (cost <= limit).then_some(cost));
            assert_eq!(out[..end], expected[..end]);
            assert!(out[end..].iter().all(|&v| v == 0xa5));
          }
        }
      }
    }
  }
}

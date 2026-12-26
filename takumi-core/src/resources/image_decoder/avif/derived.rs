//! Tables that follow from a rule or from smaller tables. They are made once for each picture, which keeps the binary
//! small.

use super::{
  header::Frame,
  tables::{QM_OFFSET, QM_STEPS, SCAN_AT, TX_HEIGHT_LOG2, TX_WIDTH_LOG2},
};

const SQUARE: usize = 32 * 33 / 2;

pub struct Derived {
  /// The order of the coefficients for each size of transform, starting at `SCAN_AT`.
  pub scan: Vec<u16>,
  /// For each plane, the weights of every size of transform, starting at `QM_OFFSET`. Empty when they are all equal.
  pub matrices: [Vec<u8>; 3],
}

impl Derived {
  pub fn new(frame: &Frame) -> Self {
    let levels = frame.matrices.unwrap_or([15; 3]);
    Self {
      scan: scans(),
      matrices: [0, 1, 2].map(|plane| {
        if levels[plane] < 15 {
          weights(levels[plane], usize::from(plane > 0))
        } else {
          Vec::new()
        }
      }),
    }
  }
}

/// Every order goes from corner to corner along the diagonals. The square ones turn around at each edge.
fn scans() -> Vec<u16> {
  let mut scan = Vec::new();
  for tx in 0..SCAN_AT.len() {
    if usize::from(SCAN_AT[tx]) != scan.len() {
      // A larger transform that has the order of a smaller one.
      continue;
    }
    let (w, h) = (1 << TX_WIDTH_LOG2[tx], 1 << TX_HEIGHT_LOG2[tx]);
    for diagonal in 0..w + h - 1 {
      let rows = (diagonal + 1usize).saturating_sub(w)..h.min(diagonal + 1);
      let goes_down = w < h || w == h && diagonal % 2 == 1;
      let at = |row: usize| (row * w + diagonal - row) as u16;
      if goes_down {
        scan.extend(rows.map(at));
      } else {
        scan.extend(rows.rev().map(at));
      }
    }
  }
  scan
}

/// Section 9.5.3: every matrix takes samples from the one for 32x32 or the one for 16x32.
fn weights(level: usize, chroma: usize) -> Vec<u8> {
  let (square, tall) = QM_STEPS[2 * level + chroma].split_at(SQUARE);
  let (mut large, mut narrow) = ([[0u8; 32]; 32], [[0u8; 16]; 32]);
  let mut steps = square.iter();
  for row in 0..32 {
    for col in 0..=row {
      let guess = match (row, col) {
        (0, 0) => 32,
        (_, 0) => large[row - 1][0],
        _ if col == row => large[row][col - 1],
        _ => large[row][col - 1]
          .wrapping_add(large[row - 1][col])
          .wrapping_sub(large[row - 1][col - 1]),
      };
      large[row][col] = guess.wrapping_add_signed(steps.next().copied().unwrap_or(0));
      large[col][row] = large[row][col];
    }
  }
  for (at, &step) in tall.iter().enumerate() {
    let (row, col) = (at / 16, at % 16);
    let guess = match (row, col) {
      (0, 0) => 32,
      (_, 0) => narrow[row - 1][0],
      (0, _) => narrow[0][col - 1],
      _ => narrow[row][col - 1]
        .wrapping_add(narrow[row - 1][col])
        .wrapping_sub(narrow[row - 1][col - 1]),
    };
    narrow[row][col] = guess.wrapping_add_signed(step);
  }
  let mut all = Vec::new();
  for tx in 0..QM_OFFSET.len() {
    if usize::from(QM_OFFSET[tx]) != all.len() {
      continue;
    }
    let (w, h) = (1usize << TX_WIDTH_LOG2[tx], 1usize << TX_HEIGHT_LOG2[tx]);
    let (short, long) = (w.min(h), w.max(h));
    // Which sample stands for each group of them.
    let first = match (short, long) {
      (4, 4) => (3, 3),
      (8, 8) | (4, 8) => (1, 1),
      (4, 16) => (1, 0),
      _ => (0, 0),
    };
    for row in 0..h {
      for col in 0..w {
        all.push(if w == h {
          large[row * (32 / w) + first.1][col * (32 / w) + first.0]
        } else {
          let (across, along) = if w < h { (col, row) } else { (row, col) };
          narrow[along * (32 / long) + first.1][across * (16 / short) + first.0]
        });
      }
    }
  }
  all
}

#[cfg(test)]
mod tests {
  use super::weights;

  /// Matches the checksum of the whole table in the specification.
  #[test]
  fn weights_match_the_specification() {
    let all = (0..15).flat_map(|level| (0..2).flat_map(move |chroma| weights(level, chroma)));
    let sum = all.fold(0x811c_9dc5u32, |sum, byte| {
      (sum ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    assert_eq!(sum, 3061207444);
  }
}

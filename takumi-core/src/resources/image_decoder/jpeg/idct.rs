//! The inverse cosine transform of `jpeg_idct_islow`, whose rounding Chrome's decoder has.
//! <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jidctint.c>

const CONST_BITS: u32 = 13;
const PASS1_BITS: u32 = 2;

/// Eight rows of eight values.
type Block = [i16; 64];

/// `a * by_a + b * by_b`, of 16-bit values, which vector units multiply fast.
#[inline(always)]
fn dot(a: i16, by_a: i16, b: i16, by_b: i16) -> i32 {
  i32::from(a) * i32::from(by_a) + i32::from(b) * i32::from(by_b)
}

/// A transform along each column of `block`, rounded off by `shift` bits. The rows from the fifth
/// on count as zero when it `is_small`.
///
/// The factors are those of `jpeg_idct_islow`, each pair that shares an input multiplied out as in
/// `jsimd_idct_islow`. The loop over the columns is outermost so that it vectorizes.
#[inline(always)]
#[allow(
  clippy::indexing_slicing,
  reason = "the transform operates on a complete 8 by 8 block"
)]
fn transform_columns(block: &Block, shift: u32, is_small: bool) -> Block {
  let mut out = [0; 64];
  let round = 1 << (shift - 1);
  let narrow = |value: i32| {
    (value.wrapping_add(round) >> shift).clamp(i16::MIN.into(), i16::MAX.into()) as i16
  };

  for x in 0..8 {
    let row = |y: usize| {
      if is_small && y > 3 {
        0
      } else {
        block[y * 8 + x]
      }
    };
    let (in0, in1, in2, in3) = (row(0), row(1), row(2), row(3));
    let (in4, in5, in6, in7) = (row(4), row(5), row(6), row(7));

    let even0 = i32::from(in0.wrapping_add(in4)) << CONST_BITS;
    let even1 = i32::from(in0.wrapping_sub(in4)) << CONST_BITS;
    let even2 = dot(in2, 4433, in6, 4433 - 15137);
    let even3 = dot(in2, 4433 + 6270, in6, 4433);

    let (z3, z4) = (in7.wrapping_add(in3), in5.wrapping_add(in1));
    let (z3, z4) = (
      dot(z3, 9633 - 16069, z4, 9633),
      dot(z3, 9633, z4, 9633 - 3196),
    );
    let odd0 = dot(in7, -7373, in1, 12299 - 7373).wrapping_add(z4);
    let odd1 = dot(in5, -20995, in3, 25172 - 20995).wrapping_add(z3);
    let odd2 = dot(in5, 16819 - 20995, in3, -20995).wrapping_add(z4);
    let odd3 = dot(in7, 2446 - 7373, in1, -7373).wrapping_add(z3);

    let even = [
      even0.wrapping_add(even3),
      even1.wrapping_add(even2),
      even1.wrapping_sub(even2),
      even0.wrapping_sub(even3),
    ];

    out[x] = narrow(even[0].wrapping_add(odd0));
    out[8 + x] = narrow(even[1].wrapping_add(odd1));
    out[16 + x] = narrow(even[2].wrapping_add(odd2));
    out[24 + x] = narrow(even[3].wrapping_add(odd3));
    out[32 + x] = narrow(even[3].wrapping_sub(odd3));
    out[40 + x] = narrow(even[2].wrapping_sub(odd2));
    out[48 + x] = narrow(even[1].wrapping_sub(odd1));
    out[56 + x] = narrow(even[0].wrapping_sub(odd0));
  }

  out
}

/// Swaps rows and columns, by interleaving the halves of the block three times.
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
#[allow(
  clippy::indexing_slicing,
  reason = "the transform operates on a complete 8 by 8 block"
)]
fn transpose(mut block: Block) -> Block {
  for _ in 0..3 {
    let mut out = [0; 64];

    for row in 0..4 {
      for x in 0..8 {
        out[row * 16 + x * 2] = block[row * 8 + x];
        out[row * 16 + x * 2 + 1] = block[32 + row * 8 + x];
      }
    }
    block = out;
  }

  block
}

#[inline(always)]
fn transform(block: &Block, is_small: bool) -> Block {
  let columns = transform_columns(block, CONST_BITS - PASS1_BITS, is_small);

  transpose(transform_columns(
    &transpose(columns),
    CONST_BITS + PASS1_BITS + 3,
    is_small,
  ))
}

/// Writes the samples of `coefficients`, dequantized by `quant`, to the 8x8 block at the start of
/// `out`, rows of `stride` samples.
#[optimize(speed)]
#[allow(
  clippy::indexing_slicing,
  reason = "the transform operates on a complete 8 by 8 block"
)]
pub(super) fn write_block(
  coefficients: &Block,
  quant: &[u16; 64],
  out: &mut [u8],
  stride: usize,
  last: usize,
) {
  if last == 0 {
    let dc = coefficients[0].wrapping_mul(quant[0] as i16);
    let sample = ((dc.wrapping_add(4) >> 3) + 128).clamp(0, 255) as u8;
    for row in out.chunks_mut(stride) {
      row[..8].fill(sample);
    }
    return;
  }

  let mut block = [0; 64];

  for ((value, &coefficient), &quant) in block.iter_mut().zip(coefficients).zip(quant) {
    *value = coefficient.wrapping_mul(quant as i16);
  }

  // The first ten zigzag positions all fall in the top-left 4x4.
  let samples = if last < 10 {
    transform(&block, true)
  } else {
    transform(&block, false)
  };
  let mut bytes = [0u8; 64];

  for (byte, &sample) in bytes.iter_mut().zip(&samples) {
    *byte = sample.saturating_add(128).clamp(0, 255) as u8;
  }
  for (row, out) in bytes.as_chunks::<8>().0.iter().zip(out.chunks_mut(stride)) {
    if let Some(out) = out.first_chunk_mut::<8>() {
      *out = *row;
    }
  }
}

/// Separable IDCT at the reduced sample centers. Each basis is scaled by 2^10,
/// with the JPEG normalization of 1/8 applied after the second pass.
#[optimize(speed)]
#[allow(
  clippy::indexing_slicing,
  reason = "the transform operates on a complete 8 by 8 block"
)]
pub(super) fn write_reduced(
  coefficients: &Block,
  quant: &[u16; 64],
  out: &mut [u8],
  stride: usize,
  side: usize,
  last: usize,
) {
  if last == 0 || side == 1 {
    let dc = i32::from(coefficients[0].wrapping_mul(quant[0] as i16));
    let sample = (((dc + 4) >> 3) + 128).clamp(0, 255) as u8;
    for row in out.chunks_mut(stride).take(side) {
      row[..side].fill(sample);
    }
    return;
  }

  if side == 2 {
    let c00 = i32::from(coefficients[0].wrapping_mul(quant[0] as i16));
    let c01 = i32::from(coefficients[1].wrapping_mul(quant[1] as i16));
    let c10 = i32::from(coefficients[8].wrapping_mul(quant[8] as i16));
    let c11 = i32::from(coefficients[9].wrapping_mul(quant[9] as i16));
    let t00 = c00 + c01;
    let t01 = c00 - c01;
    let t10 = c10 + c11;
    let t11 = c10 - c11;
    let clamp = |v: i32| (((v + 4) >> 3) + 128).clamp(0, 255) as u8;
    let rows = [
      [clamp(t00 + t10), clamp(t01 + t11)],
      [clamp(t00 - t10), clamp(t01 - t11)],
    ];
    for (row, src) in out.chunks_mut(stride).zip(rows) {
      if let Some(dst) = row.first_chunk_mut::<2>() {
        *dst = src;
      }
    }
    return;
  }

  // Specialized 4x4 butterfly matching basis rows:
  // [1024,  1338,  1024,   554]
  // [1024,   554, -1024, -1338]
  // [1024,  -554, -1024,  1338]
  // [1024, -1338,  1024,  -554]
  let mut tmp = [[0i32; 4]; 4];
  for (y, tmp_row) in tmp.iter_mut().enumerate() {
    let base = y * 8;
    let c0 = i32::from(coefficients[base].wrapping_mul(quant[base] as i16));
    let c1 = i32::from(coefficients[base + 1].wrapping_mul(quant[base + 1] as i16));
    let c2 = i32::from(coefficients[base + 2].wrapping_mul(quant[base + 2] as i16));
    let c3 = i32::from(coefficients[base + 3].wrapping_mul(quant[base + 3] as i16));
    let e0 = (c0 + c2) << 10;
    let e1 = (c0 - c2) << 10;
    let o0 = c1 * 1338 + c3 * 554;
    let o1 = c1 * 554 - c3 * 1338;
    *tmp_row = [e0 + o0, e1 + o1, e1 - o1, e0 - o0];
  }

  let mut rows = [[0u8; 4]; 4];
  for x in 0..4 {
    let r0 = i64::from(tmp[0][x]);
    let r1 = i64::from(tmp[1][x]);
    let r2 = i64::from(tmp[2][x]);
    let r3 = i64::from(tmp[3][x]);
    let e0 = ((r0 + r2) << 10) + (1i64 << 22);
    let e1 = ((r0 - r2) << 10) + (1i64 << 22);
    let o0 = r1 * 1338 + r3 * 554;
    let o1 = r1 * 554 - r3 * 1338;
    rows[0][x] = (((e0 + o0) >> 23) + 128).clamp(0, 255) as u8;
    rows[1][x] = (((e1 + o1) >> 23) + 128).clamp(0, 255) as u8;
    rows[2][x] = (((e1 - o1) >> 23) + 128).clamp(0, 255) as u8;
    rows[3][x] = (((e0 - o0) >> 23) + 128).clamp(0, 255) as u8;
  }

  for (row, src) in out.chunks_mut(stride).zip(rows) {
    if let Some(dst) = row.first_chunk_mut::<4>() {
      *dst = src;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{Block, transform, write_block, write_reduced};
  use crate::resources::image_decoder::jpeg::header::ZIGZAG;

  fn write_reduced_reference(
    coefficients: &Block,
    quant: &[u16; 64],
    out: &mut [u8],
    stride: usize,
    side: usize,
  ) {
    let basis = match side {
      4 => [
        [1024, 1338, 1024, 554],
        [1024, 554, -1024, -1338],
        [1024, -554, -1024, 1338],
        [1024, -1338, 1024, -554],
      ],
      2 => [[1024, 1024, 0, 0], [1024, -1024, 0, 0], [0; 4], [0; 4]],
      _ => [[1024, 0, 0, 0], [0; 4], [0; 4], [0; 4]],
    };
    let mut tmp = [[0i32; 4]; 4];
    for (y, row) in tmp[..side].iter_mut().enumerate() {
      for (x, weights) in basis[..side].iter().enumerate() {
        for (k, &weight) in weights[..side].iter().enumerate() {
          let i = y * 8 + k;
          row[x] += i32::from(coefficients[i].wrapping_mul(quant[i] as i16)) * weight;
        }
      }
    }
    for (row, weights) in out.chunks_mut(stride).zip(basis) {
      for (x, pixel) in row[..side].iter_mut().enumerate() {
        let mut value = 1i64 << 22;
        for (k, &weight) in weights[..side].iter().enumerate() {
          value += i64::from(tmp[k][x]) * i64::from(weight);
        }
        *pixel = ((value >> 23) + 128).clamp(0, 255) as u8;
      }
    }
  }

  #[test]
  fn sparse_blocks_match_the_full_transform() {
    let mut block = [0; 64];
    for (last, &place) in ZIGZAG[..64].iter().enumerate() {
      block[usize::from(place)] = last as i16 * 5 - 123;
      let mut out = [0; 64];
      write_block(&block, &[1; 64], &mut out, 8, last);
      let expected =
        transform(&block, false).map(|value| value.saturating_add(128).clamp(0, 255) as u8);
      assert_eq!(out, expected, "last coefficient {last}");
    }
  }

  #[test]
  fn reduced_idct_matches_reference_bit_for_bit() {
    let mut state = 0x1234_5678_9abc_def1_u64;
    let mut next_u16 = || -> u16 {
      state ^= state << 13;
      state ^= state >> 7;
      state ^= state << 17;
      (state >> 16) as u16
    };

    for side in [1, 2, 4] {
      let stride = side + 3;
      let len = stride * (side - 1) + side;

      // DC-only extreme values including i16::MIN and i16::MAX.
      for dc in [i16::MIN, -32765, -4, -1, 0, 1, 4, 32764, i16::MAX] {
        let mut block = [0; 64];
        block[0] = dc;
        let quant = [1u16; 64];
        let mut got = vec![0xaa; len];
        let mut want = vec![0xaa; len];
        write_reduced(&block, &quant, &mut got, stride, side, 0);
        write_reduced_reference(&block, &quant, &mut want, stride, side);
        assert_eq!(got, want, "dc={dc} side={side}");
      }

      // Random full and sparse blocks across quantizers.
      for case in 0..200 {
        let mut block = [0; 64];
        let mut quant = [1u16; 64];
        let last = if case % 5 == 0 { 0 } else { (case % 63) + 1 };
        for (idx, &place) in ZIGZAG[..=last].iter().enumerate() {
          let at = usize::from(place);
          block[at] = if case % 7 == 0 {
            if idx % 2 == 0 { i16::MAX } else { i16::MIN }
          } else {
            next_u16() as i16
          };
          quant[at] = (next_u16() % 64).max(1);
        }
        let mut got = vec![0x55; len];
        let mut want = vec![0x55; len];
        write_reduced(&block, &quant, &mut got, stride, side, last);
        write_reduced_reference(&block, &quant, &mut want, stride, side);
        assert_eq!(got, want, "case={case} side={side} last={last}");
      }
    }
  }
}

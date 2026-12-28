//! Inverse VP8 transform and prediction add for four rows of four samples.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
use std::arch::aarch64::*;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use std::arch::x86_64::*;

// Each pass amplifies a coefficient by less than 3.85 plus at most two
// rounding units. Two passes on signed 12-bit inputs fit signed 16-bit lanes.
const LIMIT: i16 = 2047;

macro_rules! inverse {
  ($rows:expr,$add:ident,$sub:ident,$mul:ident,$transpose:ident,$round:expr) => {{
    let pass = |[a, b, c, d]: [_; 4]| {
      let cos = |x| $add(x, $mul(x, 20091));
      let sin = |x| $add(x, $mul(x, -30068));
      let sum = $add(a, c);
      let diff = $sub(a, c);
      let outer = $add(cos(b), sin(d));
      let inner = $sub(sin(b), cos(d));
      $transpose([
        $add(sum, outer),
        $add(diff, inner),
        $sub(diff, inner),
        $sub(sum, outer),
      ])
    };
    let mut cols = pass($rows);
    cols[0] = $add(cols[0], $round);
    pass(cols)
  }};
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[inline]
pub(super) fn add(samples: &mut [u8], stride: usize, block: &[i16; 16]) -> bool {
  // SAFETY: SSE2 is enabled. Each unaligned load reads eight of the sixteen coefficients.
  unsafe {
    let a = _mm_loadu_si128(block.as_ptr().cast());
    let b = _mm_loadu_si128(block.as_ptr().add(8).cast());
    let peak = _mm_max_epi16(
      _mm_max_epi16(a, b),
      _mm_xor_si128(_mm_min_epi16(a, b), _mm_set1_epi16(-1)),
    );
    if _mm_movemask_epi8(_mm_cmpgt_epi16(peak, _mm_set1_epi16(LIMIT))) != 0 {
      return false;
    }
    let mul = |x, k| _mm_mulhi_epi16(x, _mm_set1_epi16(k));
    let split = |x, y| [x, _mm_srli_si128::<8>(x), y, _mm_srli_si128::<8>(y)];
    let transpose = |[a, b, c, d]: [__m128i; 4]| {
      let ab = _mm_unpacklo_epi16(a, b);
      let cd = _mm_unpacklo_epi16(c, d);
      split(_mm_unpacklo_epi32(ab, cd), _mm_unpackhi_epi32(ab, cd))
    };
    let rows = inverse!(
      split(a, b),
      _mm_add_epi16,
      _mm_sub_epi16,
      mul,
      transpose,
      _mm_set1_epi16(4)
    );
    for (row, x) in samples.chunks_mut(stride).zip(rows) {
      let Some(&prediction) = row.first_chunk() else {
        continue;
      };
      let p = _mm_cvtsi32_si128(i32::from_ne_bytes(prediction));
      let sum = _mm_add_epi16(
        _mm_unpacklo_epi8(p, _mm_setzero_si128()),
        _mm_srai_epi16::<3>(x),
      );
      row[..4].copy_from_slice(&_mm_cvtsi128_si32(_mm_packus_epi16(sum, sum)).to_ne_bytes());
    }
    true
  }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline]
pub(super) fn add(samples: &mut [u8], stride: usize, block: &[i16; 16]) -> bool {
  // SAFETY: NEON is enabled and the two loads cover the input array exactly.
  unsafe {
    let a = vld1q_s16(block.as_ptr());
    let b = vld1q_s16(block.as_ptr().add(8));
    if vmaxvq_s16(vmaxq_s16(vmaxq_s16(a, b), vmvnq_s16(vminq_s16(a, b)))) > LIMIT {
      return false;
    }
    let mul = |x, k| vshrn_n_s32::<16>(vmull_n_s16(x, k));
    let transpose = |[a, b, c, d]: [int16x4_t; 4]| {
      let ab = vtrn_s16(a, b);
      let cd = vtrn_s16(c, d);
      let pair = |x, y| vtrn_s32(vreinterpret_s32_s16(x), vreinterpret_s32_s16(y));
      let even = pair(ab.0, cd.0);
      let odd = pair(ab.1, cd.1);
      [even.0, odd.0, even.1, odd.1].map(|x| vreinterpret_s16_s32(x))
    };
    let input = [
      vget_low_s16(a),
      vget_high_s16(a),
      vget_low_s16(b),
      vget_high_s16(b),
    ];
    let rows = inverse!(input, vadd_s16, vsub_s16, mul, transpose, vdup_n_s16(4));
    for (row, x) in samples.chunks_mut(stride).zip(rows) {
      let Some(&prediction) = row.first_chunk() else {
        continue;
      };
      let bytes = u32::from_le_bytes(prediction);
      let p = vget_low_s16(vreinterpretq_s16_u16(vmovl_u8(vcreate_u8(u64::from(
        bytes,
      )))));
      let sum = vadd_s16(p, vshr_n_s16::<3>(x));
      let result = vqmovun_s16(vcombine_s16(sum, sum));
      row[..4].copy_from_slice(&vget_lane_u32::<0>(vreinterpret_u32_u8(result)).to_le_bytes());
    }
    true
  }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
pub(super) fn add(samples: &mut [u8], stride: usize, block: &[i16; 16]) -> bool {
  // SAFETY: The two unaligned loads cover the input array exactly.
  let (a, b) = unsafe {
    (
      v128_load(block.as_ptr().cast()),
      v128_load(block.as_ptr().add(8).cast()),
    )
  };
  let peak = i16x8_max(i16x8_max(a, b), v128_not(i16x8_min(a, b)));
  if v128_any_true(i16x8_gt(peak, i16x8_splat(LIMIT))) {
    return false;
  }
  let mul = |x, k| {
    let high = i32x4_shr(i32x4_extmul_low_i16x8(x, i16x8_splat(k)), 16);
    i16x8_narrow_i32x4(high, high)
  };
  let split = |x, y| {
    [
      x,
      i64x2_shuffle::<1, 1>(x, x),
      y,
      i64x2_shuffle::<1, 1>(y, y),
    ]
  };
  let transpose = |[a, b, c, d]: [v128; 4]| {
    let ab = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(a, b);
    let cd = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(c, d);
    split(
      i32x4_shuffle::<0, 4, 1, 5>(ab, cd),
      i32x4_shuffle::<2, 6, 3, 7>(ab, cd),
    )
  };
  let rows = inverse!(
    split(a, b),
    i16x8_add,
    i16x8_sub,
    mul,
    transpose,
    i16x8_splat(4)
  );
  for (row, x) in samples.chunks_mut(stride).zip(rows) {
    let Some(&prediction) = row.first_chunk() else {
      continue;
    };
    let p = u32x4_splat(u32::from_le_bytes(prediction));
    let sum = i16x8_add(u16x8_extend_low_u8x16(p), i16x8_shr(x, 3));
    row[..4].copy_from_slice(&u32x4_extract_lane::<0>(u8x16_narrow_i16x8(sum, sum)).to_le_bytes());
  }
  true
}

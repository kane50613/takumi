//! Fixed-size VP8 transforms. The interfaces use arrays, including at unaligned addresses.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
use std::arch::aarch64::*;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use std::arch::x86_64::*;

#[cfg(not(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
)))]
use {super::color, std::array};

#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
use std::mem::transmute;

use super::Pixel;

type Rows = [[u8; 16]; 8];

#[cfg(not(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
)))]
#[inline(always)]
pub(super) fn transpose(rows: Rows) -> Rows {
  array::from_fn(|y| array::from_fn(|x| rows[x % 8][x / 8 * 8 + y]))
}

#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
#[inline(always)]
pub(super) fn transpose(rows: Rows) -> Rows {
  #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
  // SAFETY: SSE2 is enabled. Each unpack interleaves two whole vectors.
  let (bytes, pairs, quads, halves) = unsafe {
    (
      |a, b| [_mm_unpacklo_epi8(a, b), _mm_unpackhi_epi8(a, b)],
      |a, b| [_mm_unpacklo_epi16(a, b), _mm_unpackhi_epi16(a, b)],
      |a, b| [_mm_unpacklo_epi32(a, b), _mm_unpackhi_epi32(a, b)],
      |a, b| [_mm_unpacklo_epi64(a, b), _mm_unpackhi_epi64(a, b)],
    )
  };
  #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
  // SAFETY: NEON is enabled. The reinterpretations only change lane widths.
  let (bytes, pairs, quads, halves) = unsafe {
    (
      |a, b| [vzip1q_u8(a, b), vzip2q_u8(a, b)],
      |a, b| {
        let (a, b) = (vreinterpretq_u16_u8(a), vreinterpretq_u16_u8(b));
        [vzip1q_u16(a, b), vzip2q_u16(a, b)].map(|x| vreinterpretq_u8_u16(x))
      },
      |a, b| {
        let (a, b) = (vreinterpretq_u32_u8(a), vreinterpretq_u32_u8(b));
        [vzip1q_u32(a, b), vzip2q_u32(a, b)].map(|x| vreinterpretq_u8_u32(x))
      },
      |a, b| {
        let (a, b) = (vreinterpretq_u64_u8(a), vreinterpretq_u64_u8(b));
        [vzip1q_u64(a, b), vzip2q_u64(a, b)].map(|x| vreinterpretq_u8_u64(x))
      },
    )
  };
  #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
  let (bytes, pairs, quads, halves) = (
    |a, b| {
      [
        i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(a, b),
        i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(a, b),
      ]
    },
    |a, b| {
      [
        i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(a, b),
        i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(a, b),
      ]
    },
    |a, b| {
      [
        i32x4_shuffle::<0, 4, 1, 5>(a, b),
        i32x4_shuffle::<2, 6, 3, 7>(a, b),
      ]
    },
    |a, b| [i64x2_shuffle::<0, 2>(a, b), i64x2_shuffle::<1, 3>(a, b)],
  );
  // SAFETY: Each vector is exactly 16 bytes and all bit patterns are valid.
  let [a, b, c, d, e, f, g, h] = unsafe { transmute::<Rows, [_; 8]>(rows) };
  let [a, b] = bytes(a, b);
  let [c, d] = bytes(c, d);
  let [e, f] = bytes(e, f);
  let [g, h] = bytes(g, h);
  let [a, c] = pairs(a, c);
  let [b, d] = pairs(b, d);
  let [e, g] = pairs(e, g);
  let [f, h] = pairs(f, h);
  let [a, e] = quads(a, e);
  let [b, f] = quads(b, f);
  let [c, g] = quads(c, g);
  let [d, h] = quads(d, h);
  let [a, b] = halves(a, b);
  let [c, d] = halves(c, d);
  let [e, f] = halves(e, f);
  let [g, h] = halves(g, h);
  // SAFETY: The interleaved vectors have the same layout as the input rows.
  unsafe { transmute::<[_; 8], Rows>([a, b, e, f, c, d, g, h]) }
}

/// Whether it added the samples `block` stands for.
#[cfg(not(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
)))]
#[inline]
pub(super) fn add(_: &mut [u8], _: usize, _: &[i16; 16]) -> bool {
  false
}

#[cfg(not(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
)))]
#[inline(always)]
pub(super) fn store(p: &mut [Pixel; 16], l: &[u8; 16], b: &[u8; 16], r: &[u8; 16]) {
  *p = array::from_fn(|i| color(l[i], b[i], r[i]));
}

// Each pass amplifies a coefficient by less than 3.85 plus at most two
// rounding units. Two passes on signed 12-bit inputs fit signed 16-bit lanes.
#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
const LIMIT: i16 = 2047;

#[cfg(any(
  all(target_arch = "x86_64", target_feature = "sse2"),
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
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

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[inline(always)]
pub(super) fn store(p: &mut [Pixel; 16], l: &[u8; 16], b: &[u8; 16], r: &[u8; 16]) {
  // SAFETY: SSE2 is enabled. The input arrays contain 16 bytes each and the output contains 64.
  unsafe {
    let z = _mm_setzero_si128();
    let k = |v: u16| _mm_set1_epi16(v as i16);
    let (l, b, r) = (
      _mm_loadu_si128(l.as_ptr().cast()),
      _mm_loadu_si128(b.as_ptr().cast()),
      _mm_loadu_si128(r.as_ptr().cast()),
    );
    let half = |l, b, r| {
      let l = _mm_mulhi_epu16(l, k(19077));
      let x = _mm_subs_epu16(_mm_add_epi16(l, _mm_mulhi_epu16(r, k(26149))), k(14234));
      let y = _mm_subs_epu16(
        _mm_add_epi16(l, k(8708)),
        _mm_add_epi16(_mm_mulhi_epu16(b, k(6419)), _mm_mulhi_epu16(r, k(13320))),
      );
      let w = _mm_subs_epu16(_mm_add_epi16(l, _mm_mulhi_epu16(b, k(33050))), k(17685));
      (
        _mm_srli_epi16(x, 6),
        _mm_srli_epi16(y, 6),
        _mm_srli_epi16(w, 6),
      )
    };
    let (a0, a1, a2) = half(
      _mm_unpacklo_epi8(z, l),
      _mm_unpacklo_epi8(z, b),
      _mm_unpacklo_epi8(z, r),
    );
    let (b0, b1, b2) = half(
      _mm_unpackhi_epi8(z, l),
      _mm_unpackhi_epi8(z, b),
      _mm_unpackhi_epi8(z, r),
    );
    let (x, y, w, a) = (
      _mm_packus_epi16(a0, b0),
      _mm_packus_epi16(a1, b1),
      _mm_packus_epi16(a2, b2),
      _mm_set1_epi8(-1),
    );
    let (xy, wa, xy2, wa2) = (
      _mm_unpacklo_epi8(x, y),
      _mm_unpacklo_epi8(w, a),
      _mm_unpackhi_epi8(x, y),
      _mm_unpackhi_epi8(w, a),
    );
    let o: *mut __m128i = p.as_mut_ptr().cast();
    _mm_storeu_si128(o, _mm_unpacklo_epi16(xy, wa));
    _mm_storeu_si128(o.add(1), _mm_unpackhi_epi16(xy, wa));
    _mm_storeu_si128(o.add(2), _mm_unpacklo_epi16(xy2, wa2));
    _mm_storeu_si128(o.add(3), _mm_unpackhi_epi16(xy2, wa2));
  }
}

// Expand eight samples at a time. Blue reaches 51,922 before the offset,
// so all three channels use unsigned subtraction with saturation.
#[cfg(any(
  all(target_arch = "aarch64", target_feature = "neon"),
  all(target_arch = "wasm32", target_feature = "simd128")
))]
#[inline(always)]
pub(super) fn store(p: &mut [Pixel; 16], l: &[u8; 16], b: &[u8; 16], r: &[u8; 16]) {
  for i in [0, 8] {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: NEON is enabled. Each half has eight input bytes and eight RGBA pixels.
    let (load, scale, constant, add, sub, pack, write) = unsafe {
      (
        |x: &[u8; 16]| vmovl_u8(vld1_u8(x.as_ptr().add(i))),
        |x, k| {
          vcombine_u16(
            vshrn_n_u32::<8>(vmull_n_u16(vget_low_u16(x), k)),
            vshrn_n_u32::<8>(vmull_high_n_u16(x, k)),
          )
        },
        |k| vdupq_n_u16(k),
        |x, y| vaddq_u16(x, y),
        |x, y| vqsubq_u16(x, y),
        |x| vqshrn_n_u16::<6>(x),
        |x, y, z| {
          vst4_u8(
            p.as_mut_ptr().add(i).cast(),
            uint8x8x4_t(x, y, z, vdup_n_u8(255)),
          )
        },
      )
    };
    #[cfg(target_arch = "wasm32")]
    // SAFETY: simd128 is enabled. The two stores cover exactly eight RGBA pixels.
    let (load, scale, constant, add, sub, pack, write) = unsafe {
      (
        |x: &[u8; 16]| u16x8_extend_low_u8x16(v128_load64_zero(x.as_ptr().add(i).cast())),
        |x, k| {
          let k = u16x8_splat(k);
          u16x8_narrow_i32x4(
            u32x4_shr(u32x4_extmul_low_u16x8(x, k), 8),
            u32x4_shr(u32x4_extmul_high_u16x8(x, k), 8),
          )
        },
        u16x8_splat,
        u16x8_add,
        u16x8_sub_sat,
        |x| u8x16_narrow_i16x8(u16x8_shr(x, 6), i16x8_splat(0)),
        |x, y, z| {
          let rg = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(x, y);
          let ba = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(
            z,
            u8x16_splat(255),
          );
          let out = p.as_mut_ptr().add(i).cast();
          v128_store(out, i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(rg, ba));
          v128_store(
            out.add(1),
            i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(rg, ba),
          );
        },
      )
    };
    let mut write = write;
    let (l, b, r) = (scale(load(l), 19077), load(b), load(r));
    write(
      pack(sub(add(l, scale(r, 26149)), constant(14234))),
      pack(sub(
        add(l, constant(8708)),
        add(scale(b, 6419), scale(r, 13320)),
      )),
      pack(sub(add(l, scale(b, 33050)), constant(17685))),
    );
  }
}

#[cfg(test)]
#[test]
fn columns_match_scalar() {
  let rows: Rows = std::array::from_fn(|i| std::array::from_fn(|j| (i * 16 + j) as u8));
  let expected = std::array::from_fn(|i| std::array::from_fn(|j| rows[j % 8][j / 8 * 8 + i]));
  assert_eq!(transpose(rows), expected);
  assert_eq!(transpose(expected), rows);
}

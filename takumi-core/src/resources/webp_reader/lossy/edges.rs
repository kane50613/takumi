//! Transpose two 8×8 edges side by side. Each half is one chroma plane
//! or eight rows of the same luma plane.

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
use std::arch::aarch64::*;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use std::arch::x86_64::*;

type Rows = [[u8; 16]; 8];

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
  let [a, b, c, d, e, f, g, h] = unsafe { std::mem::transmute::<Rows, [_; 8]>(rows) };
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
  unsafe { std::mem::transmute::<[_; 8], Rows>([a, b, e, f, c, d, g, h]) }
}

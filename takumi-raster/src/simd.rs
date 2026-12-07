//! Per-target SIMD primitives; `scalar` is the reference every backend is tested against.

#[cfg(target_arch = "x86_64")]
use avx2::Avx2;
#[cfg(all(target_arch = "x86_64", not(target_feature = "fma")))]
use fma::Fma;

use std::array::from_fn;

use crate::{fused_mul_add, fused_mul_add_lanes};

/// Sixteen RGBA8 pixels, the run every backend classifies at once.
pub(crate) type PixelRun = [u8; 64];

/// The widest instruction set the running CPU supports.
#[derive(Clone, Copy)]
pub(crate) enum Simd {
  /// The compile-time baseline: NEON, SSE2, wasm simd128, or scalar.
  Baseline,
  #[cfg(target_arch = "x86_64")]
  Avx2(Avx2),
}

impl Simd {
  pub(crate) fn detect() -> Self {
    #[cfg(target_arch = "x86_64")]
    if let Some(avx2) = Avx2::detect() {
      return Self::Avx2(avx2);
    }

    Self::Baseline
  }

  /// Hands `edit` every run of mixed alpha, then the tail shorter than a run.
  pub(crate) fn edit_mixed_alpha_runs(self, pixels: &mut [u8], edit: impl FnMut(&mut [[u8; 4]])) {
    match self {
      Self::Baseline => edit_runs_unless(pixels, edit, baseline::alpha_is_uniform),
      #[cfg(target_arch = "x86_64")]
      Self::Avx2(avx2) => avx2.edit_mixed_alpha_runs(pixels, edit),
    }
  }
}

/// `f * m + a` rounded once, by the instructions a loop of `highp` stages compiles for.
pub(crate) trait FusedMulAdd: Copy {
  fn fused_mul_add(self, f: f32, m: f32, a: f32) -> f32;

  /// [`Self::fused_mul_add`] of each lane.
  #[inline(always)]
  fn fused_mul_add_lanes<const N: usize>(self, f: [f32; N], m: [f32; N], a: [f32; N]) -> [f32; N] {
    from_fn(|lane| self.fused_mul_add(f[lane], m[lane], a[lane]))
  }
}

/// The compile-time baseline's [`fused_mul_add`]: the FMA instruction where the target has one, and
/// its exact emulation elsewhere.
#[derive(Clone, Copy)]
pub(crate) struct Baseline;

impl FusedMulAdd for Baseline {
  #[inline(always)]
  fn fused_mul_add(self, f: f32, m: f32, a: f32) -> f32 {
    fused_mul_add(f, m, a)
  }

  #[inline(always)]
  fn fused_mul_add_lanes<const N: usize>(self, f: [f32; N], m: [f32; N], a: [f32; N]) -> [f32; N] {
    fused_mul_add_lanes(f, m, a)
  }
}

/// A loop of `highp` stages, compiled once for each [`FusedMulAdd`] [`run_highp`] picks, as Skia
/// compiles `SkRasterPipeline_opts.h` once per instruction set. Every function the loop calls with
/// the multiply-add is `#[inline(always)]`, so it compiles with the instructions of the loop.
pub(crate) trait HighpStages {
  type Output;

  fn run<M: FusedMulAdd>(self, mad: M) -> Self::Output;
}

/// Runs `stages` with the FMA instruction where the CPU has one the build does not assume, and with
/// the [`Baseline`] elsewhere.
pub(crate) fn run_highp<S: HighpStages>(stages: S) -> S::Output {
  #[cfg(all(target_arch = "x86_64", not(target_feature = "fma")))]
  if let Some(fma) = Fma::detect() {
    return fma.run(stages);
  }

  stages.run(Baseline)
}

#[inline(always)]
fn edit_runs_unless(
  pixels: &mut [u8],
  mut edit: impl FnMut(&mut [[u8; 4]]),
  skip: impl Fn(&PixelRun) -> bool,
) {
  let (runs, tail) = pixels.as_chunks_mut::<64>();

  for run in runs {
    if skip(run) {
      continue;
    }

    edit(run.as_chunks_mut::<4>().0);
  }

  edit(tail.as_chunks_mut::<4>().0);
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
use neon as baseline;
#[cfg(not(any(
  all(target_arch = "aarch64", target_endian = "little"),
  target_arch = "x86_64",
  all(target_arch = "wasm32", target_feature = "simd128")
)))]
use scalar as baseline;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use simd128 as baseline;
#[cfg(target_arch = "x86_64")]
use sse2 as baseline;

#[allow(
  dead_code,
  reason = "the reference every SIMD backend is tested against"
)]
pub(crate) mod scalar {
  use super::PixelRun;

  /// True when every pixel's alpha is 255, or every pixel's alpha is 0.
  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    let mut all = u32::MAX;
    let mut any = 0u32;

    for pixel in run.as_chunks::<4>().0 {
      let pixel = u32::from_le_bytes(*pixel);
      all &= pixel;
      any |= pixel;
    }

    all >> 24 == 0xFF || any >> 24 == 0
  }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
pub(crate) mod neon {
  use std::arch::aarch64::*;

  use super::PixelRun;

  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: NEON is baseline on aarch64 and the loads stay inside `run`.
    unsafe {
      let p = run.as_ptr();
      let (v0, v1, v2, v3) = (
        vld1q_u8(p),
        vld1q_u8(p.add(16)),
        vld1q_u8(p.add(32)),
        vld1q_u8(p.add(48)),
      );
      let all = vandq_u8(vandq_u8(v0, v1), vandq_u8(v2, v3));
      let any = vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3));
      vminvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(all))) == 0xFF
        || vmaxvq_u32(vshrq_n_u32::<24>(vreinterpretq_u32_u8(any))) == 0
    }
  }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(crate) mod simd128 {
  use std::arch::wasm32::*;

  use super::PixelRun;

  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: the unaligned loads stay inside `run`.
    unsafe {
      let p = run.as_ptr() as *const v128;
      let (v0, v1, v2, v3) = (
        v128_load(p),
        v128_load(p.add(1)),
        v128_load(p.add(2)),
        v128_load(p.add(3)),
      );
      let all = v128_and(v128_and(v0, v1), v128_and(v2, v3));
      let any = v128_or(v128_or(v0, v1), v128_or(v2, v3));
      u32x4_all_true(u32x4_eq(u32x4_shr(all, 24), u32x4_splat(0xFF)))
        || !v128_any_true(u32x4_shr(any, 24))
    }
  }
}

#[cfg(target_arch = "x86_64")]
pub(crate) mod sse2 {
  use std::arch::x86_64::*;

  use super::PixelRun;

  /// Movemask bits of the alpha byte in each of 4 pixels.
  const ALPHA_LANES: i32 = 0x8888;

  #[inline(always)]
  pub(crate) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: SSE2 is baseline on x86_64 and the unaligned loads stay inside `run`.
    unsafe {
      let p = run.as_ptr() as *const __m128i;
      let (v0, v1, v2, v3) = (
        _mm_loadu_si128(p),
        _mm_loadu_si128(p.add(1)),
        _mm_loadu_si128(p.add(2)),
        _mm_loadu_si128(p.add(3)),
      );
      let all = _mm_and_si128(_mm_and_si128(v0, v1), _mm_and_si128(v2, v3));
      let any = _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3));
      let all_opaque = _mm_movemask_epi8(_mm_cmpeq_epi8(all, _mm_set1_epi8(-1))) & ALPHA_LANES;
      let all_clear = _mm_movemask_epi8(_mm_cmpeq_epi8(any, _mm_setzero_si128())) & ALPHA_LANES;
      all_opaque == ALPHA_LANES || all_clear == ALPHA_LANES
    }
  }
}

#[cfg(target_arch = "x86_64")]
pub(crate) mod avx2 {
  use std::arch::{is_x86_feature_detected, x86_64::*};

  use super::{PixelRun, edit_runs_unless};

  /// Movemask bits of the alpha byte in each of 8 pixels.
  const ALPHA_LANES: u32 = 0x8888_8888;

  /// Proof of AVX2 support; only [`Avx2::detect`] constructs it.
  #[derive(Clone, Copy)]
  pub(crate) struct Avx2(());

  impl Avx2 {
    pub(crate) fn detect() -> Option<Self> {
      is_x86_feature_detected!("avx2").then_some(Self(()))
    }

    pub(crate) fn edit_mixed_alpha_runs(self, pixels: &mut [u8], edit: impl FnMut(&mut [[u8; 4]])) {
      // SAFETY: `self` exists only after AVX2 was detected.
      unsafe { edit_mixed_alpha_runs(pixels, edit) }
    }
  }

  #[target_feature(enable = "avx2")]
  fn edit_mixed_alpha_runs(pixels: &mut [u8], edit: impl FnMut(&mut [[u8; 4]])) {
    edit_runs_unless(pixels, edit, |run| alpha_is_uniform(run));
  }

  #[target_feature(enable = "avx2")]
  #[inline]
  pub(super) fn alpha_is_uniform(run: &PixelRun) -> bool {
    // SAFETY: the unaligned loads stay inside `run`.
    unsafe {
      let p = run.as_ptr() as *const __m256i;
      let (v0, v1) = (_mm256_loadu_si256(p), _mm256_loadu_si256(p.add(1)));
      let all = _mm256_and_si256(v0, v1);
      let any = _mm256_or_si256(v0, v1);
      let all_opaque = _mm256_movemask_epi8(_mm256_cmpeq_epi8(all, _mm256_set1_epi8(-1))) as u32;
      let all_clear = _mm256_movemask_epi8(_mm256_cmpeq_epi8(any, _mm256_setzero_si256())) as u32;
      all_opaque & ALPHA_LANES == ALPHA_LANES || all_clear & ALPHA_LANES == ALPHA_LANES
    }
  }
}

#[cfg(all(target_arch = "x86_64", not(target_feature = "fma")))]
pub(crate) mod fma {
  use std::arch::is_x86_feature_detected;

  use super::{FusedMulAdd, HighpStages};

  /// Proof of FMA support; only [`Fma::detect`] constructs it.
  #[derive(Clone, Copy)]
  pub(crate) struct Fma(());

  impl Fma {
    pub(crate) fn detect() -> Option<Self> {
      is_x86_feature_detected!("fma").then_some(Self(()))
    }

    pub(crate) fn run<S: HighpStages>(self, stages: S) -> S::Output {
      // SAFETY: `self` exists only after FMA was detected.
      unsafe { run(self, stages) }
    }

    /// The FMA the tests compare the [`Baseline`](super::Baseline) against, which a CPU without
    /// one skips unless `TAKUMI_REQUIRE_FMA` asks for it.
    #[cfg(test)]
    pub(crate) fn detect_for_tests() -> Option<Self> {
      let fma = Self::detect();

      assert!(
        fma.is_some() || std::env::var_os("TAKUMI_REQUIRE_FMA").is_none(),
        "TAKUMI_REQUIRE_FMA is set on a CPU without FMA"
      );
      fma
    }
  }

  /// `vfmadd`, which `f32::mul_add` compiles to inside a function that enables FMA.
  impl FusedMulAdd for Fma {
    #[inline(always)]
    fn fused_mul_add(self, f: f32, m: f32, a: f32) -> f32 {
      f.mul_add(m, a)
    }
  }

  #[target_feature(enable = "fma")]
  fn run<S: HighpStages>(fma: Fma, stages: S) -> S::Output {
    stages.run(fma)
  }

  #[cfg(test)]
  mod tests {
    use std::{array::from_fn, time::Instant};

    use super::{super::Baseline, *};

    const CHUNK: usize = 1024;

    /// Each `f[i] * m[i] + a[i]`, rounded once by `M`.
    struct MulAdds<'a> {
      f: &'a [f32; CHUNK],
      m: &'a [f32; CHUNK],
      a: &'a [f32; CHUNK],
    }

    impl HighpStages for MulAdds<'_> {
      type Output = [f32; CHUNK];

      #[inline(always)]
      fn run<M: FusedMulAdd>(self, mad: M) -> [f32; CHUNK] {
        from_fn(|i| mad.fused_mul_add(self.f[i], self.m[i], self.a[i]))
      }
    }

    /// The baseline's emulation against the instruction on 64M inputs: products near their
    /// negated addend, where the sum cancels and double rounding bites, and arbitrary bits, which
    /// reach the subnormals, infinities and NaNs.
    #[test]
    fn the_baseline_rounds_as_the_fma_instruction_does() {
      let Some(fma) = Fma::detect_for_tests() else {
        return;
      };
      let mut state = 0x9E37_79B9_7F4A_7C15_u64;
      let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
      };
      let unit = |bits: u64| (bits >> 40) as f32 / (1 << 24) as f32;
      let (mut f, mut m, mut a) = ([0.0; CHUNK], [0.0; CHUNK], [0.0; CHUNK]);
      let mut timings = [0.0; 2];

      for chunk in 0..(1 << 16) {
        for i in 0..CHUNK {
          if chunk % 4 == 3 {
            (f[i], m[i], a[i]) = (
              f32::from_bits(next() as u32),
              f32::from_bits(next() as u32),
              f32::from_bits(next() as u32),
            );
            continue;
          }
          (f[i], m[i]) = (unit(next()) * 2.0 - 1.0, unit(next()) * 4.0);

          let spread = unit(next());

          a[i] = if next() & 1 == 0 {
            spread
          } else {
            -(f[i] * m[i]) * spread.mul_add(1e-6, 1.0)
          };
        }

        let inputs = || MulAdds {
          f: &f,
          m: &m,
          a: &a,
        };
        let start = Instant::now();
        let baseline = inputs().run(Baseline);
        let middle = Instant::now();
        let instruction = fma.run(inputs());

        timings[0] += (middle - start).as_secs_f64();
        timings[1] += middle.elapsed().as_secs_f64();
        for i in 0..CHUNK {
          // Which input's payload a NaN carries differs between the two, and no stored pixel keeps one.
          if baseline[i].is_nan() {
            assert!(instruction[i].is_nan(), "{} * {} + {}", f[i], m[i], a[i]);
            continue;
          }
          assert_eq!(
            baseline[i].to_bits(),
            instruction[i].to_bits(),
            "{} * {} + {}",
            f[i],
            m[i],
            a[i]
          );
        }
      }

      eprintln!(
        "64M multiply-adds: baseline {:.0}ms, FMA {:.0}ms",
        timings[0] * 1e3,
        timings[1] * 1e3
      );
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn runs() -> Vec<PixelRun> {
    let mut runs = vec![[0u8; 64], [0xFF; 64]];

    for (fill, salt) in [(0xFF, 37), (0, 53)] {
      let mut rgb_noise = [fill; 64];

      for (i, byte) in rgb_noise.iter_mut().enumerate() {
        if i % 4 != 3 {
          *byte = (i * salt) as u8;
        }
      }

      runs.push(rgb_noise);
    }

    for pixel in 0..16 {
      for alpha in [0u8, 1, 0x80, 0xFE, 0xFF] {
        for fill in [0xFF, 0] {
          let mut run = [fill; 64];
          run[pixel * 4 + 3] = alpha;
          runs.push(run);
        }
      }
    }

    runs
  }

  fn assert_matches_scalar(name: &str, backend: impl Fn(&PixelRun) -> bool) {
    for run in runs() {
      assert_eq!(
        backend(&run),
        scalar::alpha_is_uniform(&run),
        "{name} disagrees with scalar on {run:?}"
      );
    }
  }

  #[cfg(target_arch = "x86_64")]
  impl Avx2 {
    fn alpha_is_uniform(self, run: &PixelRun) -> bool {
      // SAFETY: `self` exists only after AVX2 was detected.
      unsafe { avx2::alpha_is_uniform(run) }
    }
  }

  #[test]
  fn scalar_reference() {
    assert!(scalar::alpha_is_uniform(&[0xFF; 64]));
    assert!(scalar::alpha_is_uniform(&[0; 64]));
    let mut mixed = [0xFF; 64];
    mixed[3] = 0x80;
    assert!(!scalar::alpha_is_uniform(&mixed));
    let mut one_visible = [0; 64];
    one_visible[63] = 1;
    assert!(!scalar::alpha_is_uniform(&one_visible));
  }

  #[test]
  fn baseline_matches_scalar() {
    assert_matches_scalar("baseline", baseline::alpha_is_uniform);
  }

  #[cfg(target_arch = "x86_64")]
  #[test]
  fn avx2_matches_scalar() {
    if let Some(avx2) = Avx2::detect() {
      assert_matches_scalar("avx2", |run| avx2.alpha_is_uniform(run));
    }
  }

  #[test]
  fn edits_mixed_runs_and_tail() {
    let mut pixels = vec![0xFF; 64 * 3 + 8];
    pixels[64 + 3] = 0x80;
    let mut edited = Vec::new();
    Simd::detect().edit_mixed_alpha_runs(&mut pixels, |run| edited.push(run.len()));
    assert_eq!(edited, [16, 2]);
  }
}

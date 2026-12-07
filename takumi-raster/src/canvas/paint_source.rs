use std::array;

use crate::pixmap::{Pixmap, PixmapRef};

use crate::{
  BackgroundTile, BilinearRows, ColorTile, SampledBitmapView,
  style::{Affine, ImageScalingAlgorithm},
};

#[derive(Clone, Copy)]
pub(crate) enum PaintSource<'a> {
  Pixmap(PixmapRef<'a>),
  BackgroundTile(&'a BackgroundTile),
  ColorTile(&'a ColorTile),
}

impl<'a> PaintSource<'a> {
  pub(crate) fn width(self) -> u32 {
    match self {
      Self::Pixmap(pixmap) => pixmap.width(),
      Self::BackgroundTile(tile) => tile.width(),
      Self::ColorTile(tile) => tile.width(),
    }
  }

  pub(crate) fn height(self) -> u32 {
    match self {
      Self::Pixmap(pixmap) => pixmap.height(),
      Self::BackgroundTile(tile) => tile.height(),
      Self::ColorTile(tile) => tile.height(),
    }
  }

  pub(crate) fn get_pixel(self, x: u32, y: u32) -> [u8; 4] {
    match self {
      Self::Pixmap(pixmap) => {
        let width = pixmap.width();
        let height = pixmap.height();
        if x >= width || y >= height {
          return [0; 4];
        }
        let index = (y * width + x) as usize;
        pixmap.pixels()[index]
      }
      Self::BackgroundTile(tile) => tile.get_pixel(x, y),
      Self::ColorTile(tile) => tile.get_pixel(x, y),
    }
  }

  /// The form pixel loops sample from, resolved once. Loops reading more than one pixel resolve first.
  pub(crate) fn resolve(self) -> ResolvedSource<'a> {
    let Self::BackgroundTile(tile) = self else {
      return ResolvedSource::Direct(self);
    };

    match tile {
      BackgroundTile::Pixmap(source) => {
        ResolvedSource::Direct(Self::Pixmap(source.as_ref().as_ref()))
      }
      _ => match tile.sampled_bitmap_view() {
        Some(view) => match view.identity_source() {
          Some(source) => ResolvedSource::Direct(Self::Pixmap(source)),
          None => ResolvedSource::Bitmap(view),
        },
        None => ResolvedSource::Direct(self),
      },
    }
  }

  /// Rows for destination columns `x_start..x_start + width`, resolved once so
  /// every row fill reads pixels the cheapest way the source allows.
  pub(crate) fn rows(self, x_start: u32, width: u32) -> RowSource<'a> {
    if let Some(color) = self.premultiplied_constant() {
      return RowSource::Constant(color);
    }

    match self.resolve() {
      ResolvedSource::Direct(Self::Pixmap(source)) => RowSource::Copy { source, x_start },
      ResolvedSource::Bitmap(view) => {
        if let Some(rows) = view.bilinear_rows(x_start, width) {
          return RowSource::Bilinear(rows);
        }
        RowSource::Sampled {
          source: ResolvedSource::Bitmap(view),
          x_start,
        }
      }
      source => RowSource::Sampled { source, x_start },
    }
  }

  pub(crate) fn as_pixmap_ref(self) -> Option<PixmapRef<'a>> {
    match self.resolve() {
      ResolvedSource::Direct(Self::Pixmap(source)) => Some(source),
      _ => None,
    }
  }

  pub(crate) fn premultiplied_constant(self) -> Option<[u8; 4]> {
    match self {
      Self::ColorTile(tile) => Some(tile.get_pixel(0, 0)),
      Self::BackgroundTile(BackgroundTile::Color(tile)) => Some(tile.get_pixel(0, 0)),
      _ => None,
    }
  }
}

/// A [`PaintSource`] after [`PaintSource::resolve`].
#[derive(Clone, Copy)]
pub(crate) enum ResolvedSource<'a> {
  Direct(PaintSource<'a>),
  Bitmap(SampledBitmapView<'a>),
}

impl ResolvedSource<'_> {
  pub(crate) fn width(self) -> u32 {
    match self {
      Self::Direct(source) => source.width(),
      Self::Bitmap(view) => view.size().width,
    }
  }

  pub(crate) fn height(self) -> u32 {
    match self {
      Self::Direct(source) => source.height(),
      Self::Bitmap(view) => view.size().height,
    }
  }

  pub(crate) fn get_pixel(self, x: u32, y: u32) -> [u8; 4] {
    match self {
      Self::Direct(source) => source.get_pixel(x, y),
      Self::Bitmap(view) => view.sample(x, y),
    }
  }
}

/// A paint source read one destination row at a time.
pub(crate) enum RowSource<'a> {
  Copy {
    source: PixmapRef<'a>,
    x_start: u32,
  },
  Bilinear(BilinearRows<'a>),
  Constant([u8; 4]),
  Sampled {
    source: ResolvedSource<'a>,
    x_start: u32,
  },
}

impl RowSource<'_> {
  /// Fills `dst` with source row `y` using caller-owned scratch buffers so worker threads can
  /// sample independent bands in parallel without contention.
  pub(crate) fn fill_with_scratch(&self, y: u32, scratch: &mut RowScratch, dst: &mut [[u8; 4]]) {
    match self {
      Self::Copy { source, x_start } => {
        let start = y as usize * source.width() as usize + *x_start as usize;
        dst.copy_from_slice(&source.pixels()[start..start + dst.len()]);
      }
      Self::Bilinear(rows) => rows.fill_with_scratch(y, scratch, dst),
      Self::Constant(color) => dst.fill(*color),
      Self::Sampled { source, x_start } => {
        for (i, pixel) in dst.iter_mut().enumerate() {
          *pixel = source.get_pixel(x_start + i as u32, y);
        }
      }
    }
  }
}

impl<'a> From<PixmapRef<'a>> for ResolvedSource<'a> {
  fn from(value: PixmapRef<'a>) -> Self {
    Self::Direct(PaintSource::Pixmap(value))
  }
}

impl<'a> From<PixmapRef<'a>> for PaintSource<'a> {
  fn from(value: PixmapRef<'a>) -> Self {
    Self::Pixmap(value)
  }
}

impl<'a> From<&'a Pixmap> for PaintSource<'a> {
  fn from(value: &'a Pixmap) -> Self {
    Self::Pixmap(value.as_ref())
  }
}

impl<'a> From<&'a BackgroundTile> for PaintSource<'a> {
  fn from(value: &'a BackgroundTile) -> Self {
    Self::BackgroundTile(value)
  }
}

impl<'a> From<&'a ColorTile> for PaintSource<'a> {
  fn from(value: &'a ColorTile) -> Self {
    Self::ColorTile(value)
  }
}

/// One axis of Skia's lowp `bilerp_clamp_8888`: the two texels around a sample point, clamped to
/// the image, and the point's offset between them in Q15, so every sampler matches byte for byte.
/// Past the 16-bit range lowp quantizes into, it is one axis of the highp `bilerp_clamp_large`.
/// Approximate there: Skia picks highp for a whole draw whose image-space bounds leave that range,
/// where this picks it for each sample point outside it.
/// <https://skia.googlesource.com/skia/+/refs/heads/main/src/opts/SkRasterPipeline_opts.h>
/// <https://skia.googlesource.com/skia/+/refs/heads/main/src/shaders/SkImageShader.cpp>
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct BilinearAxis {
  floor: usize,
  ceil: usize,
  /// The offset from `floor` toward `ceil`, `[0, 1)` mapped onto `[-1, 1)` in Q15.
  offset: i16,
  /// The offset in floats, `fract(coordinate + 0.5)`, which `bilerp_clamp_large` weights by.
  fraction: f32,
  /// Whether the sample point lies within the 16-bit range lowp quantizes into.
  lowp: bool,
}

/// The two source rows a vertical axis reads.
#[derive(Clone, Copy)]
pub(crate) struct BilinearRow<'p> {
  axis: BilinearAxis,
  top: &'p [[u8; 4]],
  bottom: &'p [[u8; 4]],
}

/// Bilinear magnification one row at a time, each source row lerped across once, matching
/// [`BilinearAxis::mix`].
pub(crate) struct BilinearColumns {
  columns: Vec<BilinearAxis>,
  all_lowp: bool,
}

/// Reusable per-thread scratch storage for [`BilinearColumns`] and [`ScaledRows`].
#[derive(Default)]
pub(crate) struct RowScratch {
  lerped: LerpedRows,
}

/// The last two source rows lerped across the columns by [`BilinearAxis::lerp_x`], each by its
/// row index.
#[derive(Default)]
struct LerpedRows([(Option<usize>, Vec<[u16; 4]>); 2]);

impl BilinearColumns {
  pub(crate) fn new(columns: Vec<BilinearAxis>) -> Self {
    let all_lowp = columns.iter().all(|column| column.lowp);
    Self { columns, all_lowp }
  }

  /// [`BilinearAxis::mix`] of each column at source rows `row` into `out`.
  #[cfg(test)]
  pub(crate) fn fill(&self, source: PixmapRef<'_>, row: BilinearAxis, out: &mut [[u8; 4]]) {
    let mut scratch = RowScratch::default();
    self.fill_with_scratch(source, row, &mut scratch, out);
  }

  /// [`BilinearAxis::mix`] of each column at source rows `row` into `out`, reusing `scratch`.
  pub(crate) fn fill_with_scratch(
    &self,
    source: PixmapRef<'_>,
    row: BilinearAxis,
    scratch: &mut RowScratch,
    out: &mut [[u8; 4]],
  ) {
    if !(row.lowp && self.all_lowp) {
      let rows = row.rows(source);

      for (out, column) in out.iter_mut().zip(&self.columns) {
        *out = column.mix(rows);
      }
      return;
    }

    let lerped = &mut scratch.lerped;
    let top = lerped.slot(source, &self.columns, row.floor, row.ceil);
    let bottom = if row.ceil == row.floor {
      top
    } else {
      lerped.slot(source, &self.columns, row.ceil, row.floor)
    };
    let [top, bottom] = [top, bottom].map(|slot| &lerped.0[slot].1);

    bilinear_vertical_lerp_q15(top, bottom, row, out);
  }
}

/// Bit-exact Q15 vertical lerp over horizontally lerped `[u16; 4]` rows, matching
/// [`BilinearAxis::lerp_y`].
fn bilinear_vertical_lerp_q15(
  top: &[[u16; 4]],
  bottom: &[[u16; 4]],
  row: BilinearAxis,
  out: &mut [[u8; 4]],
) {
  let len = out.len().min(top.len()).min(bottom.len());
  #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
  let i = {
    let mut i = 0;
    // SAFETY: NEON is baseline on aarch64. `top` and `bottom` hold `lerp_x` values in `[0, 32640]`,
    // so `bottom - top` lies in `[-32640, 32640]` (never `i16::MIN`) and `vqrdmulhq_s16` matches
    // `scaled_mult(offset, width)` bit-for-bit without saturation.
    unsafe {
      use std::arch::aarch64::{
        vaddq_u16, vcombine_u8, vdupq_n_s16, vld1q_u16, vqrdmulhq_s16, vreinterpretq_s16_u16,
        vreinterpretq_u16_s16, vrshrn_n_u16, vst1_u8, vst1q_u8, vsubq_s16,
      };
      let voffset = vdupq_n_s16(row.offset);
      let top_ptr = top.as_ptr().cast::<u16>();
      let bot_ptr = bottom.as_ptr().cast::<u16>();
      let out_ptr = out.as_mut_ptr().cast::<u8>();

      while i + 4 <= len {
        let t0 = vld1q_u16(top_ptr.add(i * 4));
        let b0 = vld1q_u16(bot_ptr.add(i * 4));
        let w0 = vsubq_s16(vreinterpretq_s16_u16(b0), vreinterpretq_s16_u16(t0));
        let s0 = vqrdmulhq_s16(voffset, w0);
        let r0 = vrshrn_n_u16::<8>(vaddq_u16(vaddq_u16(b0, t0), vreinterpretq_u16_s16(s0)));

        let t1 = vld1q_u16(top_ptr.add((i + 2) * 4));
        let b1 = vld1q_u16(bot_ptr.add((i + 2) * 4));
        let w1 = vsubq_s16(vreinterpretq_s16_u16(b1), vreinterpretq_s16_u16(t1));
        let s1 = vqrdmulhq_s16(voffset, w1);
        let r1 = vrshrn_n_u16::<8>(vaddq_u16(vaddq_u16(b1, t1), vreinterpretq_u16_s16(s1)));

        vst1q_u8(out_ptr.add(i * 4), vcombine_u8(r0, r1));
        i += 4;
      }

      while i + 2 <= len {
        let t0 = vld1q_u16(top_ptr.add(i * 4));
        let b0 = vld1q_u16(bot_ptr.add(i * 4));
        let w0 = vsubq_s16(vreinterpretq_s16_u16(b0), vreinterpretq_s16_u16(t0));
        let s0 = vqrdmulhq_s16(voffset, w0);
        let r0 = vrshrn_n_u16::<8>(vaddq_u16(vaddq_u16(b0, t0), vreinterpretq_u16_s16(s0)));

        vst1_u8(out_ptr.add(i * 4), r0);
        i += 2;
      }
    }
    i
  };
  #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
  let i = 0;

  for ((dst, top), bottom) in out[i..len]
    .iter_mut()
    .zip(&top[i..len])
    .zip(&bottom[i..len])
  {
    *dst = array::from_fn(|channel| row.lerp_y(top[channel], bottom[channel]));
  }
}

/// Bit-exact Q15 vertical lerp over whole-pixel-aligned `[u8; 4]` source rows (`lerp_x` at an
/// exact texel centre equals `u16::from(channel) << 7`).
fn shift_vertical_lerp_q15(
  top: &[[u8; 4]],
  bottom: &[[u8; 4]],
  row: BilinearAxis,
  out: &mut [[u8; 4]],
) {
  let len = out.len().min(top.len()).min(bottom.len());
  #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
  let i = {
    let mut i = 0;
    // SAFETY: NEON is baseline on aarch64. `vshll_n_u8::<7>` maps `[0, 255]` to `[0, 32640]`,
    // matching `lerp_x` on a texel centre, so `vqrdmulhq_s16` matches `scaled_mult` bit-for-bit.
    unsafe {
      use std::arch::aarch64::{
        vaddq_u16, vcombine_u8, vdupq_n_s16, vget_high_u8, vget_low_u8, vld1_u8, vld1q_u8,
        vqrdmulhq_s16, vreinterpretq_s16_u16, vreinterpretq_u16_s16, vrshrn_n_u16, vshll_n_u8,
        vst1_u8, vst1q_u8, vsubq_s16,
      };
      let voffset = vdupq_n_s16(row.offset);
      let top_ptr = top.as_ptr().cast::<u8>();
      let bot_ptr = bottom.as_ptr().cast::<u8>();
      let out_ptr = out.as_mut_ptr().cast::<u8>();

      while i + 4 <= len {
        let tv = vld1q_u8(top_ptr.add(i * 4));
        let bv = vld1q_u8(bot_ptr.add(i * 4));

        let t0 = vshll_n_u8::<7>(vget_low_u8(tv));
        let b0 = vshll_n_u8::<7>(vget_low_u8(bv));
        let w0 = vsubq_s16(vreinterpretq_s16_u16(b0), vreinterpretq_s16_u16(t0));
        let s0 = vqrdmulhq_s16(voffset, w0);
        let r0 = vrshrn_n_u16::<8>(vaddq_u16(vaddq_u16(b0, t0), vreinterpretq_u16_s16(s0)));

        let t1 = vshll_n_u8::<7>(vget_high_u8(tv));
        let b1 = vshll_n_u8::<7>(vget_high_u8(bv));
        let w1 = vsubq_s16(vreinterpretq_s16_u16(b1), vreinterpretq_s16_u16(t1));
        let s1 = vqrdmulhq_s16(voffset, w1);
        let r1 = vrshrn_n_u16::<8>(vaddq_u16(vaddq_u16(b1, t1), vreinterpretq_u16_s16(s1)));

        vst1q_u8(out_ptr.add(i * 4), vcombine_u8(r0, r1));
        i += 4;
      }

      while i + 2 <= len {
        let t0 = vshll_n_u8::<7>(vld1_u8(top_ptr.add(i * 4)));
        let b0 = vshll_n_u8::<7>(vld1_u8(bot_ptr.add(i * 4)));
        let w0 = vsubq_s16(vreinterpretq_s16_u16(b0), vreinterpretq_s16_u16(t0));
        let s0 = vqrdmulhq_s16(voffset, w0);
        let r0 = vrshrn_n_u16::<8>(vaddq_u16(vaddq_u16(b0, t0), vreinterpretq_u16_s16(s0)));

        vst1_u8(out_ptr.add(i * 4), r0);
        i += 2;
      }
    }
    i
  };
  #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
  let i = 0;

  for ((dst, top), bottom) in out[i..len]
    .iter_mut()
    .zip(&top[i..len])
    .zip(&bottom[i..len])
  {
    *dst = array::from_fn(|channel| {
      row.lerp_y(
        u16::from(top[channel]) << 7,
        u16::from(bottom[channel]) << 7,
      )
    });
  }
}

impl LerpedRows {
  /// The slot holding source row `index` lerped across `columns`, lerping it into the slot that
  /// does not hold row `keep` when neither has it.
  fn slot(
    &mut self,
    source: PixmapRef<'_>,
    columns: &[BilinearAxis],
    index: usize,
    keep: usize,
  ) -> usize {
    if let Some(slot) = self.0.iter().position(|(row, _)| *row == Some(index)) {
      return slot;
    }

    let slot = usize::from(self.0[0].0 == Some(keep) && index != keep);
    let stride = source.width() as usize;
    let pixels = &source.pixels()[index * stride..][..stride];
    let (row, lerped) = &mut self.0[slot];

    *row = Some(index);
    lerped.clear();
    lerped.extend(
      columns
        .iter()
        .map(|column| column.lerp_x(pixels[column.floor], pixels[column.ceil])),
    );

    slot
  }
}

impl BilinearAxis {
  /// The axis of the sample point `coordinate` across `extent` texels, quantized to 16.16 fixed
  /// point half a texel back, as `bilerp_clamp_8888_impl` quantizes it.
  pub(crate) fn new(coordinate: f32, extent: u32) -> Self {
    let fraction = coordinate + 0.5 - (coordinate + 0.5).floor();

    if !(f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&coordinate) {
      // `ix_and_ptr` clamps each of the taps half a texel either side into the image.
      let last = extent.saturating_sub(1) as f32;

      return Self {
        floor: (coordinate - 0.5).clamp(0.0, last) as usize,
        ceil: (coordinate + 0.5).clamp(0.0, last) as usize,
        offset: 0,
        fraction,
        lowp: false,
      };
    }

    let quantized = (65536.0 * coordinate + 0.5).floor() as i32 - 32768;
    let start = quantized >> 16;
    let last = extent.saturating_sub(1) as i32;

    Self {
      floor: start.clamp(0, last) as usize,
      ceil: start.saturating_add(1).clamp(0, last) as usize,
      offset: (quantized ^ 0x8000) as i16,
      fraction,
      lowp: true,
    }
  }

  /// The texel at or before the sample point, clamped into the image.
  pub(crate) fn floor(self) -> usize {
    self.floor
  }

  /// The texel after [`Self::floor`], clamped into the image.
  pub(crate) fn ceil(self) -> usize {
    self.ceil
  }

  /// Whether the sample point lands on the `floor` texel, which the lerps then return exactly.
  pub(crate) fn on_texel(self) -> bool {
    self.lowp && self.offset == i16::MIN
  }

  /// `lerpX`: `left` toward `right` by this axis's offset, on `[0, 255 << 7]`.
  #[inline(always)]
  fn lerp_x(self, left: [u8; 4], right: [u8; 4]) -> [u16; 4] {
    array::from_fn(|channel| {
      let width = (i16::from(right[channel]) - i16::from(left[channel])) << 7;
      let middle = (u16::from(right[channel]) + u16::from(left[channel])) << 7;

      middle
        .wrapping_add_signed(scaled_mult(self.offset, width))
        .wrapping_add(1)
        >> 1
    })
  }

  /// `lerpY`: `top` toward `bottom`, each a [`Self::lerp_x`] result, by this axis's offset, back
  /// on `[0, 255]`.
  #[inline(always)]
  fn lerp_y(self, top: u16, bottom: u16) -> u8 {
    let width = bottom as i16 - top as i16;

    ((bottom + top)
      .wrapping_add_signed(scaled_mult(self.offset, width))
      .wrapping_add(0x80)
      >> 8) as u8
  }

  pub(crate) fn rows(self, source: PixmapRef<'_>) -> BilinearRow<'_> {
    let stride = source.width() as usize;
    let pixels = source.pixels();

    BilinearRow {
      axis: self,
      top: &pixels[self.floor * stride..][..stride],
      bottom: &pixels[self.ceil * stride..][..stride],
    }
  }

  /// The four taps around this column and `row`'s axis, lerped across each row and then down.
  #[inline(always)]
  pub(crate) fn mix(self, row: BilinearRow<'_>) -> [u8; 4] {
    self.mix_taps(
      row.axis,
      [
        row.top[self.floor],
        row.top[self.ceil],
        row.bottom[self.floor],
        row.bottom[self.ceil],
      ],
    )
  }

  /// `[top left, top right, bottom left, bottom right]` lerped by this column and `row`.
  #[inline(always)]
  pub(crate) fn mix_taps(
    self,
    row: Self,
    [top_left, top_right, bottom_left, bottom_right]: [[u8; 4]; 4],
  ) -> [u8; 4] {
    if !(self.lowp && row.lowp) {
      return self.mix_taps_highp(row, [top_left, top_right, bottom_left, bottom_right]);
    }

    let top = self.lerp_x(top_left, top_right);
    let bottom = self.lerp_x(bottom_left, bottom_right);

    array::from_fn(|channel| row.lerp_y(top[channel], bottom[channel]))
  }

  /// `bilerp_clamp_large`: each tap weighted by the area it overlaps in floats, stored as
  /// `store_8888`'s `to_unorm` rounds on the SIMD targets Chrome ships, ties to even.
  fn mix_taps_highp(self, row: Self, taps: [[u8; 4]; 4]) -> [u8; 4] {
    let (x, y) = (self.fraction, row.fraction);
    let areas = [(1.0 - x) * (1.0 - y), x * (1.0 - y), (1.0 - x) * y, x * y];

    array::from_fn(|channel| {
      let value: f32 = taps
        .iter()
        .zip(areas)
        .map(|(tap, area)| f32::from(tap[channel]) / 255.0 * area)
        .sum();

      (value * 255.0).round_ties_even() as u8
    })
  }
}

/// `scaled_mult`: `a * b` in Q15, rounded, as `_mm_mulhrs_epi16` gives it.
#[inline(always)]
fn scaled_mult(a: i16, b: i16) -> i16 {
  ((i32::from(a) * i32::from(b) + (1 << 14)) >> 15) as i16
}

/// An axis-aligned scale sampled bilinearly: column taps derived once, row taps once per row.
pub(crate) struct ScaledRows<'a> {
  source: PixmapRef<'a>,
  transform: Affine,
  x_start: f32,
  columns: ScaledColumns,
}

/// What each destination column of a [`ScaledRows`] reads.
enum ScaledColumns {
  /// A whole-pixel shift, whose taps all land on pixel centres: column `i` reads source column
  /// `start + i`.
  Shift {
    start: usize,
  },
  Bilinear(BilinearColumns),
}

impl<'a> ScaledRows<'a> {
  /// `x_start` and the `y` given to `fill` are in the transform's input space.
  pub(crate) fn new(
    source: ResolvedSource<'a>,
    transform: Affine,
    algorithm: ImageScalingAlgorithm,
    x_start: f32,
    width: usize,
  ) -> Option<Self> {
    let ResolvedSource::Direct(PaintSource::Pixmap(source)) = source else {
      return None;
    };

    if transform.b != 0.0
      || transform.c != 0.0
      || matches!(algorithm, ImageScalingAlgorithm::Pixelated)
    {
      return None;
    }

    let (mut sample_x, _) = transform.transform_point(x_start, 0.0);
    let start = sample_x - 0.5;

    if transform.a == 1.0
      && transform.d == 1.0
      && start.fract() == 0.0
      && start >= 0.0
      && start as usize + width <= source.width() as usize
    {
      return Some(Self {
        source,
        transform,
        x_start,
        columns: ScaledColumns::Shift {
          start: start as usize,
        },
      });
    }

    let mut advance = || {
      let x = sample_x;
      sample_x += transform.a;
      x
    };
    let columns = (0..width)
      .map(|_| BilinearAxis::new(advance(), source.width()))
      .collect();

    Some(Self {
      source,
      transform,
      x_start,
      columns: ScaledColumns::Bilinear(BilinearColumns::new(columns)),
    })
  }

  #[cfg(test)]
  pub(crate) fn fill(&self, y: f32, out: &mut [[u8; 4]]) {
    let mut scratch = RowScratch::default();
    self.fill_with_scratch(y, &mut scratch, out);
  }

  pub(crate) fn fill_with_scratch(&self, y: f32, scratch: &mut RowScratch, out: &mut [[u8; 4]]) {
    let (_, sample_y) = self.transform.transform_point(self.x_start, y);

    match &self.columns {
      ScaledColumns::Shift { start } => {
        let row = BilinearAxis::new(sample_y, self.source.height());
        let stride = self.source.width() as usize;
        let source = self.source.pixels();

        if row.on_texel() {
          out.copy_from_slice(&source[row.floor * stride + start..][..out.len()]);
          return;
        }

        if row.lowp && start.saturating_add(out.len()) <= i16::MAX as usize {
          let top = &source[row.floor * stride + start..][..out.len()];
          let bottom = &source[row.ceil * stride + start..][..out.len()];
          shift_vertical_lerp_q15(top, bottom, row, out);
          return;
        }

        let rows = row.rows(self.source);

        for (index, dst) in out.iter_mut().enumerate() {
          *dst = BilinearAxis::new((start + index) as f32 + 0.5, stride as u32).mix(rows);
        }
      }
      ScaledColumns::Bilinear(columns) => {
        columns.fill_with_scratch(
          self.source,
          BilinearAxis::new(sample_y, self.source.height()),
          scratch,
          out,
        );
      }
    }
  }
}

/// `image` at the sample point `(x, y)`, nearest when pixelated and bilinear otherwise.
pub(crate) fn interpolate(
  image: ResolvedSource<'_>,
  algorithm: ImageScalingAlgorithm,
  x: f32,
  y: f32,
) -> Option<[u8; 4]> {
  if matches!(algorithm, ImageScalingAlgorithm::Pixelated) {
    return interpolate_nearest(image, x, y);
  }

  interpolate_bilinear(image, x, y)
}

#[inline(always)]
fn interpolate_nearest(image: ResolvedSource<'_>, x: f32, y: f32) -> Option<[u8; 4]> {
  let w = image.width();
  let h = image.height();
  if w == 0 || h == 0 {
    return None;
  }

  let px = x.floor().max(0.0) as u32;
  let px = px.min(w.saturating_sub(1));
  let py = y.floor().max(0.0) as u32;
  let py = py.min(h.saturating_sub(1));

  Some(image.get_pixel(px, py))
}

#[inline(always)]
fn interpolate_bilinear(image: ResolvedSource<'_>, x: f32, y: f32) -> Option<[u8; 4]> {
  let w = image.width();
  let h = image.height();

  if w == 0 || h == 0 {
    return None;
  }

  let column = BilinearAxis::new(x, w);
  let row = BilinearAxis::new(y, h);
  let tap = |x: usize, y: usize| image.get_pixel(x as u32, y as u32);
  let p00 = tap(column.floor, row.floor);

  if (column.floor == column.ceil && row.floor == row.ceil) || (column.on_texel() && row.on_texel())
  {
    return Some(p00);
  }

  Some(column.mix_taps(
    row,
    [
      p00,
      tap(column.ceil, row.floor),
      tap(column.floor, row.ceil),
      tap(column.ceil, row.ceil),
    ],
  ))
}

#[cfg(test)]
mod tests {
  use crate::pixmap::Pixmap;
  use takumi_core::geometry::Size;

  use super::{
    BilinearAxis, BilinearColumns, ScaledColumns, ScaledRows, bilinear_vertical_lerp_q15,
    interpolate, interpolate_bilinear, shift_vertical_lerp_q15,
  };
  use crate::style::{Affine, ImageScalingAlgorithm};

  #[test]
  fn a_filled_row_mixes_each_column_alone() {
    let pixmap = noisy_pixmap();
    // Rows that repeat, step within one source row, skip rows, go back, and reach the last row,
    // where both taps read the same source row.
    let sample_ys = [
      0.0, 0.2, 0.7, 0.9, 1.6, 5.3, 5.4, 2.1, 30.5, 60.2, 61.0, 60.9, 13.37,
    ];

    for (case, width) in [1, 7, 8, 9, 23, 97].into_iter().enumerate() {
      let step = 97.0 / width as f32 * 0.83;
      let columns: Vec<BilinearAxis> = (0..width)
        .map(|index| BilinearAxis::new(index as f32 * step + 0.1 * case as f32, 97))
        .collect();
      let filler = BilinearColumns::new(columns.clone());

      for sample_y in sample_ys {
        let row = BilinearAxis::new(sample_y + case as f32 * 0.3, 61);
        let mut filled = vec![[0; 4]; width];

        filler.fill(pixmap.as_ref(), row, &mut filled);
        for (column, filled) in columns.iter().zip(&filled) {
          assert_eq!(
            *filled,
            column.mix(row.rows(pixmap.as_ref())),
            "width {width} at y {sample_y}"
          );
        }
      }
    }
  }

  /// A 97x61 pixmap of legal premultiplied noise.
  fn noisy_pixmap() -> Pixmap {
    let mut pixmap = Pixmap::new(Size::new(97, 61)).unwrap();

    for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
      let byte = |shift: u32| ((index as u32).wrapping_mul(2_654_435_761) >> shift) as u8;
      let alpha = byte(24);

      *pixel = [
        byte(3) % (alpha.saturating_add(1)),
        byte(9) % (alpha.saturating_add(1)),
        byte(15) % (alpha.saturating_add(1)),
        alpha,
      ];
    }
    pixmap
  }

  #[test]
  fn shifted_rows_match_the_per_pixel_sampler() {
    let pixmap = noisy_pixmap();
    let source = pixmap.as_ref().into();
    let width = 25;

    // Row offsets off the pixel centre and rows past either edge still read through bilinear taps.
    for (shift_x, shift_y, row_offset) in [
      (7.0, 3.0, 0.5),
      (7.0, 3.0, 0.75),
      (0.0, -2.0, 0.5),
      (72.0, 50.0, 0.5),
    ] {
      let transform = Affine::translation(shift_x, shift_y);
      let rows =
        ScaledRows::new(source, transform, ImageScalingAlgorithm::Auto, 0.5, width).unwrap();
      let mut row = vec![[0; 4]; width];

      assert!(matches!(rows.columns, ScaledColumns::Shift { .. }));
      for y in 0..20 {
        let y = y as f32 + row_offset;
        let (mut sample_x, sample_y) = transform.transform_point(0.5, y);

        rows.fill(y, &mut row);
        for &pixel in &row {
          let expected =
            interpolate(source, ImageScalingAlgorithm::Auto, sample_x, sample_y).unwrap_or([0; 4]);

          assert_eq!(pixel, expected, "shift {shift_x},{shift_y} at row {y}");
          sample_x += 1.0;
        }
      }
    }
  }

  #[test]
  fn scaled_rows_match_the_per_pixel_sampler() {
    let pixmap = noisy_pixmap();

    for (scale_x, scale_y) in [(3.1, 2.4), (2.7, 0.6), (0.8, 1.9)] {
      let transform = Affine::translation(1.25, -0.5) * Affine::scale(scale_x, scale_y);
      let width = 25;
      let source = pixmap.as_ref().into();
      let rows =
        ScaledRows::new(source, transform, ImageScalingAlgorithm::Auto, 0.5, width).unwrap();
      let mut row = vec![[0; 4]; width];

      for y in 0..20 {
        let (mut sample_x, sample_y) = transform.transform_point(0.5, y as f32 + 0.5);

        rows.fill(y as f32 + 0.5, &mut row);
        for &pixel in &row {
          let expected =
            interpolate(source, ImageScalingAlgorithm::Auto, sample_x, sample_y).unwrap_or([0; 4]);

          assert_eq!(pixel, expected, "scale {scale_x}x{scale_y} row {y}");
          sample_x += transform.a;
        }
      }
    }
  }

  /// Sampling takes pixel-centre coordinates: a draw that lands whole-pixel
  /// must read a texel exactly, not blend two of them.
  #[test]
  fn sampling_a_pixel_centre_reads_that_pixel() -> Result<(), &'static str> {
    let mut pixmap = Pixmap::new(Size::new(2, 1)).ok_or("failed to create pixmap")?;
    let pixels = pixmap.pixels_mut();
    pixels[0] = [0, 0, 0, 255];
    pixels[1] = [255, 255, 255, 255];

    let centre = interpolate_bilinear(pixmap.as_ref().into(), 0.5, 0.5).ok_or("sampled")?;
    assert_eq!(centre[0], 0, "a pixel centre reads the pixel itself");

    let corner = interpolate_bilinear(pixmap.as_ref().into(), 0.0, 0.5).ok_or("sampled")?;
    assert_eq!(corner[0], 0, "clamped at the left edge");

    let between = interpolate_bilinear(pixmap.as_ref().into(), 1.0, 0.5).ok_or("sampled")?;
    assert_eq!(
      between,
      [128, 128, 128, 255],
      "halfway between two pixels rounds as Skia's lowp lerps do"
    );

    Ok(())
  }

  /// Past the 16-bit range lowp quantizes into, a sample point reads the texels around it through
  /// highp, where 16.16 fixed point would overflow.
  #[test]
  fn a_sample_past_the_lowp_range_reads_its_own_texels() -> Result<(), &'static str> {
    let width = 40_001;
    let mut pixmap = Pixmap::new(Size::new(width, 1)).ok_or("failed to create pixmap")?;

    pixmap.pixels_mut()[width as usize - 1] = [255; 4];
    pixmap.pixels_mut()[0] = [0, 0, 255, 255];

    let last = interpolate_bilinear(pixmap.as_ref().into(), 40_000.5, 0.5).ok_or("sampled")?;
    let first = interpolate_bilinear(pixmap.as_ref().into(), -40_000.0, 0.5).ok_or("sampled")?;

    assert_eq!(last, [255; 4]);
    assert_eq!(first, [0, 0, 255, 255]);
    Ok(())
  }

  /// A sample point on a texel centre reads that texel exactly, on every channel value.
  #[test]
  fn a_sample_on_a_texel_centre_reads_the_texel() {
    let column = BilinearAxis::new(3.5, 8);
    let row = BilinearAxis::new(0.5, 1);

    assert!(column.on_texel());
    for value in 0..=u8::MAX {
      let texel = [value, value / 2, value / 3, value];

      assert_eq!(
        column.mix_taps(row, [texel, [255; 4], texel, [255; 4]]),
        texel
      );
    }
  }

  #[test]
  fn q15_vertical_lerp_matches_scalar_exhaustively() {
    let edge_vals: [u16; 9] = [0, 1, 127, 128, 129, 16320, 32512, 32639, 32640];
    let mut top_edges = Vec::new();
    let mut bot_edges = Vec::new();
    for &t in &edge_vals {
      for &b in &edge_vals {
        top_edges.push([t, b, t / 2, 32640 - b]);
        bot_edges.push([b, t, 32640 - t, b / 2]);
      }
    }
    let mut out = vec![[0u8; 4]; top_edges.len()];

    for offset in i16::MIN..=i16::MAX {
      let row = BilinearAxis {
        floor: 0,
        ceil: 1,
        offset,
        fraction: 0.0,
        lowp: true,
      };
      bilinear_vertical_lerp_q15(&top_edges, &bot_edges, row, &mut out);
      for ((&got, &t), &b) in out.iter().zip(&top_edges).zip(&bot_edges) {
        let expected = std::array::from_fn(|c| row.lerp_y(t[c], b[c]));
        assert_eq!(
          got, expected,
          "bilinear_vertical_lerp_q15 mismatch at offset={offset} top={t:?} bot={b:?}"
        );
      }
    }

    let boundary_offsets = [
      i16::MIN,
      i16::MIN + 1,
      -16384,
      -1,
      0,
      1,
      16384,
      i16::MAX - 1,
      i16::MAX,
    ];
    for len in 0..=19 {
      let top_u16: Vec<[u16; 4]> = (0..len)
        .map(|i| {
          let a = ((i * 53 + 7) & 0xff) as u8;
          let b = ((i * 97 + 19) & 0xff) as u8;
          let col = BilinearAxis {
            floor: 0,
            ceil: 1,
            offset: boundary_offsets[i % boundary_offsets.len()],
            fraction: 0.0,
            lowp: true,
          };
          col.lerp_x([a, 255 - a, a / 2, 255], [b, 255 - b, b / 2, a])
        })
        .collect();
      let bot_u16: Vec<[u16; 4]> = (0..len)
        .map(|i| {
          let a = ((i * 71 + 31) & 0xff) as u8;
          let b = ((i * 13 + 211) & 0xff) as u8;
          let col = BilinearAxis {
            floor: 0,
            ceil: 1,
            offset: boundary_offsets[(i + 3) % boundary_offsets.len()],
            fraction: 0.0,
            lowp: true,
          };
          col.lerp_x([a, b, 255 - a, b], [255 - b, a, b, 255 - a])
        })
        .collect();
      let top_u8: Vec<[u8; 4]> = (0..len)
        .map(|i| {
          [
            ((i * 37) & 0xff) as u8,
            ((i * 83 + 11) & 0xff) as u8,
            ((i * 193 + 5) & 0xff) as u8,
            255u8.wrapping_sub((i * 17) as u8),
          ]
        })
        .collect();
      let bot_u8: Vec<[u8; 4]> = (0..len)
        .map(|i| {
          [
            255u8.wrapping_sub((i * 41) as u8),
            ((i * 29 + 127) & 0xff) as u8,
            ((i * 67 + 200) & 0xff) as u8,
            ((i * 131 + 3) & 0xff) as u8,
          ]
        })
        .collect();

      let mut got_bilin = vec![[0u8; 4]; len];
      let mut got_shift = vec![[0u8; 4]; len];
      for &offset in &boundary_offsets {
        let row = BilinearAxis {
          floor: 0,
          ceil: 1,
          offset,
          fraction: 0.0,
          lowp: true,
        };
        bilinear_vertical_lerp_q15(&top_u16, &bot_u16, row, &mut got_bilin);
        for ((&got, &t), &b) in got_bilin.iter().zip(&top_u16).zip(&bot_u16) {
          let expected = std::array::from_fn(|c| row.lerp_y(t[c], b[c]));
          assert_eq!(got, expected, "len={len} offset={offset}");
        }

        shift_vertical_lerp_q15(&top_u8, &bot_u8, row, &mut got_shift);
        for (idx, ((&got, &t), &b)) in got_shift.iter().zip(&top_u8).zip(&bot_u8).enumerate() {
          let col = BilinearAxis::new(idx as f32 + 0.5, (len.max(1) + 1) as u32);
          let expected = col.mix_taps(row, [t, [0; 4], b, [0; 4]]);
          assert_eq!(got, expected, "shift len={len} idx={idx} offset={offset}");
        }
      }
    }
  }
}

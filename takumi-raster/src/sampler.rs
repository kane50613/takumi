//! Reading an image at sample points, as Skia's `SkImageShader` does: the bilinear and nearest
//! samplers the canvas and the shaders share.

use std::array;

use takumi_core::{
  cpu::dispatch,
  geometry::{Point, Rect},
  paint::SpreadMethod,
};

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::{
  blend::{clamp_01, unit_pixel, unorm_to_byte},
  canvas::PaintSource,
  pipeline::map_point,
  pixmap::PixmapRef,
  source_over::scale_premultiplied_pixel,
  style::{Affine, ImageScalingAlgorithm},
};

/// Which of Skia's stages a draw samples a clamped image bilinearly with, picked once per draw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bilerp {
  /// `bilerp_clamp_8888`, in 16.16 fixed point on the 8-bit pipeline.
  Lowp,
  /// `bilerp_clamp_8888_force_highp`, which weighs the taps in floats as `bilerp_clamp_large`.
  Highp,
}

impl Bilerp {
  /// `SkImageShader::appendStages`' pick: highp when the draw's device `bounds`, mapped into the
  /// image by `device_to_image`, leave the 16-bit range lowp quantizes into. Empty bounds skip
  /// the check, as Skia's do.
  /// <https://skia.googlesource.com/skia/+/refs/heads/main/src/shaders/SkImageShader.cpp>
  pub(crate) fn for_draw(bounds: Option<Rect<f32>>, device_to_image: Affine) -> Self {
    let Some(bounds) = bounds else {
      return Self::Lowp;
    };
    let in_range = |value: f32| (f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&value);

    match bounds.transformed(device_to_image) {
      Some(image)
        if [image.left, image.top, image.right, image.bottom]
          .into_iter()
          .all(in_range) =>
      {
        Self::Lowp
      }
      _ => Self::Highp,
    }
  }
}

/// One axis of Skia's lowp `bilerp_clamp_8888`, or of the highp `bilerp_clamp_large` under
/// [`Bilerp::Highp`]: the two texels around a sample point, clamped to the image, and the point's
/// offset between them as a 16-bit fraction.
/// <https://skia.googlesource.com/skia/+/refs/heads/main/src/opts/SkRasterPipeline_opts.h>
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct BilinearAxis {
  floor: usize,
  ceil: usize,
  /// The low 16 bits of the quantized coordinate.
  offset: u16,
  /// The offset in floats, `fract(coordinate + 0.5)`, which `bilerp_clamp_large` weights by.
  fraction: f32,
  /// Whether the draw samples on the lowp pipeline.
  lowp: bool,
}

/// The two source rows a vertical axis reads.
#[derive(Clone, Copy)]
struct BilinearRow<'p> {
  axis: BilinearAxis,
  top: &'p [[u8; 4]],
  bottom: &'p [[u8; 4]],
}

/// Bilinear magnification one row at a time, each source row lerped across once, matching
/// [`BilinearAxis::mix`].
pub(crate) struct BilinearColumns<'a> {
  source: PixmapRef<'a>,
  columns: Vec<BilinearAxis>,
  lerped: LerpedRows,
}

/// The last two source rows lerped across the columns by [`BilinearAxis::lerp_x`], each by its
/// row index.
#[derive(Default)]
struct LerpedRows([(Option<usize>, Vec<[u16; 4]>); 2]);

impl<'a> BilinearColumns<'a> {
  /// `columns` of `source`, each built under the same [`Bilerp`] as the rows `fill` takes.
  pub(crate) fn new(source: PixmapRef<'a>, columns: Vec<BilinearAxis>) -> Self {
    Self {
      source,
      columns,
      lerped: LerpedRows::default(),
    }
  }

  /// [`BilinearAxis::mix`] of each column at source rows `row` into `out`.
  #[optimize(speed)]
  pub(crate) fn fill(&mut self, row: BilinearAxis, out: &mut [[u8; 4]]) {
    if !row.lowp {
      let rows = row.rows(self.source);

      for (out, column) in out.iter_mut().zip(&self.columns) {
        *out = column.mix(rows);
      }
      return;
    }

    let lerped = &mut self.lerped;
    let top = lerped.slot(self.source, &self.columns, row.floor, row.ceil);
    let bottom = lerped.slot(self.source, &self.columns, row.ceil, row.floor);
    let [top, bottom] = [top, bottom].map(|slot| &lerped.0[slot].1);

    dispatch(
      #[inline(always)]
      || {
        let out = out.as_flattened_mut().iter_mut();

        for ((out, &top), &bottom) in out.zip(top.as_flattened()).zip(bottom.as_flattened()) {
          *out = row.lerp_y(top, bottom);
        }
      },
    );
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
    lerped.resize(columns.len(), [0; 4]);
    dispatch(
      #[inline(always)]
      || {
        let (chunks, rest) = lerped.as_chunks_mut::<16>();
        let (column_chunks, column_rest) = columns.as_chunks::<16>();

        // Reading the taps apart from the arithmetic lets the arithmetic run on whole vectors.
        for (lerped, columns) in chunks.iter_mut().zip(column_chunks) {
          let left = columns.map(|column| pixels[column.floor]);
          let right = columns.map(|column| pixels[column.ceil]);

          for (((lerped, left), right), column) in
            lerped.iter_mut().zip(left).zip(right).zip(columns)
          {
            *lerped = column.lerp_x(left, right);
          }
        }
        for (lerped, column) in rest.iter_mut().zip(column_rest) {
          *lerped = column.lerp_x(pixels[column.floor], pixels[column.ceil]);
        }
      },
    );

    slot
  }
}

impl BilinearAxis {
  /// The axis of the sample point `coordinate` across `extent` texels, quantized to 16.16 fixed
  /// point half a texel back as `bilerp_clamp_8888_impl` quantizes it, or in floats under
  /// [`Bilerp::Highp`].
  pub(crate) fn new(coordinate: f32, extent: u32, bilerp: Bilerp) -> Self {
    if bilerp == Bilerp::Highp {
      // `ix_and_ptr` clamps each of the taps half a texel either side into the image.
      let last = extent.saturating_sub(1) as f32;

      return Self {
        floor: (coordinate - 0.5).clamp(0.0, last) as usize,
        ceil: (coordinate + 0.5).clamp(0.0, last) as usize,
        offset: 0,
        fraction: coordinate + 0.5 - (coordinate + 0.5).floor(),
        lowp: false,
      };
    }

    // Skia's vector subtraction wraps, which sends `-32768.0` to the last texel.
    let quantized = ((65536.0 * coordinate + 0.5).floor() as i32).wrapping_sub(32768);
    let start = quantized >> 16;
    let last = extent.saturating_sub(1) as i32;

    Self {
      floor: start.clamp(0, last) as usize,
      ceil: start.saturating_add(1).clamp(0, last) as usize,
      offset: quantized as u16,
      fraction: 0.0,
      lowp: true,
    }
  }

  /// Whether the sample point lands on the `floor` texel, which the lerps then return exactly.
  fn on_texel(self) -> bool {
    self.lowp && self.offset == 0
  }

  /// `lerpX`: `left` toward `right` by this axis's offset, on `[0, 255 << 7]`.
  #[inline(always)]
  fn lerp_x(self, left: [u8; 4], right: [u8; 4]) -> [u16; 4] {
    array::from_fn(|channel| {
      let left = i32::from(left[channel]);
      let right = i32::from(right[channel]);

      // Skia's Q15 multiply rounds before the halving add rounds. Both biases survive the shift.
      (((left << 16) + i32::from(self.offset) * (right - left) + (1 << 7) + (1 << 8)) >> 9) as u16
    })
  }

  /// `lerpY`: `top` toward `bottom`, each a [`Self::lerp_x`] result, by this axis's offset, back
  /// on `[0, 255]`.
  #[inline(always)]
  fn lerp_y(self, top: u16, bottom: u16) -> u8 {
    let top = i32::from(top);
    let bottom = i32::from(bottom);

    // lerp_x tops out at 255 << 7, so the weighted sum and both rounding biases fit in i32.
    (((top << 16) + i32::from(self.offset) * (bottom - top) + (1 << 14) + (1 << 22)) >> 23) as u8
  }

  fn rows(self, source: PixmapRef<'_>) -> BilinearRow<'_> {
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
  fn mix(self, row: BilinearRow<'_>) -> [u8; 4] {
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
  fn mix_taps(
    self,
    row: Self,
    [top_left, top_right, bottom_left, bottom_right]: [[u8; 4]; 4],
  ) -> [u8; 4] {
    if !(self.lowp && row.lowp) {
      return self.mix_taps_highp(row, [top_left, top_right, bottom_left, bottom_right]);
    }

    if (top_left == top_right) & (top_left == bottom_left) & (top_left == bottom_right) {
      return top_left;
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

/// An axis-aligned scale sampled bilinearly: column taps derived once, row taps once per row.
pub(crate) struct ScaledRows<'a> {
  source: PixmapRef<'a>,
  transform: Affine,
  x_start: f32,
  bilerp: Bilerp,
  columns: ScaledColumns<'a>,
}

/// What each destination column of a [`ScaledRows`] reads.
enum ScaledColumns<'a> {
  /// A whole-pixel shift, whose taps all land on pixel centres: column `i` reads source column
  /// `start + i`.
  Shift {
    start: usize,
  },
  Bilinear(BilinearColumns<'a>),
}

impl<'a> ScaledRows<'a> {
  /// `x_start` and the `y` given to `fill` are in the transform's input space.
  pub(crate) fn new(
    source: PaintSource<'a>,
    transform: Affine,
    algorithm: ImageScalingAlgorithm,
    bilerp: Bilerp,
    x_start: f32,
    width: usize,
  ) -> Option<Self> {
    let PaintSource::Pixmap(source) = source else {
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
        bilerp,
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
      .map(|_| BilinearAxis::new(advance(), source.width(), bilerp))
      .collect();

    Some(Self {
      source,
      transform,
      x_start,
      bilerp,
      columns: ScaledColumns::Bilinear(BilinearColumns::new(source, columns)),
    })
  }

  #[optimize(speed)]
  pub(crate) fn fill(&mut self, y: f32, out: &mut [[u8; 4]]) {
    let (_, sample_y) = self.transform.transform_point(self.x_start, y);

    match &mut self.columns {
      ScaledColumns::Shift { start } => {
        let row = BilinearAxis::new(sample_y, self.source.height(), self.bilerp);
        let stride = self.source.width() as usize;
        let source = self.source.pixels();

        if row.on_texel() {
          out.copy_from_slice(&source[row.floor * stride + *start..][..out.len()]);
          return;
        }

        let rows = row.rows(self.source);

        for (index, dst) in out.iter_mut().enumerate() {
          *dst =
            BilinearAxis::new((*start + index) as f32 + 0.5, stride as u32, self.bilerp).mix(rows);
        }
      }
      ScaledColumns::Bilinear(columns) => {
        columns.fill(
          BilinearAxis::new(sample_y, self.source.height(), self.bilerp),
          out,
        );
      }
    }
  }
}

/// `image` at the sample point `(x, y)`, nearest when pixelated and bilinear otherwise.
#[inline(always)]
pub(crate) fn interpolate(
  image: PaintSource<'_>,
  algorithm: ImageScalingAlgorithm,
  bilerp: Bilerp,
  x: f32,
  y: f32,
) -> Option<[u8; 4]> {
  if matches!(algorithm, ImageScalingAlgorithm::Pixelated) {
    return interpolate_nearest(image, x, y);
  }

  interpolate_bilinear(image, bilerp, x, y)
}

#[inline(always)]
fn interpolate_nearest(image: PaintSource<'_>, x: f32, y: f32) -> Option<[u8; 4]> {
  let w = image.size().width;
  let h = image.size().height;
  if w == 0 || h == 0 {
    return None;
  }

  Some(image.get_pixel(nearest_texel(x, w) as u32, nearest_texel(y, h) as u32))
}

/// `gather_8888` under `roundDownAtInteger`, which `SkImageShader` sets for nearest sampling:
/// `ix_and_ptr` clamps `coordinate` into `(0, size)` and steps one ulp down, so an integer picks
/// the texel before it.
fn nearest_texel(coordinate: f32, size: u32) -> usize {
  let limit = f32::from_bits((size as f32).to_bits() - 1);

  f32::from_bits(coordinate.max(f32::MIN_POSITIVE).min(limit).to_bits() - 1) as usize
}

#[inline]
#[optimize(speed)]
fn interpolate_bilinear(image: PaintSource<'_>, bilerp: Bilerp, x: f32, y: f32) -> Option<[u8; 4]> {
  let w = image.size().width;
  let h = image.size().height;

  if w == 0 || h == 0 {
    return None;
  }

  if let PaintSource::Pixmap(pixmap) = image {
    return Some(bilerp.sample(pixmap.pixels(), w, h, x, y));
  }

  Some(bilerp_clamp(x, y, w, h, bilerp, |x, y| {
    image.get_pixel(x as u32, y as u32)
  }))
}

impl Bilerp {
  /// [`bilerp_clamp`] over `pixels`, compiled once per pipeline so the texel reads inline.
  #[optimize(speed)]
  pub(crate) fn sample(
    self,
    pixels: &[[u8; 4]],
    width: u32,
    height: u32,
    x: f32,
    y: f32,
  ) -> [u8; 4] {
    let tap = |x: usize, y: usize| pixels[y * width as usize + x];

    match self {
      Self::Lowp => bilerp_clamp(x, y, width, height, Self::Lowp, tap),
      Self::Highp => bilerp_clamp(x, y, width, height, Self::Highp, tap),
    }
  }
}

/// `bilerp_clamp_8888` at `(x, y)` in a `width` by `height` image whose texels `tap` reads.
#[inline(always)]
fn bilerp_clamp(
  x: f32,
  y: f32,
  width: u32,
  height: u32,
  bilerp: Bilerp,
  tap: impl Fn(usize, usize) -> [u8; 4],
) -> [u8; 4] {
  let column = BilinearAxis::new(x, width, bilerp);
  let row = BilinearAxis::new(y, height, bilerp);
  let top_left = tap(column.floor, row.floor);

  if (column.floor == column.ceil && row.floor == row.ceil) || (column.on_texel() && row.on_texel())
  {
    return top_left;
  }

  column.mix_taps(
    row,
    [
      top_left,
      tap(column.ceil, row.floor),
      tap(column.floor, row.ceil),
      tap(column.ceil, row.ceil),
    ],
  )
}

/// Bilinear sampling of a scaled tile one destination row at a time.
pub(crate) struct BilinearRows<'a> {
  logical_height: u32,
  bilerp: Bilerp,
  columns: BilinearColumns<'a>,
}

impl<'a> BilinearRows<'a> {
  /// `columns` of a source drawn `logical_height` tall.
  pub(crate) fn new(logical_height: u32, bilerp: Bilerp, columns: BilinearColumns<'a>) -> Self {
    Self {
      logical_height,
      bilerp,
      columns,
    }
  }

  #[optimize(speed)]
  pub(crate) fn fill(&mut self, y: u32, dst: &mut [[u8; 4]]) {
    let source_height = self.columns.source.height();

    self.columns.fill(
      BilinearAxis::new(
        (y as f32 + 0.5) * source_height as f32 / self.logical_height.max(1) as f32,
        source_height,
        self.bilerp,
      ),
      dst,
    );
  }
}

/// How an image is sampled between its pixels, Skia's `SkFilterMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ImageFilter {
  #[cfg(feature = "svg")]
  Nearest,
  Linear,
}

/// An image shader, `SkImageShader` under a `Pad` (clamp), `Repeat`, or `Reflect` (mirror) tile
/// mode.
pub(crate) struct ImageShader<'a> {
  pixels: &'a [[u8; 4]],
  width: u32,
  height: u32,
  /// Maps a device pixel center onto the image's pixel grid.
  device_to_image: Affine,
  spread: SpreadMethod,
  filter: ImageFilter,
  bilerp: Bilerp,
  /// The paint alpha the samples scale by, `scale_1_float`.
  opacity: f32,
}

impl<'a> ImageShader<'a> {
  /// `image` drawn under `transform` from image pixels to device pixels at `opacity`, by a draw
  /// whose device bounds are `bounds`. `None` for a transform that does not invert.
  pub(crate) fn new(
    image: PixmapRef<'a>,
    transform: Affine,
    bounds: Option<Rect<f32>>,
    spread: SpreadMethod,
    filter: ImageFilter,
    opacity: f32,
  ) -> Option<Self> {
    let device_to_image = transform.skia_invert()?;

    Some(Self {
      pixels: image.pixels(),
      width: image.width(),
      height: image.height(),
      device_to_image,
      spread,
      filter,
      bilerp: Bilerp::for_draw(bounds, device_to_image),
      opacity,
    })
  }

  /// Whether the draw takes `bilerp_clamp_8888_force_highp`, which has no lowp form.
  pub(crate) fn needs_highp(&self) -> bool {
    self.filter == ImageFilter::Linear
      && self.spread == SpreadMethod::Pad
      && self.bilerp == Bilerp::Highp
  }

  #[cfg_attr(target_arch = "wasm32", inline(never))]
  #[optimize(speed)]
  pub(crate) fn shade_row(&self, x: i32, y: i32, out: &mut [[u8; 4]]) {
    let alpha = unorm_to_byte(self.opacity);
    let scaled = |pixel| scale_premultiplied_pixel(pixel, alpha);

    match self.filter {
      #[cfg(feature = "svg")]
      ImageFilter::Nearest => self.sample_row(x, y, out, |u, v| scaled(self.nearest(u, v))),
      ImageFilter::Linear => match self.spread {
        SpreadMethod::Repeat | SpreadMethod::Reflect => match self.whole_offset() {
          Some(offset) => {
            self.copy_row(i64::from(x) + offset.x, i64::from(y) + offset.y, out);

            if alpha != u8::MAX {
              out.iter_mut().for_each(|pixel| *pixel = scaled(*pixel));
            }
          }
          None => self.sample_row(x, y, out, |u, v| scaled(self.bilinear(u - 0.5, v - 0.5))),
        },
        SpreadMethod::Pad => self.sample_row(x, y, out, |u, v| scaled(self.bilinear_clamped(u, v))),
      },
    }
  }

  /// [`Self::shade_row`] as the `highp` stages carry the samples to the blend, unrounded and
  /// clamped by `clamp_01`.
  pub(crate) fn shade_row_highp(&self, x: i32, y: i32, out: &mut [[f32; 4]]) {
    let scaled = |pixel: [f32; 4]| clamp_01(pixel.map(|channel| channel * self.opacity));

    match self.filter {
      #[cfg(feature = "svg")]
      ImageFilter::Nearest => {
        self.sample_row(x, y, out, |u, v| scaled(unit_pixel(self.nearest(u, v))))
      }
      ImageFilter::Linear => self.sample_row(x, y, out, |u, v| {
        scaled(self.bilinear_highp(u - 0.5, v - 0.5))
      }),
    }
  }

  /// The offset from device pixels to image pixels, if the image only moves by whole pixels, where
  /// [`Self::bilinear`] weighs one texel by 1 and the others by 0.
  fn whole_offset(&self) -> Option<Point<i64>> {
    whole_pixel_offset(self.device_to_image)
  }

  /// The texels from column `x` of row `y` on, repeated or mirrored past the image's edges.
  fn copy_row(&self, x: i64, y: i64, out: &mut [[u8; 4]]) {
    copy_tiled_row(
      self.pixels,
      0,
      self.width as usize,
      self.width,
      self.height,
      self.spread == SpreadMethod::Reflect,
      x,
      y,
      out,
    );
  }

  /// `sample` at each pixel center of the row from `(x, y)`, mapped onto the image.
  #[inline(always)]
  fn sample_row<P>(&self, x: i32, y: i32, out: &mut [P], sample: impl Fn(f32, f32) -> P) {
    for (offset, pixel) in out.iter_mut().enumerate() {
      let (u, v) = map_point(
        &self.device_to_image,
        x as f32 + offset as f32 + 0.5,
        y as f32 + 0.5,
      );

      *pixel = sample(u, v);
    }
  }

  /// `bilerp_clamp_8888`, which Skia's lowp pipeline runs for a clamped image: the four texels
  /// around the sample point `(u, v)`.
  fn bilinear_clamped(&self, u: f32, v: f32) -> [u8; 4] {
    self
      .bilerp
      .sample(self.pixels, self.width, self.height, u, v)
  }

  /// The highp `bilinear` sampler Skia runs for a repeated or mirrored image: the four texels
  /// around `(u, v)`, each tiled on its own, weighted by distance, in floats.
  fn bilinear(&self, u: f32, v: f32) -> [u8; 4] {
    let corners = self.bilinear_corners(u, v);

    std::array::from_fn(|channel| {
      let value: f32 = corners
        .iter()
        .map(|(texel, weight)| f32::from(texel[channel]) * weight)
        .sum();

      (value + 0.5) as u8
    })
  }

  /// `highp`'s `bilerp_clamp_8888`: [`Self::bilinear`] summed in fractions of 1, unrounded.
  fn bilinear_highp(&self, u: f32, v: f32) -> [f32; 4] {
    let corners = self.bilinear_corners(u, v);

    std::array::from_fn(|channel| {
      corners.iter().fold(0.0, |sum, (texel, weight)| {
        sum + weight * unit_pixel(*texel)[channel]
      })
    })
  }

  /// The four texels around `(u, v)` with their weights by distance.
  fn bilinear_corners(&self, u: f32, v: f32) -> [([u8; 4], f32); 4] {
    let origin = Point::new(u.floor(), v.floor());
    let fraction = Point::new(u - origin.x, v - origin.y);
    let left = self.column(origin.x);
    let right = self.column(origin.x + 1.0);
    let top = self.row_start(origin.y);
    let bottom = self.row_start(origin.y + 1.0);

    [
      (
        self.pixels[top + left],
        (1.0 - fraction.x) * (1.0 - fraction.y),
      ),
      (self.pixels[top + right], fraction.x * (1.0 - fraction.y)),
      (self.pixels[bottom + left], (1.0 - fraction.x) * fraction.y),
      (self.pixels[bottom + right], fraction.x * fraction.y),
    ]
  }

  /// The column of the pixel grid at `x`, its center tiled as `spread` has it.
  fn column(&self, x: f32) -> usize {
    self
      .tile(x + 0.5, self.width)
      .clamp(0.0, self.width as f32 - 1.0) as usize
  }

  /// The index of the first texel of the pixel grid's row at `y`, its center tiled as `spread`
  /// has it.
  fn row_start(&self, y: f32) -> usize {
    self
      .tile(y + 0.5, self.height)
      .clamp(0.0, self.height as f32 - 1.0) as usize
      * self.width as usize
  }

  /// [`nearest_texel`] of the tiled sample point.
  #[cfg(feature = "svg")]
  fn nearest(&self, u: f32, v: f32) -> [u8; 4] {
    let index = |coordinate: f32, size: u32| nearest_texel(self.tile(coordinate, size), size);

    self.pixels[index(v, self.height) * self.width as usize + index(u, self.width)]
  }

  /// `coordinate` tiled across `size` texels as `spread` has it, Skia's `repeat_x` and `mirror_x`.
  fn tile(&self, coordinate: f32, size: u32) -> f32 {
    let size = size as f32;

    match self.spread {
      SpreadMethod::Repeat => coordinate - (coordinate / size).floor() * size,
      SpreadMethod::Reflect => {
        ((coordinate - size) - 2.0 * size * ((coordinate - size) / (2.0 * size)).floor() - size)
          .abs()
      }
      SpreadMethod::Pad => coordinate,
    }
  }
}

/// The offset from device pixels to image pixels, if `device_to_image` only moves by whole pixels.
fn whole_pixel_offset(device_to_image: Affine) -> Option<Point<i64>> {
  /// Up to here an `f32` holds every pixel center.
  const MAX_EXACT: f32 = (1 << 22) as f32;

  let Affine { a, b, c, d, x, y } = device_to_image;
  let whole = |offset: f32| offset.fract() == 0.0 && offset.abs() < MAX_EXACT;

  ([a, b, c, d] == [1.0, 0.0, 0.0, 1.0] && whole(x) && whole(y))
    .then(|| Point::new(x as i64, y as i64))
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn copy_tiled_row(
  pixels: &[[u8; 4]],
  origin: usize,
  stride: usize,
  width: u32,
  height: u32,
  reflect: bool,
  mut x: i64,
  y: i64,
  mut out: &mut [[u8; 4]],
) {
  let tile = |index: i64, size: u32| {
    let size = i64::from(size);
    let mirrored = reflect && index.div_euclid(size) % 2 != 0;

    (index.rem_euclid(size) as usize, mirrored)
  };
  let (w, h) = (width as usize, height as usize);
  let (row, mirrored) = tile(y, height);
  let row = if mirrored { h - 1 - row } else { row };
  let texels = &pixels[origin + row * stride..][..w];

  while !out.is_empty() {
    let (first, mirrored) = tile(x, width);
    let (run, rest) = out.split_at_mut(out.len().min(w - first));

    if mirrored {
      for (pixel, texel) in run.iter_mut().zip(texels[..w - first].iter().rev()) {
        *pixel = *texel;
      }
    } else {
      run.copy_from_slice(&texels[first..][..run.len()]);
    }
    x += run.len() as i64;
    out = rest;
  }
}

#[inline(never)]
fn edge_index(index: i32, size: u32, reflect: bool) -> usize {
  if !reflect {
    return index.clamp(0, size.saturating_sub(1) as i32) as usize;
  }
  let s = i64::from(size);
  let period = 2 * s;
  let mut m = i64::from(index).rem_euclid(period);
  if m >= s {
    m = period - 1 - m;
  }
  m as usize
}

/// Bilinear blend of four premultiplied RGBA8 texels with weights `wx, wy` in `0..=4096`.
#[inline(always)]
fn bilerp_4x8(c00: [u8; 4], c10: [u8; 4], c01: [u8; 4], c11: [u8; 4], wx: u32, wy: u32) -> [u8; 4] {
  let ix = 4096 - wx;
  let iy = 4096 - wy;
  let w00 = ix * iy;
  let w10 = wx * iy;
  let w01 = ix * wy;
  let w11 = wx * wy;
  std::array::from_fn(|i| {
    ((u32::from(c00[i]) * w00
      + u32::from(c10[i]) * w10
      + u32::from(c01[i]) * w01
      + u32::from(c11[i]) * w11
      + (1 << 23))
      >> 24) as u8
  })
}

fn affine_in_fixed_range(m: Affine, bounds: crate::Placement) -> bool {
  let mx = f64::from(
    bounds
      .left
      .unsigned_abs()
      .max(bounds.right().unsigned_abs()),
  ) + 1.0;
  let my = f64::from(
    bounds
      .top
      .unsigned_abs()
      .max(bounds.bottom().unsigned_abs()),
  ) + 1.0;
  let u = f64::from(m.a).abs() * mx + f64::from(m.c).abs() * my + f64::from(m.x).abs();
  let v = f64::from(m.b).abs() * mx + f64::from(m.d).abs() * my + f64::from(m.y).abs();
  u < 2e8 && v < 2e8
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn sample_affine_bilerp_row(
  src: &[[u8; 4]],
  origin: usize,
  stride: usize,
  src_w: u32,
  src_h: u32,
  device_to_image: Affine,
  x0: i32,
  y: i32,
  reflect: bool,
  out: &mut [[u8; 4]],
) {
  const FRAC: u32 = 24;
  const SCALE: f64 = (1u64 << FRAC) as f64;

  let a = f64::from(device_to_image.a);
  let b = f64::from(device_to_image.b);
  let c = f64::from(device_to_image.c);
  let d = f64::from(device_to_image.d);
  let tx = f64::from(device_to_image.x);
  let ty = f64::from(device_to_image.y);
  let px0 = f64::from(x0) + 0.5;
  let py = f64::from(y) + 0.5;

  let mut u = ((a * px0 + c * py + tx - 0.5) * SCALE).round() as i64;
  let mut v = ((b * px0 + d * py + ty - 0.5) * SCALE).round() as i64;
  let du = (a * SCALE).round() as i64;
  let dv = (b * SCALE).round() as i64;
  let interior_w = src_w.saturating_sub(1);
  let interior_h = src_h.saturating_sub(1);

  for pixel in out.iter_mut() {
    let ix = (u >> FRAC) as i32;
    let iy = (v >> FRAC) as i32;
    let wx = (((u & 0x00FF_FFFF) + 0x800) >> 12) as u32;
    let wy = (((v & 0x00FF_FFFF) + 0x800) >> 12) as u32;
    let (c00, c10, c01, c11) = if (ix as u32) < interior_w && (iy as u32) < interior_h {
      let top = origin + iy as usize * stride + ix as usize;
      let bot = top + stride;
      (src[top], src[top + 1], src[bot], src[bot + 1])
    } else {
      let left = edge_index(ix, src_w, reflect);
      let right = edge_index(ix.saturating_add(1), src_w, reflect);
      let top = origin + edge_index(iy, src_h, reflect) * stride;
      let bot = origin + edge_index(iy.saturating_add(1), src_h, reflect) * stride;
      (
        src[top + left],
        src[top + right],
        src[bot + left],
        src[bot + right],
      )
    };
    *pixel = bilerp_4x8(c00, c10, c01, c11, wx, wy);
    u = u.wrapping_add(du);
    v = v.wrapping_add(dv);
  }
}

/// Samples a reflected sub-rectangle of `source` into a new pixmap of `dst_size` through
/// `image_to_device` (mapping source-local coordinates into destination pixels).
#[inline(never)]
pub(crate) fn read_reflected(
  source: PixmapRef<'_>,
  src_local: crate::Placement,
  image_to_device: Affine,
  dst_size: takumi_core::geometry::Size<u32>,
) -> Option<crate::pixmap::Pixmap> {
  if src_local.width == 0 || src_local.height == 0 {
    return None;
  }
  let device_to_image = image_to_device.skia_invert()?;
  let mut out = crate::pixmap::Pixmap::new(dst_size)?;
  let src_pixels = source.pixels();
  let stride = source.width() as usize;
  let origin = src_local.top as usize * stride + src_local.left as usize;
  let width = dst_size.width as usize;

  if let Some(offset) = whole_pixel_offset(device_to_image) {
    #[cfg(feature = "rayon")]
    if width * dst_size.height as usize >= 131_072 && rayon::current_num_threads() > 1 {
      const BAND_ROWS: usize = 64;
      out
        .pixels_mut()
        .par_chunks_mut(BAND_ROWS * width)
        .enumerate()
        .for_each(|(band, rows)| {
          let y0 = (band * BAND_ROWS) as i32;
          for (dy, row) in rows.chunks_exact_mut(width).enumerate() {
            copy_tiled_row(
              src_pixels,
              origin,
              stride,
              src_local.width,
              src_local.height,
              true,
              offset.x,
              i64::from(y0 + dy as i32) + offset.y,
              row,
            );
          }
        });
      return Some(out);
    }

    for (y, row) in out.pixels_mut().chunks_exact_mut(width).enumerate() {
      copy_tiled_row(
        src_pixels,
        origin,
        stride,
        src_local.width,
        src_local.height,
        true,
        offset.x,
        i64::from(y as i32) + offset.y,
        row,
      );
    }
    return Some(out);
  }

  let dst_bounds = crate::Placement {
    left: 0,
    top: 0,
    width: dst_size.width,
    height: dst_size.height,
  };
  if affine_in_fixed_range(device_to_image, dst_bounds) {
    #[cfg(feature = "rayon")]
    if width * dst_size.height as usize >= 32_768 && rayon::current_num_threads() > 1 {
      const BAND_ROWS: usize = 32;
      out
        .pixels_mut()
        .par_chunks_mut(BAND_ROWS * width)
        .enumerate()
        .for_each(|(band, rows)| {
          let y0 = (band * BAND_ROWS) as i32;
          for (dy, row) in rows.chunks_exact_mut(width).enumerate() {
            sample_affine_bilerp_row(
              src_pixels,
              origin,
              stride,
              src_local.width,
              src_local.height,
              device_to_image,
              0,
              y0 + dy as i32,
              true,
              row,
            );
          }
        });
      return Some(out);
    }

    for (y, row) in out.pixels_mut().chunks_exact_mut(width).enumerate() {
      sample_affine_bilerp_row(
        src_pixels,
        origin,
        stride,
        src_local.width,
        src_local.height,
        device_to_image,
        0,
        y as i32,
        true,
        row,
      );
    }
    return Some(out);
  }

  None
}

#[cfg(test)]
mod tests;
/// Paints `src` through `inverse` into an empty `dst` buffer under `mask`, using the shared
/// 24-bit fixed-point bilinear sampler. Returns `false` when coordinates exceed fixed-point range.
#[cfg(feature = "rayon")]
#[inline(never)]
pub(crate) fn paint_transformed_into_empty(
  dst: &mut crate::pixmap::PixmapMut<'_>,
  src: PixmapRef<'_>,
  inverse: Affine,
  mask_placement: crate::Placement,
  mask_alpha: &[u8],
) -> bool {
  let Some(bounds) = mask_placement.clamp_to(dst.size()) else {
    return true;
  };
  let (src_w, src_h) = (src.width(), src.height());
  if src_w == 0 || src_h == 0 {
    return true;
  }
  if !affine_in_fixed_range(inverse, bounds) {
    return false;
  }

  let src_pixels = src.pixels();
  let src_stride = src_w as usize;
  let dst_stride = dst.width() as usize;
  let mask_stride = mask_placement.width as usize;
  let mask_dx = (bounds.left - mask_placement.left) as usize;
  let mask_dy = (bounds.top - mask_placement.top) as usize;
  let width = bounds.width as usize;

  let paint_row = |y_idx: usize, dst_full_row: &mut [[u8; 4]]| {
    let alphas = &mask_alpha[(mask_dy + y_idx) * mask_stride + mask_dx..][..width];
    let Some(first) = alphas.iter().position(|&alpha| alpha != 0) else {
      return;
    };
    let last = alphas
      .iter()
      .rposition(|&alpha| alpha != 0)
      .unwrap_or(first);
    let span = first..last + 1;
    let dst_row = &mut dst_full_row[bounds.left as usize + first..][..span.len()];
    sample_affine_bilerp_row(
      src_pixels,
      0,
      src_stride,
      src_w,
      src_h,
      inverse,
      bounds.left + first as i32,
      bounds.top + y_idx as i32,
      false,
      dst_row,
    );
    for (pixel, &cov) in dst_row.iter_mut().zip(&alphas[span]) {
      if cov == 0 {
        *pixel = [0; 4];
      } else if cov != u8::MAX {
        *pixel = scale_premultiplied_pixel(*pixel, cov);
      }
    }
  };

  let dst_slice =
    &mut dst.pixels_mut()[bounds.top as usize * dst_stride..bounds.bottom() as usize * dst_stride];

  #[cfg(feature = "rayon")]
  if width.saturating_mul(bounds.height as usize) >= 32_768 && rayon::current_num_threads() > 1 {
    const BAND_ROWS: usize = 32;
    dst_slice
      .par_chunks_mut(BAND_ROWS * dst_stride)
      .enumerate()
      .for_each(|(band, rows)| {
        let base = band * BAND_ROWS;
        for (i, dst_row) in rows.chunks_exact_mut(dst_stride).enumerate() {
          paint_row(base + i, dst_row);
        }
      });
    return true;
  }

  for (y_idx, dst_row) in dst_slice.chunks_exact_mut(dst_stride).enumerate() {
    paint_row(y_idx, dst_row);
  }
  true
}

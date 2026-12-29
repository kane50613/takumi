//! Reading an image at sample points, as Skia's `SkImageShader` does: the bilinear and nearest
//! samplers the canvas and the shaders share.

use std::{array, cell::RefCell};

use takumi_core::{
  geometry::{Point, Rect},
  paint::SpreadMethod,
};

use crate::{
  blend::{clamp_01, unit_pixel, unorm_to_byte},
  canvas::{PaintSource, ResolvedSource},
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
  lerped: RefCell<LerpedRows>,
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
      lerped: RefCell::default(),
    }
  }

  /// [`BilinearAxis::mix`] of each column at source rows `row` into `out`.
  #[optimize(speed)]
  pub(crate) fn fill(&self, row: BilinearAxis, out: &mut [[u8; 4]]) {
    if !row.lowp {
      let rows = row.rows(self.source);

      for (out, column) in out.iter_mut().zip(&self.columns) {
        *out = column.mix(rows);
      }
      return;
    }

    let mut lerped = self.lerped.borrow_mut();
    let top = lerped.slot(self.source, &self.columns, row.floor, row.ceil);
    let bottom = lerped.slot(self.source, &self.columns, row.ceil, row.floor);
    let [top, bottom] = [top, bottom].map(|slot| &lerped.0[slot].1);

    for ((out, top), bottom) in out.iter_mut().zip(top).zip(bottom) {
      *out = array::from_fn(|channel| row.lerp_y(top[channel], bottom[channel]));
    }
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
    source: ResolvedSource<'a>,
    transform: Affine,
    algorithm: ImageScalingAlgorithm,
    bilerp: Bilerp,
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
  pub(crate) fn fill(&self, y: f32, out: &mut [[u8; 4]]) {
    let (_, sample_y) = self.transform.transform_point(self.x_start, y);

    match &self.columns {
      ScaledColumns::Shift { start } => {
        let row = BilinearAxis::new(sample_y, self.source.height(), self.bilerp);
        let stride = self.source.width() as usize;
        let source = self.source.pixels();

        if row.on_texel() {
          out.copy_from_slice(&source[row.floor * stride + start..][..out.len()]);
          return;
        }

        let rows = row.rows(self.source);

        for (index, dst) in out.iter_mut().enumerate() {
          *dst =
            BilinearAxis::new((start + index) as f32 + 0.5, stride as u32, self.bilerp).mix(rows);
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
  image: ResolvedSource<'_>,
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
fn interpolate_nearest(image: ResolvedSource<'_>, x: f32, y: f32) -> Option<[u8; 4]> {
  let w = image.width();
  let h = image.height();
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
fn interpolate_bilinear(
  image: ResolvedSource<'_>,
  bilerp: Bilerp,
  x: f32,
  y: f32,
) -> Option<[u8; 4]> {
  let w = image.width();
  let h = image.height();

  if w == 0 || h == 0 {
    return None;
  }

  if let ResolvedSource::Direct(PaintSource::Pixmap(pixmap)) = image {
    return Some(bilerp.sample(pixmap.pixels(), w, h, x, y));
  }

  Some(bilerp_clamp(x, y, w, h, bilerp, |x, y| {
    image.get_pixel(x as u32, y as u32)
  }))
}

impl Bilerp {
  /// [`bilerp_clamp`] over `pixels`, compiled once per pipeline so the texel reads inline.
  #[optimize(speed)]
  fn sample(self, pixels: &[[u8; 4]], width: u32, height: u32, x: f32, y: f32) -> [u8; 4] {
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
  pub(crate) fn fill(&self, y: u32, dst: &mut [[u8; 4]]) {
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
    /// Up to here an `f32` holds every pixel center.
    const MAX_EXACT: f32 = (1 << 22) as f32;

    let Affine { a, b, c, d, x, y } = self.device_to_image;
    let whole = |offset: f32| offset.fract() == 0.0 && offset.abs() < MAX_EXACT;

    ([a, b, c, d] == [1.0, 0.0, 0.0, 1.0] && whole(x) && whole(y))
      .then(|| Point::new(x as i64, y as i64))
  }

  /// The texels from column `x` of row `y` on, repeated or mirrored past the image's edges.
  fn copy_row(&self, x: i64, y: i64, mut out: &mut [[u8; 4]]) {
    let tile = |index: i64, size: u32| {
      let size = i64::from(size);
      let mirrored = self.spread == SpreadMethod::Reflect && index.div_euclid(size) % 2 != 0;

      (index.rem_euclid(size) as usize, mirrored)
    };
    let (width, height) = (self.width as usize, self.height as usize);
    let (row, mirrored) = tile(y, self.height);
    let row = if mirrored { height - 1 - row } else { row };
    let texels = &self.pixels[row * width..][..width];
    let mut x = x;

    while !out.is_empty() {
      let (first, mirrored) = tile(x, self.width);
      let (run, rest) = out.split_at_mut(out.len().min(width - first));

      if mirrored {
        for (pixel, texel) in run.iter_mut().zip(texels[..width - first].iter().rev()) {
          *pixel = *texel;
        }
      } else {
        run.copy_from_slice(&texels[first..][..run.len()]);
      }
      x += run.len() as i64;
      out = rest;
    }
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

#[cfg(test)]
mod tests {
  use crate::pixmap::Pixmap;
  use takumi_core::geometry::{Rect, Size};

  use takumi_core::paint::SpreadMethod;

  use super::{
    Bilerp, BilinearAxis, BilinearColumns, ImageFilter, ImageShader, PixmapRef, ScaledColumns,
    ScaledRows, interpolate, interpolate_bilinear, scale_premultiplied_pixel, unorm_to_byte,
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
        .map(|index| BilinearAxis::new(index as f32 * step + 0.1 * case as f32, 97, Bilerp::Lowp))
        .collect();
      let filler = BilinearColumns::new(pixmap.as_ref(), columns.clone());

      for sample_y in sample_ys {
        let row = BilinearAxis::new(sample_y + case as f32 * 0.3, 61, Bilerp::Lowp);
        let mut filled = vec![[0; 4]; width];

        filler.fill(row, &mut filled);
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
      let rows = ScaledRows::new(
        source,
        transform,
        ImageScalingAlgorithm::Auto,
        Bilerp::Lowp,
        0.5,
        width,
      )
      .unwrap();
      let mut row = vec![[0; 4]; width];

      assert!(matches!(rows.columns, ScaledColumns::Shift { .. }));
      for y in 0..20 {
        let y = y as f32 + row_offset;
        let (mut sample_x, sample_y) = transform.transform_point(0.5, y);

        rows.fill(y, &mut row);
        for &pixel in &row {
          let expected = interpolate(
            source,
            ImageScalingAlgorithm::Auto,
            Bilerp::Lowp,
            sample_x,
            sample_y,
          )
          .unwrap_or([0; 4]);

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
      let rows = ScaledRows::new(
        source,
        transform,
        ImageScalingAlgorithm::Auto,
        Bilerp::Lowp,
        0.5,
        width,
      )
      .unwrap();
      let mut row = vec![[0; 4]; width];

      for y in 0..20 {
        let (mut sample_x, sample_y) = transform.transform_point(0.5, y as f32 + 0.5);

        rows.fill(y as f32 + 0.5, &mut row);
        for &pixel in &row {
          let expected = interpolate(
            source,
            ImageScalingAlgorithm::Auto,
            Bilerp::Lowp,
            sample_x,
            sample_y,
          )
          .unwrap_or([0; 4]);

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

    let centre =
      interpolate_bilinear(pixmap.as_ref().into(), Bilerp::Lowp, 0.5, 0.5).ok_or("sampled")?;
    assert_eq!(centre[0], 0, "a pixel centre reads the pixel itself");

    let corner =
      interpolate_bilinear(pixmap.as_ref().into(), Bilerp::Lowp, 0.0, 0.5).ok_or("sampled")?;
    assert_eq!(corner[0], 0, "clamped at the left edge");

    let between =
      interpolate_bilinear(pixmap.as_ref().into(), Bilerp::Lowp, 1.0, 0.5).ok_or("sampled")?;
    assert_eq!(
      between,
      [128, 128, 128, 255],
      "halfway between two pixels rounds as Skia's lowp lerps do"
    );

    Ok(())
  }

  /// A draw whose bounds leave the 16-bit range lowp quantizes into samples every point through
  /// highp, those inside the range too, as `SkImageShader` picks one stage for the whole draw.
  #[test]
  fn a_draw_past_the_lowp_range_samples_in_highp() -> Result<(), &'static str> {
    let width = 40_001;
    let mut pixmap = Pixmap::new(Size::new(width, 1)).ok_or("failed to create pixmap")?;

    pixmap.pixels_mut()[width as usize - 1] = [255; 4];
    pixmap.pixels_mut()[0] = [0, 0, 255, 255];
    pixmap.pixels_mut()[1] = [255, 0, 0, 255];

    let bilerp = Bilerp::for_draw(
      Rect::from_xywh(0.0, 0.0, width as f32, 1.0),
      Affine::IDENTITY,
    );
    let source = pixmap.as_ref().into();
    let sample = |x| interpolate_bilinear(source, bilerp, x, 0.5).ok_or("sampled");

    assert_eq!(bilerp, Bilerp::Highp);
    assert_eq!(
      Bilerp::for_draw(Rect::from_xywh(0.0, 0.0, 100.0, 1.0), Affine::IDENTITY),
      Bilerp::Lowp
    );
    assert_eq!(sample(40_000.5)?, [255; 4]);
    assert_eq!(sample(-40_000.0)?, [0, 0, 255, 255]);
    assert_eq!(
      sample(0.8)?,
      BilinearAxis::new(0.8, width, Bilerp::Highp).mix_taps(
        BilinearAxis::new(0.5, 1, Bilerp::Highp),
        [
          [0, 0, 255, 255],
          [255, 0, 0, 255],
          [0, 0, 255, 255],
          [255, 0, 0, 255]
        ],
      )
    );
    Ok(())
  }

  /// A nearest sample on a texel edge reads the texel before it, as Skia's gather does.
  #[test]
  fn nearest_sampling_on_a_texel_edge_reads_the_texel_before_it() -> Result<(), &'static str> {
    let pixels = [[0, 0, 255, 255], [255, 0, 0, 255]];
    let image = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(2, 1)).ok_or("image")?;
    let sample = |x| {
      interpolate(
        image.into(),
        ImageScalingAlgorithm::Pixelated,
        Bilerp::Lowp,
        x,
        0.5,
      )
    };

    assert_eq!(sample(1.0), Some([0, 0, 255, 255]));
    assert_eq!(sample(1.5), Some([255, 0, 0, 255]));
    assert_eq!(sample(2.0), Some([255, 0, 0, 255]));
    Ok(())
  }

  #[test]
  fn lowp_lerps_match_skias_two_rounding_steps() {
    for offset in 0..=u16::MAX {
      let axis = BilinearAxis::new(0.5 + f32::from(offset) / 65536.0, 2, Bilerp::Lowp);
      let scaled = |width: i32| ((i32::from(offset) - 32768) * width + (1 << 14)) >> 15;
      let left = [0, 255, 74, offset as u8];
      let right = [255, 0, 74, (offset >> 8) as u8];
      let result = axis.lerp_x(left, right);

      for ((x, left), right) in result.into_iter().zip(left).zip(right) {
        let left = i32::from(left) << 7;
        let right = i32::from(right) << 7;
        let expected = (left + right + scaled(right - left) + 1) >> 1;

        assert_eq!(i32::from(x), expected);
      }

      for (top, bottom) in [
        (0, 32640),
        (32640, 0),
        (result[0], result[3]),
        (result[2], result[2]),
      ] {
        let width = i32::from(bottom) - i32::from(top);
        let expected = (i32::from(top + bottom) + scaled(width) + 128) >> 8;

        assert_eq!(i32::from(axis.lerp_y(top, bottom)), expected);
      }
    }
  }

  /// At `-32768.0`, the bottom of the lowp range, the 16.16 quantization wraps as Skia's vector
  /// subtraction does and reads the last texel.
  #[test]
  fn lowp_wraps_at_the_bottom_of_its_range() -> Result<(), &'static str> {
    let pixels = [[0, 0, 255, 255], [255, 0, 0, 255]];
    let image = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(2, 1)).ok_or("image")?;

    assert_eq!(
      interpolate_bilinear(image.into(), Bilerp::Lowp, -32768.0, 0.5),
      Some([255, 0, 0, 255])
    );
    Ok(())
  }

  /// A sample point on a texel centre reads that texel exactly, on every channel value.
  #[test]
  fn a_sample_on_a_texel_centre_reads_the_texel() {
    let column = BilinearAxis::new(3.5, 8, Bilerp::Lowp);
    let row = BilinearAxis::new(0.5, 1, Bilerp::Lowp);

    assert!(column.on_texel());
    for value in 0..=u8::MAX {
      let texel = [value, value / 2, value / 3, value];

      assert_eq!(
        column.mix_taps(row, [texel, [255; 4], texel, [255; 4]]),
        texel
      );
    }
  }

  #[cfg(feature = "svg")]
  #[test]
  fn nearest_sampling_on_a_texel_edge_takes_the_texel_before_it() {
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    let pixels = [red, blue, red, blue];
    let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(4, 1)) else {
      unreachable!("four pixels make a 4 by 1 image");
    };
    let Some(shader) = ImageShader::new(
      image,
      Affine::scale(0.5, 1.0),
      Rect::from_xywh(0.0, 0.0, 2.0, 1.0),
      SpreadMethod::Pad,
      ImageFilter::Nearest,
      1.0,
    ) else {
      unreachable!("a half scale inverts");
    };
    let mut row = [[0; 4]; 2];

    shader.shade_row(0, 0, &mut row);

    assert_eq!(row, [red, red]);
  }

  /// A mirrored image reflects past each edge, Skia's `mirror_x`: the texel past the right edge
  /// is the last one again, and the one past the left edge the first.
  #[test]
  fn a_mirrored_image_reflects_past_its_edges() {
    let pixels = [[10; 4], [20; 4], [30; 4], [40; 4]];
    let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(4, 1)) else {
      unreachable!("four pixels make a 4 by 1 image");
    };
    let Some(shader) = ImageShader::new(
      image,
      Affine::translation(2.0, 0.0),
      None,
      SpreadMethod::Reflect,
      ImageFilter::Linear,
      1.0,
    ) else {
      unreachable!("a translation inverts");
    };
    let mut row = [[0; 4]; 8];

    shader.shade_row(0, 0, &mut row);

    assert_eq!(row.map(|pixel| pixel[0]), [20, 10, 10, 20, 30, 40, 40, 30]);
  }

  /// An image moved by whole pixels shades as the sampler weighs it, past every edge.
  #[test]
  fn a_tiled_image_moved_by_whole_pixels_shades_as_sampled() {
    for (width, height) in [(1, 1), (1, 3), (2, 2), (5, 3), (7, 1)] {
      let pixels: Vec<[u8; 4]> = (0..width * height)
        .map(|index| [index as u8 * 7, index as u8 * 3, index as u8, 200])
        .collect();
      let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(width, height))
      else {
        unreachable!("the pixels fill the image");
      };

      for (spread, opacity, offset) in [SpreadMethod::Repeat, SpreadMethod::Reflect]
        .into_iter()
        .flat_map(|spread| [1.0, 0.4].map(|opacity| (spread, opacity)))
        .flat_map(|(spread, opacity)| {
          [(0.0, 0.0), (3.0, -4.0), (-11.0, 6.0)].map(|offset| (spread, opacity, offset))
        })
      {
        let transform = Affine::translation(offset.0, offset.1);
        let Some(shader) =
          ImageShader::new(image, transform, None, spread, ImageFilter::Linear, opacity)
        else {
          unreachable!("a translation inverts");
        };

        assert!(shader.whole_offset().is_some());

        for y in -9..9 {
          let mut row = [[0; 4]; 37];
          let mut sampled = row;
          let alpha = unorm_to_byte(opacity);

          shader.shade_row(-13, y, &mut row);
          shader.sample_row(-13, y, &mut sampled, |u, v| {
            scale_premultiplied_pixel(shader.bilinear(u - 0.5, v - 0.5), alpha)
          });

          assert_eq!(
            row, sampled,
            "{width}x{height} {spread:?} {offset:?} row {y}"
          );
        }
      }
    }
  }
}

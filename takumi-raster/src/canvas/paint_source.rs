use crate::pixmap::{Pixmap, PixmapRef};

use crate::{
  BackgroundTile, BilinearRows, BoxRows, ColorTile, SampledBitmapView,
  style::{Affine, ImageScalingAlgorithm},
};

#[derive(Clone, Copy)]
pub(crate) struct SamplingFootprint {
  pub(crate) x: f32,
  pub(crate) y: f32,
}

impl SamplingFootprint {
  pub(crate) fn new(x: f32, y: f32) -> Self {
    Self {
      x: x.max(0.0),
      y: y.max(0.0),
    }
  }

  /// The source pixels one destination pixel covers under `transform`.
  pub(crate) fn of(transform: Affine) -> Self {
    Self::new(
      transform.a.hypot(transform.b),
      transform.c.hypot(transform.d),
    )
  }

  pub(crate) fn is_minifying(self) -> bool {
    self.x > 1.0 || self.y > 1.0
  }

  pub(crate) fn box_span_x(self) -> f32 {
    self.x.max(1.0)
  }

  pub(crate) fn box_span_y(self) -> f32 {
    self.y.max(1.0)
  }
}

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
        if let Some(rows) = view.box_rows(x_start, width) {
          return RowSource::Box(rows);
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
  Box(BoxRows<'a>),
  Constant([u8; 4]),
  Sampled {
    source: ResolvedSource<'a>,
    x_start: u32,
  },
}

/// Reusable per-thread scratch space for row-wise bilinear and box sampling.
#[derive(Default)]
pub(crate) struct RowScratch {
  lerped: LerpedRows,
  box_vert: Vec<[f32; 4]>,
  box_int: Vec<[u32; 4]>,
}

impl RowSource<'_> {
  /// Fills `dst` with source row `y`, reusing `scratch` across rows.
  pub(crate) fn fill_with_scratch(&self, y: u32, scratch: &mut RowScratch, dst: &mut [[u8; 4]]) {
    match self {
      Self::Copy { source, x_start } => {
        let start = y as usize * source.width() as usize + *x_start as usize;
        dst.copy_from_slice(&source.pixels()[start..start + dst.len()]);
      }
      Self::Bilinear(rows) => rows.fill_with_scratch(y, scratch, dst),
      Self::Box(rows) => rows.fill_with_scratch(y, scratch, dst),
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

/// One axis of a bilinear lookup, casts included, so every sampler matches byte for byte.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct BilinearAxis {
  floor: usize,
  ceil: usize,
  ratio: u32,
}

/// The two source rows a vertical axis reads.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct BilinearRow<'p> {
  axis: BilinearAxis,
  top: &'p [[u8; 4]],
  bottom: &'p [[u8; 4]],
}

/// Bilinear magnification one row at a time, each source row lerped once, matching
/// [`BilinearAxis::mix`].
pub(crate) struct BilinearColumns {
  columns: Vec<BilinearAxis>,
}

/// The last two source rows lerped across the columns, each by its row index.
#[derive(Default)]
struct LerpedRows([(Option<usize>, Vec<[u16; 4]>); 2]);

impl BilinearColumns {
  pub(crate) fn new(columns: Vec<BilinearAxis>) -> Self {
    Self { columns }
  }

  /// [`BilinearAxis::mix`] of each column at source rows `row` into `out`, reusing `scratch`.
  pub(crate) fn fill_with_scratch(
    &self,
    source: PixmapRef<'_>,
    row: BilinearAxis,
    scratch: &mut RowScratch,
    out: &mut [[u8; 4]],
  ) {
    let lerped = &mut scratch.lerped;
    if row.ratio == 0 || row.floor == row.ceil {
      let slot = lerped.slot(source, &self.columns, row.floor, row.floor);
      let top = &lerped.0[slot].1;
      for (dst, top) in out.iter_mut().zip(top) {
        *dst = [
          (top[0] >> 8) as u8,
          (top[1] >> 8) as u8,
          (top[2] >> 8) as u8,
          (top[3] >> 8) as u8,
        ];
      }
      return;
    }

    let top = lerped.slot(source, &self.columns, row.floor, row.ceil);
    let bottom = lerped.slot(source, &self.columns, row.ceil, row.floor);
    let [top, bottom] = [top, bottom].map(|slot| &lerped.0[slot].1);

    bilinear_vertical_lerp(top, bottom, row.ratio, out);
  }
}

#[inline]
fn bilinear_vertical_lerp(top: &[[u16; 4]], bottom: &[[u16; 4]], weight: u32, out: &mut [[u8; 4]]) {
  let len = out.len().min(top.len()).min(bottom.len());
  let inv = 256 - weight;
  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = 0;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i + 4 <= len` ensures 16-u16 reads from `top`/`bottom` and 16-u8 writes to `out`.
    unsafe {
      let tp = top.as_ptr() as *const u16;
      let bp = bottom.as_ptr() as *const u16;
      let op = out.as_mut_ptr() as *mut u8;
      let inv_u16 = inv as u16;
      let w_u16 = weight as u16;

      while i + 4 <= len {
        let t0 = vld1q_u16(tp.add(i * 4));
        let b0 = vld1q_u16(bp.add(i * 4));
        let lo0 = vmlal_n_u16(
          vmull_n_u16(vget_low_u16(t0), inv_u16),
          vget_low_u16(b0),
          w_u16,
        );
        let hi0 = vmlal_high_n_u16(vmull_high_n_u16(t0, inv_u16), b0, w_u16);
        let p0 = vcombine_u16(vshrn_n_u32::<16>(lo0), vshrn_n_u32::<16>(hi0));

        let t1 = vld1q_u16(tp.add((i + 2) * 4));
        let b1 = vld1q_u16(bp.add((i + 2) * 4));
        let lo1 = vmlal_n_u16(
          vmull_n_u16(vget_low_u16(t1), inv_u16),
          vget_low_u16(b1),
          w_u16,
        );
        let hi1 = vmlal_high_n_u16(vmull_high_n_u16(t1, inv_u16), b1, w_u16);
        let p1 = vcombine_u16(vshrn_n_u32::<16>(lo1), vshrn_n_u32::<16>(hi1));

        vst1q_u8(op.add(i * 4), vcombine_u8(vmovn_u16(p0), vmovn_u16(p1)));
        i += 4;
      }
    }
  }

  for ((dst, top), bottom) in out[i..len]
    .iter_mut()
    .zip(&top[i..len])
    .zip(&bottom[i..len])
  {
    *dst = [
      ((u32::from(top[0]) * inv + u32::from(bottom[0]) * weight) >> 16) as u8,
      ((u32::from(top[1]) * inv + u32::from(bottom[1]) * weight) >> 16) as u8,
      ((u32::from(top[2]) * inv + u32::from(bottom[2]) * weight) >> 16) as u8,
      ((u32::from(top[3]) * inv + u32::from(bottom[3]) * weight) >> 16) as u8,
    ];
  }
}

#[inline]
fn shift_vertical_lerp(top: &[[u8; 4]], bottom: &[[u8; 4]], ratio: u32, out: &mut [[u8; 4]]) {
  let len = out.len().min(top.len()).min(bottom.len());
  let inv = (256 - ratio) as u16;
  let w = ratio as u16;
  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = 0;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i + 4 <= len` ensures 16-byte reads from `top`/`bottom` and 16-byte writes to `out`.
    unsafe {
      let tp = top.as_ptr() as *const u8;
      let bp = bottom.as_ptr() as *const u8;
      let op = out.as_mut_ptr() as *mut u8;

      while i + 4 <= len {
        let t = vld1q_u8(tp.add(i * 4));
        let b = vld1q_u8(bp.add(i * 4));

        let lo = vmlaq_n_u16(
          vmulq_n_u16(vmovl_u8(vget_low_u8(t)), inv),
          vmovl_u8(vget_low_u8(b)),
          w,
        );
        let hi = vmlaq_n_u16(vmulq_n_u16(vmovl_high_u8(t), inv), vmovl_high_u8(b), w);

        vst1q_u8(
          op.add(i * 4),
          vcombine_u8(vshrn_n_u16::<8>(lo), vshrn_n_u16::<8>(hi)),
        );
        i += 4;
      }
    }
  }

  for ((dst, t), b) in out[i..len]
    .iter_mut()
    .zip(&top[i..len])
    .zip(&bottom[i..len])
  {
    *dst = [
      ((u16::from(t[0]) * inv + u16::from(b[0]) * w) >> 8) as u8,
      ((u16::from(t[1]) * inv + u16::from(b[1]) * w) >> 8) as u8,
      ((u16::from(t[2]) * inv + u16::from(b[2]) * w) >> 8) as u8,
      ((u16::from(t[3]) * inv + u16::from(b[3]) * w) >> 8) as u8,
    ];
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
    lerped.reserve(columns.len());
    for column in columns {
      let left = pixels[column.floor];
      let right = pixels[column.ceil];
      let ratio = column.ratio as u16;
      let inv = 256 - ratio;

      lerped.push([
        u16::from(left[0]) * inv + u16::from(right[0]) * ratio,
        u16::from(left[1]) * inv + u16::from(right[1]) * ratio,
        u16::from(left[2]) * inv + u16::from(right[2]) * ratio,
        u16::from(left[3]) * inv + u16::from(right[3]) * ratio,
      ]);
    }

    slot
  }
}

impl BilinearAxis {
  pub(crate) fn new(coordinate: f32, extent: u32) -> Self {
    let last = extent.saturating_sub(1);
    let clamped = (coordinate - 0.5).clamp(0.0, last as f32);
    let floor = clamped.floor() as u32;

    Self {
      floor: floor as usize,
      ceil: (floor + 1).min(last) as usize,
      ratio: ((clamped - floor as f32) * 256.0) as u32,
    }
  }

  #[cfg(test)]
  pub(crate) fn rows(self, source: PixmapRef<'_>) -> BilinearRow<'_> {
    let stride = source.width() as usize;
    let pixels = source.pixels();

    BilinearRow {
      axis: self,
      top: &pixels[self.floor * stride..][..stride],
      bottom: &pixels[self.ceil * stride..][..stride],
    }
  }

  /// 8.8 fixed-point weights for the taps `[floor, ceil] x [top, bottom]`.
  #[inline(always)]
  fn weights(self, row: Self) -> [u32; 4] {
    let u_opposite = 256 - self.ratio;
    let v_opposite = 256 - row.ratio;

    [
      u_opposite * v_opposite,
      self.ratio * v_opposite,
      u_opposite * row.ratio,
      self.ratio * row.ratio,
    ]
  }

  /// Legal premultiplied taps average to a legal premultiplied colour; measured 4% faster
  /// on a full-canvas image when force-inlined.
  #[cfg(test)]
  #[inline(always)]
  pub(crate) fn mix(self, row: BilinearRow<'_>) -> [u8; 4] {
    mix_taps(
      [
        row.top[self.floor],
        row.top[self.ceil],
        row.bottom[self.floor],
        row.bottom[self.ceil],
      ],
      self.weights(row.axis),
    )
  }
}

#[inline(always)]
fn mix_taps(taps: [[u8; 4]; 4], weights: [u32; 4]) -> [u8; 4] {
  std::array::from_fn(|channel| {
    let sum: u32 = taps
      .iter()
      .zip(weights)
      .map(|(tap, weight)| tap[channel] as u32 * weight)
      .sum();

    (sum >> 16) as u8
  })
}

/// An axis-aligned, non-minifying scale: column taps derived once, row taps once per row.
pub(crate) struct ScaledRows<'a> {
  source: PixmapRef<'a>,
  transform: Affine,
  x_start: f32,
  columns: ScaledColumns,
}

/// What each destination column of a [`ScaledRows`] reads: two bilinear taps when the draw
/// magnifies, a box span when it minifies.
enum ScaledColumns {
  /// A whole-pixel shift, whose taps all land on pixel centres: column `i` reads source column
  /// `start + i`.
  Shift {
    start: usize,
  },
  Bilinear(BilinearColumns),
  Box {
    columns: Vec<BoxAxis>,
    span_y: f32,
  },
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

    let footprint = SamplingFootprint::of(transform);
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
    let columns = if footprint.is_minifying() {
      ScaledColumns::Box {
        columns: (0..width)
          .map(|_| BoxAxis::new(advance(), footprint.box_span_x(), source.width()))
          .collect(),
        span_y: footprint.box_span_y(),
      }
    } else {
      ScaledColumns::Bilinear(BilinearColumns::new(
        (0..width)
          .map(|_| BilinearAxis::new(advance(), source.width()))
          .collect(),
      ))
    };

    Some(Self {
      source,
      transform,
      x_start,
      columns,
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

        if row.ratio == 0 || row.floor == row.ceil {
          out.copy_from_slice(&source[row.floor * stride + start..][..out.len()]);
          return;
        }

        let top = &source[row.floor * stride + start..][..out.len()];
        let bottom = &source[row.ceil * stride + start..][..out.len()];
        shift_vertical_lerp(top, bottom, row.ratio, out);
      }
      ScaledColumns::Bilinear(columns) => {
        columns.fill_with_scratch(
          self.source,
          BilinearAxis::new(sample_y, self.source.height()),
          scratch,
          out,
        );
      }
      ScaledColumns::Box { columns, span_y } => {
        BoxAxis::new(sample_y, *span_y, self.source.height()).fill_row_with_scratch(
          self.source,
          columns,
          scratch,
          out,
        );
      }
    }
  }
}

pub(crate) fn interpolate_with_footprint(
  image: ResolvedSource<'_>,
  algorithm: ImageScalingAlgorithm,
  x: f32,
  y: f32,
  footprint: SamplingFootprint,
) -> Option<[u8; 4]> {
  if matches!(algorithm, ImageScalingAlgorithm::Pixelated) {
    return interpolate_nearest(image, x, y);
  }

  if footprint.is_minifying() {
    return interpolate_box(image, x, y, footprint);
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

  if (column.floor == column.ceil && row.floor == row.ceil) || (column.ratio == 0 && row.ratio == 0)
  {
    return Some(p00);
  }

  Some(mix_taps(
    [
      p00,
      tap(column.ceil, row.floor),
      tap(column.floor, row.ceil),
      tap(column.ceil, row.ceil),
    ],
    column.weights(row),
  ))
}

fn interpolate_box(
  image: ResolvedSource<'_>,
  x: f32,
  y: f32,
  footprint: SamplingFootprint,
) -> Option<[u8; 4]> {
  let width = image.width();
  let height = image.height();
  if width == 0 || height == 0 {
    return None;
  }

  box_average(
    BoxAxis::new(x, footprint.box_span_x(), width),
    BoxAxis::new(y, footprint.box_span_y(), height),
    |source_x, source_y| image.get_pixel(source_x, source_y),
  )
}

/// Maximum interior rows summed in `u32` without overflow (`u32::MAX / 255`).
const MAX_U32_BOX_TAPS: u32 = u32::MAX / u8::MAX as u32;

/// One axis of a box filter: the source span a destination pixel covers, casts included, so
/// every sampler matches byte for byte.
///
/// Approximate: Chromium/Skia minifies bitmaps through mipmaps (`SkMipmap`) and linear/cubic
/// resampling, whereas Takumi uses a separable vertical-then-horizontal box average. Factoring
/// the 2D box integral into exact integer interior vertical sums followed by horizontal weighting
/// can differ by at most 1 LSB from a naive 2D `f32` sum on values near a half-integer boundary.
#[derive(Clone, Copy)]
pub(crate) struct BoxAxis {
  low: f32,
  high: f32,
  start: u32,
  end: u32,
}

impl BoxAxis {
  pub(crate) fn new(coordinate: f32, span: f32, extent: u32) -> Self {
    let size = extent as f32;
    let center = if span >= size {
      size * 0.5
    } else {
      coordinate.clamp(span * 0.5, size - span * 0.5)
    };
    let low = (center - span * 0.5).clamp(0.0, size);
    let high = (center + span * 0.5).clamp(0.0, size);

    Self {
      low,
      high,
      start: low.floor() as u32,
      end: high.ceil().min(size) as u32,
    }
  }

  /// How much of source pixel `index` the span covers.
  #[inline(always)]
  fn weight(self, index: u32) -> f32 {
    let edge = index as f32;

    (self.high.min(edge + 1.0) - self.low.max(edge)).max(0.0)
  }

  /// Box-averages `source` across this row span under each of `columns`, into `out`, reusing
  /// `scratch` for the separable vertical collapse.
  pub(crate) fn fill_row_with_scratch(
    self,
    source: PixmapRef<'_>,
    columns: &[BoxAxis],
    scratch: &mut RowScratch,
    out: &mut [[u8; 4]],
  ) {
    let len = out.len().min(columns.len());
    if len == 0 || self.start >= self.end {
      out[..len].fill([0; 4]);
      return;
    }

    let row_count = self.end - self.start;
    let first_wy = self.weight(self.start);
    let (mid_start, mid_end, last_wy, y_total) = if row_count == 1 {
      (self.end, self.end, 0.0f32, first_wy)
    } else {
      let mid_start = self.start + 1;
      let mid_end = self.end - 1;
      let last_wy = self.weight(mid_end);
      (
        mid_start,
        mid_end,
        last_wy,
        first_wy + (mid_end - mid_start) as f32 + last_wy,
      )
    };

    if y_total == 0.0 {
      out[..len].fill([0; 4]);
      return;
    }

    let mut min_x = u32::MAX;
    let mut max_x = 0u32;
    for col in &columns[..len] {
      if col.start < col.end {
        min_x = min_x.min(col.start);
        max_x = max_x.max(col.end);
      }
    }
    if min_x >= max_x {
      out[..len].fill([0; 4]);
      return;
    }

    let span_w = (max_x - min_x) as usize;
    let stride = source.width() as usize;
    let pixels = source.pixels();
    let vert = &mut scratch.box_vert;
    vert.resize(span_w, [0.0; 4]);

    if row_count == 1 {
      let src_row = &pixels[self.start as usize * stride + min_x as usize..][..span_w];
      scale_rgba_row_to_f32(src_row, first_wy, vert);
    } else if mid_start == mid_end {
      let top_row = &pixels[self.start as usize * stride + min_x as usize..][..span_w];
      let bot_row = &pixels[mid_end as usize * stride + min_x as usize..][..span_w];
      combine_two_rgba_rows_to_f32(top_row, first_wy, bot_row, last_wy, vert);
    } else if mid_end - mid_start <= MAX_U32_BOX_TAPS {
      let int_sum = &mut scratch.box_int;
      int_sum.clear();
      int_sum.resize(span_w, [0u32; 4]);

      for sy in mid_start..mid_end {
        let src_row = &pixels[sy as usize * stride + min_x as usize..][..span_w];
        accumulate_rgba_row_u32(src_row, int_sum);
      }

      let top_row = &pixels[self.start as usize * stride + min_x as usize..][..span_w];
      let bot_row = &pixels[mid_end as usize * stride + min_x as usize..][..span_w];
      finalize_vertical_box_rows(int_sum, top_row, first_wy, bot_row, last_wy, vert);
    } else {
      let mut wide_sum = vec![[0u64; 4]; span_w];
      for sy in mid_start..mid_end {
        let src_row = &pixels[sy as usize * stride + min_x as usize..][..span_w];
        for (dst, px) in wide_sum.iter_mut().zip(src_row) {
          dst[0] += u64::from(px[0]);
          dst[1] += u64::from(px[1]);
          dst[2] += u64::from(px[2]);
          dst[3] += u64::from(px[3]);
        }
      }

      let top_row = &pixels[self.start as usize * stride + min_x as usize..][..span_w];
      let bot_row = &pixels[mid_end as usize * stride + min_x as usize..][..span_w];
      for (((dst, mid), t), b) in vert.iter_mut().zip(&wide_sum).zip(top_row).zip(bot_row) {
        *dst = [
          (mid[0] as f32 + f32::from(t[0]) * first_wy) + f32::from(b[0]) * last_wy,
          (mid[1] as f32 + f32::from(t[1]) * first_wy) + f32::from(b[1]) * last_wy,
          (mid[2] as f32 + f32::from(t[2]) * first_wy) + f32::from(b[2]) * last_wy,
          (mid[3] as f32 + f32::from(t[3]) * first_wy) + f32::from(b[3]) * last_wy,
        ];
      }
    }

    for (dst, col) in out[..len].iter_mut().zip(&columns[..len]) {
      if col.start >= col.end {
        *dst = [0; 4];
        continue;
      }

      let s = (col.start - min_x) as usize;
      let e = (col.end - min_x) as usize;
      let col_count = e - s;
      let first_wx = col.weight(col.start);

      let (sum, x_total) = if col_count == 1 {
        if first_wx == 0.0 {
          *dst = [0; 4];
          continue;
        }
        (scale_f32x4(vert[s], first_wx), first_wx)
      } else {
        let last_wx = col.weight(col.end - 1);
        let x_total = first_wx + (col_count - 2) as f32 + last_wx;
        if x_total == 0.0 {
          *dst = [0; 4];
          continue;
        }
        let mut acc = if first_wx != 0.0 {
          scale_f32x4(vert[s], first_wx)
        } else {
          [0.0; 4]
        };
        for v in &vert[s + 1..e - 1] {
          acc[0] += v[0];
          acc[1] += v[1];
          acc[2] += v[2];
          acc[3] += v[3];
        }
        if last_wx != 0.0 {
          let last = vert[e - 1];
          acc[0] += last[0] * last_wx;
          acc[1] += last[1] * last_wx;
          acc[2] += last[2] * last_wx;
          acc[3] += last[3] * last_wx;
        }
        (acc, x_total)
      };

      let total_weight = x_total * y_total;
      *dst = [
        (sum[0] / total_weight).round() as u8,
        (sum[1] / total_weight).round() as u8,
        (sum[2] / total_weight).round() as u8,
        (sum[3] / total_weight).round() as u8,
      ];
    }
  }
}

#[inline(always)]
fn scale_f32x4(v: [f32; 4], w: f32) -> [f32; 4] {
  [v[0] * w, v[1] * w, v[2] * w, v[3] * w]
}

fn scale_rgba_row_to_f32(src: &[[u8; 4]], weight: f32, out: &mut [[f32; 4]]) {
  for (dst, px) in out.iter_mut().zip(src) {
    *dst = [
      f32::from(px[0]) * weight,
      f32::from(px[1]) * weight,
      f32::from(px[2]) * weight,
      f32::from(px[3]) * weight,
    ];
  }
}

fn combine_two_rgba_rows_to_f32(
  top: &[[u8; 4]],
  first_w: f32,
  bot: &[[u8; 4]],
  last_w: f32,
  out: &mut [[f32; 4]],
) {
  let len = out.len().min(top.len()).min(bot.len());
  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = 0;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i + 4 <= len` guarantees 16-byte loads from `top`/`bot` and 16-f32 stores to `out`.
    unsafe {
      let tp = top.as_ptr() as *const u8;
      let bp = bot.as_ptr() as *const u8;
      let op = out.as_mut_ptr() as *mut f32;
      let wf = vdupq_n_f32(first_w);
      let wl = vdupq_n_f32(last_w);

      while i + 4 <= len {
        let t = vld1q_u8(tp.add(i * 4));
        let b = vld1q_u8(bp.add(i * 4));

        let t_lo16 = vmovl_u8(vget_low_u8(t));
        let t_hi16 = vmovl_high_u8(t);
        let b_lo16 = vmovl_u8(vget_low_u8(b));
        let b_hi16 = vmovl_high_u8(b);

        let r0 = vaddq_f32(
          vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(t_lo16))), wf),
          vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(b_lo16))), wl),
        );
        let r1 = vaddq_f32(
          vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(t_lo16)), wf),
          vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(b_lo16)), wl),
        );
        let r2 = vaddq_f32(
          vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(t_hi16))), wf),
          vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(b_hi16))), wl),
        );
        let r3 = vaddq_f32(
          vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(t_hi16)), wf),
          vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(b_hi16)), wl),
        );

        vst1q_f32(op.add(i * 4), r0);
        vst1q_f32(op.add(i * 4 + 4), r1);
        vst1q_f32(op.add(i * 4 + 8), r2);
        vst1q_f32(op.add(i * 4 + 12), r3);
        i += 4;
      }
    }
  }

  for ((dst, t), b) in out[i..len].iter_mut().zip(&top[i..len]).zip(&bot[i..len]) {
    *dst = [
      f32::from(t[0]) * first_w + f32::from(b[0]) * last_w,
      f32::from(t[1]) * first_w + f32::from(b[1]) * last_w,
      f32::from(t[2]) * first_w + f32::from(b[2]) * last_w,
      f32::from(t[3]) * first_w + f32::from(b[3]) * last_w,
    ];
  }
}

fn accumulate_rgba_row_u32(src: &[[u8; 4]], acc: &mut [[u32; 4]]) {
  let len = acc.len().min(src.len());
  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = 0;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i + 4 <= len` guarantees 16-byte loads from `src` and 16-u32 read/writes on `acc`.
    unsafe {
      let sp = src.as_ptr() as *const u8;
      let ap = acc.as_mut_ptr() as *mut u32;

      while i + 4 <= len {
        let v = vld1q_u8(sp.add(i * 4));
        let lo16 = vmovl_u8(vget_low_u8(v));
        let hi16 = vmovl_high_u8(v);

        let a0 = vaddw_u16(vld1q_u32(ap.add(i * 4)), vget_low_u16(lo16));
        let a1 = vaddw_high_u16(vld1q_u32(ap.add(i * 4 + 4)), lo16);
        let a2 = vaddw_u16(vld1q_u32(ap.add(i * 4 + 8)), vget_low_u16(hi16));
        let a3 = vaddw_high_u16(vld1q_u32(ap.add(i * 4 + 12)), hi16);

        vst1q_u32(ap.add(i * 4), a0);
        vst1q_u32(ap.add(i * 4 + 4), a1);
        vst1q_u32(ap.add(i * 4 + 8), a2);
        vst1q_u32(ap.add(i * 4 + 12), a3);
        i += 4;
      }
    }
  }

  for (dst, px) in acc[i..len].iter_mut().zip(&src[i..len]) {
    dst[0] += u32::from(px[0]);
    dst[1] += u32::from(px[1]);
    dst[2] += u32::from(px[2]);
    dst[3] += u32::from(px[3]);
  }
}

fn finalize_vertical_box_rows(
  int_sum: &[[u32; 4]],
  top: &[[u8; 4]],
  first_w: f32,
  bot: &[[u8; 4]],
  last_w: f32,
  out: &mut [[f32; 4]],
) {
  let len = out.len().min(int_sum.len()).min(top.len()).min(bot.len());
  #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
  let mut i = 0;

  #[cfg(target_arch = "aarch64")]
  {
    use std::arch::aarch64::*;

    // SAFETY: `i + 4 <= len` guarantees 16-u32 loads from `int_sum`, 16-u8 loads from `top`/`bot`,
    // and 16-f32 stores to `out`.
    unsafe {
      let ip = int_sum.as_ptr() as *const u32;
      let tp = top.as_ptr() as *const u8;
      let bp = bot.as_ptr() as *const u8;
      let op = out.as_mut_ptr() as *mut f32;
      let wf = vdupq_n_f32(first_w);
      let wl = vdupq_n_f32(last_w);

      while i + 4 <= len {
        let t = vld1q_u8(tp.add(i * 4));
        let b = vld1q_u8(bp.add(i * 4));
        let t_lo16 = vmovl_u8(vget_low_u8(t));
        let t_hi16 = vmovl_high_u8(t);
        let b_lo16 = vmovl_u8(vget_low_u8(b));
        let b_hi16 = vmovl_high_u8(b);

        let m0 = vcvtq_f32_u32(vld1q_u32(ip.add(i * 4)));
        let m1 = vcvtq_f32_u32(vld1q_u32(ip.add(i * 4 + 4)));
        let m2 = vcvtq_f32_u32(vld1q_u32(ip.add(i * 4 + 8)));
        let m3 = vcvtq_f32_u32(vld1q_u32(ip.add(i * 4 + 12)));

        let r0 = vaddq_f32(
          vaddq_f32(
            m0,
            vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(t_lo16))), wf),
          ),
          vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(b_lo16))), wl),
        );
        let r1 = vaddq_f32(
          vaddq_f32(m1, vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(t_lo16)), wf)),
          vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(b_lo16)), wl),
        );
        let r2 = vaddq_f32(
          vaddq_f32(
            m2,
            vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(t_hi16))), wf),
          ),
          vmulq_f32(vcvtq_f32_u32(vmovl_u16(vget_low_u16(b_hi16))), wl),
        );
        let r3 = vaddq_f32(
          vaddq_f32(m3, vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(t_hi16)), wf)),
          vmulq_f32(vcvtq_f32_u32(vmovl_high_u16(b_hi16)), wl),
        );

        vst1q_f32(op.add(i * 4), r0);
        vst1q_f32(op.add(i * 4 + 4), r1);
        vst1q_f32(op.add(i * 4 + 8), r2);
        vst1q_f32(op.add(i * 4 + 12), r3);
        i += 4;
      }
    }
  }

  for (((dst, mid), t), b) in out[i..len]
    .iter_mut()
    .zip(&int_sum[i..len])
    .zip(&top[i..len])
    .zip(&bot[i..len])
  {
    *dst = [
      (mid[0] as f32 + f32::from(t[0]) * first_w) + f32::from(b[0]) * last_w,
      (mid[1] as f32 + f32::from(t[1]) * first_w) + f32::from(b[1]) * last_w,
      (mid[2] as f32 + f32::from(t[2]) * first_w) + f32::from(b[2]) * last_w,
      (mid[3] as f32 + f32::from(t[3]) * first_w) + f32::from(b[3]) * last_w,
    ];
  }
}

/// The box average of the source pixels `columns` and `rows` cover, read through `pixel`, using
/// the same separable vertical-then-horizontal order as [`BoxAxis::fill_row_with_scratch`].
#[inline(always)]
fn box_average(
  columns: BoxAxis,
  rows: BoxAxis,
  pixel: impl Fn(u32, u32) -> [u8; 4],
) -> Option<[u8; 4]> {
  if rows.start >= rows.end || columns.start >= columns.end {
    return None;
  }

  let row_count = rows.end - rows.start;
  let first_wy = rows.weight(rows.start);
  let (mid_start, mid_end, last_wy, y_total) = if row_count == 1 {
    (rows.end, rows.end, 0.0f32, first_wy)
  } else {
    let mid_start = rows.start + 1;
    let mid_end = rows.end - 1;
    let last_wy = rows.weight(mid_end);
    (
      mid_start,
      mid_end,
      last_wy,
      first_wy + (mid_end - mid_start) as f32 + last_wy,
    )
  };

  if y_total == 0.0 {
    return None;
  }

  let col_sum = |sx: u32| -> [f32; 4] {
    if row_count == 1 {
      let p = pixel(sx, rows.start);
      [
        f32::from(p[0]) * first_wy,
        f32::from(p[1]) * first_wy,
        f32::from(p[2]) * first_wy,
        f32::from(p[3]) * first_wy,
      ]
    } else if mid_start == mid_end {
      let t = pixel(sx, rows.start);
      let b = pixel(sx, mid_end);
      [
        f32::from(t[0]) * first_wy + f32::from(b[0]) * last_wy,
        f32::from(t[1]) * first_wy + f32::from(b[1]) * last_wy,
        f32::from(t[2]) * first_wy + f32::from(b[2]) * last_wy,
        f32::from(t[3]) * first_wy + f32::from(b[3]) * last_wy,
      ]
    } else if mid_end - mid_start <= MAX_U32_BOX_TAPS {
      let mut mid = [0u32; 4];
      for sy in mid_start..mid_end {
        let p = pixel(sx, sy);
        mid[0] += u32::from(p[0]);
        mid[1] += u32::from(p[1]);
        mid[2] += u32::from(p[2]);
        mid[3] += u32::from(p[3]);
      }
      let t = pixel(sx, rows.start);
      let b = pixel(sx, mid_end);
      [
        (mid[0] as f32 + f32::from(t[0]) * first_wy) + f32::from(b[0]) * last_wy,
        (mid[1] as f32 + f32::from(t[1]) * first_wy) + f32::from(b[1]) * last_wy,
        (mid[2] as f32 + f32::from(t[2]) * first_wy) + f32::from(b[2]) * last_wy,
        (mid[3] as f32 + f32::from(t[3]) * first_wy) + f32::from(b[3]) * last_wy,
      ]
    } else {
      let mut mid = [0u64; 4];
      for sy in mid_start..mid_end {
        let p = pixel(sx, sy);
        mid[0] += u64::from(p[0]);
        mid[1] += u64::from(p[1]);
        mid[2] += u64::from(p[2]);
        mid[3] += u64::from(p[3]);
      }
      let t = pixel(sx, rows.start);
      let b = pixel(sx, mid_end);
      [
        (mid[0] as f32 + f32::from(t[0]) * first_wy) + f32::from(b[0]) * last_wy,
        (mid[1] as f32 + f32::from(t[1]) * first_wy) + f32::from(b[1]) * last_wy,
        (mid[2] as f32 + f32::from(t[2]) * first_wy) + f32::from(b[2]) * last_wy,
        (mid[3] as f32 + f32::from(t[3]) * first_wy) + f32::from(b[3]) * last_wy,
      ]
    }
  };

  let col_count = columns.end - columns.start;
  let first_wx = columns.weight(columns.start);
  let (sum, x_total) = if col_count == 1 {
    if first_wx == 0.0 {
      return None;
    }
    (scale_f32x4(col_sum(columns.start), first_wx), first_wx)
  } else {
    let last_wx = columns.weight(columns.end - 1);
    let x_total = first_wx + (col_count - 2) as f32 + last_wx;
    if x_total == 0.0 {
      return None;
    }
    let mut acc = if first_wx != 0.0 {
      scale_f32x4(col_sum(columns.start), first_wx)
    } else {
      [0.0; 4]
    };
    for sx in columns.start + 1..columns.end - 1 {
      let v = col_sum(sx);
      acc[0] += v[0];
      acc[1] += v[1];
      acc[2] += v[2];
      acc[3] += v[3];
    }
    if last_wx != 0.0 {
      let last = col_sum(columns.end - 1);
      acc[0] += last[0] * last_wx;
      acc[1] += last[1] * last_wx;
      acc[2] += last[2] * last_wx;
      acc[3] += last[3] * last_wx;
    }
    (acc, x_total)
  };

  let total_weight = x_total * y_total;
  Some([
    (sum[0] / total_weight).round() as u8,
    (sum[1] / total_weight).round() as u8,
    (sum[2] / total_weight).round() as u8,
    (sum[3] / total_weight).round() as u8,
  ])
}

#[cfg(test)]
mod tests {
  use crate::pixmap::Pixmap;
  use takumi_core::geometry::Size;

  use super::{
    BilinearAxis, BilinearColumns, SamplingFootprint, ScaledColumns, ScaledRows,
    interpolate_bilinear, interpolate_with_footprint,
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
      let mut scratch = super::RowScratch::default();

      for sample_y in sample_ys {
        let row = BilinearAxis::new(sample_y + case as f32 * 0.3, 61);
        let mut filled = vec![[0; 4]; width];

        filler.fill_with_scratch(pixmap.as_ref(), row, &mut scratch, &mut filled);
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
          let expected = interpolate_with_footprint(
            source,
            ImageScalingAlgorithm::Auto,
            sample_x,
            sample_y,
            SamplingFootprint::of(transform),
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
      let footprint = SamplingFootprint::of(transform);
      let width = 25;
      let source = pixmap.as_ref().into();
      let rows =
        ScaledRows::new(source, transform, ImageScalingAlgorithm::Auto, 0.5, width).unwrap();
      let mut row = vec![[0; 4]; width];

      for y in 0..20 {
        let (mut sample_x, sample_y) = transform.transform_point(0.5, y as f32 + 0.5);

        rows.fill(y as f32 + 0.5, &mut row);
        for &pixel in &row {
          let expected = interpolate_with_footprint(
            source,
            ImageScalingAlgorithm::Auto,
            sample_x,
            sample_y,
            footprint,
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

    let centre = interpolate_bilinear(pixmap.as_ref().into(), 0.5, 0.5).ok_or("sampled")?;
    assert_eq!(centre[0], 0, "a pixel centre reads the pixel itself");

    let corner = interpolate_bilinear(pixmap.as_ref().into(), 0.0, 0.5).ok_or("sampled")?;
    assert_eq!(corner[0], 0, "clamped at the left edge");

    let between = interpolate_bilinear(pixmap.as_ref().into(), 1.0, 0.5).ok_or("sampled")?;
    assert!(
      (between[0] as i16 - 128).abs() <= 1,
      "halfway between two pixels blends them"
    );

    Ok(())
  }

  #[test]
  fn minified_sampling_averages_high_frequency_content() -> Result<(), &'static str> {
    let mut pixmap = Pixmap::new(Size::new(8, 1)).ok_or("failed to create pixmap")?;
    for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
      let value = if index % 2 == 0 { 0 } else { 255 };
      *pixel = [value, value, value, 255];
    }

    let sample = interpolate_with_footprint(
      pixmap.as_ref().into(),
      ImageScalingAlgorithm::Auto,
      4.0,
      0.5,
      SamplingFootprint::new(8.0, 1.0),
    )
    .ok_or("failed to sample minified image")?;

    assert!((sample[0] as i16 - 128).abs() <= 1);
    assert!((sample[1] as i16 - 128).abs() <= 1);
    assert!((sample[2] as i16 - 128).abs() <= 1);
    assert_eq!(sample[3], 255);
    Ok(())
  }
}

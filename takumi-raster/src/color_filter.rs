//! Pointwise filters as Skia's color filters run them: each in floats on unpremultiplied colors,
//! composed so a run of them stores bytes once. CSS color functions run here as well, as Blink's
//! `FilterEffectBuilder` builds them from the same primitives.

#[cfg(feature = "svg")]
use std::sync::OnceLock;

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::blend::unorm_to_byte;
#[cfg(feature = "svg")]
use crate::transfer_fn::transfer_stage;
use takumi_core::{
  filter::{ColorMatrix, ColorMatrixChain},
  style::TransferTable,
};
#[cfg(feature = "svg")]
use takumi_core::{skcms::TransferFunction, style::Color, svg_filter::ColorSpace};

/// Skia's `SkRasterPipeline` reads a byte as a float by this product rather than a division.
pub(crate) const BYTE_TO_FLOAT: f32 = 1.0 / 255.0;

/// One color filter.
#[derive(Clone, Debug)]
pub(crate) enum ColorFilter {
  /// `SkColorFilters::SRGBToLinearGamma` or `LinearToSRGBGamma`, into this space.
  #[cfg(feature = "svg")]
  Space(ColorSpace),
  /// `SkColorFilters::Matrix`.
  Matrix(ColorMatrixChain),
  /// `SkColorFilters::TableARGB`, with each channel through its table, if any.
  Table(Box<[Option<TransferTable>; 4]>),
}

/// Color filters a result holds until a primitive reads its pixels, applied in order.
#[derive(Clone, Debug, Default)]
pub(crate) struct ColorFilters(Vec<ColorFilter>);

impl ColorFilters {
  #[cfg(feature = "svg")]
  pub(crate) fn push(&mut self, filter: ColorFilter) {
    self.0.push(filter);
  }

  /// Appends `matrix`, folded into the matrices that run last.
  pub(crate) fn push_matrix(&mut self, matrix: ColorMatrix) {
    match self.0.last_mut() {
      Some(ColorFilter::Matrix(chain)) => chain.push(matrix),
      _ => self.0.push(ColorFilter::Matrix(matrix.into())),
    }
  }

  /// Appends `tables`, one per channel, composed into the tables that run last.
  pub(crate) fn push_tables(&mut self, tables: [Option<TransferTable>; 4]) {
    let Some(ColorFilter::Table(last)) = self.0.last_mut() else {
      self.0.push(ColorFilter::Table(Box::new(tables)));
      return;
    };

    for (last, table) in last.iter_mut().zip(tables) {
      let Some(table) = table else {
        continue;
      };

      match last {
        Some(last) => last
          .iter_mut()
          .for_each(|entry| *entry = table[usize::from(*entry)]),
        None => *last = Some(table),
      }
    }
  }

  pub(crate) fn is_empty(&self) -> bool {
    self.0.is_empty()
  }

  /// Whether the chain is as long as a result may defer, which bounds the filters every result
  /// copies when a document chains many pointwise primitives.
  #[cfg(feature = "svg")]
  pub(crate) fn is_full(&self) -> bool {
    self.0.len() >= MAX_DEFERRED
  }

  /// Runs every filter over premultiplied pixels, storing each pixel once.
  pub(crate) fn apply(&self, pixels: &mut [[u8; 4]]) {
    // Transparent pixels all map alike, and a layer is mostly transparent.
    let transparent = self.run([0; 4]);

    #[cfg(feature = "rayon")]
    if pixels.len() >= PARALLEL_PIXELS && rayon::current_num_threads() > 1 {
      pixels.par_chunks_mut(PARALLEL_SLAB).for_each(|slab| {
        self.apply_slice(slab, transparent);
      });
      return;
    }

    self.apply_slice(pixels, transparent);
  }

  #[inline(never)]
  fn apply_slice(&self, pixels: &mut [[u8; 4]], transparent: [u8; 4]) {
    #[cfg(feature = "svg")]
    if let [ColorFilter::Space(space)] = self.0[..] {
      let table = space_table(space);

      for chunk in pixels.chunks_mut(CHUNK) {
        if chunk_alpha_bits(chunk).1 == 0 {
          continue;
        }
        for pixel in chunk {
          let row = &table[usize::from(pixel[3])];

          *pixel = [
            row[usize::from(pixel[0])],
            row[usize::from(pixel[1])],
            row[usize::from(pixel[2])],
            pixel[3],
          ];
        }
      }

      return;
    }

    let mut lanes = Lanes::default();

    let lone_rgb_table = match &self.0[..] {
      [ColorFilter::Table(tables)] if tables[3].is_none() => Some(tables.as_ref()),
      _ => None,
    };

    for chunk in pixels.chunks_mut(CHUNK) {
      let (all, any) = chunk_alpha_bits(chunk);
      if any == 0 {
        chunk.fill(transparent);
        continue;
      }
      let opaque = all >> 24 == 0xFF;
      if opaque && let Some(tables) = lone_rgb_table {
        for (channel, table) in tables[..3].iter().enumerate() {
          if let Some(table) = table {
            for pixel in chunk.iter_mut() {
              pixel[channel] = table[usize::from(pixel[channel])];
            }
          }
        }
        continue;
      }

      self.run_chunk(&mut lanes, chunk, opaque);
    }
  }

  /// The filters over one premultiplied pixel.
  fn run(&self, pixel: [u8; 4]) -> [u8; 4] {
    let mut pixels = [pixel];

    self.run_chunk(&mut Lanes::default(), &mut pixels, pixel[3] == u8::MAX);
    pixels[0]
  }

  /// The filters over at most a [`CHUNK`] of premultiplied pixels, through `lanes`.
  #[inline(never)]
  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn run_chunk(&self, lanes: &mut Lanes, pixels: &mut [[u8; 4]], mut all_opaque: bool) {
    lanes.load(pixels);

    for filter in &self.0 {
      all_opaque = filter.apply(lanes, all_opaque);
    }

    lanes.store(pixels);
  }
}

#[inline(always)]
fn chunk_alpha_bits(chunk: &[[u8; 4]]) -> (u32, u32) {
  chunk.iter().fold((u32::MAX, 0u32), |(all, any), &pixel| {
    let word = u32::from_le_bytes(pixel);
    (all & word, any | word)
  })
}

/// Most color filters a result defers before it runs them.
#[cfg(feature = "svg")]
const MAX_DEFERRED: usize = 8;

/// Pixels a chunk of `ColorFilters::apply` holds as floats.
const CHUNK: usize = 64;

/// Minimum pixels before `ColorFilters::apply` splits across rayon workers.
#[cfg(feature = "rayon")]
const PARALLEL_PIXELS: usize = 65_536;

/// Pixels per rayon task (32 KiB, L1-cache resident).
#[cfg(feature = "rayon")]
const PARALLEL_SLAB: usize = CHUNK * 128;

/// A chunk of premultiplied pixels as floats, one array per channel, so each step of a filter
/// runs down an array and vectorizes.
struct Lanes {
  channels: [[f32; CHUNK]; 4],
  len: usize,
}

impl Default for Lanes {
  fn default() -> Self {
    Self {
      channels: [[0.0; CHUNK]; 4],
      len: 0,
    }
  }
}

impl Lanes {
  #[inline(always)]
  fn load(&mut self, pixels: &[[u8; 4]]) {
    self.len = pixels.len();
    let [red, green, blue, alpha] = &mut self.channels;

    for (index, &[r, g, b, a]) in pixels.iter().enumerate() {
      red[index] = f32::from(r) * BYTE_TO_FLOAT;
      green[index] = f32::from(g) * BYTE_TO_FLOAT;
      blue[index] = f32::from(b) * BYTE_TO_FLOAT;
      alpha[index] = f32::from(a) * BYTE_TO_FLOAT;
    }
  }

  #[inline(always)]
  fn store(&self, pixels: &mut [[u8; 4]]) {
    let [red, green, blue, alpha] = &self.channels;

    for (index, pixel) in pixels.iter_mut().enumerate() {
      *pixel = [
        unorm_to_byte(red[index]),
        unorm_to_byte(green[index]),
        unorm_to_byte(blue[index]),
        unorm_to_byte(alpha[index]),
      ];
    }
  }
}

/// Each color byte by alpha, converted into `space` as `ColorFilter::Space` converts it, so a lone
/// conversion looks up what it would compute.
#[cfg(feature = "svg")]
fn space_table(space: ColorSpace) -> &'static [[u8; 256]; 256] {
  static TO_LINEAR: OnceLock<Box<[[u8; 256]; 256]>> = OnceLock::new();
  static TO_SRGB: OnceLock<Box<[[u8; 256]; 256]>> = OnceLock::new();

  let cell = match space {
    ColorSpace::LinearRgb => &TO_LINEAR,
    ColorSpace::Srgb => &TO_SRGB,
  };

  cell.get_or_init(|| {
    let filters = ColorFilters(vec![ColorFilter::Space(space)]);
    let mut lanes = Lanes::default();
    let mut table = Box::new([[0; 256]; 256]);

    for (alpha, row) in table.iter_mut().enumerate() {
      let mut pixels: [[u8; 4]; 256] = std::array::from_fn(|byte| [byte as u8, 0, 0, alpha as u8]);

      for chunk in pixels.chunks_mut(CHUNK) {
        filters.run_chunk(&mut lanes, chunk, alpha == usize::from(u8::MAX));
      }

      *row = pixels.map(|pixel| pixel[0]);
    }

    table
  })
}

impl ColorFilter {
  /// The filter over a chunk of premultiplied colors, unpremultiplying them first and
  /// premultiplying after as Skia's stages around a color filter do.
  #[inline(never)]
  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn apply(&self, lanes: &mut Lanes, all_opaque: bool) -> bool {
    let len = lanes.len;
    let [rgb @ .., alpha] = &mut lanes.channels;
    let alpha = &mut alpha[..len];

    if !all_opaque {
      let [red, green, blue] = rgb;
      for (((red, green), blue), alpha) in red[..len]
        .iter_mut()
        .zip(&mut green[..len])
        .zip(&mut blue[..len])
        .zip(alpha.iter())
      {
        let scale = if *alpha > 0.0 { 1.0 / *alpha } else { 0.0 };

        *red *= scale;
        *green *= scale;
        *blue *= scale;
      }
    }

    let mut out_opaque = all_opaque;

    match self {
      #[cfg(feature = "svg")]
      Self::Space(space) => {
        let curve = match space {
          ColorSpace::LinearRgb => &TransferFunction::SRGB,
          ColorSpace::Srgb => &LINEAR_TO_SRGB,
        };

        if len == CHUNK {
          transfer_stage(curve, rgb.as_flattened_mut());
        } else {
          for channel in rgb.iter_mut() {
            transfer_stage(curve, &mut channel[..len]);
          }
        }
      }
      Self::Matrix(chain) => {
        let [red, green, blue] = rgb;
        for matrix in &chain.0 {
          let v = matrix.fe_color_matrix_values();
          out_opaque &= v[15..20] == [0.0, 0.0, 0.0, 1.0, 0.0];
          for index in 0..len {
            let (r, g, b, a) = (red[index], green[index], blue[index], alpha[index]);
            red[index] = (r * v[0] + (g * v[1] + (b * v[2] + (a * v[3] + v[4])))).clamp(0.0, 1.0);
            green[index] = (r * v[5] + (g * v[6] + (b * v[7] + (a * v[8] + v[9])))).clamp(0.0, 1.0);
            blue[index] =
              (r * v[10] + (g * v[11] + (b * v[12] + (a * v[13] + v[14])))).clamp(0.0, 1.0);
            alpha[index] =
              (r * v[15] + (g * v[16] + (b * v[17] + (a * v[18] + v[19])))).clamp(0.0, 1.0);
          }
        }
      }
      Self::Table(tables) => {
        if tables[3].is_some() {
          out_opaque = false;
        }
        let [red, green, blue] = rgb;
        for (channel, table) in [
          &mut red[..len],
          &mut green[..len],
          &mut blue[..len],
          &mut *alpha,
        ]
        .into_iter()
        .zip(tables.iter())
        {
          if let Some(table) = table {
            for value in channel.iter_mut() {
              *value = f32::from(table[usize::from(unorm_to_byte(*value))]) * BYTE_TO_FLOAT;
            }
          }
        }
      }
    }

    if !out_opaque {
      let [red, green, blue] = rgb;
      for (((red, green), blue), alpha) in red[..len]
        .iter_mut()
        .zip(&mut green[..len])
        .zip(&mut blue[..len])
        .zip(alpha.iter())
      {
        *red *= *alpha;
        *green *= *alpha;
        *blue *= *alpha;
      }
    }
    out_opaque
  }
}

/// The sRGB `color` converted into this space, as Blink's `AdaptColorToOperatingInterpolationSpace`
/// runs the conversion filter on it.
#[cfg(feature = "svg")]
pub(crate) fn convert_color(space: ColorSpace, Color([red, green, blue, alpha]): Color) -> Color {
  match space {
    ColorSpace::Srgb => Color([red, green, blue, alpha]),
    ColorSpace::LinearRgb => {
      let mut rgb = [red, green, blue].map(|channel| f32::from(channel) * BYTE_TO_FLOAT);
      transfer_stage(&TransferFunction::SRGB, &mut rgb);
      let [red, green, blue] = rgb;

      Color([
        unorm_to_byte(red),
        unorm_to_byte(green),
        unorm_to_byte(blue),
        alpha,
      ])
    }
  }
}

/// `skcms_sRGB_Inverse_TransferFunction`.
#[cfg(feature = "svg")]
const LINEAR_TO_SRGB: TransferFunction = TransferFunction {
  g: 0.416_666_66,
  a: 1.137_283_3,
  b: -0.0,
  c: 12.92,
  d: 0.003_130_805,
  e: -0.054_969_788,
  f: -0.0,
};

#[cfg(all(test, feature = "svg"))]
mod tests {
  use super::*;

  #[test]
  fn a_round_trip_through_linear_keeps_every_byte() {
    let filters = ColorFilters(vec![
      ColorFilter::Space(ColorSpace::LinearRgb),
      ColorFilter::Space(ColorSpace::Srgb),
    ]);

    for byte in 0..=u8::MAX {
      let mut pixels = [[byte, byte, byte, 255]];

      filters.apply(&mut pixels);

      assert!(
        pixels[0][0].abs_diff(byte) <= 1,
        "{byte} became {}",
        pixels[0][0]
      );
    }
  }
}

#[cfg(test)]
mod fast_path_tests {
  use super::*;
  use crate::style::Filter;
  use takumi_core::filter::ColorMatrix;

  fn scalar_apply(filters: &ColorFilters, pixels: &mut [[u8; 4]]) {
    for pixel in pixels.iter_mut() {
      let mut single = [*pixel];
      let mut lanes = Lanes::default();
      lanes.load(&single);
      for filter in &filters.0 {
        filter.apply(&mut lanes, false);
      }
      lanes.store(&mut single);
      *pixel = single[0];
    }
  }

  #[test]
  fn table_and_matrix_fast_paths_match_scalar_across_alphas() {
    let mut table_filters = ColorFilters::default();
    if let Some(tables) =
      Filter::Brightness(takumi_core::style::PercentageNumber(1.35)).transfer_tables()
    {
      table_filters.push_tables(tables);
    }

    let mut matrix_filters = ColorFilters::default();
    if let Some(matrix) =
      ColorMatrix::from_filter(&Filter::Saturate(takumi_core::style::PercentageNumber(1.4)))
    {
      matrix_filters.push_matrix(matrix);
    }
    if let Some(matrix) =
      ColorMatrix::from_filter(&Filter::Contrast(takumi_core::style::PercentageNumber(1.2)))
    {
      matrix_filters.push_matrix(matrix);
    }

    let mut pixels = Vec::with_capacity(70_000);
    // Opaque chunks, all-transparent chunks, and mixed alpha chunks past PARALLEL_PIXELS.
    for i in 0..70_000usize {
      let chunk = i / CHUNK;
      let p = match chunk % 4 {
        0 => [0, 0, 0, 0],
        1 => [(i * 7) as u8, (i * 13) as u8, (i * 29) as u8, 255],
        2 => {
          let a = ((i * 17) % 256) as u8;
          let r = (((i * 3) & 255) as u32 * u32::from(a) / 255) as u8;
          let g = (((i * 5) & 255) as u32 * u32::from(a) / 255) as u8;
          let b = (((i * 11) & 255) as u32 * u32::from(a) / 255) as u8;
          [r, g, b, a]
        }
        _ => [
          (i & 255) as u8,
          ((i >> 1) & 255) as u8,
          ((i >> 2) & 255) as u8,
          255,
        ],
      };
      pixels.push(p);
    }

    for filters in [&table_filters, &matrix_filters] {
      let mut expected = pixels.clone();
      let mut actual = pixels.clone();
      scalar_apply(filters, &mut expected);
      filters.apply(&mut actual);
      assert_eq!(actual, expected);
    }
  }
}

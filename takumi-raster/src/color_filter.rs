//! Pointwise filters as Skia's color filters run them: each in floats on unpremultiplied colors,
//! composed so a run of them stores bytes once. CSS color functions run here as well, as Blink's
//! `FilterEffectBuilder` builds them from the same primitives.

#[cfg(feature = "svg")]
use std::sync::OnceLock;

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
    #[cfg(feature = "svg")]
    if let [ColorFilter::Space(space)] = self.0[..] {
      let table = space_table(space);

      for pixel in pixels {
        let row = &table[usize::from(pixel[3])];

        *pixel = [
          row[usize::from(pixel[0])],
          row[usize::from(pixel[1])],
          row[usize::from(pixel[2])],
          pixel[3],
        ];
      }

      return;
    }

    // Transparent pixels all map alike, and a layer is mostly transparent.
    let transparent = self.run([0; 4]);
    let mut lanes = Lanes::default();

    for chunk in pixels.chunks_mut(CHUNK) {
      if chunk.iter().all(|pixel| *pixel == [0; 4]) {
        chunk.fill(transparent);
        continue;
      }

      self.run_chunk(&mut lanes, chunk);
    }
  }

  /// Runs every filter over premultiplied pixels held as floats, storing none of them.
  pub(super) fn apply_floats(&self, pixels: &mut [[f32; 4]]) {
    let mut lanes = Lanes::default();

    for chunk in pixels.chunks_mut(CHUNK) {
      lanes.len = chunk.len();
      for (index, pixel) in chunk.iter().enumerate() {
        for (lane, channel) in lanes.channels.iter_mut().zip(pixel) {
          lane[index] = *channel;
        }
      }
      for filter in &self.0 {
        filter.apply(&mut lanes);
      }
      for (index, pixel) in chunk.iter_mut().enumerate() {
        *pixel = std::array::from_fn(|channel| lanes.channels[channel][index]);
      }
    }
  }

  /// The filters over one premultiplied pixel.
  fn run(&self, pixel: [u8; 4]) -> [u8; 4] {
    let mut pixels = [pixel];

    self.run_chunk(&mut Lanes::default(), &mut pixels);
    pixels[0]
  }

  /// The filters over at most a [`CHUNK`] of premultiplied pixels, through `lanes`.
  fn run_chunk(&self, lanes: &mut Lanes, pixels: &mut [[u8; 4]]) {
    lanes.load(pixels);

    for filter in &self.0 {
      filter.apply(lanes);
    }

    lanes.store(pixels);
  }
}

/// Most color filters a result defers before it runs them.
#[cfg(feature = "svg")]
const MAX_DEFERRED: usize = 8;

/// Pixels a chunk of `ColorFilters::apply` holds as floats.
const CHUNK: usize = 64;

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
  fn load(&mut self, pixels: &[[u8; 4]]) {
    self.len = pixels.len();

    for (index, pixel) in pixels.iter().enumerate() {
      for (lane, channel) in self.channels.iter_mut().zip(pixel) {
        lane[index] = f32::from(*channel) * BYTE_TO_FLOAT;
      }
    }
  }

  fn store(&self, pixels: &mut [[u8; 4]]) {
    for (index, pixel) in pixels.iter_mut().enumerate() {
      *pixel = std::array::from_fn(|channel| unorm_to_byte(self.channels[channel][index]));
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
        filters.run_chunk(&mut lanes, chunk);
      }

      *row = pixels.map(|pixel| pixel[0]);
    }

    table
  })
}

impl ColorFilter {
  /// The filter over a chunk of premultiplied colors, unpremultiplying them first and
  /// premultiplying after as Skia's stages around a color filter do.
  fn apply(&self, lanes: &mut Lanes) {
    let len = lanes.len;
    let [red, green, blue, alpha] = &mut lanes.channels;
    let (red, green, blue, alpha) = (
      &mut red[..len],
      &mut green[..len],
      &mut blue[..len],
      &mut alpha[..len],
    );

    for (((red, green), blue), alpha) in red
      .iter_mut()
      .zip(green.iter_mut())
      .zip(blue.iter_mut())
      .zip(alpha.iter())
    {
      let scale = if *alpha > 0.0 { 1.0 / *alpha } else { 0.0 };

      *red *= scale;
      *green *= scale;
      *blue *= scale;
    }

    match self {
      #[cfg(feature = "svg")]
      Self::Space(space) => {
        let curve = match space {
          ColorSpace::LinearRgb => &TransferFunction::SRGB,
          ColorSpace::Srgb => &LINEAR_TO_SRGB,
        };

        for channel in [&mut *red, &mut *green, &mut *blue] {
          for value in channel.iter_mut() {
            *value = transfer_stage(curve, *value);
          }
        }
      }
      Self::Matrix(chain) => {
        for index in 0..len {
          [red[index], green[index], blue[index], alpha[index]] =
            chain.apply([red[index], green[index], blue[index], alpha[index]]);
        }
      }
      Self::Table(tables) => {
        for (channel, table) in [&mut *red, &mut *green, &mut *blue, &mut *alpha]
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

    for (((red, green), blue), alpha) in red
      .iter_mut()
      .zip(green.iter_mut())
      .zip(blue.iter_mut())
      .zip(alpha.iter())
    {
      *red *= *alpha;
      *green *= *alpha;
      *blue *= *alpha;
    }
  }
}

/// The sRGB `color` converted into this space, as Blink's `AdaptColorToOperatingInterpolationSpace`
/// runs the conversion filter on it.
#[cfg(feature = "svg")]
pub(crate) fn convert_color(space: ColorSpace, Color([red, green, blue, alpha]): Color) -> Color {
  match space {
    ColorSpace::Srgb => Color([red, green, blue, alpha]),
    ColorSpace::LinearRgb => {
      let [red, green, blue] = [red, green, blue]
        .map(|channel| transfer_stage(&TransferFunction::SRGB, f32::from(channel) * BYTE_TO_FLOAT));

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

//! The pointwise primitives of a filter and its color space conversions as Skia's color filters run
//! them: each in floats on unpremultiplied colors, composed so a run of them stores bytes once.

#[cfg(feature = "svg")]
mod space;

use crate::blend::unorm_to_stored_byte;
#[cfg(feature = "svg")]
use takumi_core::svg_filter::ColorSpace;
use takumi_core::{filter::ColorMatrixChain, style::TransferTable};

#[cfg(feature = "svg")]
pub(crate) use space::convert_color;
#[cfg(feature = "svg")]
use space::{LINEAR_TO_SRGB, SRGB_TO_LINEAR, space_table};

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
  /// `SkColorFilters::TableARGB`, with a channel that has no table through the identity table.
  Table(Box<[Option<TransferTable>; 4]>),
}

/// Color filters a result holds until a primitive reads its pixels, applied in order.
#[derive(Clone, Debug, Default)]
pub(crate) struct ColorFilters(Vec<ColorFilter>);

impl ColorFilters {
  pub(crate) fn push(&mut self, filter: ColorFilter) {
    self.0.push(filter);
  }

  pub(crate) fn is_empty(&self) -> bool {
    self.0.is_empty()
  }

  /// Whether the chain is as long as a result may defer, which bounds the filters every result
  /// copies when a document chains many pointwise primitives.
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
      *pixel = std::array::from_fn(|channel| unorm_to_stored_byte(self.channels[channel][index]));
    }
  }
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
          ColorSpace::LinearRgb => &SRGB_TO_LINEAR,
          ColorSpace::Srgb => &LINEAR_TO_SRGB,
        };

        for channel in [&mut *red, &mut *green, &mut *blue] {
          for value in channel.iter_mut() {
            *value = curve.evaluate(*value);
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
          for value in channel.iter_mut() {
            let byte = unorm_to_stored_byte(*value);

            *value =
              f32::from(table.map_or(byte, |table| table[usize::from(byte)])) * BYTE_TO_FLOAT;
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

#[cfg(test)]
mod tests {
  use std::array;

  use super::*;

  /// 0.3 is 76.5 of 255 in floats, which `to_unorm` rounds to the even 76 before the lookup, where
  /// rounding half up would take 77.
  #[test]
  fn a_table_lookup_rounds_its_index_with_ties_to_even() {
    let identity: TransferTable = array::from_fn(|index| index as u8);
    let mut lanes = Lanes::default();

    lanes.channels[0][0] = 0.3;
    lanes.channels[3][0] = 1.0;
    lanes.len = 1;
    ColorFilter::Table(Box::new([None, None, None, Some(identity)])).apply(&mut lanes);

    assert_eq!(lanes.channels[0][0], 76.0 * BYTE_TO_FLOAT);
  }
}

//! AVIF stills, decoded from the AV1 bitstream specification and the AVIF one.
//!
//! Film grain is left out, and files that need more than one layer are refused.
//!
//! Sources: <https://aomediacodec.github.io/av1-spec/> and <https://aomediacodec.github.io/av1-avif/>.

mod cdef;
mod container;
mod copy;
mod deblock;
mod derived;
mod header;
mod intra;
mod restore;
mod rgba;
mod symbol;
#[rustfmt::skip]
mod tables;
#[cfg(test)]
mod tests;
mod tile;
mod transform;

use container::{Container, Item, Turn};
use header::{Frame, Sequence};
use restore::Unit;

use super::{
  DecodeError, DecodeFailure as Error, DecodeResult, DetectedImageFormat, MAX_IMAGE_PIXELS,
  check_dimensions, rgba_buffer,
};
use crate::resources::image_buffer::ImageBuffer;

fn avif_error(cause: Error) -> DecodeError {
  DecodeError::format(DetectedImageFormat::Avif, cause)
}

pub(super) fn decode_avif(bytes: &[u8]) -> DecodeResult<ImageBuffer> {
  let container = Container::read(bytes).map_err(avif_error)?;
  let picture = container
    .rgba(MAX_IMAGE_PIXELS as usize)
    .map_err(avif_error)?;
  let size = (picture.width as u32, picture.height as u32);

  check_dimensions(size.0, size.1)?;
  if !picture.is_premultiplied {
    return rgba_buffer(picture.data, size);
  }
  ImageBuffer::from_premultiplied_rgba(picture.data, size.0, size.1)
    .ok_or(DecodeError::InvalidBuffer)
}

/// The size after the crop and the turns that the file asks for.
pub(super) fn avif_dimensions(bytes: &[u8]) -> DecodeResult<(u32, u32)> {
  let container = Container::read(bytes).map_err(avif_error)?;
  let (width, height) = container.size().map_err(avif_error)?;
  let size = (
    width.min(u32::MAX as usize) as u32,
    height.min(u32::MAX as usize) as u32,
  );

  check_dimensions(size.0, size.1)?;
  Ok(size)
}

/// The samples of one plane, with room around the picture for whole superblocks.
#[derive(Clone, Default)]
pub struct Plane {
  pub data: Vec<u16>,
  pub stride: usize,
  pub width: usize,
  pub height: usize,
}

impl Plane {
  fn new(width: usize, height: usize, rows: usize) -> Self {
    let stride = width.next_multiple_of(128);
    Self {
      data: vec![0; stride * rows],
      stride,
      width,
      height,
    }
  }
}

pub type Planes = [Plane; 3];

/// What the filters need to know about the blocks, for the whole picture.
struct Blocks {
  /// For each four samples of a plane, the size of the transform.
  tx: [Vec<u8>; 3],
  /// For each four luma samples, the filter levels. Empty when they are the same everywhere.
  levels: Vec<[u8; 4]>,
  segments: Vec<u8>,
  /// For each eight luma samples, whether a block there has coefficients.
  coded: Vec<bool>,
  cdef: Vec<Option<u8>>,
  /// For each four luma samples, what a copied block nearby needs to know. Empty without copied blocks.
  neighbours: Vec<copy::Neighbour>,
  units: [Vec<Unit>; 3],
  unit_count: [(usize, usize); 3],
  derived: derived::Derived,
}

impl Blocks {
  fn new(seq: &Sequence, frame: &Frame) -> Self {
    let area = frame.cols * frame.rows;
    let sub = |plane: usize| {
      if plane == 0 {
        (0, 0)
      } else {
        (seq.sub_x, seq.sub_y)
      }
    };
    let unit_count = [0, 1, 2].map(|plane| {
      if frame.restoration[plane] == header::RESTORE_NONE {
        return (0, 0);
      }
      let (sub_x, sub_y) = sub(plane);
      let size = frame.restoration_size[plane];
      (
        restore::unit_count(size, frame.upscaled_width.div_ceil(1 << sub_x)),
        restore::unit_count(size, frame.height.div_ceil(1 << sub_y)),
      )
    });
    Self {
      tx: [0, 1, 2].map(|plane| {
        let (sub_x, sub_y) = sub(plane);
        vec![
          0;
          if plane < seq.planes {
            (frame.cols >> sub_x) * (frame.rows >> sub_y)
          } else {
            0
          }
        ]
      }),
      levels: vec![
        [0; 4];
        if deblock::has_own_levels(frame) {
          area
        } else {
          0
        }
      ],
      segments: vec![0; if frame.segments.enabled { area } else { 0 }],
      coded: vec![false; area / 4],
      neighbours: vec![copy::Neighbour::default(); if frame.intra_copy { area } else { 0 }],
      cdef: vec![None; frame.cols.div_ceil(16) * frame.rows.div_ceil(16)],
      units: unit_count.map(|(cols, rows)| vec![Unit::default(); cols * rows]),
      unit_count,
      derived: derived::Derived::new(frame),
    }
  }
}

/// A decoded picture. A monochrome one has only the first plane.
pub struct Image {
  pub planes: Planes,
  pub count: usize,
  pub sub_x: usize,
  pub sub_y: usize,
  pub bit_depth: u32,
  pub full_range: bool,
  /// The numbers of the primaries, the transfer curve and the matrix.
  pub color: [u32; 3],
}

/// Decodes the first picture of an AV1 stream. `config` is the `av1C` box, or empty.
pub fn decode(data: &[u8], config: &[u8], most_pixels: usize) -> Result<Image, Error> {
  let header::Picture {
    sequence: seq,
    frame,
    tiles,
  } = header::read(data, config)?;
  let pixels = frame.upscaled_width.checked_mul(frame.height);
  if pixels.is_none_or(|pixels| pixels > most_pixels) {
    return Err(Error::TooLarge);
  }
  let sub = |plane: usize| {
    if plane == 0 {
      (0, 0)
    } else {
      (seq.sub_x, seq.sub_y)
    }
  };
  let mut planes = [0, 1, 2].map(|plane| {
    if plane >= seq.planes {
      return Plane::default();
    }
    let (sub_x, sub_y) = sub(plane);
    let (width, height) = (
      frame.width.div_ceil(1 << sub_x),
      frame.height.div_ceil(1 << sub_y),
    );
    Plane::new(
      width,
      height,
      (frame.rows * 4).next_multiple_of(128) >> sub_y,
    )
  });
  let mut blocks = Blocks::new(&seq, &frame);
  let cols = frame.tile_cols.len() - 1;
  for (index, data) in tiles.into_iter().enumerate() {
    tile::Tile::decode(
      &seq,
      &frame,
      &mut planes,
      &mut blocks,
      data,
      (index / cols, index % cols),
    )?;
  }

  deblock::filter(&seq, &frame, &mut planes, &blocks);
  let restores = frame.restoration != [header::RESTORE_NONE; 3];
  let mut before = None;
  if frame.cdef_bits.is_some() {
    let source = planes.clone();
    cdef::filter(&seq, &frame, &source, &mut planes, &blocks);
    before = Some(source);
  }
  if frame.width != frame.upscaled_width {
    planes = restore::stretch(&seq, &frame, &planes);
    before = before
      .filter(|_| restores)
      .map(|before| restore::stretch(&seq, &frame, &before));
  }
  if restores {
    let before = before.unwrap_or_else(|| planes.clone());
    restore::restore(&seq, &frame, &before, &mut planes, &blocks);
  }
  Ok(Image {
    planes,
    count: seq.planes,
    sub_x: seq.sub_x,
    sub_y: seq.sub_y,
    bit_depth: seq.bit_depth,
    full_range: seq.full_range,
    color: [seq.primaries, seq.transfer, seq.matrix],
  })
}

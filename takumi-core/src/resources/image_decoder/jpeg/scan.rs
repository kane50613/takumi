//! The scans of a JPEG, ITU T.81 Annexes F and G, into the samples of each component.

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use super::{
  header::{Component, Frame, Header, Scan, ZIGZAG},
  huffman::{BitReader, HuffmanTable},
  idct::{write_block, write_reduced},
};
use crate::resources::image_decoder::DecodeFailure;

type Block = [i16; 64];

/// The samples of one component, in whole blocks.
pub(super) struct Plane {
  pub samples: Vec<u8>,
  pub stride: usize,
  side: usize,
}

impl Plane {
  /// Writes the block at `(x, y)`, counted in blocks.
  #[inline(always)]
  fn write(&mut self, (x, y): (usize, usize), block: &Block, quant: &[u16; 64], last: usize) {
    let start = (y * self.stride + x) * self.side;
    let end = start + self.stride * (self.side - 1) + self.side;

    if let Some(out) = self.samples.get_mut(start..end) {
      if self.side == 8 {
        write_block(block, quant, out, self.stride, last);
      } else {
        write_reduced(block, quant, out, self.stride, self.side, last);
      }
    }
  }
}

/// The coefficients of one component, which a progressive JPEG refines over its scans.
struct Coefficients {
  values: Vec<i16>,
  nonzero: Vec<u64>,
  side: usize,
  columns: usize,
}

// Outside the reduced IDCT, only the zero/nonzero state affects refinement bits.
struct Band<'a> {
  values: &'a mut [i16],
  side: usize,
  nonzero: &'a mut u64,
}

impl Band<'_> {
  #[inline(always)]
  fn offset(&self, index: usize) -> Option<usize> {
    let at = place(index);
    if self.side == 8 {
      return Some(at);
    }
    let (x, y) = (at % 8, at / 8);
    (x < self.side && y < self.side).then_some(y * self.side + x)
  }

  #[inline(always)]
  fn set(&mut self, index: usize, value: i16) {
    if let Some(i) = self.offset(index) {
      self.values[i] = value;
    }
    let bit = 1u64 << index.min(63);
    *self.nonzero = (*self.nonzero & !bit) | (u64::from(value != 0) * bit);
  }

  #[inline(always)]
  fn refine(&mut self, index: usize, bits: &mut BitReader<'_>, bit: i16) {
    if bits.bit()
      && let Some(i) = self.offset(index)
    {
      let coefficient = &mut self.values[i];
      if *coefficient & bit == 0 {
        *coefficient = coefficient.wrapping_add(if *coefficient < 0 { -bit } else { bit });
      }
    }
  }
}

/// What the scans read so far hold.
pub(super) struct Picture {
  planes: Vec<Plane>,
  spectral_end: usize,
  /// Empty for a sequential JPEG, whose blocks each come whole.
  coefficients: Vec<Coefficients>,
}

/// What one block of a scan leaves for the next, until a restart marker.
#[derive(Default)]
struct Carry {
  /// The last DC coefficient of each component of the scan.
  dc: [i32; 4],
  /// The blocks left that the band ends in before their first new coefficient.
  end_of_band_run: u32,
}

impl Picture {
  pub(super) fn new(frame: &Frame, side: usize) -> Self {
    let (mcu_columns, mcu_rows) = frame.mcu_size();
    let sizes = frame
      .components
      .iter()
      .map(|c| (mcu_columns * c.horizontal, mcu_rows * c.vertical));

    Self {
      spectral_end: ZIGZAG[..64]
        .iter()
        .rposition(|&p| usize::from(p / 8) < side && usize::from(p % 8) < side)
        .unwrap_or(0),
      planes: sizes
        .clone()
        .map(|(columns, rows)| Plane {
          samples: vec![128; columns * rows * side * side],
          stride: columns * side,
          side,
        })
        .collect(),
      coefficients: sizes
        .filter(|_| frame.progressive)
        .map(|(columns, rows)| Coefficients {
          values: vec![0; columns * rows * side * side],
          nonzero: if side > 1 {
            vec![0; columns * rows]
          } else {
            Vec::new()
          },
          side,
          columns,
        })
        .collect(),
    }
  }

  // A refinement consumes a bit for each nonzero coefficient, including ones
  // outside the reduced transform. Trace those dependencies back to earlier scans.
  pub(super) fn required_scans(&self, frame: &Frame, bytes: &[u8]) -> u128 {
    if !frame.progressive || self.spectral_end == 63 {
      return u128::MAX;
    }
    if self.spectral_end == 0 {
      return 0;
    }
    let mut header = Header::default();
    let mut position = 0;
    let mut bands = Vec::new();
    while bands.len() < super::MAX_SCANS {
      let Ok(super::Stop::Scan(segment)) = header.read(bytes, &mut position) else {
        break;
      };
      let Ok(scan) = Scan::parse(frame, segment) else {
        break;
      };
      bands.push((scan.components[0].index, scan.start, scan.end, scan.high));
    }
    let mut needed = [self.spectral_end; 4];
    let mut keep = 0;
    for (i, (component, start, end, high)) in bands.into_iter().enumerate().rev() {
      if start <= needed[component] {
        keep |= 1u128 << i;
        if high != 0 {
          needed[component] = needed[component].max(end);
        }
      }
    }
    keep
  }

  /// Decodes `scan` from `bits`, as far as its data goes.
  #[optimize(speed)]
  pub(super) fn read(
    &mut self,
    header: &Header,
    scan: &Scan,
    bits: &mut BitReader<'_>,
    required: bool,
  ) -> Result<(), DecodeFailure> {
    let Some(frame) = &header.frame else {
      return Err(DecodeFailure::Malformed);
    };
    let mut dc_tables = [None; 4];
    let mut ac_tables = [None; 4];

    for (slot, component) in scan.components.iter().enumerate() {
      dc_tables[slot] = header.dc_tables[component.dc_table]
        .as_ref()
        .filter(|table| table.is_within(15));
      ac_tables[slot] = header.ac_tables[component.ac_table].as_ref();
    }

    let count = scan.components.len();
    let has_all = |tables: &[Option<&HuffmanTable>; 4]| tables.iter().flatten().count() == count;
    let needs_dc = scan.start == 0 && scan.high == 0;

    if (needs_dc && !has_all(&dc_tables)) || (scan.end > 0 && !has_all(&ac_tables)) {
      return Err(DecodeFailure::Malformed);
    }

    // Header::read skips stuffed bytes and restart markers up to the next marker.
    if !required && scan.start > self.spectral_end {
      return Ok(());
    }
    let interval = header.restart_interval;

    if !frame.progressive {
      let planes = &mut self.planes;

      walk(frame, scan, interval, bits, |bits, carry, slot, at| {
        let (Some(dc), Some(ac)) = (dc_tables[slot], ac_tables[slot]) else {
          return;
        };
        let index = scan.components[slot].index;
        let mut block = [0; 64];

        let last = read_block(
          bits,
          dc,
          ac,
          &mut carry.dc[slot],
          &mut block,
          self.spectral_end,
        );

        if let Some(quant) = &frame.components[index].quant {
          planes[index].write(at, &block, quant, last);
        }
      });
      return Ok(());
    }

    let coefficients = &mut self.coefficients;

    walk(frame, scan, interval, bits, |bits, carry, slot, (x, y)| {
      let component = &mut coefficients[scan.components[slot].index];
      let index = y * component.columns + x;
      let side = component.side;
      let len = side * side;
      let Some(values) = component.values.get_mut(index * len..(index + 1) * len) else {
        return;
      };

      match (scan.start, scan.high) {
        (0, 0) => {
          if let Some(table) = dc_tables[slot] {
            let (_, difference) = bits.symbol_and_value(table);

            carry.dc[slot] = carry.dc[slot].wrapping_add(difference);
            values[0] = (carry.dc[slot] << scan.low) as i16;
          }
        }
        (0, _) => values[0] |= i16::from(bits.bit()) << scan.low,
        (_, high) => {
          if let Some(table) = ac_tables[slot] {
            let run = &mut carry.end_of_band_run;

            let block = &mut Band {
              values,
              side,
              nonzero: &mut component.nonzero[index],
            };
            if high == 0 {
              read_band(bits, table, scan, run, block);
            } else {
              refine_band(bits, table, scan, run, block);
            }
          }
        }
      }
    });
    Ok(())
  }

  /// The samples of each component, once every scan is read.
  pub(super) fn into_planes(mut self, components: &[Component]) -> Vec<Plane> {
    for ((plane, coefficients), component) in self
      .planes
      .iter_mut()
      .zip(self.coefficients)
      .zip(components)
    {
      let Some(quant) = &component.quant else {
        continue;
      };

      let side = plane.side;
      let stride = plane.stride;
      let columns = coefficients.columns;
      let values = &coefficients.values;
      let nonzero = &coefficients.nonzero;

      #[cfg(feature = "rayon")]
      if plane.samples.len() >= 1 << 16 && stride > 0 && side > 0 {
        const BAND_BLOCK_ROWS: usize = 4;
        let block_len = side * side;
        let row_samples = stride * side;
        let row_coeffs = columns * block_len;
        plane
          .samples
          .par_chunks_mut(BAND_BLOCK_ROWS * row_samples)
          .enumerate()
          .for_each(|(band, sample_band)| {
            let start_y = band * BAND_BLOCK_ROWS;
            let block_rows = sample_band.len() / row_samples;
            let coeff_band = &values[start_y * row_coeffs..(start_y + block_rows) * row_coeffs];
            let nz_band = if side > 1 {
              &nonzero[start_y * columns..(start_y + block_rows) * columns]
            } else {
              &[]
            };
            decode_plane_band(
              sample_band,
              coeff_band,
              nz_band,
              columns,
              side,
              stride,
              quant,
            );
          });
        continue;
      }

      decode_plane_band(
        &mut plane.samples,
        values,
        nonzero,
        columns,
        side,
        stride,
        quant,
      );
    }

    self.planes
  }
}

/// Calls `read` for every block of `scan` in the order its data has them, with the index of the
/// block's component in the scan and its place in that component, until the data ends.
#[inline(always)]
fn walk<'a>(
  frame: &Frame,
  scan: &Scan,
  restart_interval: usize,
  bits: &mut BitReader<'a>,
  mut read: impl FnMut(&mut BitReader<'a>, &mut Carry, usize, (usize, usize)),
) {
  let sampling: Vec<(usize, usize)> = scan
    .components
    .iter()
    .map(|c| &frame.components[c.index])
    .map(|c| (c.horizontal, c.vertical))
    .collect();
  // A scan of one component holds only the blocks that show, in rows of their own.
  let (sampling, (columns, rows)) = match scan.components.as_slice() {
    [only] => {
      let (width, height) = frame.sample_size(&frame.components[only.index]);

      (vec![(1, 1)], (width.div_ceil(8), height.div_ceil(8)))
    }
    _ => (sampling, frame.mcu_size()),
  };
  let mut carry = Carry::default();
  let mut until_restart = restart_interval;

  for row in 0..rows {
    for column in 0..columns {
      if restart_interval > 0 {
        if until_restart == 0 {
          if !bits.restart() {
            return;
          }
          carry = Carry::default();
          until_restart = restart_interval;
        }
        until_restart -= 1;
      }
      if bits.exhausted {
        if restart_interval == 0 {
          return;
        }
        continue;
      }

      for (slot, &(horizontal, vertical)) in sampling.iter().enumerate() {
        for y in 0..vertical {
          for x in 0..horizontal {
            let at = (column * horizontal + x, row * vertical + y);

            read(bits, &mut carry, slot, at);
          }
        }
      }
    }
  }
}

/// The place in its block of the `index`th coefficient of a zigzag scan.
#[inline(always)]
fn place(index: usize) -> usize {
  usize::from(ZIGZAG[index] & 63)
}

/// Reads a whole block and returns its last nonzero zigzag index, or zero for DC alone.
#[inline(always)]
fn read_block(
  bits: &mut BitReader<'_>,
  dc_table: &HuffmanTable,
  ac_table: &HuffmanTable,
  dc: &mut i32,
  block: &mut Block,
  spectral_end: usize,
) -> usize {
  let (_, difference) = bits.symbol_and_value(dc_table);

  *dc = dc.wrapping_add(difference);
  block[0] = *dc as i16;

  bits.read_ac(ac_table, block, spectral_end)
}

/// The first pass over a band, T.81 G.1.2.2.
#[inline(always)]
fn read_band(
  bits: &mut BitReader<'_>,
  table: &HuffmanTable,
  scan: &Scan,
  end_of_band_run: &mut u32,
  block: &mut Band<'_>,
) {
  if *end_of_band_run > 0 {
    *end_of_band_run -= 1;
    return;
  }

  let mut index = scan.start;

  while index <= scan.end {
    let (symbol, value) = bits.symbol_and_value(table);
    let run = symbol >> 4;

    if symbol & 15 == 0 {
      if run < 15 {
        *end_of_band_run = read_run(bits, run) - 1;
        break;
      }
      index += 16;
      continue;
    }
    index += usize::from(run);
    block.set(index, (value << scan.low) as i16);
    index += 1;
  }
}

/// The blocks an end-of-band symbol with `run` covers, this one included.
#[inline(always)]
fn read_run(bits: &mut BitReader<'_>, run: u8) -> u32 {
  let extra = if run == 0 { 0 } else { bits.bits(run.into()) };

  (1 << run) + extra as u32
}

/// A later pass over a band, T.81 G.1.2.3, which adds one bit to each coefficient.
#[inline(always)]
fn refine_band(
  bits: &mut BitReader<'_>,
  table: &HuffmanTable,
  scan: &Scan,
  end_of_band_run: &mut u32,
  block: &mut Band<'_>,
) {
  let bit = 1i16 << scan.low;
  let mut remaining = *block.nonzero & (u64::MAX << scan.start) & (u64::MAX >> (63 - scan.end));

  let mut index = scan.start;

  while *end_of_band_run == 0 && index <= scan.end {
    // The value of a new coefficient is one bit, its sign.
    let (symbol, value) = bits.symbol_and_value(table);
    let (run, size) = (symbol >> 4, symbol & 15);

    if size == 0 && run < 15 {
      *end_of_band_run = read_run(bits, run);
      break;
    }

    let new = (value.signum() as i16) << scan.low;

    // Each occupied position consumes a refinement bit but does not count toward the run.
    index += usize::from(run);
    while remaining != 0 && remaining.trailing_zeros() as usize <= index {
      block.refine(remaining.trailing_zeros() as usize, bits, bit);
      remaining &= remaining - 1;
      index += 1;
    }
    if index <= scan.end {
      block.set(index, new);
    }
    index += 1;
  }

  if *end_of_band_run > 0 {
    while remaining != 0 {
      block.refine(remaining.trailing_zeros() as usize, bits, bit);
      remaining &= remaining - 1;
    }
    *end_of_band_run -= 1;
  }
}

#[cfg_attr(not(target_arch = "wasm32"), optimize(speed))]
fn decode_plane_band(
  samples: &mut [u8],
  coeffs: &[i16],
  nonzero: &[u64],
  columns: usize,
  side: usize,
  stride: usize,
  quant: &[u16; 64],
) {
  let block_len = side * side;
  let row_samples = stride * side;
  let row_coeffs = columns * block_len;

  for (local_y, (sample_row, coeff_row)) in samples
    .chunks_exact_mut(row_samples)
    .zip(coeffs.chunks_exact(row_coeffs))
    .enumerate()
  {
    for (x, values) in coeff_row.chunks_exact(block_len).enumerate() {
      let mut tmp = [0; 64];
      let block = if let Some(full) = values.first_chunk::<64>() {
        full
      } else {
        for (out, row) in tmp
          .as_chunks_mut::<8>()
          .0
          .iter_mut()
          .zip(values.chunks_exact(side))
        {
          out[..side].copy_from_slice(row);
        }
        &tmp
      };
      let last = if side > 1 {
        63 - nonzero[local_y * columns + x].max(1).leading_zeros() as usize
      } else {
        0
      };
      let start = x * side;
      let end = start + stride * (side - 1) + side;
      if let Some(out) = sample_row.get_mut(start..end) {
        if side == 8 {
          write_block(block, quant, out, stride, last);
        } else {
          write_reduced(block, quant, out, stride, side, last);
        }
      }
    }
  }
}

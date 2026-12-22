//! JPEG images of 8-bit samples in Huffman-coded scans, sequential and progressive, as the
//! [specification](https://www.w3.org/Graphics/JPEG/itu-t81.pdf) describes them.

use std::num::Wrapping;

use crate::resources::image_decoder::DecodeFailure::{
  self, Malformed, TooLarge, Truncated, Unsupported,
};

/// The place in a block, by rows, of each coefficient in the order scans give them.
pub(super) const ZIGZAG: [u8; 64] = [
  0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
  13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52,
  45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The most scans read, as each one of a small file can pass over a large image.
const MAX_SCANS: usize = 100;

/// The bits of a code that index its table.
const TABLE_BITS: u32 = 9;

type Block = [i16; 64];

/// The place of the coefficient at `index`. Only damaged data gives one past the block.
#[inline]
fn place_of(index: usize) -> usize {
  usize::from(ZIGZAG[index & 63] & 63)
}

/// What the components of an image hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorModel {
  Luma,
  YCbCr,
  Rgb,
  /// Inverted CMYK, as Adobe's software writes it.
  Cmyk,
  /// Inverted CMYK whose first three components are YCbCr.
  Ycck,
}

/// A JPEG image whose headers have been read up to its first scan.
pub struct JpegReader<'a> {
  pub width: u32,
  pub height: u32,
  pub color: ColorModel,
  input: &'a [u8],
  position: usize,
  progressive: bool,
  quantization: [Option<[u16; 64]>; 4],
  dc_codes: [Option<Code>; 4],
  ac_codes: [Option<Code>; 4],
  restart_interval: usize,
  is_jfif: bool,
  adobe_transform: Option<u8>,
  icc_chunks: Vec<&'a [u8]>,
  components: Vec<Component>,
  /// The most blocks a component has across and down in a unit of an interleaved scan.
  unit: (usize, usize),
  scan: Scan,
}

#[derive(Default)]
struct Component {
  id: u8,
  /// The blocks across and down in a unit of an interleaved scan.
  blocks_per_unit: (usize, usize),
  quantization_index: usize,
  /// The table in place at the first scan of the component.
  quantization: Option<[u16; 64]>,
  dc_code: usize,
  ac_code: usize,
  /// The blocks in a row of whole units.
  columns: usize,
  blocks: Vec<Block>,
  /// The rows of samples of one row of units, after the last row of the one above.
  samples: Vec<u8>,
}

#[derive(Default)]
struct Scan {
  components: Vec<usize>,
  /// The first and last coefficient the scan gives.
  band: (usize, usize),
  refines: bool,
  shift: u32,
}

impl<'a> JpegReader<'a> {
  pub fn new(input: &'a [u8]) -> Result<Self, DecodeFailure> {
    if !input.starts_with(&[0xFF, 0xD8]) {
      return Err(Malformed);
    }

    let mut reader = Self {
      width: 0,
      height: 0,
      color: ColorModel::Luma,
      input,
      position: 2,
      progressive: false,
      quantization: [None; 4],
      dc_codes: [const { None }; 4],
      ac_codes: [const { None }; 4],
      restart_interval: 0,
      is_jfif: false,
      adobe_transform: None,
      icc_chunks: Vec::new(),
      components: Vec::new(),
      unit: (1, 1),
      scan: Scan::default(),
    };

    if !reader.read_to_scan()? {
      return Err(Malformed);
    }
    reader.color = reader.color_model()?;
    Ok(reader)
  }

  /// The ICC profile, `None` when a part of it is missing.
  pub fn icc_profile(&self) -> Option<Vec<u8>> {
    let mut chunks = self.icc_chunks.clone();

    chunks.sort_unstable_by_key(|chunk| chunk[0]);

    let complete = chunks.iter().enumerate().all(|(index, chunk)| {
      usize::from(chunk[0]) == index + 1 && usize::from(chunk[1]) == chunks.len()
    });

    (complete && !chunks.is_empty()).then(|| {
      chunks
        .iter()
        .flat_map(|chunk| &chunk[2..])
        .copied()
        .collect()
    })
  }

  /// Reads segments up to the start of the next scan, `false` when the image ends first.
  fn read_to_scan(&mut self) -> Result<bool, DecodeFailure> {
    loop {
      let (marker, data) = self.next_segment()?;

      match marker {
        0xC0..=0xC2 => self.read_frame(marker == 0xC2, data)?,
        0xC4 => self.read_codes(data)?,
        0xC3 | 0xC5..=0xCF => return Err(Unsupported),
        0xD9 => return Ok(false),
        0xDA => {
          self.read_scan_header(data).ok_or(Malformed)?;
          return Ok(true);
        }
        0xDB => self.read_quantization(data).ok_or(Malformed)?,
        0xDD => {
          let &interval = data.first_chunk().ok_or(Malformed)?;

          self.restart_interval = usize::from(u16::from_be_bytes(interval));
        }
        // A shorter one is not the marker that JFIF describes, and libjpeg passes over it.
        0xE0 if data.len() >= 14 && data.starts_with(b"JFIF\0") => self.is_jfif = true,
        0xE2 => {
          if let Some(chunk) = data.strip_prefix(b"ICC_PROFILE\0")
            && chunk.len() >= 2
          {
            self.icc_chunks.push(chunk);
          }
        }
        0xEE if data.starts_with(b"Adobe") => self.adobe_transform = data.get(11).copied(),
        _ => {}
      }
    }
  }

  /// The marker of the next segment and what follows its length, past any bytes before it.
  fn next_segment(&mut self) -> Result<(u8, &'a [u8]), DecodeFailure> {
    loop {
      let marker = next_marker(self.input, self.position).ok_or(Truncated)?;

      self.position = marker + 1;

      let marker = self.input[marker];

      match marker {
        0x01 | 0xD0..=0xD8 => {}
        0xD9 => return Ok((marker, &[])),
        _ => {
          let rest = &self.input[self.position..];
          let length = usize::from(u16::from_be_bytes(*rest.first_chunk().ok_or(Truncated)?));
          let data = rest.get(..length).ok_or(Truncated)?;

          self.position += length;
          return Ok((marker, data.get(2..).ok_or(Malformed)?));
        }
      }
    }
  }

  fn read_frame(&mut self, progressive: bool, data: &[u8]) -> Result<(), DecodeFailure> {
    let (&[precision, h0, h1, w0, w1, count], components) =
      data.split_first_chunk().ok_or(Malformed)?;

    if precision != 8 {
      return Err(Unsupported);
    }

    let height = u32::from(u16::from_be_bytes([h0, h1]));
    let width = u32::from(u16::from_be_bytes([w0, w1]));

    // A second frame changes nothing, as the scans before it still give an image.
    if !self.components.is_empty()
      || width == 0
      || height == 0
      || components.len() != 3 * usize::from(count)
    {
      return Err(Malformed);
    }
    (self.width, self.height) = (width, height);
    self.progressive = progressive;

    for &[id, sampling, quantization_index] in components.as_chunks().0 {
      // The samples of a lone component are the image's, whatever share of a unit they claim.
      let sampling = if count == 1 { 0x11 } else { sampling };
      let blocks_per_unit = (usize::from(sampling >> 4), usize::from(sampling & 15));

      if !matches!(blocks_per_unit, (1..=4, 1..=4)) || quantization_index > 3 {
        return Err(Malformed);
      }
      self.unit.0 = self.unit.0.max(blocks_per_unit.0);
      self.unit.1 = self.unit.1.max(blocks_per_unit.1);
      self.components.push(Component {
        id,
        blocks_per_unit,
        quantization_index: usize::from(quantization_index),
        ..Component::default()
      });
    }

    let (columns, _) = self.units();

    for component in &mut self.components {
      component.columns = columns * component.blocks_per_unit.0;
    }
    Ok(())
  }

  /// The units of an interleaved scan across and down the image.
  fn units(&self) -> (usize, usize) {
    (
      (self.width as usize).div_ceil(8 * self.unit.0),
      (self.height as usize).div_ceil(8 * self.unit.1),
    )
  }

  /// Decided as libjpeg does it, by the JFIF marker, then Adobe's, then the names of components.
  fn color_model(&self) -> Result<ColorModel, DecodeFailure> {
    match (self.components.len(), self.adobe_transform) {
      (1, _) => Ok(ColorModel::Luma),
      (3, _) if self.is_jfif => Ok(ColorModel::YCbCr),
      (3, Some(0)) => Ok(ColorModel::Rgb),
      (3, None)
        if self
          .components
          .iter()
          .map(|component| component.id)
          .eq(*b"RGB") =>
      {
        Ok(ColorModel::Rgb)
      }
      (3, _) => Ok(ColorModel::YCbCr),
      (4, None | Some(0)) => Ok(ColorModel::Cmyk),
      (4, _) => Ok(ColorModel::Ycck),
      _ => Err(Unsupported),
    }
  }

  fn read_quantization(&mut self, mut data: &[u8]) -> Option<()> {
    while let Some((&header, rest)) = data.split_first() {
      let wide = header >> 4 == 1;
      let (values, rest) = rest.split_at_checked(64 << usize::from(wide))?;
      let mut table = [0; 64];

      for (index, &place) in ZIGZAG.iter().enumerate() {
        table[usize::from(place)] = if wide {
          u16::from_be_bytes([values[2 * index], values[2 * index + 1]])
        } else {
          u16::from(values[index])
        };
      }
      *self.quantization.get_mut(usize::from(header & 15))? = Some(table);
      data = rest;
    }
    Some(())
  }

  fn read_codes(&mut self, mut data: &[u8]) -> Result<(), DecodeFailure> {
    while let Some((&header, rest)) = data.split_first() {
      let (counts, rest) = rest.split_first_chunk().ok_or(Malformed)?;
      let total = counts.iter().map(|&count| usize::from(count)).sum();
      let (symbols, rest) = rest.split_at_checked(total).ok_or(Malformed)?;
      let codes = match header >> 4 {
        0 => &mut self.dc_codes,
        1 => &mut self.ac_codes,
        _ => return Err(Malformed),
      };

      *codes.get_mut(usize::from(header & 15)).ok_or(Malformed)? =
        Some(Code::new(counts, symbols).ok_or(Malformed)?);
      data = rest;
    }
    Ok(())
  }

  fn read_scan_header(&mut self, data: &[u8]) -> Option<()> {
    let (&count, rest) = data.split_first()?;
    let (components, rest) = rest.split_at_checked(2 * usize::from(count))?;
    let &[first, last, approximation] = rest.first_chunk()?;

    self.scan = Scan {
      components: Vec::new(),
      band: if self.progressive {
        (usize::from(first), usize::from(last))
      } else {
        (0, 63)
      },
      refines: self.progressive && approximation >> 4 != 0,
      shift: if self.progressive {
        u32::from(approximation & 15)
      } else {
        0
      },
    };

    for &[id, codes] in components.as_chunks().0 {
      let index = self
        .components
        .iter()
        .position(|component| component.id == id)?;
      let component = &mut self.components[index];

      if self.scan.components.contains(&index) {
        return None;
      }
      component.dc_code = usize::from(codes >> 4) & 3;
      component.ac_code = usize::from(codes & 3);
      for (is_ac, codes, index) in [
        (false, &mut self.dc_codes, component.dc_code),
        (true, &mut self.ac_codes, component.ac_code),
      ] {
        if codes[index].is_none() {
          codes[index] =
            standard_code(is_ac, index).and_then(|(counts, symbols)| Code::new(&counts, &symbols));
        }
      }
      if component.quantization.is_none() {
        component.quantization = self.quantization[component.quantization_index];
      }
      self.scan.components.push(index);
    }

    let (first, last) = self.scan.band;
    let has_valid_band = first <= last
      && last < 64
      && (!self.progressive || (first == 0) == (last == 0) && (first == 0 || count == 1));

    (count > 0 && self.scan.shift < 14 && has_valid_band).then_some(())
  }

  /// Reads the image as rows of RGBA. Where its data is damaged or missing, it is gray.
  pub fn read_rgba(mut self) -> Result<Vec<u8>, DecodeFailure> {
    let (_, rows) = self.units();
    let in_one_scan = !self.progressive && self.scan.components.len() == self.components.len();
    let rows_held = if in_one_scan { 1 } else { rows };

    for component in &mut self.components {
      let blocks = component.columns * component.blocks_per_unit.1;

      component.blocks = vec![[0; 64]; blocks * rows_held];
      component.samples = vec![0; component.columns * 8 * (8 * component.blocks_per_unit.1 + 1)];
    }

    if !in_one_scan {
      self.read_scans()?;
    }

    let mut entropy = self.entropy();
    let mut output = vec![0; self.width as usize * self.height as usize * 4];
    let mut lines = Lines::new(&self);

    for row in 0..rows {
      if in_one_scan {
        for component in &mut self.components {
          component.blocks.fill([0; 64]);
        }
        self.read_units(&mut entropy, 1)?;
      }
      for component in &mut self.components {
        component.transform(if in_one_scan { 0 } else { row }, row > 0);
      }
      lines.convert(&self, row, &mut output);
    }
    Ok(output)
  }

  fn entropy(&self) -> Entropy<'a> {
    Entropy {
      bits: Bits::new(self.input, self.position),
      units_to_restart: self.restart_interval,
      is_damaged: false,
      predictions: [0; 4],
      blocks_to_skip: 0,
    }
  }

  fn read_scans(&mut self) -> Result<(), DecodeFailure> {
    for _ in 0..MAX_SCANS {
      let mut entropy = self.entropy();
      let rows = match self.scan.components[..] {
        [index] => {
          let down = self.components[index].blocks_per_unit.1;

          (self.height as usize * down).div_ceil(8 * self.unit.1)
        }
        _ => self.units().1,
      };

      self.read_units(&mut entropy, rows)?;
      self.position = entropy.bits.position;

      match self.read_to_scan() {
        Ok(true) => {}
        // Past damage, the scans so far still give the image, if a rough one.
        Ok(false) | Err(_) => return Ok(()),
      }
    }
    Err(TooLarge)
  }

  /// Reads the next `rows` rows of the scan's units into the blocks from the first on.
  fn read_units(&mut self, entropy: &mut Entropy<'_>, rows: usize) -> Result<(), DecodeFailure> {
    let scan = &self.scan;
    let (unit_columns, _) = self.units();
    let is_interleaved = scan.components.len() > 1 || self.components.len() == 1;
    let columns = if is_interleaved {
      unit_columns
    } else {
      let across = self.components[scan.components[0]].blocks_per_unit.0;

      (self.width as usize * across).div_ceil(8 * self.unit.0)
    };

    for row in 0..rows {
      for column in 0..columns {
        if self.restart_interval > 0 {
          if entropy.units_to_restart == 0 {
            entropy.restart();
            entropy.units_to_restart = self.restart_interval;
          }
          entropy.units_to_restart -= 1;
        }
        if entropy.is_damaged {
          continue;
        }

        for &index in &scan.components {
          let component = &mut self.components[index];
          let (across, down) = if is_interleaved {
            component.blocks_per_unit
          } else {
            (1, 1)
          };
          let dc_code = self.dc_codes[component.dc_code].as_ref();
          let ac_code = self.ac_codes[component.ac_code].as_ref();

          for y in 0..down {
            for x in 0..across {
              let place = (row * down + y) * component.columns + column * across + x;
              let block = &mut component.blocks[place];
              let prediction = &mut entropy.predictions[index];
              let read = if !self.progressive {
                entropy.bits.read_block(
                  dc_code.ok_or(Malformed)?,
                  ac_code.ok_or(Malformed)?,
                  block,
                  prediction,
                )
              } else if scan.band.0 == 0 {
                entropy
                  .bits
                  .read_dc(scan, dc_code, &mut block[0], prediction)
              } else {
                entropy.read_band(scan, ac_code.ok_or(Malformed)?, block)
              };

              entropy.is_damaged |= read.is_none() || entropy.bits.has_overrun();
            }
          }
        }
      }
    }
    Ok(())
  }
}

/// The place of the byte that names the next marker from `position` on.
fn next_marker(input: &[u8], position: usize) -> Option<usize> {
  let pairs = input.get(position..)?.windows(2);

  pairs
    .into_iter()
    .position(|pair| pair[0] == 0xFF && !matches!(pair[1], 0 | 0xFF))
    .map(|offset| position + offset + 1)
}

/// The state a scan's data is read in.
struct Entropy<'a> {
  bits: Bits<'a>,
  units_to_restart: usize,
  /// Whether nothing more can be read up to the next restart.
  is_damaged: bool,
  predictions: [i32; 4],
  /// The blocks whose band has ended already.
  blocks_to_skip: u32,
}

impl Entropy<'_> {
  /// Continues after the next restart marker, when that is the marker that comes next. Otherwise
  /// stays at the marker or the end, so that no later call searches the same bytes.
  fn restart(&mut self) {
    let input = self.bits.input;

    match next_marker(input, self.bits.position) {
      Some(marker) if matches!(input[marker], 0xD0..=0xD7) => {
        self.bits = Bits::new(input, marker + 1);
        self.is_damaged = false;
        self.predictions = [0; 4];
        self.blocks_to_skip = 0;
      }
      other => {
        self.bits.position = other.map_or(input.len(), |marker| marker - 1);
        self.is_damaged = true;
      }
    }
  }

  /// Reads a progressive scan's coefficients of a block past the first.
  fn read_band(&mut self, scan: &Scan, code: &Code, block: &mut Block) -> Option<()> {
    let (mut place, last) = scan.band;
    let unit = 1 << scan.shift;

    while self.blocks_to_skip == 0 && place <= last {
      let (mut zeros, value) = self.bits.read_coefficient(code)?;

      if value == 0 && zeros < 15 {
        self.blocks_to_skip = (1 << zeros) + self.bits.take(zeros);
      } else if scan.refines {
        while place <= last {
          let coefficient = &mut block[place_of(place)];

          place += 1;
          if *coefficient != 0 {
            self.bits.refine(coefficient, unit);
          } else if zeros == 0 {
            *coefficient = value.wrapping_mul(unit);
            break;
          } else {
            zeros -= 1;
          }
        }
      } else {
        place += zeros as usize;
        block[place_of(place)] = value.wrapping_mul(unit);
        place += 1;
      }
    }

    if self.blocks_to_skip > 0 {
      self.blocks_to_skip -= 1;
      while scan.refines && place <= last {
        let coefficient = &mut block[place_of(place)];

        place += 1;
        if *coefficient != 0 {
          self.bits.refine(coefficient, unit);
        }
      }
    }
    Some(())
  }
}

/// A scan's data from the most significant bit on. Past its end come zeros.
#[derive(Clone, Copy)]
struct Bits<'a> {
  input: &'a [u8],
  position: usize,
  /// The next bits, from the top.
  ahead: u64,
  count: u32,
  /// How many of the bits ahead lie past the end.
  padding: u32,
}

impl<'a> Bits<'a> {
  fn new(input: &'a [u8], position: usize) -> Self {
    Self {
      input,
      position,
      ahead: 0,
      count: 0,
      padding: 0,
    }
  }

  /// Holds at least 32 bits ahead, the most a coefficient takes.
  #[inline]
  fn refill(&mut self) {
    if self.count >= 32 {
      return;
    }

    if let Some(&bytes) = self
      .input
      .get(self.position..)
      .and_then(<[u8]>::first_chunk)
    {
      let word = u64::from_be_bytes(bytes);

      // No byte is 0xFF, which only a marker or an escaped data byte starts with.
      if (!word).wrapping_sub(0x0101_0101_0101_0101) & word & 0x8080_8080_8080_8080 == 0 {
        let taken = (63 - self.count) / 8;

        // The bits past the count are those the next refill puts there again.
        self.ahead |= word >> self.count;
        self.count += taken * 8;
        self.position += taken as usize;
        return;
      }
    }
    *self = self.refilled_by_bytes();
  }

  #[cold]
  #[inline(never)]
  fn refilled_by_bytes(mut self) -> Self {
    while self.count <= 56 {
      let byte = match self.input.get(self.position..) {
        Some([0xFF, 0, ..]) => {
          self.position += 2;
          0xFF
        }
        Some([0xFF, ..] | []) | None => {
          self.padding += 8;
          0
        }
        Some(&[byte, ..]) => {
          self.position += 1;
          byte
        }
      };

      self.ahead |= u64::from(byte) << (56 - self.count);
      self.count += 8;
    }
    self
  }

  fn has_overrun(&self) -> bool {
    self.count < self.padding
  }

  /// The next `count` bits, at most 16.
  #[inline]
  fn take(&mut self, count: u32) -> u32 {
    let bits = (self.ahead >> 48) as u32 >> (16 - count);

    self.skip(count);
    bits
  }

  #[inline]
  fn skip(&mut self, count: u32) {
    self.ahead <<= count;
    self.count -= count;
  }

  /// The zeros before the next coefficient and its value, which is 0 when the block or 16 zeros end.
  #[inline(always)]
  fn read_coefficient(&mut self, code: &Code) -> Option<(u32, i16)> {
    self.refill();

    let mut entry = code.table[(self.ahead >> (64 - TABLE_BITS)) as usize];

    if entry == 0 {
      entry = code.long_entry((self.ahead >> 48) as u32)?;
    }
    self.skip(entry & 0xFF);

    let size = entry >> 12 & 15;
    let value = if size == 0 {
      (entry >> 16) as i16
    } else {
      extend(self.take(size), size)
    };

    Some((entry >> 8 & 15, value))
  }

  /// Reads a block of a sequential scan.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn read_block(
    &mut self,
    dc_code: &Code,
    ac_code: &Code,
    block: &mut Block,
    prediction: &mut i32,
  ) -> Option<()> {
    let mut bits = *self;
    let (_, difference) = bits.read_coefficient(dc_code)?;
    let mut place = 1;

    *prediction = prediction.wrapping_add(i32::from(difference));
    block[0] = *prediction as i16;

    while place < 64 {
      let (zeros, value) = bits.read_coefficient(ac_code)?;

      if value == 0 && zeros < 15 {
        break;
      }
      place += zeros as usize;
      block[place_of(place)] = value;
      place += 1;
    }
    *self = bits;
    Some(())
  }

  /// Reads a progressive scan's first coefficient of a block.
  fn read_dc(
    &mut self,
    scan: &Scan,
    code: Option<&Code>,
    coefficient: &mut i16,
    prediction: &mut i32,
  ) -> Option<()> {
    if scan.refines {
      self.refill();
      *coefficient |= (self.take(1) << scan.shift) as i16;
    } else {
      let (_, difference) = self.read_coefficient(code?)?;

      *prediction = prediction.wrapping_add(i32::from(difference));
      *coefficient = (*prediction << scan.shift) as i16;
    }
    Some(())
  }

  /// Reads the next bit of a coefficient that is not zero.
  #[inline]
  fn refine(&mut self, coefficient: &mut i16, unit: i16) {
    self.refill();
    if self.take(1) == 1 && *coefficient & unit == 0 {
      *coefficient = coefficient.wrapping_add(coefficient.signum() * unit);
    }
  }
}

/// The value of `size` bits, whose lower half stands for negative numbers.
#[inline]
fn extend(bits: u32, size: u32) -> i16 {
  let value = bits as i32;

  (if value < 1 << (size - 1) {
    value - (1 << size) + 1
  } else {
    value
  }) as i16
}

/// A Huffman code whose symbols give the zeros before a coefficient and the bits of its value.
struct Code {
  /// What each run of [`TABLE_BITS`] bits starts with, 0 when the code is longer. From the lowest
  /// bit, 8 bits count the bits to skip, 4 the zeros and 4 the bits of the value still to read. The
  /// upper 16 are the value, when it was within the run.
  table: Box<[u32; 1 << TABLE_BITS]>,
  /// The first 16-bit number past the codes of each length, from 1 bit on.
  limits: [u32; 16],
  /// What a code of each length is off from the place of its symbol.
  offsets: [i32; 16],
  symbols: Vec<u8>,
}

impl Code {
  fn new(counts: &[u8; 16], symbols: &[u8]) -> Option<Self> {
    let mut code = Self {
      table: Box::new([0; 1 << TABLE_BITS]),
      limits: [0; 16],
      offsets: [0; 16],
      symbols: symbols.to_vec(),
    };
    let mut next = 0;
    let mut place = 0;

    for (index, &count) in counts.iter().enumerate() {
      let length = index as u32 + 1;

      code.offsets[index] = place - next as i32;
      next += u32::from(count);
      place += i32::from(count);
      if next > 1 << length {
        return None;
      }
      code.limits[index] = next << (16 - length);
      next <<= 1;
    }

    for start in 0..1 << TABLE_BITS {
      let bits = start << (16 - TABLE_BITS);

      let Some(entry) = code.long_entry(bits) else {
        continue;
      };
      let length = entry & 0xFF;
      let size = entry >> 12 & 15;

      if length + size <= TABLE_BITS {
        let value = if size == 0 {
          0
        } else {
          extend((bits << length & 0xFFFF) >> (16 - size), size)
        };

        code.table[start as usize] =
          u32::from(value as u16) << 16 | entry & 0xF00 | (length + size);
      } else if length <= TABLE_BITS {
        code.table[start as usize] = entry;
      }
    }
    Some(code)
  }

  /// The table's entry for the code that starts the 16 bits given, with the value still to read.
  #[inline(never)]
  fn long_entry(&self, bits: u32) -> Option<u32> {
    let index = self.limits.iter().position(|&limit| bits < limit)?;
    let place = (bits >> (15 - index)) as i32 + self.offsets[index];
    let symbol = u32::from(*self.symbols.get(place as usize)?);

    Some((symbol & 15) << 12 | (symbol >> 4) << 8 | (index as u32 + 1))
  }
}

/// How many codes of each length the specification suggests, and their symbols.
pub(super) fn standard_code(is_ac: bool, index: usize) -> Option<([u8; 16], Vec<u8>)> {
  let (counts, first): ([u8; 16], &[u8]) = match (is_ac, index) {
    (false, 0) => ([0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], &[]),
    (false, 1) => ([0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0], &[]),
    (true, 0) => (
      [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125],
      &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61,
        0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52,
        0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82,
      ],
    ),
    (true, 1) => (
      [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119],
      &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61,
        0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33,
        0x52, 0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1,
      ],
    ),
    _ => return None,
  };
  let mut symbols = first.to_vec();

  if is_ac {
    symbols
      .extend((0..=255).filter(|symbol| matches!(symbol & 15, 1..=10) && !first.contains(symbol)));
  } else {
    symbols.extend(0..12);
  }
  Some((counts, symbols))
}

impl Component {
  /// Turns a row of units into samples, keeping the last row of those above.
  fn transform(&mut self, unit_row: usize, keeps_last_row: bool) {
    let stride = self.columns * 8;
    let down = self.blocks_per_unit.1;
    let blocks = &self.blocks[unit_row * down * self.columns..][..down * self.columns];
    let quantization = self.quantization.unwrap_or([0; 64]);

    if keeps_last_row {
      self.samples.copy_within(8 * down * stride.., 0);
    }

    for (row, blocks) in blocks.chunks_exact(self.columns).enumerate() {
      let samples = &mut self.samples[(8 * row + 1) * stride..][..8 * stride];

      for (column, block) in blocks.iter().enumerate() {
        transform(block, &quantization, &mut samples[8 * column..], stride);
      }
    }
  }
}

type Lanes = [Wrapping<i32>; 8];

/// Writes a block's 8 rows of 8 samples at the start of each `stride` samples.
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn transform(block: &Block, quantization: &[u16; 64], samples: &mut [u8], stride: usize) {
  if block[1..].iter().all(|&value| value == 0) {
    let level = i32::from(block[0]).wrapping_mul(i32::from(quantization[0]));
    let level = (level.wrapping_add(4 + 1024) >> 3).clamp(0, 255) as u8;

    write_block(&[[level; 8]; 8], samples, stride);
    return;
  }

  let mut rows = [[Wrapping(0); 8]; 8];

  for (row, (block, quantization)) in rows.iter_mut().zip(
    block
      .as_chunks::<8>()
      .0
      .iter()
      .zip(quantization.as_chunks::<8>().0),
  ) {
    for x in 0..8 {
      row[x] = Wrapping(i32::from(block[x])) * Wrapping(i32::from(quantization[x]));
    }
  }
  transform_columns::<10>(&mut rows, 512);
  rows = transposed(&rows);
  transform_columns::<17>(&mut rows, 512 + 65536 + (128 << 17));
  rows = transposed(&rows);

  let mut output = [[0; 8]; 8];

  for (output, row) in output.iter_mut().zip(&rows) {
    for (sample, value) in output.iter_mut().zip(row) {
      *sample = value.0.clamp(0, 255) as u8;
    }
  }
  write_block(&output, samples, stride);
}

#[inline(always)]
fn write_block(block: &[[u8; 8]; 8], samples: &mut [u8], stride: usize) {
  for (y, row) in block.iter().enumerate() {
    if let Some(output) = samples
      .get_mut(y * stride..)
      .and_then(<[u8]>::first_chunk_mut)
    {
      *output = *row;
    }
  }
}

#[inline(always)]
fn transposed(rows: &[Lanes; 8]) -> [Lanes; 8] {
  std::array::from_fn(|y| std::array::from_fn(|x| rows[x][y]))
}

/// The inverse cosine transform of each column, with 12 bits of fraction, as
/// [stb_image](https://github.com/nothings/stb/blob/master/stb_image.h) computes it.
#[inline(always)]
fn transform_columns<const SHIFT: usize>(rows: &mut [Lanes; 8], bias: i32) {
  let bias = Wrapping(bias);
  let [r0, r1, r2, r3, r4, r5, r6, r7] = rows;

  // Without a loop inside it, this one vectorizes.
  for x in 0..8 {
    let shared = (r2[x] + r6[x]) * Wrapping(2217);
    let low = shared + r6[x] * Wrapping(-7567);
    let high = shared + r2[x] * Wrapping(3135);
    let sum = ((r0[x] + r4[x]) << 12) + bias;
    let difference = ((r0[x] - r4[x]) << 12) + bias;
    let (e0, e1, e2, e3) = (sum + high, difference + low, difference - low, sum - high);

    let (s1, s3, s5, s7) = (r1[x], r3[x], r5[x], r7[x]);
    let shared = (s7 + s3 + s5 + s1) * Wrapping(4816);
    let outer = shared + (s7 + s1) * Wrapping(-3685);
    let inner = shared + (s5 + s3) * Wrapping(-10497);
    let third = (s7 + s3) * Wrapping(-8034);
    let first = (s5 + s1) * Wrapping(-1597);
    let o0 = s1 * Wrapping(6149) + outer + first;
    let o1 = s3 * Wrapping(12586) + inner + third;
    let o2 = s5 * Wrapping(8410) + inner + first;
    let o3 = s7 * Wrapping(1223) + outer + third;

    r0[x] = (e0 + o0) >> SHIFT;
    r1[x] = (e1 + o1) >> SHIFT;
    r2[x] = (e2 + o2) >> SHIFT;
    r3[x] = (e3 + o3) >> SHIFT;
    r4[x] = (e3 - o3) >> SHIFT;
    r5[x] = (e2 - o2) >> SHIFT;
    r6[x] = (e1 - o1) >> SHIFT;
    r7[x] = (e0 - o0) >> SHIFT;
  }
}

/// The rows of an image's components at its full size, a line at a time.
struct Lines {
  /// The line of each component, with room for whole units.
  full: [Vec<u8>; 4],
  narrow: Vec<u8>,
  /// The first line not yet converted.
  next: usize,
}

impl Lines {
  fn new(reader: &JpegReader<'_>) -> Self {
    let width = reader.units().0 * reader.unit.0 * 8;

    Self {
      full: std::array::from_fn(|_| vec![0; width]),
      narrow: vec![0; width],
      next: 0,
    }
  }

  /// Writes the lines that the units up to `unit_row` give. The last one waits for the row below it.
  fn convert(&mut self, reader: &JpegReader<'_>, unit_row: usize, output: &mut [u8]) {
    let height = reader.height as usize;
    let given = (unit_row + 1) * reader.unit.1 * 8;
    let end = if given >= height { height } else { given - 1 };
    let stride = reader.width as usize * 4;

    for line in self.next..end {
      for (component, full) in reader.components.iter().zip(&mut self.full) {
        component.write_line(reader, unit_row, line, &mut self.narrow, full);
      }
      write_pixels(
        reader.color,
        &self.full,
        &mut output[line * stride..][..stride],
      );
    }
    self.next = end;
  }
}

impl Component {
  /// Writes a line of the image in `full`, blending the samples of a component of half its size.
  fn write_line(
    &self,
    reader: &JpegReader<'_>,
    unit_row: usize,
    line: usize,
    narrow: &mut [u8],
    full: &mut [u8],
  ) {
    let (unit_across, unit_down) = reader.unit;
    let (across, down) = self.blocks_per_unit;
    let is_blended = 2 * across >= unit_across && 2 * down >= unit_down;
    let width = self.columns * 8;
    let first = unit_row * down * 8;
    let last = reader.units().1 * down * 8 - 1;
    let row = |row: usize| &self.samples[(row + 1 - first) * width..][..width];
    let near = line * down / unit_down;
    let narrow = &mut narrow[..width];

    if is_blended && 2 * down == unit_down {
      let far = if line.is_multiple_of(2) {
        near.saturating_sub(1)
      } else {
        last.min(near + 1)
      };

      blend_rows(row(near), row(far), narrow);
    } else {
      narrow.copy_from_slice(row(near));
    }

    if across == unit_across {
      full.copy_from_slice(narrow);
    } else if is_blended && 2 * across == unit_across {
      double(narrow, full);
    } else {
      for (x, sample) in full.iter_mut().enumerate() {
        *sample = narrow[x * across / unit_across];
      }
    }
  }
}

#[inline]
fn blend(near: u8, far: u8) -> u8 {
  ((3 * u16::from(near) + u16::from(far) + 2) >> 2) as u8
}

#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn blend_rows(near: &[u8], far: &[u8], output: &mut [u8]) {
  for ((output, &near), &far) in output.iter_mut().zip(near).zip(far) {
    *output = blend(near, far);
  }
}

/// Writes two samples for each, blended with the one on their side.
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn double(input: &[u8], output: &mut [u8]) {
  let output = output.as_chunks_mut::<2>().0;
  let last = input.len() - 1;

  output[0] = [input[0], blend(input[0], input[1])];
  output[last] = [blend(input[last], input[last - 1]), input[last]];
  for (output, around) in output[1..last].iter_mut().zip(input.windows(3)) {
    *output = [blend(around[1], around[0]), blend(around[1], around[2])];
  }
}

#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn write_pixels(
  color: ColorModel,
  [first, second, third, fourth]: &[Vec<u8>; 4],
  output: &mut [u8],
) {
  let pixels = output.as_chunks_mut::<4>().0;

  if color == ColorModel::Luma {
    for (pixel, &luma) in pixels.iter_mut().zip(first) {
      *pixel = [luma, luma, luma, 255];
    }
    return;
  }

  let samples = first.iter().zip(second).zip(third);

  if matches!(color, ColorModel::YCbCr | ColorModel::Ycck) {
    for (pixel, ((&luma, &blue), &red)) in pixels.iter_mut().zip(samples) {
      let blue = i32::from(blue) - 128;
      let red = i32::from(red) - 128;
      let channel = |chroma: i32| {
        let chroma = ((chroma + (1 << 13) - 1) >> 14) as i16;

        (i16::from(luma) + chroma).clamp(0, 255) as u8
      };

      *pixel = [
        channel(22970 * red),
        channel(-11700 * red - 5638 * blue),
        channel(29032 * blue),
        255,
      ];
    }
  } else {
    for (pixel, ((&red, &green), &blue)) in pixels.iter_mut().zip(samples) {
      *pixel = [red, green, blue, 255];
    }
  }

  if matches!(color, ColorModel::Cmyk | ColorModel::Ycck) {
    let inversion = if color == ColorModel::Ycck { 255 } else { 0 };

    for (pixel, &key) in pixels.iter_mut().zip(fourth) {
      for channel in &mut pixel[..3] {
        let product = u32::from(*channel ^ inversion) * u32::from(key) + 128;

        *channel = ((product + (product >> 8)) >> 8) as u8;
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
  use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
  use zune_jpeg::JpegDecoder;

  use super::{ColorModel, JpegReader};
  use crate::resources::image_decoder::DecodeFailure;

  const SIZE: (u16, u16) = (37, 29);

  /// Pixels of `channels` smooth channels with an edge through them.
  fn pixels(channels: usize) -> Vec<u8> {
    let (width, height) = (usize::from(SIZE.0), usize::from(SIZE.1));

    (0..width * height * channels)
      .map(|index| {
        let (x, y, channel) = (
          index / channels % width,
          index / channels / width,
          index % channels,
        );

        (x * (3 + channel) + y * (5 - channel) + if x > y { 90 } else { 0 }) as u8
      })
      .collect()
  }

  fn encoded(
    color: ColorType,
    channels: usize,
    set: impl Fn(&mut Encoder<&mut Vec<u8>>),
  ) -> Vec<u8> {
    let mut output = Vec::new();
    let mut encoder = Encoder::new(&mut output, 90);

    set(&mut encoder);
    encoder
      .encode(&pixels(channels), SIZE.0, SIZE.1, color)
      .unwrap();
    output
  }

  fn read(bytes: &[u8]) -> Result<Vec<u8>, DecodeFailure> {
    JpegReader::new(bytes)?.read_rgba()
  }

  fn read_by_zune(bytes: &[u8]) -> Vec<u8> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);

    JpegDecoder::new_with_options(ZCursor::new(bytes), options)
      .decode()
      .unwrap()
  }

  /// The greatest difference of a color channel from the pixels encoded.
  fn worst_difference(rgba: &[u8], expected: impl Iterator<Item = [u8; 3]>) -> u8 {
    rgba
      .as_chunks::<4>()
      .0
      .iter()
      .zip(expected)
      .flat_map(|(pixel, expected)| {
        std::array::from_fn::<_, 3, _>(|index| pixel[index].abs_diff(expected[index]))
      })
      .max()
      .unwrap()
  }

  #[test]
  fn every_sampling_and_scan_reads_as_zune_jpeg_reads_it() {
    for sampling in [
      SamplingFactor::R_4_4_4,
      SamplingFactor::R_4_2_2,
      SamplingFactor::R_4_4_0,
      SamplingFactor::R_4_2_0,
    ] {
      for progressive in [false, true] {
        for restart in [0, 1, 3] {
          let file = |optimized| {
            encoded(ColorType::Rgb, 3, |encoder| {
              encoder.set_sampling_factor(sampling);
              encoder.set_progressive(progressive);
              encoder.set_restart_interval(restart);
              encoder.set_optimized_huffman_tables(optimized);
            })
          };
          let expected = read_by_zune(&file(false));

          // The encoder's own codes leave out symbols that restarts and progressive scans write.
          for optimized in [false, !progressive && restart == 0] {
            assert!(
              read(&file(optimized)) == Ok(expected.clone()),
              "{sampling:?}, progressive {progressive}, restart {restart}, optimized {optimized}"
            );
          }
        }
      }
    }
    let gray = encoded(ColorType::Luma, 1, |_| {});

    assert_eq!(read(&gray).unwrap(), read_by_zune(&gray));
  }

  /// The encoder writes a scan for each component when one has four blocks to a unit.
  #[test]
  fn components_in_scans_of_their_own_read_as_the_image() {
    for sampling in [
      SamplingFactor::R_4_1_1,
      SamplingFactor::R_4_1_0,
      SamplingFactor::R_4_4_1,
    ] {
      let luma = |set: SamplingFactor| {
        let file = encoded(ColorType::Rgb, 3, |encoder| {
          encoder.set_sampling_factor(set)
        });

        read(&file)
          .unwrap()
          .as_chunks::<4>()
          .0
          .iter()
          .map(|&[red, green, blue, _]| {
            (i32::from(red) * 299 + i32::from(green) * 587 + i32::from(blue) * 114) / 1000
          })
          .collect::<Vec<_>>()
      };
      let differences = luma(sampling)
        .into_iter()
        .zip(luma(SamplingFactor::R_4_4_4));
      let total: i32 = differences
        .map(|(luma, expected)| (luma - expected).abs())
        .sum();

      assert!(
        total < 4 * i32::from(SIZE.0) * i32::from(SIZE.1),
        "{sampling:?} is off by {total}"
      );
    }
  }

  #[test]
  fn four_components_read_as_the_colors_they_print() {
    let expected = |pixels: Vec<u8>| {
      pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[cyan, magenta, yellow, key]| {
          [cyan, magenta, yellow]
            .map(|ink| ((255 - u32::from(ink)) * (255 - u32::from(key)) / 255) as u8)
        })
        .collect::<Vec<_>>()
    };

    for (color, model) in [
      (ColorType::Cmyk, ColorModel::Cmyk),
      (ColorType::CmykAsYcck, ColorModel::Ycck),
    ] {
      let file = encoded(color, 4, |encoder| {
        encoder.set_sampling_factor(SamplingFactor::R_4_4_4)
      });
      let reader = JpegReader::new(&file).unwrap();

      assert_eq!(reader.color, model);

      let worst = worst_difference(
        &reader.read_rgba().unwrap(),
        expected(pixels(4)).into_iter(),
      );

      assert!(worst < 40, "{model:?} is off by {worst}");
    }
  }

  /// `file` whose components have these names.
  fn named(file: &[u8], names: &[u8]) -> Vec<u8> {
    let mut file = file.to_vec();

    for (marker, first, step) in [(0xC0, 10, 3), (0xDA, 5, 2)] {
      let segment = file
        .windows(2)
        .position(|pair| pair == [0xFF, marker])
        .unwrap();

      for (index, name) in names.iter().enumerate() {
        file[segment + first + step * index] = *name;
      }
    }
    file
  }

  #[test]
  fn markers_decide_the_color_model_before_names() {
    let adobe = |file: &[u8], transform| {
      let mut file = file.to_vec();
      let segment = [
        &[0xFF, 0xEE, 0, 14][..],
        b"Adobe",
        &[0, 100, 0, 0, 0, 0, transform],
      ]
      .concat();

      file.splice(2..2, segment);
      file
    };
    let color = |file: &[u8]| JpegReader::new(file).unwrap().color;

    let jfif = encoded(ColorType::Rgb, 3, |_| {});
    let bare = without(&jfif, 0xE0);
    let rgb = named(&bare, b"RGB");

    assert_eq!(color(&named(&jfif, b"RGB")), ColorModel::YCbCr);
    assert_eq!(color(&bare), ColorModel::YCbCr);
    assert_eq!(color(&adobe(&bare, 0)), ColorModel::Rgb);
    assert_eq!(color(&rgb), ColorModel::Rgb);
    assert_eq!(color(&adobe(&rgb, 1)), ColorModel::YCbCr);

    let mut cut_short = adobe(&bare, 0);

    cut_short.splice(2..2, *b"\xFF\xE0\0\x07JFIF\0");
    assert_eq!(color(&cut_short), ColorModel::Rgb);

    let inks = without(&encoded(ColorType::Cmyk, 4, |_| {}), 0xEE);

    assert_eq!(color(&inks), ColorModel::Cmyk);
    for (transform, expected) in [
      (0, ColorModel::Cmyk),
      (1, ColorModel::Ycck),
      (2, ColorModel::Ycck),
    ] {
      assert_eq!(color(&adobe(&inks, transform)), expected);
    }
  }

  /// `file` without the segments that `marker` names.
  fn without(file: &[u8], marker: u8) -> Vec<u8> {
    let mut output = file[..2].to_vec();
    let mut position = 2;

    while file[position + 1] != 0xDA {
      let length = 2 + usize::from(u16::from_be_bytes([file[position + 2], file[position + 3]]));

      if file[position + 1] != marker {
        output.extend_from_slice(&file[position..position + length]);
      }
      position += length;
    }
    output.extend_from_slice(&file[position..]);
    output
  }

  #[test]
  fn a_frame_without_codes_reads_with_the_standard_ones() {
    let file = encoded(ColorType::Rgb, 3, |_| {});
    let bare = without(&file, 0xC4);

    assert!(bare.len() < file.len());
    assert_eq!(read(&bare), read(&file));
    assert_eq!(read(&without(&file, 0xC0)), Err(DecodeFailure::Malformed));
  }

  /// `file` with the sampling factors of its components replaced.
  fn sampled(file: &[u8], sampling: [u8; 3]) -> Vec<u8> {
    let mut file = file.to_vec();
    let frame = file
      .windows(2)
      .position(|pair| pair == [0xFF, 0xC0])
      .unwrap();

    for (index, factors) in sampling.into_iter().enumerate() {
      file[frame + 11 + 3 * index] = factors;
    }
    file
  }

  #[test]
  fn factors_that_do_not_divide_read_as_an_image() {
    let file = encoded(ColorType::Rgb, 3, |encoder| {
      encoder.set_sampling_factor(SamplingFactor::R_4_4_4);
    });

    for sampling in [
      [0x41, 0x31, 0x21],
      [0x14, 0x13, 0x12],
      [0x33, 0x22, 0x11],
      [0x23, 0x32, 0x44],
    ] {
      let pixels = read(&sampled(&file, sampling)).unwrap();

      assert_eq!(
        pixels.len(),
        usize::from(SIZE.0) * usize::from(SIZE.1) * 4,
        "{sampling:x?}"
      );
    }
  }

  #[test]
  fn a_second_frame_changes_nothing() {
    let file = encoded(ColorType::Rgb, 3, |encoder| encoder.set_progressive(true));
    let expected = read(&file).unwrap();
    let mut file = file[..file.len() - 2].to_vec();

    file.extend([
      0xFF, 0xC2, 0, 17, 8, 1, 0, 1, 0, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0,
    ]);
    assert!(read(&file) == Ok(expected));
  }

  /// Without the restart markers it declares, each unit would search the rest of the file for one.
  #[test]
  fn missing_restart_markers_are_searched_for_once() {
    let mut file = without(&encoded(ColorType::Luma, 1, |_| {}), 0xDD);
    let frame = file
      .windows(2)
      .position(|pair| pair == [0xFF, 0xC0])
      .unwrap();

    file[frame + 5..frame + 9].copy_from_slice(&[0x10, 0, 0x10, 0]);
    file.splice(2..2, [0xFF, 0xDD, 0, 4, 0, 1]);
    file.truncate(file.len() - 2);
    file.resize(file.len() + (4 << 20), 0);

    assert_eq!(read(&file).unwrap().len(), 0x1000 * 0x1000 * 4);
  }

  #[test]
  fn data_cut_short_leaves_the_rest_gray() {
    for progressive in [false, true] {
      let file = encoded(ColorType::Rgb, 3, |encoder| {
        encoder.set_progressive(progressive)
      });
      let whole = read(&file).unwrap();

      for end in 0..file.len() {
        match read(&file[..end]) {
          Ok(pixels) => assert_eq!(pixels.len(), whole.len()),
          Err(failure) => {
            assert!(
              end < 2 && failure == DecodeFailure::Malformed || failure == DecodeFailure::Truncated
            );
          }
        }
      }
    }

    let file = encoded(ColorType::Rgb, 3, |_| {});
    let half = read(&file[..file.len() * 3 / 4]).unwrap();

    assert_eq!(half[..4], read(&file).unwrap()[..4]);
    assert_eq!(half[half.len() - 4..], [128, 128, 128, 255]);
  }
}

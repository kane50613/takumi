//! The marker segments of a JPEG, ITU T.81 Annex B.
//! <https://www.w3.org/Graphics/JPEG/itu-t81.pdf>

use super::huffman::HuffmanTable;
use crate::resources::image_decoder::DecodeFailure;

/// Where each coefficient of a zigzag scan lies in its block, with the last place repeated for the
/// runs of a broken file that step past the end.
pub(super) const ZIGZAG: [u8; 80] = [
  0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
  13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52,
  45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63, 63,
  63, 63, 63, 63, 63,
];

/// The most blocks an interleaved MCU may hold, `C_MAX_BLOCKS_IN_MCU`.
const MAX_MCU_BLOCKS: usize = 10;

/// What a component's samples stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JpegColor {
  Gray,
  YCbCr,
  Rgb,
  Cmyk,
  Ycck,
}

/// One component of a frame.
#[derive(Clone, Copy, Default)]
pub(super) struct Component {
  id: u8,
  pub horizontal: usize,
  pub vertical: usize,
  quant_index: usize,
  /// The component's quantization table, taken when its first scan starts.
  pub quant: Option<[u16; 64]>,
}

/// A start of frame segment.
pub(super) struct Frame {
  pub width: usize,
  pub height: usize,
  pub progressive: bool,
  pub components: Vec<Component>,
  /// The largest sampling factors of the components.
  pub max_horizontal: usize,
  pub max_vertical: usize,
}

impl Frame {
  /// The samples of `component` that show, without the padding that fills its last blocks.
  pub(super) fn sample_size(&self, component: &Component) -> (usize, usize) {
    (
      (self.width * component.horizontal).div_ceil(self.max_horizontal),
      (self.height * component.vertical).div_ceil(self.max_vertical),
    )
  }

  /// The frame's size in MCUs of an interleaved scan.
  pub(super) fn mcu_size(&self) -> (usize, usize) {
    (
      self.width.div_ceil(self.max_horizontal * 8),
      self.height.div_ceil(self.max_vertical * 8),
    )
  }

  fn parse(marker: u8, segment: &[u8]) -> Result<Self, DecodeFailure> {
    let &[precision, h1, h0, w1, w0, count, ref rest @ ..] = segment else {
      return Err(DecodeFailure::Malformed);
    };
    let count = usize::from(count);

    if precision != 8 || !matches!(count, 1 | 3 | 4) {
      return Err(DecodeFailure::Unsupported);
    }

    let mut components: Vec<Component> = Vec::with_capacity(count);

    for &[id, sampling, quant_index] in rest.as_chunks::<3>().0.iter().take(count) {
      let (horizontal, vertical) = (usize::from(sampling >> 4), usize::from(sampling & 15));

      if !(1..=4).contains(&horizontal)
        || !(1..=4).contains(&vertical)
        || quant_index > 3
        || components.iter().any(|component| component.id == id)
      {
        return Err(DecodeFailure::Malformed);
      }
      components.push(Component {
        id,
        horizontal,
        vertical,
        quant_index: quant_index.into(),
        quant: None,
      });
    }
    if components.len() != count {
      return Err(DecodeFailure::Malformed);
    }
    // One component has nothing to be sampled against.
    if let [only] = components.as_mut_slice() {
      (only.horizontal, only.vertical) = (1, 1);
    }

    let max_horizontal = components.iter().map(|c| c.horizontal).max().unwrap_or(1);
    let max_vertical = components.iter().map(|c| c.vertical).max().unwrap_or(1);

    if components
      .iter()
      .any(|c| max_horizontal % c.horizontal != 0 || max_vertical % c.vertical != 0)
    {
      return Err(DecodeFailure::Unsupported);
    }

    Ok(Self {
      width: usize::from(u16::from_be_bytes([w1, w0])),
      height: usize::from(u16::from_be_bytes([h1, h0])),
      progressive: marker == 0xC2,
      components,
      max_horizontal,
      max_vertical,
    })
  }
}

/// One component of a scan, with the tables it reads.
#[derive(Clone, Copy)]
pub(super) struct ScanComponent {
  pub index: usize,
  pub dc_table: usize,
  pub ac_table: usize,
}

/// A start of scan segment.
pub(super) struct Scan {
  pub components: Vec<ScanComponent>,
  /// The band of coefficients the scan carries.
  pub start: usize,
  pub end: usize,
  /// The bit it refines from, zero on the first pass over the band, and the bit it carries.
  pub high: u32,
  pub low: u32,
}

impl Scan {
  pub(super) fn parse(frame: &Frame, segment: &[u8]) -> Result<Self, DecodeFailure> {
    let (&count, rest) = segment.split_first().ok_or(DecodeFailure::Malformed)?;
    let count = usize::from(count);
    let (selectors, band) = rest
      .split_at_checked(count * 2)
      .ok_or(DecodeFailure::Malformed)?;
    let mut components = Vec::with_capacity(count);

    for &[id, tables] in selectors.as_chunks::<2>().0 {
      let index = frame
        .components
        .iter()
        .position(|component| component.id == id)
        .ok_or(DecodeFailure::Malformed)?;
      let (dc_table, ac_table) = (usize::from(tables >> 4), usize::from(tables & 15));

      if dc_table > 3
        || ac_table > 3
        || components
          .iter()
          .any(|component: &ScanComponent| component.index == index)
      {
        return Err(DecodeFailure::Malformed);
      }
      components.push(ScanComponent {
        index,
        dc_table,
        ac_table,
      });
    }

    let blocks: usize = components
      .iter()
      .filter_map(|c| frame.components.get(c.index))
      .map(|c| c.horizontal * c.vertical)
      .sum();

    if components.is_empty() || (count > 1 && blocks > MAX_MCU_BLOCKS) {
      return Err(DecodeFailure::Malformed);
    }
    if !frame.progressive {
      return Ok(Self {
        components,
        start: 0,
        end: 63,
        high: 0,
        low: 0,
      });
    }

    let &[start, end, approximation, ..] = band else {
      return Err(DecodeFailure::Malformed);
    };
    let (high, low) = (u32::from(approximation >> 4), u32::from(approximation & 15));
    let band_is_valid = if start == 0 {
      end == 0
    } else {
      count == 1 && start <= end && end < 64
    };

    if !band_is_valid || low > 13 || (high != 0 && high != low + 1) {
      return Err(DecodeFailure::Malformed);
    }

    Ok(Self {
      components,
      start: start.into(),
      end: end.into(),
      high,
      low,
    })
  }
}

/// What the segments read so far say.
#[derive(Default)]
pub(super) struct Header {
  pub frame: Option<Frame>,
  pub dc_tables: [Option<HuffmanTable>; 4],
  pub ac_tables: [Option<HuffmanTable>; 4],
  quant_tables: [Option<[u16; 64]>; 4],
  /// MCUs between restart markers, zero without them.
  pub restart_interval: usize,
  has_jfif: bool,
  /// The color transform of an Adobe segment.
  adobe_transform: Option<u8>,
}

/// Where a run of segments stopped.
pub(super) enum Stop<'a> {
  /// At the entropy-coded data after this scan segment.
  Scan(&'a [u8]),
  End,
}

impl Header {
  /// Reads segments from `position`, which is left after the last one read, up to the next scan.
  pub(super) fn read<'a>(
    &mut self,
    bytes: &'a [u8],
    position: &mut usize,
  ) -> Result<Stop<'a>, DecodeFailure> {
    loop {
      // Skips what lies before the next marker, and the fill bytes ahead of its code.
      while bytes.get(*position).is_some_and(|&byte| byte != 0xFF) {
        *position += 1;
      }
      while bytes.get(*position) == Some(&0xFF) {
        *position += 1;
      }

      let Some(&marker) = bytes.get(*position) else {
        return Err(DecodeFailure::Truncated);
      };
      *position += 1;

      match marker {
        0x00 | 0x01 | 0xD0..=0xD8 => continue,
        0xD9 => return Ok(Stop::End),
        _ => {}
      }

      let Some(&[high, low]) = bytes.get(*position..*position + 2) else {
        return Err(DecodeFailure::Truncated);
      };
      let length = usize::from(u16::from_be_bytes([high, low]));

      if length < 2 {
        return Err(DecodeFailure::Malformed);
      }

      let segment = bytes
        .get(*position + 2..*position + length)
        .ok_or(DecodeFailure::Truncated)?;
      *position += length;

      match marker {
        0xC0..=0xC2 => {
          if self.frame.is_some() {
            return Err(DecodeFailure::Malformed);
          }
          self.frame = Some(Frame::parse(marker, segment)?);
        }
        0xC4 => self.read_huffman_tables(segment)?,
        // Lossless, hierarchical and arithmetic-coded frames.
        0xC3 | 0xC5..=0xCF => return Err(DecodeFailure::Unsupported),
        0xDA => return Ok(Stop::Scan(segment)),
        0xDB => self.read_quant_tables(segment)?,
        0xDD => {
          let &[high, low, ..] = segment else {
            return Err(DecodeFailure::Malformed);
          };
          self.restart_interval = u16::from_be_bytes([high, low]).into();
        }
        0xE0 if segment.starts_with(b"JFIF\0") => self.has_jfif = true,
        0xEE if segment.starts_with(b"Adobe") => {
          self.adobe_transform = segment.get(11).copied().or(self.adobe_transform);
        }
        _ => {}
      }
    }
  }

  fn read_quant_tables(&mut self, mut segment: &[u8]) -> Result<(), DecodeFailure> {
    while let Some((&info, rest)) = segment.split_first() {
      let slot = self
        .quant_tables
        .get_mut(usize::from(info & 15))
        .ok_or(DecodeFailure::Malformed)?;
      let bytes = if info >> 4 == 0 { 1 } else { 2 };
      let (values, rest) = rest
        .split_at_checked(64 * bytes)
        .ok_or(DecodeFailure::Malformed)?;
      let mut table = [0u16; 64];

      for (value, &place) in values.chunks_exact(bytes).zip(&ZIGZAG) {
        table[usize::from(place)] = value
          .iter()
          .fold(0, |value, &byte| value << 8 | u16::from(byte));
      }
      *slot = Some(table);
      segment = rest;
    }

    Ok(())
  }

  fn read_huffman_tables(&mut self, mut segment: &[u8]) -> Result<(), DecodeFailure> {
    while let Some((&info, rest)) = segment.split_first() {
      let (counts, rest) = rest
        .split_first_chunk::<16>()
        .ok_or(DecodeFailure::Malformed)?;
      let total = counts.iter().copied().map(usize::from).sum();
      let (symbols, rest) = rest
        .split_at_checked(total)
        .ok_or(DecodeFailure::Malformed)?;
      let tables = match info >> 4 {
        0 => &mut self.dc_tables,
        1 => &mut self.ac_tables,
        _ => return Err(DecodeFailure::Malformed),
      };
      let slot = tables
        .get_mut(usize::from(info & 15))
        .ok_or(DecodeFailure::Malformed)?;

      *slot = Some(HuffmanTable::new(counts, symbols).ok_or(DecodeFailure::Malformed)?);
      segment = rest;
    }

    Ok(())
  }

  /// Gives the components of `scan` that have none yet their quantization tables, as they stand
  /// when the first scan of each starts.
  pub(super) fn latch_quant_tables(&mut self, scan: &Scan) -> Result<(), DecodeFailure> {
    let Some(frame) = &mut self.frame else {
      return Err(DecodeFailure::Malformed);
    };

    for component in &scan.components {
      if let Some(component) = frame.components.get_mut(component.index)
        && component.quant.is_none()
      {
        component.quant = self
          .quant_tables
          .get(component.quant_index)
          .copied()
          .flatten();
        component.quant.ok_or(DecodeFailure::Malformed)?;
      }
    }

    Ok(())
  }

  /// `default_decompress_parms`' guess of the color space.
  /// <https://github.com/libjpeg-turbo/libjpeg-turbo/blob/main/src/jdapimin.c>
  pub(super) fn color(&self) -> JpegColor {
    let ids: Vec<u8> = self
      .frame
      .iter()
      .flat_map(|frame| frame.components.iter().map(|component| component.id))
      .collect();

    match (ids.as_slice(), self.adobe_transform) {
      ([_], _) => JpegColor::Gray,
      ([_, _, _, _], None | Some(0)) => JpegColor::Cmyk,
      ([_, _, _, _], _) => JpegColor::Ycck,
      _ if self.has_jfif => JpegColor::YCbCr,
      (_, Some(0)) | (b"RGB", None) => JpegColor::Rgb,
      _ => JpegColor::YCbCr,
    }
  }
}

//! Reads PNG files a row at a time. <https://www.w3.org/TR/png-3/>

use std::{borrow::Cow, mem::swap};

use crate::resources::{
  image_decoder::{
    DecodeFailure::{self, Malformed, TooLarge, Truncated},
    Dispose, PNG_SIGNATURE,
  },
  inflate::{Inflater, OVERRUN, WINDOW, inflate_to_vec},
  png_encoder::chunk_crc,
};

/// Longest row this reads, as libpng's callers cap a file that lies about its size.
const MAX_ROW_BYTES: u64 = 64 << 20;

/// Most pixels this reads, whose widest samples still fit a 32-bit address space.
const MAX_PIXELS: u64 = 1 << 28;

/// Longest ICC profile this reads.
const MAX_PROFILE_LEN: usize = 64 << 20;

/// Bytes inflated at a time, past the ones a match reaches back to.
const BUFFER: usize = 64 * 1024;

/// What a sample of a pixel means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ColorType {
  Grayscale = 0,
  Rgb = 2,
  Indexed = 3,
  GrayscaleAlpha = 4,
  Rgba = 6,
}

impl ColorType {
  /// Samples per pixel.
  pub fn channels(self) -> usize {
    match self {
      Self::Grayscale | Self::Indexed => 1,
      Self::GrayscaleAlpha => 2,
      Self::Rgb => 3,
      Self::Rgba => 4,
    }
  }
}

/// The fields of an `IHDR` chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
  pub width: u32,
  pub height: u32,
  pub bit_depth: u8,
  pub color_type: ColorType,
  pub interlaced: bool,
}

impl Header {
  /// Reads the header of a PNG file, and the chunks after it.
  pub fn read(bytes: &[u8]) -> Result<(Self, Chunks<'_>), DecodeFailure> {
    let mut chunks = Chunks::new(bytes).ok_or(if PNG_SIGNATURE.starts_with(bytes) {
      Truncated
    } else {
      Malformed
    })?;
    let first = chunks.next().ok_or(Truncated)?;

    if first.id != *b"IHDR" || !first.is_intact() {
      return Err(Malformed);
    }
    Self::parse(first.data)
      .map(|header| (header, chunks))
      .ok_or(Malformed)
  }

  fn parse(data: &[u8]) -> Option<Self> {
    let data: &[u8; 13] = data.try_into().ok()?;
    let color_type = match data[9] {
      0 => ColorType::Grayscale,
      2 => ColorType::Rgb,
      3 => ColorType::Indexed,
      4 => ColorType::GrayscaleAlpha,
      6 => ColorType::Rgba,
      _ => return None,
    };
    let header = Self {
      width: read_u32(data, 0)?,
      height: read_u32(data, 4)?,
      bit_depth: data[8],
      color_type,
      interlaced: data[12] == 1,
    };
    let depth_fits = match header.bit_depth {
      1 | 2 | 4 => matches!(color_type, ColorType::Grayscale | ColorType::Indexed),
      8 => true,
      16 => color_type != ColorType::Indexed,
      _ => false,
    };

    (header.width > 0
      && header.height > 0
      && depth_fits
      && data[10] == 0
      && data[11] == 0
      && data[12] < 2)
      .then_some(header)
  }

  fn bits_per_pixel(self) -> usize {
    self.color_type.channels() * usize::from(self.bit_depth)
  }

  /// Bytes a row of `width` pixels takes, without its filter byte.
  fn row_bytes(self, width: u32) -> usize {
    (width as usize * self.bits_per_pixel()).div_ceil(8)
  }
}

/// The fields of an `fcTL` chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameControl {
  pub width: u32,
  pub height: u32,
  pub x_offset: u32,
  pub y_offset: u32,
  pub delay_num: u16,
  pub delay_den: u16,
  /// What happens to the canvas after the frame is shown.
  pub dispose: Dispose,
  /// Whether the frame draws over the canvas instead of replacing what it covers.
  pub blends: bool,
}

impl FrameControl {
  pub(crate) fn parse(data: &[u8]) -> Option<Self> {
    let data: &[u8; 26] = data.try_into().ok()?;

    Some(Self {
      width: read_u32(data, 4)?,
      height: read_u32(data, 8)?,
      x_offset: read_u32(data, 12)?,
      y_offset: read_u32(data, 16)?,
      delay_num: u16::from_be_bytes([data[20], data[21]]),
      delay_den: u16::from_be_bytes([data[22], data[23]]),
      dispose: match data[24] {
        0 => Dispose::Keep,
        1 => Dispose::Background,
        2 => Dispose::Previous,
        _ => return None,
      },
      blends: match data[25] {
        0 => false,
        1 => true,
        _ => return None,
      },
    })
  }

  fn fits(&self, header: &Header) -> bool {
    self.width > 0
      && self.height > 0
      && self
        .x_offset
        .checked_add(self.width)
        .is_some_and(|right| right <= header.width)
      && self
        .y_offset
        .checked_add(self.height)
        .is_some_and(|bottom| bottom <= header.height)
  }
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
  data
    .get(at..)?
    .first_chunk()
    .map(|bytes| u32::from_be_bytes(*bytes))
}

/// One chunk of a PNG file.
#[derive(Clone, Copy)]
pub struct Chunk<'a> {
  pub id: [u8; 4],
  pub data: &'a [u8],
  crc: u32,
}

impl Chunk<'_> {
  pub fn is_intact(&self) -> bool {
    chunk_crc(&self.id, self.data) == self.crc
  }

  /// Whether a reader that does not know this chunk cannot draw the image.
  pub fn is_critical(&self) -> bool {
    self.id[0] & 0x20 == 0
  }
}

/// The chunks after a PNG file's signature, up to the first that is cut short.
#[derive(Clone)]
pub struct Chunks<'a>(&'a [u8]);

impl<'a> Chunks<'a> {
  pub(crate) fn new(bytes: &'a [u8]) -> Option<Self> {
    bytes.strip_prefix(&PNG_SIGNATURE).map(Self)
  }
}

impl<'a> Iterator for Chunks<'a> {
  type Item = Chunk<'a>;

  fn next(&mut self) -> Option<Chunk<'a>> {
    let (header, rest) = self.0.split_first_chunk::<8>()?;
    let (data, rest) = rest.split_at_checked(read_u32(header, 0)? as usize)?;
    let (crc, rest) = rest.split_first_chunk()?;

    self.0 = rest;
    Some(Chunk {
      id: [header[4], header[5], header[6], header[7]],
      data,
      crc: u32::from_be_bytes(*crc),
    })
  }
}

/// A row of a frame, unfiltered, and the pixels of the frame it holds.
pub struct Row<'a> {
  pub samples: &'a [u8],
  /// Pixels in the row.
  pub width: usize,
  /// Where the row's first pixel lands, and how far apart its pixels are.
  pub x: usize,
  pub y: usize,
  pub step: usize,
}

/// The first pixel of each Adam7 pass, and the distance between its pixels.
const PASSES: [([u32; 2], [u32; 2]); 7] = [
  ([0, 0], [8, 8]),
  ([4, 0], [8, 8]),
  ([0, 4], [4, 8]),
  ([2, 0], [4, 4]),
  ([0, 2], [2, 4]),
  ([1, 0], [2, 2]),
  ([0, 1], [1, 2]),
];

/// A PNG file read up to the image data of a frame, or of the still image.
pub struct PngReader<'a> {
  pub header: Header,
  chunks: Chunks<'a>,
  palette: Option<&'a [u8]>,
  transparency: Option<&'a [u8]>,
  /// The compressed `iCCP` profile.
  profile: Option<&'a [u8]>,
  /// Frames the animation declares.
  frames: Option<u32>,
  /// The control of the frame at hand.
  pub(crate) frame: Option<FrameControl>,
  /// Images left to read, the one at hand included.
  remaining: u32,
  next_sequence: u32,
  /// The next chunk, the first of image data.
  next: Option<Chunk<'a>>,
  /// Whether `IDAT` was read.
  has_image: bool,
}

impl<'a> PngReader<'a> {
  /// Reads up to the first image data.
  pub fn new(bytes: &'a [u8]) -> Result<Self, DecodeFailure> {
    let (header, chunks) = Header::read(bytes)?;

    if u64::from(header.width) * header.bits_per_pixel() as u64 / 8 > MAX_ROW_BYTES
      || u64::from(header.width) * u64::from(header.height) > MAX_PIXELS
    {
      return Err(TooLarge);
    }

    let mut reader = Self {
      header,
      chunks,
      palette: None,
      transparency: None,
      profile: None,
      frames: None,
      frame: None,
      remaining: 0,
      next_sequence: 0,
      next: None,
      has_image: false,
    };

    reader.find_image()?;
    reader.remaining = match reader.frames {
      Some(frames) => frames + u32::from(reader.frame.is_none()),
      None => 1,
    };
    Ok(reader)
  }

  /// The size of the frame at hand.
  pub fn size(&self) -> (u32, u32) {
    match self.frame {
      Some(frame) => (frame.width, frame.height),
      None => (self.header.width, self.header.height),
    }
  }

  /// Whether pixels are transparent by their own alpha or by `tRNS`.
  pub fn has_alpha(&self) -> bool {
    self.transparency.is_some()
      || matches!(
        self.header.color_type,
        ColorType::GrayscaleAlpha | ColorType::Rgba
      )
  }

  /// Reads chunks up to image data.
  fn find_image(&mut self) -> Result<(), DecodeFailure> {
    let mut has_control = false;

    loop {
      let chunk = self.chunks.next().ok_or(Truncated)?;

      if !chunk.is_intact() {
        if chunk.is_critical() || chunk.id == *b"fdAT" {
          return Err(Malformed);
        }
        continue;
      }

      let data = chunk.data;

      match &chunk.id {
        b"IDAT" if !self.has_image => {
          self.next = Some(chunk);
          return Ok(());
        }
        b"fdAT" if has_control && self.has_image => {
          self.next = Some(chunk);
          return Ok(());
        }
        b"PLTE" if self.palette.is_none() && (3..=768).contains(&data.len()) => {
          self.palette = Some(data);
        }
        b"tRNS" if !self.has_image && self.transparency.is_none() => {
          let needed = match self.header.color_type {
            ColorType::Grayscale => 2,
            ColorType::Rgb => 6,
            ColorType::Indexed if self.palette.is_some() => 1,
            _ => continue,
          };

          if (needed..=256).contains(&data.len()) {
            self.transparency = Some(data);
          }
        }
        b"iCCP" if !self.has_image && self.profile.is_none() => self.profile = Some(data),
        b"acTL" if !self.has_image && self.frames.is_none() && data.len() == 8 => {
          self.frames = read_u32(data, 0).filter(|frames| (1..=i32::MAX as u32).contains(frames));
        }
        b"fcTL" => {
          let frame = FrameControl::parse(data)
            .filter(|frame| {
              frame.fits(&self.header)
                && (self.has_image
                  || (frame.width, frame.height) == (self.header.width, self.header.height))
            })
            .ok_or(Malformed)?;

          self.sequence(data)?;
          self.frame = Some(frame);
          has_control = true;
        }
        _ if chunk.is_critical() || chunk.id == *b"fdAT" => return Err(Malformed),
        _ => {}
      }
    }
  }

  /// Checks that `data` starts with the next sequence number, and returns the rest.
  fn sequence(&mut self, data: &'a [u8]) -> Result<&'a [u8], DecodeFailure> {
    let rest = data
      .strip_prefix(&self.next_sequence.to_be_bytes())
      .ok_or(Malformed)?;

    self.next_sequence += 1;
    Ok(rest)
  }

  /// The zlib stream of the image at hand, which ends with the chunk after its last one.
  fn image_data(&mut self) -> Result<Cow<'a, [u8]>, DecodeFailure> {
    let first = self.next.take().ok_or(Malformed)?;
    let mut stream = Cow::Borrowed(&[][..]);
    let mut chunk = first;

    self.has_image = true;
    self.remaining = self.remaining.saturating_sub(1);
    loop {
      if !chunk.is_intact() {
        return Err(Malformed);
      }

      let data = if chunk.id == *b"fdAT" {
        self.sequence(chunk.data)?
      } else {
        chunk.data
      };

      if stream.is_empty() {
        stream = Cow::Borrowed(data);
      } else {
        stream.to_mut().extend_from_slice(data);
      }

      let mut after = self.chunks.clone();

      // The image ends where a chunk of another type starts, even one cut short.
      if after.0.len() < 8 {
        return Err(Truncated);
      }
      if after.0[4..8] != first.id {
        return Ok(stream);
      }
      chunk = after.next().ok_or(Truncated)?;
      self.chunks = after;
    }
  }

  /// Moves to the next frame, past the image at hand if it was not read.
  pub(crate) fn next_frame(&mut self) -> Result<(), DecodeFailure> {
    if self.next.is_some() {
      self.image_data()?;
    }
    if self.remaining == 0 {
      return Err(Malformed);
    }
    self.find_image()
  }

  /// Passes each row of the image at hand to `draw`, in the order the file stores them.
  pub fn read_rows(&mut self, draw: &mut dyn FnMut(Row<'_>)) -> Result<(), DecodeFailure> {
    let (width, height) = self.size();
    let stream = self.image_data()?;

    if self.header.color_type == ColorType::Indexed && self.palette.is_none() {
      return Err(Malformed);
    }

    let passes = if self.header.interlaced {
      &PASSES[..]
    } else {
      &[([0, 0], [1, 1])]
    };
    // A pass without pixels has no rows.
    let passes = passes.iter().filter_map(|&([x, y], [across, down])| {
      let width = width.saturating_sub(x).div_ceil(across);
      let height = height.saturating_sub(y).div_ceil(down);

      (width > 0).then_some(([x, y], [across, down], width, height))
    });
    let total = passes
      .clone()
      .map(|(.., width, height)| height as usize * (self.header.row_bytes(width) + 1))
      .fold(0, usize::saturating_add);
    let mut rows = Rows::new(
      Inflater::new(&stream)?,
      self.header.row_bytes(width),
      total,
      self.header.bits_per_pixel().div_ceil(8),
    );

    for ([x, y], [across, down], width, _) in passes {
      rows.start_pass(self.header.row_bytes(width));
      for y in (y..height).step_by(down as usize) {
        draw(Row {
          samples: rows.next()?,
          width: width as usize,
          x: x as usize,
          y: y as usize,
          step: across as usize,
        });
      }
    }
    Ok(())
  }

  /// The image at hand as straight-alpha RGBA.
  pub fn read_rgba(&mut self) -> Result<Vec<u8>, DecodeFailure> {
    let stride = self.size().0 as usize * 4;
    let colors = self.colors();
    let header = self.header;
    let mut rgba = vec![0; stride * self.size().1 as usize];
    let mut spread = vec![0; if header.interlaced { stride } else { 0 }];

    self.read_rows(&mut |row| {
      let target = &mut rgba[row.y * stride..][..stride];

      if row.step == 1 && row.x == 0 {
        colors.write_rgba(&header, row.samples, target);
        return;
      }

      let pixels = &mut spread[..row.width * 4];

      colors.write_rgba(&header, row.samples, pixels);
      for (pixel, target) in pixels.as_chunks::<4>().0.iter().zip(
        target.as_chunks_mut::<4>().0[row.x..]
          .iter_mut()
          .step_by(row.step),
      ) {
        *target = *pixel;
      }
    })?;
    Ok(rgba)
  }

  /// What the pixels of this file mean.
  pub fn colors(&self) -> Colors {
    Colors::new(&self.header, self.palette, self.transparency)
  }

  /// The ICC profile `iCCP` holds.
  pub fn icc_profile(&self) -> Option<Vec<u8>> {
    let data = self.profile?;
    let name = data.iter().take(80).position(|&byte| byte == 0)?;
    let &[0, ref profile @ ..] = data.get(name + 1..)? else {
      return None;
    };

    if name == 0 {
      return None;
    }
    inflate_to_vec(profile, MAX_PROFILE_LEN).ok()
  }
}

/// The RGBA that samples stand for.
pub struct Colors {
  /// By palette index or gray level of at most 8 bits.
  table: [[u8; 4]; 256],
  /// The samples of the color `tRNS` makes transparent, for a pixel wider than a table index.
  transparent: Option<Vec<u8>>,
}

impl Colors {
  fn new(header: &Header, palette: Option<&[u8]>, transparency: Option<&[u8]>) -> Self {
    let mut table = [[0, 0, 0, 255]; 256];

    if header.color_type == ColorType::Indexed {
      let palette = palette.unwrap_or_default().as_chunks::<3>().0;

      for (entry, &[red, green, blue]) in table.iter_mut().zip(palette) {
        *entry = [red, green, blue, 255];
      }
      // More alphas than colors make the whole chunk invalid.
      for (entry, &alpha) in table.iter_mut().zip(
        transparency
          .filter(|alphas| alphas.len() <= palette.len())
          .unwrap_or_default(),
      ) {
        entry[3] = alpha;
      }
    } else if header.bit_depth <= 8 {
      let levels = (1 << header.bit_depth) - 1;

      for (level, entry) in table.iter_mut().enumerate().take(levels + 1) {
        let gray = (level * 255 / levels) as u8;
        let is_clear = header.color_type == ColorType::Grayscale
          && transparency.is_some_and(|color| usize::from(color[1]) == level);

        *entry = [gray, gray, gray, if is_clear { 0 } else { 255 }];
      }
    }

    Self {
      table,
      transparent: transparency.map(|color| {
        if header.bit_depth == 16 {
          color.to_vec()
        } else {
          color.iter().skip(1).step_by(2).take(3).copied().collect()
        }
      }),
    }
  }

  /// Whether `tRNS` makes the pixel of these `samples`, more than one byte, transparent.
  pub fn is_transparent(&self, samples: &[u8]) -> bool {
    self.transparent.as_deref() == Some(samples)
  }

  /// Writes the pixels in `samples` as straight-alpha RGBA, 16-bit samples as their high bytes.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  pub fn write_rgba(&self, header: &Header, samples: &[u8], rgba: &mut [u8]) {
    let pixels = rgba.as_chunks_mut::<4>().0;
    let depth = usize::from(header.bit_depth);

    match (header.color_type, depth) {
      (ColorType::Rgba, 8) => rgba.copy_from_slice(samples),
      (ColorType::Rgb, 8) if self.transparent.is_none() => {
        for (pixel, &[red, green, blue]) in pixels.iter_mut().zip(samples.as_chunks::<3>().0) {
          *pixel = [red, green, blue, 255];
        }
      }
      (ColorType::Grayscale | ColorType::Indexed, 8) => {
        for (pixel, &index) in pixels.iter_mut().zip(samples) {
          *pixel = self.table[usize::from(index)];
        }
      }
      (ColorType::Grayscale | ColorType::Indexed, ..8) => {
        for (index, pixel) in pixels.iter_mut().enumerate() {
          let bit = index * depth;
          let sample = samples[bit / 8] >> (8 - depth - bit % 8);

          *pixel = self.table[usize::from(sample) & ((1 << depth) - 1)];
        }
      }
      (color_type, _) => {
        let step = depth / 8;
        let channels = color_type.channels();

        for (pixel, samples) in pixels.iter_mut().zip(samples.chunks_exact(channels * step)) {
          let [red, green, blue] = if channels < 3 {
            [samples[0]; 3]
          } else {
            [samples[0], samples[step], samples[2 * step]]
          };
          let alpha = match color_type {
            ColorType::GrayscaleAlpha => samples[step],
            ColorType::Rgba => samples[3 * step],
            _ if self.is_transparent(samples) => 0,
            _ => 255,
          };

          *pixel = [red, green, blue, alpha];
        }
      }
    }
  }
}

/// The rows of an image, inflated as they are read.
struct Rows<'a> {
  inflater: Inflater<'a>,
  buffer: Vec<u8>,
  /// Where the next row starts in `buffer`, and where the data there ends.
  start: usize,
  filled: usize,
  /// Bytes the rows not inflated yet take.
  left: usize,
  bytes_per_pixel: usize,
  row_bytes: usize,
  previous: Vec<u8>,
  current: Vec<u8>,
}

impl<'a> Rows<'a> {
  /// Rows of at most `row_bytes`, `total` bytes with their filters.
  fn new(inflater: Inflater<'a>, row_bytes: usize, total: usize, bytes_per_pixel: usize) -> Self {
    Self {
      inflater,
      buffer: vec![0; total.min(WINDOW + BUFFER.max(row_bytes + 1)) + OVERRUN],
      start: 0,
      filled: 0,
      left: total,
      bytes_per_pixel,
      row_bytes,
      previous: vec![0; row_bytes],
      current: vec![0; row_bytes],
    }
  }

  /// Starts rows of `row_bytes` that follow no other.
  fn start_pass(&mut self, row_bytes: usize) {
    self.row_bytes = row_bytes;
    self.previous.fill(0);
  }

  fn next(&mut self) -> Result<&[u8], DecodeFailure> {
    let len = self.row_bytes + 1;

    if self.filled - self.start < len {
      let kept = self.start.min(self.filled.saturating_sub(WINDOW));

      self.buffer.copy_within(kept..self.filled, 0);
      self.start -= kept;
      self.filled -= kept;

      let end = (self.filled + self.left).min(self.buffer.len() - OVERRUN);
      let filled = self.inflater.inflate(&mut self.buffer, self.filled, end)?;

      // Data past the last row is none of the image's.
      self.left = self.left.saturating_sub(filled - self.filled);
      self.filled = filled;
      if self.filled - self.start < len {
        return Err(Malformed);
      }
    }

    let row = &self.buffer[self.start..][..len];

    self.start += len;
    unfilter(
      row[0],
      self.bytes_per_pixel,
      &self.previous[..len - 1],
      &row[1..],
      &mut self.current[..len - 1],
    )?;
    swap(&mut self.previous, &mut self.current);
    Ok(&self.previous[..len - 1])
  }
}

/// Undoes a row's `filter`, from the row `above` it. <https://www.w3.org/TR/png-3/#9Filters>
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn unfilter(
  filter: u8,
  bytes_per_pixel: usize,
  above: &[u8],
  row: &[u8],
  output: &mut [u8],
) -> Result<(), DecodeFailure> {
  match filter {
    0 => output.copy_from_slice(row),
    2 => {
      for ((output, &byte), &above) in output.iter_mut().zip(row).zip(above) {
        *output = byte.wrapping_add(above);
      }
    }
    1 | 3 | 4 => match bytes_per_pixel {
      1 => predict::<1>(filter, above, row, output),
      2 => predict::<2>(filter, above, row, output),
      3 => predict::<3>(filter, above, row, output),
      4 => predict::<4>(filter, above, row, output),
      6 => predict::<6>(filter, above, row, output),
      _ => predict::<8>(filter, above, row, output),
    },
    _ => return Err(Malformed),
  }
  Ok(())
}

/// Undoes a filter that predicts each pixel of `N` bytes from the one on its left.
#[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
fn predict<const N: usize>(filter: u8, above: &[u8], row: &[u8], output: &mut [u8]) {
  let mut left = [0; N];
  let pixels = output
    .as_chunks_mut::<N>()
    .0
    .iter_mut()
    .zip(row.as_chunks::<N>().0)
    .zip(above.as_chunks::<N>().0);

  match filter {
    1 => {
      for ((output, row), _) in pixels {
        for index in 0..N {
          left[index] = row[index].wrapping_add(left[index]);
        }
        *output = left;
      }
    }
    3 => {
      for ((output, row), above) in pixels {
        for index in 0..N {
          left[index] = row[index].wrapping_add(left[index].midpoint(above[index]));
        }
        *output = left;
      }
    }
    _ => {
      let mut above_left = [0; N];
      let mut left = [0; N];

      for ((output, row), above) in pixels {
        // Under flat pixels the left one always is the closest, which spares comparing.
        if *above != above_left {
          for index in 0..N {
            left[index] = paeth(
              left[index],
              i16::from(above[index]),
              i16::from(above_left[index]),
            );
          }
          above_left = *above;
        }
        for index in 0..N {
          output[index] = row[index].wrapping_add(left[index] as u8);
          left[index] = i16::from(output[index]);
        }
      }
    }
  }
}

/// The closest of the three to `left + above - above_left`, in stb_image's formulation.
/// <https://github.com/nothings/stb/blob/master/stb_image.h>
#[inline(always)]
fn paeth(left: i16, above: i16, above_left: i16) -> i16 {
  let threshold = above_left * 3 - (left + above);
  let (low, high) = (left.min(above), left.max(above));
  let closest = if high <= threshold { low } else { above_left };

  if threshold <= low { high } else { closest }
}

#[cfg(test)]
mod tests {
  use std::io::{Cursor, Write};

  use flate2::{Compression, write::ZlibEncoder};
  use png::{ColorType as PngColorType, Decoder, Transformations};

  use super::{Chunks, ColorType, PASSES, PngReader};
  use crate::resources::{
    image_decoder::{DecodeFailure, PNG_SIGNATURE},
    png_encoder::chunk_crc,
  };

  const SIZE: (u32, u32) = (13, 11);

  /// Bytes without a pattern, others for each `seed`.
  fn noise(len: usize, seed: u32) -> Vec<u8> {
    (0..len as u32)
      .map(|index| ((index ^ seed).wrapping_mul(2_654_435_761) >> 21) as u8)
      .collect()
  }

  fn png(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut png = PNG_SIGNATURE.to_vec();

    for (id, data) in chunks {
      png.extend_from_slice(&(data.len() as u32).to_be_bytes());
      png.extend_from_slice(*id);
      png.extend_from_slice(data);
      png.extend_from_slice(&chunk_crc(id, data).to_be_bytes());
    }
    png
  }

  /// A PNG of noise under every filter, with a palette and `tRNS` where its color type takes them.
  fn noisy_png(color_type: ColorType, depth: u8, interlaced: bool) -> Vec<u8> {
    let mut header = [0; 13];

    header[..4].copy_from_slice(&SIZE.0.to_be_bytes());
    header[4..8].copy_from_slice(&SIZE.1.to_be_bytes());
    header[8] = depth;
    header[9] = color_type as u8;
    header[12] = u8::from(interlaced);

    let mut rows = Vec::new();
    let passes = if interlaced {
      &PASSES[..]
    } else {
      &[([0, 0], [1, 1])]
    };

    for &([x, y], [across, down]) in passes {
      let width = (SIZE.0 - x).div_ceil(across) as usize;
      let len = (width * color_type.channels() * usize::from(depth)).div_ceil(8);

      for y in (y..SIZE.1).step_by(down as usize) {
        rows.push((y % 5) as u8);
        rows.extend(noise(len, y + across * 64));
      }
    }

    let mut stream = ZlibEncoder::new(Vec::new(), Compression::default());

    stream.write_all(&rows).unwrap();

    let stream = stream.finish().unwrap();
    let (head, tail) = stream.split_at(stream.len() / 2);
    let palette = noise(3 * 200_usize.min(1 << depth.min(8)), 7);
    let mut chunks = vec![(b"IHDR", &header[..])];

    match color_type {
      ColorType::Indexed => chunks.extend([(b"PLTE", &palette[..]), (b"tRNS", &palette[..2])]),
      ColorType::Grayscale => chunks.push((b"tRNS", &[0, 1])),
      ColorType::Rgb => chunks.push((b"tRNS", &[0, 1, 0, 2, 0, 3])),
      ColorType::GrayscaleAlpha | ColorType::Rgba => {}
    }
    chunks.extend([(b"IDAT", head), (b"IDAT", tail), (b"IEND", &[])]);
    png(&chunks)
  }

  /// The RGBA the png crate reads.
  fn png_crate_rgba(png: &[u8]) -> Vec<u8> {
    let mut decoder = Decoder::new(Cursor::new(png));

    decoder.set_transformations(
      Transformations::EXPAND | Transformations::STRIP_16 | Transformations::ALPHA,
    );

    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];

    reader.next_frame(&mut pixels).unwrap();
    if reader.output_color_type().0 == PngColorType::GrayscaleAlpha {
      pixels = pixels
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|&[gray, alpha]| [gray, gray, gray, alpha])
        .collect();
    }
    pixels
  }

  #[test]
  fn every_format_reads_as_the_png_crate_reads_it() {
    for (color_type, depths) in [
      (ColorType::Grayscale, &[1, 2, 4, 8, 16][..]),
      (ColorType::Rgb, &[8, 16]),
      (ColorType::Indexed, &[1, 2, 4, 8]),
      (ColorType::GrayscaleAlpha, &[8, 16]),
      (ColorType::Rgba, &[8, 16]),
    ] {
      for &depth in depths {
        for interlaced in [false, true] {
          let png = noisy_png(color_type, depth, interlaced);
          let mut reader = PngReader::new(&png).unwrap();

          assert_eq!(
            reader.read_rgba().unwrap(),
            png_crate_rgba(&png),
            "{color_type:?} {depth} interlaced {interlaced}"
          );
        }
      }
    }
  }

  #[test]
  fn an_interlaced_frame_smaller_than_the_canvas_reads_as_an_image_of_its_own() {
    let image = noisy_png(ColorType::Rgba, 8, true);
    let mut header: [u8; 13] = image[16..29].try_into().unwrap();
    let frame = |sequence: u32, size: (u32, u32)| {
      let fields = [sequence, size.0, size.1, 0, 0, 0].map(u32::to_be_bytes);

      [&fields.concat()[..], &[0, 0]].concat()
    };
    let (canvas, subframe) = (frame(0, (20, 20)), frame(1, SIZE));
    let mut data = 2_u32.to_be_bytes().to_vec();

    header[..8].copy_from_slice(&[0, 0, 0, 20, 0, 0, 0, 20]);
    for chunk in Chunks::new(&image).unwrap() {
      if &chunk.id == b"IDAT" {
        data.extend_from_slice(chunk.data);
      }
    }

    let png = png(&[
      (b"IHDR", &header),
      (b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]),
      (b"fcTL", &canvas),
      (b"IDAT", &[]),
      (b"fcTL", &subframe),
      (b"fdAT", &data),
      (b"IEND", &[]),
    ]);
    let mut reader = PngReader::new(&png).unwrap();

    reader.next_frame().unwrap();
    assert_eq!(reader.size(), SIZE);
    assert_eq!(reader.read_rgba().unwrap(), png_crate_rgba(&image));
  }

  #[test]
  fn a_file_cut_short_anywhere_is_an_error() {
    let png = noisy_png(ColorType::Rgba, 8, false);

    for len in 0..png.len() - 12 {
      assert!(
        PngReader::new(&png[..len])
          .and_then(|mut reader| reader.read_rgba())
          .is_err(),
        "{len}"
      );
    }
  }

  #[test]
  fn an_image_too_large_to_address_is_an_error() {
    let mut header: [u8; 13] = noisy_png(ColorType::Rgba, 8, false)[16..29]
      .try_into()
      .unwrap();

    header[..8].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);

    let png = png(&[(b"IHDR", &header), (b"IDAT", &[])]);

    assert_eq!(PngReader::new(&png).err(), Some(DecodeFailure::TooLarge));
  }

  #[test]
  fn only_an_unknown_critical_chunk_is_an_error() {
    let header = &noisy_png(ColorType::Rgba, 8, false)[16..29];

    let reads = |id| {
      let png = png(&[(b"IHDR", header), (id, &[]), (b"IDAT", &[])]);

      PngReader::new(&png).is_ok()
    };

    assert!(!reads(b"NEWS"));
    assert!(reads(b"neWs"));
  }
}

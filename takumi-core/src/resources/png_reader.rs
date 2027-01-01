//! Reads PNG files a row at a time. <https://www.w3.org/TR/png-3/>

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]
use std::{
  array,
  mem::{swap, take},
  num::NonZeroU64,
};

use crate::bytes::Bytes;
use crate::resources::{
  deflate::crc32,
  image_decoder::{
    DecodeFailure::{self, Malformed, TooLarge, Truncated},
    Dispose, FrameInfo, PNG_SIGNATURE,
  },
};

/// Longest row this reads, as libpng's callers cap a file that lies about its size.
const MAX_ROW_BYTES: u64 = 64 << 20;

/// Most pixels this reads, whose widest samples still fit a 32-bit address space.
const MAX_PIXELS: u64 = 1 << 28;

/// Longest ICC profile this reads.
const MAX_PROFILE_LEN: usize = 64 << 20;

/// Bytes inflated at a time, past the ones a match reaches back to.
const WINDOW: usize = 32768;
const BUFFER: usize = 64 * 1024;

/// What a sample of a pixel means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ColorType {
  /// One gray sample.
  Grayscale = 0,
  /// Red, green and blue.
  Rgb = 2,
  /// An index into `PLTE`.
  Indexed = 3,
  /// Gray and alpha.
  GrayscaleAlpha = 4,
  /// Red, green, blue and alpha.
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
  /// Pixels across the image.
  pub width: u32,
  /// Rows of the image.
  pub height: u32,
  /// Bits of a sample, or of a palette index.
  pub bit_depth: u8,
  /// What the samples of a pixel mean.
  pub color_type: ColorType,
  /// Whether rows are stored in the seven passes of Adam7.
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
    let first = chunks.next().ok_or_else(|| chunks.end())?;

    if first.id != *b"IHDR" || !first.is_intact() {
      return Err(Malformed);
    }
    Self::parse(first.data)
      .map(|header| (header, chunks))
      .ok_or(Malformed)
  }

  fn parse(data: &[u8]) -> Option<Self> {
    let mut fields = Bytes::new(data);
    let width = fields.u32_be().ok()?;
    let height = fields.u32_be().ok()?;
    let &[bit_depth, color, 0, 0, interlace] = fields.rest() else {
      return None;
    };
    let color_type = match color {
      0 => ColorType::Grayscale,
      2 => ColorType::Rgb,
      3 => ColorType::Indexed,
      4 => ColorType::GrayscaleAlpha,
      6 => ColorType::Rgba,
      _ => return None,
    };
    let header = Self {
      width,
      height,
      bit_depth,
      color_type,
      interlaced: interlace == 1,
    };
    let depth_fits = match header.bit_depth {
      1 | 2 | 4 => matches!(color_type, ColorType::Grayscale | ColorType::Indexed),
      8 => true,
      16 => color_type != ColorType::Indexed,
      _ => false,
    };

    (header.width > 0 && header.height > 0 && depth_fits && interlace < 2).then_some(header)
  }

  fn bits_per_pixel(self) -> usize {
    self.color_type.channels() * usize::from(self.bit_depth)
  }

  /// Bytes a row of `width` pixels takes, without its filter byte.
  fn row_bytes(self, width: u32) -> usize {
    (width as usize * self.bits_per_pixel()).div_ceil(8)
  }
}

/// The CRC a chunk of type `id` holding `data` carries.
pub(crate) fn chunk_crc(id: &[u8; 4], data: &[u8]) -> u32 {
  crc32(crc32(0, id), data)
}

/// Reads an `fcTL` chunk, or none when its length or an op is wrong.
pub(crate) fn frame_control(data: &[u8]) -> Option<FrameInfo> {
  let mut fields = Bytes::new(data).at(4).ok()?;
  let width = fields.u32_be().ok()?;
  let height = fields.u32_be().ok()?;
  let x = fields.u32_be().ok()?;
  let y = fields.u32_be().ok()?;
  let delay = u64::from(fields.u16_be().ok()?);
  let unit = NonZeroU64::new(u64::from(fields.u16_be().ok()?)).or(NonZeroU64::new(100))?;
  let &[dispose, blends] = fields.rest() else {
    return None;
  };
  Some(FrameInfo {
    rect: (x, y, width, height),
    duration_ms: (delay * 1000 / unit).max(1) as u32,
    dispose: match dispose {
      0 => Dispose::Keep,
      1 => Dispose::Background,
      2 => Dispose::Previous,
      _ => return None,
    },
    blends: match blends {
      0 => false,
      1 => true,
      _ => return None,
    },
  })
}

/// Whether a frame has pixels, all of them on the canvas.
fn fits((x, y, width, height): (u32, u32, u32, u32), header: &Header) -> bool {
  let inside = |start: u32, length: u32, limit| {
    length > 0 && start.checked_add(length).is_some_and(|end| end <= limit)
  };

  inside(x, width, header.width) && inside(y, height, header.height)
}

/// One chunk of a PNG file.
#[derive(Clone, Copy)]
pub struct Chunk<'a> {
  /// The chunk type.
  pub id: [u8; 4],
  /// The payload.
  pub data: &'a [u8],
  crc: u32,
}

impl Chunk<'_> {
  /// Whether the CRC matches.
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

  /// The bytes after the last chunk read.
  pub fn rest(&self) -> &'a [u8] {
    self.0
  }

  /// The type of the next chunk, which may be cut short.
  fn next_id(&self) -> Option<[u8; 4]> {
    Bytes::new(self.0).at(4).ok()?.array().ok()
  }

  /// Whether the next chunk claims more than a chunk can hold.
  fn has_oversized_next(&self) -> bool {
    Bytes::new(self.0)
      .u32_be()
      .is_ok_and(|length| length > i32::MAX as u32)
  }

  /// Why no chunk follows: the file is cut short, unless the header there already is wrong.
  fn end(&self) -> DecodeFailure {
    let wrong = self.next_id().is_some_and(|id| {
      let known = [*b"IHDR", *b"PLTE", *b"IDAT", *b"IEND"].contains(&id);

      self.has_oversized_next() || (id[0] & 0x20 == 0 && !known)
    });

    if wrong { Malformed } else { Truncated }
  }
}

impl<'a> Iterator for Chunks<'a> {
  type Item = Chunk<'a>;

  fn next(&mut self) -> Option<Chunk<'a>> {
    let (id, data, crc) = crate::resources::image_decoder::next_png_chunk(&mut self.0)?;
    Some(Chunk { id, data, crc })
  }
}

/// A row of a frame, unfiltered, and the pixels of the frame it holds.
pub struct Row<'a> {
  /// The samples, packed as the file has them.
  pub samples: &'a [u8],
  /// Pixels in the row.
  pub width: usize,
  /// Column of the first pixel.
  pub x: usize,
  /// The row of the frame.
  pub y: usize,
  /// Columns from one pixel to the next.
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
  /// The `IHDR` of the file.
  pub header: Header,
  chunks: Chunks<'a>,
  palette: Option<&'a [u8]>,
  transparency: Option<&'a [u8]>,
  /// The compressed `iCCP` profile.
  profile: Option<&'a [u8]>,
  /// Frames the animation declares.
  frames: Option<u32>,
  /// The control of the frame at hand.
  pub(crate) frame: Option<FrameInfo>,
  /// Images left to read, the one at hand included.
  remaining: u32,
  next_sequence: u32,
  /// Whether the next chunk is the first of image data not read yet.
  pending: bool,
  /// Whether `IDAT` was read.
  has_image: bool,
}

impl<'a> PngReader<'a> {
  /// Reads up to the first image data.
  pub fn new(bytes: &'a [u8]) -> Result<Self, DecodeFailure> {
    let (header, chunks) = Header::read(bytes)?;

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
      pending: false,
      has_image: false,
    };

    reader.find_image()?;
    // The png crate's memory limit, which it meets on reaching the image data.
    if u64::from(header.width) * header.bits_per_pixel() as u64 / 8 > MAX_ROW_BYTES {
      return Err(TooLarge);
    }
    reader.remaining = match reader.frames {
      Some(frames) => frames + u32::from(reader.frame.is_none()),
      None => 1,
    };
    Ok(reader)
  }

  /// The size of the frame at hand.
  pub fn size(&self) -> (u32, u32) {
    match self.frame {
      Some(frame) => (frame.rect.2, frame.rect.3),
      None => (self.header.width, self.header.height),
    }
  }

  /// Pixels of the frame at hand, or an error for more than this reads.
  pub fn frame_pixels(&self) -> Result<usize, DecodeFailure> {
    let (width, height) = self.size();
    let pixels = u64::from(width) * u64::from(height);

    if pixels > MAX_PIXELS {
      return Err(TooLarge);
    }
    Ok(pixels as usize)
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
      // Image data is found by its header alone, so that a file cut inside it still has a size.
      let starts = match self.chunks.next_id() {
        Some(id) if id == *b"IDAT" => !self.has_image,
        Some(id) if id == *b"fdAT" => has_control && self.has_image,
        _ => false,
      };
      if starts && !self.chunks.has_oversized_next() {
        self.pending = true;
        return Ok(());
      }

      let chunk = self.chunks.next().ok_or_else(|| self.chunks.end())?;

      if !chunk.is_intact() {
        if chunk.is_critical() || chunk.id == *b"fdAT" {
          return Err(Malformed);
        }
        continue;
      }

      let data = chunk.data;

      match &chunk.id {
        b"PLTE"
          if self.palette.is_none()
            && (3..=768).contains(&data.len())
            && data.len().is_multiple_of(3) =>
        {
          // One that follows the image data cannot color it.
          self.palette = (!self.has_image).then_some(data);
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
          self.frames = Bytes::new(data)
            .u32_be()
            .ok()
            .filter(|frames| (1..=i32::MAX as u32).contains(frames));
        }
        b"fcTL" => {
          let frame = frame_control(data)
            .filter(|FrameInfo { rect, .. }| {
              fits(*rect, &self.header)
                && (self.has_image || (rect.2, rect.3) == (self.header.width, self.header.height))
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

    self.next_sequence = self.next_sequence.checked_add(1).ok_or(Malformed)?;
    Ok(rest)
  }

  /// The zlib stream of the image at hand, which ends with the chunk after its last one.
  fn image_data(&mut self) -> Result<ImageData<'a>, DecodeFailure> {
    if !take(&mut self.pending) {
      return Err(Malformed);
    }
    let first = self.chunks.next().ok_or_else(|| self.chunks.end())?;
    // As the png crate does, a damaged `fdAT` is read and a damaged `IDAT` is not.
    if first.is_critical() && !first.is_intact() {
      return Err(Malformed);
    }
    let mut stream = ImageData {
      input: &[],
      chunks: self.chunks.clone(),
      following: 0,
    };
    let mut chunk = first;

    self.has_image = true;
    self.remaining = self.remaining.saturating_sub(1);
    loop {
      let data = if chunk.id == *b"fdAT" {
        self.sequence(chunk.data)?
      } else {
        chunk.data
      };

      if stream.following == 0 {
        stream.input = data;
      }
      let mut after = self.chunks.clone();

      // The image ends where a chunk of another type starts, even one cut short.
      let next = after.next_id().ok_or(Truncated)?;

      if after.has_oversized_next() {
        return Err(Malformed);
      }
      if next != first.id {
        return Ok(stream);
      }
      chunk = after.next().ok_or_else(|| after.end())?;
      if chunk.is_critical() && !chunk.is_intact() {
        return Err(Malformed);
      }
      stream.following += 1;
      self.chunks = after;
    }
  }

  /// Moves to the next frame, past the image at hand if it was not read.
  pub(crate) fn next_frame(&mut self) -> Result<(), DecodeFailure> {
    if self.pending {
      self.image_data()?;
    }
    if self.remaining == 0 {
      return Err(Malformed);
    }
    self.find_image()
  }

  /// Passes each row of the image at hand to `draw`, in the order the file stores them.
  #[optimize(speed)]
  pub fn read_rows(&mut self, draw: &mut dyn FnMut(Row<'_>)) -> Result<(), DecodeFailure> {
    let (width, height) = self.size();
    self.frame_pixels()?;
    let stream = self.image_data()?;

    if self.header.color_type == ColorType::Indexed && self.palette.is_none() {
      return Err(Malformed);
    }

    let passes = if self.header.interlaced {
      &PASSES[..]
    } else {
      &[([0, 0], [1, 1])]
    };
    let passes = passes.iter().map(|&([x, y], [across, down])| {
      let width = width.saturating_sub(x).div_ceil(across);
      let height = height.saturating_sub(y).div_ceil(down);

      ([x, y], [across, down], width, height)
    });
    // The png crate, and so Chrome, counts a filter byte for each line of an Adam7 pass without
    // pixels. It reads on for them, and shows nothing when the stream stops short of its end.
    let beyond: usize = passes
      .clone()
      .filter(|&(.., width, _)| width == 0)
      .map(|(.., height)| height as usize)
      .sum();
    let passes = passes.filter(|&(.., width, _)| width > 0);
    let total = passes
      .clone()
      .map(|(.., width, height)| height as usize * (self.header.row_bytes(width) + 1))
      .fold(0, usize::saturating_add);
    let mut rows = Rows::new(
      stream,
      self.header.row_bytes(width),
      total.checked_add(beyond).ok_or(TooLarge)?,
      self.header.bits_per_pixel().div_ceil(8),
    );

    let mut previous = vec![0; rows.row_bytes];
    let mut current = vec![0; rows.row_bytes];

    for ([x, y], [across, down], width, _) in passes {
      rows.row_bytes = self.header.row_bytes(width);
      previous.fill(0);
      for y in (y..height).step_by(down as usize) {
        let len = rows.row_bytes;
        let bpp = rows.bytes_per_pixel;
        let (&filter, row) = rows.filtered()?.split_first().ok_or(Malformed)?;
        let above = previous.get(..len).ok_or(Malformed)?;
        let target = current.get_mut(..len).ok_or(Malformed)?;
        unfilter(filter, bpp, above, row, target)?;
        draw(Row {
          samples: target,
          width: width as usize,
          x: x as usize,
          y: y as usize,
          step: across as usize,
        });
        swap(&mut previous, &mut current);
      }
    }
    rows.row_bytes = 0;
    for _ in 0..beyond {
      if let Err(error) = rows.filtered() {
        if rows.decoder.is_done() {
          break;
        }
        return Err(error);
      }
    }
    Ok(())
  }

  /// The image at hand as straight-alpha RGBA.
  #[optimize(speed)]
  #[allow(
    clippy::expect_used,
    reason = "Adam7 passes are bounded by the validated frame"
  )]
  pub fn read_rgba(&mut self) -> Result<Vec<u8>, DecodeFailure> {
    let pixels = self.frame_pixels()?;
    let stride = self.size().0 as usize * 4;
    let colors = self.colors();
    let header = self.header;
    let mut rgba = vec![0; pixels * 4];
    if !header.interlaced && header.color_type == ColorType::Rgba && header.bit_depth == 8 {
      let stream = self.image_data()?;
      let mut rows = Rows::new(stream, stride, (stride + 1) * self.size().1 as usize, 4);
      let previous = vec![0; stride];
      let mut above = previous.as_slice();
      for target in rgba.chunks_exact_mut(stride) {
        let (&filter, row) = rows.filtered()?.split_first().ok_or(Malformed)?;
        unfilter(filter, 4, above, row, target)?;
        above = target;
      }
      return Ok(rgba);
    }
    let mut spread = vec![0; if header.interlaced { stride } else { 0 }];

    self.read_rows(&mut |row| {
      let target = rgba
        .get_mut(row.y * stride..(row.y + 1) * stride)
        .expect("Adam7 row fits the frame");

      if row.step == 1 && row.x == 0 {
        colors.write_rgba(&header, row.samples, target);
        return;
      }

      let pixels = spread
        .get_mut(..row.width * 4)
        .expect("Adam7 pass fits a full row");

      colors.write_rgba(&header, row.samples, pixels);
      scatter(
        pixels,
        target
          .get_mut(row.x * 4..)
          .expect("Adam7 pass starts in the row"),
        row.step,
      );
    })?;
    Ok(rgba)
  }

  /// What the pixels of this file mean.
  pub fn colors(&self) -> Colors {
    Colors::new(&self.header, self.palette, self.transparency)
  }

  /// The RGB entries of `PLTE`.
  pub fn palette(&self) -> Option<&'a [u8]> {
    self.palette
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
    fdeflate::decompress_to_vec_bounded(profile, MAX_PROFILE_LEN).ok()
  }
}

/// Writes each RGBA pixel of `pixels` to every `step`th one of `target`.
#[optimize(speed)]
#[inline(never)]
fn scatter(pixels: &[u8], target: &mut [u8], step: usize) {
  let targets = target.as_chunks_mut::<4>().0.iter_mut().step_by(step);

  for (&pixel, target) in pixels.as_chunks::<4>().0.iter().zip(targets) {
    *target = pixel;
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
    } else if header.color_type == ColorType::Grayscale && header.bit_depth <= 8 {
      let levels = (1 << header.bit_depth) - 1;

      for (level, entry) in table.iter_mut().enumerate().take(levels + 1) {
        let gray = (level * 255 / levels) as u8;
        let is_clear =
          transparency.is_some_and(|color| color.get(1).is_some_and(|&v| usize::from(v) == level));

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

  #[allow(clippy::expect_used, reason = "a byte selects one of 256 entries")]
  fn color(&self, sample: u8) -> [u8; 4] {
    *self
      .table
      .get(usize::from(sample))
      .expect("the table covers every byte")
  }

  /// The alpha of a pixel that is one sample of at most 8 bits.
  pub fn alpha(&self, sample: u8) -> u8 {
    self.color(sample)[3]
  }

  /// Whether `tRNS` makes the pixel of these `samples`, more than one byte, transparent.
  pub fn is_transparent(&self, samples: &[u8]) -> bool {
    self.transparent.as_deref() == Some(samples)
  }

  /// Writes the pixels in `samples` as straight-alpha RGBA, 16-bit samples as their high bytes.
  #[optimize(speed)]
  #[inline(never)]
  pub(crate) fn write_rgba(&self, header: &Header, samples: &[u8], rgba: &mut [u8]) {
    let pixels = rgba.as_chunks_mut::<4>().0;
    let depth = usize::from(header.bit_depth);

    match (header.color_type, depth) {
      (ColorType::Rgba, 8) => rgba.copy_from_slice(samples),
      (ColorType::Rgb, 8) if self.transparent.is_none() => {
        // Four RGB pixels expand into one 16-byte store.
        let (input, tail) = samples.as_chunks::<12>();
        let (output, rest) = rgba.as_chunks_mut::<16>();
        for (&[r0, g0, b0, r1, g1, b1, r2, g2, b2, r3, g3, b3], pixel) in input.iter().zip(output) {
          *pixel = [
            r0, g0, b0, 255, r1, g1, b1, 255, r2, g2, b2, 255, r3, g3, b3, 255,
          ];
        }
        for (pixel, &[red, green, blue]) in rest
          .as_chunks_mut::<4>()
          .0
          .iter_mut()
          .zip(tail.as_chunks::<3>().0)
        {
          *pixel = [red, green, blue, 255];
        }
      }
      (ColorType::Rgb, 16) if self.transparent.is_none() => {
        for (pixel, &[red, _, green, _, blue, _]) in pixels.iter_mut().zip(samples.as_chunks().0) {
          *pixel = [red, green, blue, 255];
        }
      }
      (ColorType::Rgba, 16) => {
        let (blocks, rest) = rgba.as_chunks_mut::<16>();
        let (input, tail) = samples.as_chunks::<32>();
        for (out, row) in blocks.iter_mut().zip(input) {
          *out = [
            row[0], row[2], row[4], row[6], row[8], row[10], row[12], row[14], row[16], row[18],
            row[20], row[22], row[24], row[26], row[28], row[30],
          ];
        }
        for (byte, &[high, _]) in rest.iter_mut().zip(tail.as_chunks().0) {
          *byte = high;
        }
      }
      (ColorType::Grayscale | ColorType::Indexed, 8) => {
        for (pixel, &index) in pixels.iter_mut().zip(samples) {
          *pixel = self.color(index);
        }
      }
      (ColorType::Grayscale | ColorType::Indexed, ..8) => {
        let count = 8 / depth;
        let mask = (1u8 << depth) - 1;
        for (group, &byte) in pixels.chunks_mut(count).zip(samples) {
          for (index, pixel) in group.iter_mut().enumerate() {
            *pixel = self.color((byte >> (8 - depth * (index + 1))) & mask);
          }
        }
      }
      (color_type, _) => {
        let step = depth / 8;
        let channels = color_type.channels();

        for (pixel, samples) in pixels.iter_mut().zip(samples.chunks_exact(channels * step)) {
          let alpha = || if self.is_transparent(samples) { 0 } else { 255 };
          *pixel = match (color_type, samples) {
            (ColorType::Grayscale, &[gray, _]) => [gray, gray, gray, alpha()],
            (ColorType::GrayscaleAlpha, &[gray, a] | &[gray, _, a, _]) => [gray, gray, gray, a],
            (ColorType::Rgb, &[r, g, b] | &[r, _, g, _, b, _]) => [r, g, b, alpha()],
            _ => continue,
          };
        }
      }
    }
  }
}

/// Validated IDAT or fdAT chunks. The inflater borrows one payload at a time.
struct ImageData<'a> {
  input: &'a [u8],
  chunks: Chunks<'a>,
  following: usize,
}

impl ImageData<'_> {
  fn advance(&mut self) -> Result<(), DecodeFailure> {
    let chunk = self.chunks.next().ok_or(Truncated)?;
    self.following -= 1;
    self.input = if chunk.id == *b"fdAT" {
      Bytes::new(chunk.data).at(4).map_err(|_| Malformed)?.rest()
    } else {
      chunk.data
    };
    Ok(())
  }
}

/// The rows of an image, inflated as they are read.
struct Rows<'a> {
  stream: ImageData<'a>,
  decoder: Box<fdeflate::Decompressor>,
  buffer: Vec<u8>,
  /// Where the next row starts in `buffer`, and where the data there ends.
  start: usize,
  filled: usize,
  /// Bytes the rows not inflated yet take.
  left: usize,
  bytes_per_pixel: usize,
  row_bytes: usize,
}

impl<'a> Rows<'a> {
  /// Rows of at most `row_bytes`, `total` bytes with their filters.
  fn new(stream: ImageData<'a>, row_bytes: usize, total: usize, bytes_per_pixel: usize) -> Self {
    let mut decoder = Box::new(fdeflate::Decompressor::new());
    decoder.ignore_adler32();
    Self {
      stream,
      decoder,
      buffer: vec![0; total.min(WINDOW + BUFFER.max(row_bytes + 1))],
      start: 0,
      filled: 0,
      left: total,
      bytes_per_pixel,
      row_bytes,
    }
  }

  #[optimize(speed)]
  fn filtered(&mut self) -> Result<&[u8], DecodeFailure> {
    let len = self.row_bytes + 1;

    while self.filled - self.start < len {
      if self.filled == self.buffer.len() {
        let kept = self.start.min(self.filled.saturating_sub(WINDOW));

        self.buffer.copy_within(kept..self.filled, 0);
        self.start -= kept;
        self.filled -= kept;
      }

      let end = (self.filled + self.left).min(self.buffer.len());
      while self.stream.input.is_empty() && self.stream.following > 0 {
        self.stream.advance()?;
      }
      let (consumed, written) = self
        .decoder
        .read(
          self.stream.input,
          self.buffer.get_mut(..end).ok_or(Malformed)?,
          self.filled,
          self.stream.following == 0,
        )
        .map_err(|_| Malformed)?;
      if consumed == 0 && written == 0 {
        return Err(Malformed);
      }
      self.stream.input = self.stream.input.get(consumed..).ok_or(Malformed)?;
      self.left -= written;
      self.filled += written;
    }

    let row = self
      .buffer
      .get(self.start..self.start + len)
      .ok_or(Malformed)?;

    self.start += len;
    Ok(row)
  }
}

// The WASM builds optimize this crate for size, so each pixel loop asks for speed.
/// Undoes a row's `filter`, from the row `above` it. <https://www.w3.org/TR/png-3/#9Filters>
#[optimize(speed)]
#[inline(never)]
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
    // Four pixels at once are slower than one at a time in WASM.
    1 if bytes_per_pixel == 3 && cfg!(not(target_arch = "wasm32")) => {
      add_left::<3, 12>(row, output)
    }
    1 if bytes_per_pixel == 4 && cfg!(not(target_arch = "wasm32")) => {
      add_left::<4, 16>(row, output)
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

/// Adds to each pixel of `N` bytes the one on its left, four pixels of a `GROUP` at once: the
/// running sums within the group need two vector additions, and the group before it a third.
#[optimize(speed)]
#[allow(
  clippy::indexing_slicing,
  reason = "the filter runs on complete rows grouped by pixel width"
)]
fn add_left<const N: usize, const GROUP: usize>(row: &[u8], output: &mut [u8]) {
  let (groups, tail) = row.as_chunks::<GROUP>();
  let (outputs, output_tail) = output.as_chunks_mut::<GROUP>();
  let add = |a: [u8; GROUP], b: [u8; GROUP]| array::from_fn(|i| a[i].wrapping_add(b[i]));
  let shifted = |a: [u8; GROUP], by: usize| array::from_fn(|i| if i < by { 0 } else { a[i - by] });
  let mut left = [0; GROUP];

  for (output, &group) in outputs.iter_mut().zip(groups) {
    let pairs = add(group, shifted(group, N));
    let sums = add(add(pairs, shifted(pairs, 2 * N)), left);

    *output = sums;
    left = array::from_fn(|i| sums[GROUP - N + i % N]);
  }
  for (index, &byte) in tail.iter().enumerate() {
    let before = if index < N {
      left[index]
    } else {
      output_tail[index - N]
    };

    output_tail[index] = byte.wrapping_add(before);
  }
}

/// Runs `$body` for each `$index` below `$n`, at most 8. A crate built for size does not unroll
/// loops, even in a function that asks for speed.
macro_rules! each_channel {
  ($n:ident, $index:ident, $body:block) => {
    each_channel!(@ $n, $index, $body, 0 1 2 3 4 5 6 7)
  };
  (@ $n:ident, $index:ident, $body:block, $($at:literal)*) => {
    $(if $at < $n {
      let $index = $at;
      $body
    })*
  };
}

/// Undoes a filter that predicts each pixel of `N` bytes from the one on its left.
#[optimize(speed)]
#[allow(
  clippy::indexing_slicing,
  reason = "the filter runs on complete rows grouped by pixel width"
)]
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
        each_channel!(N, index, {
          left[index] = row[index].wrapping_add(left[index]);
        });
        *output = left;
      }
    }
    3 => {
      for ((output, row), above) in pixels {
        each_channel!(N, index, {
          left[index] = row[index].wrapping_add(left[index].midpoint(above[index]));
        });
        *output = left;
      }
    }
    // Keep the previous samples as bytes in WASM. Native SIMD compares the widened lanes together.
    #[cfg(target_arch = "wasm32")]
    _ => {
      let mut above_left = [0; N];

      for ((output, row), above) in pixels {
        if *above == above_left {
          each_channel!(N, index, {
            left[index] = row[index].wrapping_add(left[index]);
          });
        } else {
          each_channel!(N, index, {
            let predicted = paeth(
              i16::from(left[index]),
              i16::from(above[index]),
              i16::from(above_left[index]),
            );
            left[index] = row[index].wrapping_add(predicted as u8);
          });
        }
        *output = left;
        above_left = *above;
      }
    }
    #[cfg(not(target_arch = "wasm32"))]
    _ => {
      let mut left = [0_i16; N];
      let mut above_left = [0_i16; N];

      for ((output, row), above) in pixels {
        // Under a flat row the left pixel always is the closest, which spares comparing.
        if above.map(i16::from) == above_left {
          each_channel!(N, index, {
            output[index] = row[index].wrapping_add(left[index] as u8);
          });
        } else {
          each_channel!(N, index, {
            let predicted = paeth(left[index], i16::from(above[index]), above_left[index]);

            output[index] = row[index].wrapping_add(predicted as u8);
          });
        }
        each_channel!(N, index, {
          left[index] = i16::from(output[index]);
          above_left[index] = i16::from(above[index]);
        });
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
  use std::io::Cursor;

  use png::{ColorType as PngColorType, Decoder, Transformations};

  use super::{Chunks, ColorType, PASSES, PngReader};
  use crate::resources::{
    image_decoder::{DecodeFailure, PNG_SIGNATURE},
    png_reader::chunk_crc,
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

    let stream = fdeflate::compress_to_vec(&rows);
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
  fn a_chunk_too_long_for_the_format_after_the_image_is_malformed() {
    let mut png = noisy_png(ColorType::Rgb, 8, false);
    let end = png.len() - 12;

    png[end] = 0x80;
    assert_eq!(
      PngReader::new(&png).unwrap().read_rgba(),
      Err(DecodeFailure::Malformed)
    );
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

    let pixels = PngReader::new(&png).and_then(|mut reader| reader.read_rgba());

    assert_eq!(pixels.err(), Some(DecodeFailure::TooLarge));
  }

  #[test]
  fn an_interlaced_image_longer_than_the_buffer_reads() {
    let height = 200_000_u32;
    let mut header: [u8; 13] = noisy_png(ColorType::Grayscale, 8, true)[16..29]
      .try_into()
      .unwrap();

    header[..4].copy_from_slice(&1_u32.to_be_bytes());
    header[4..8].copy_from_slice(&height.to_be_bytes());

    let data = fdeflate::compress_to_vec(&vec![0; 4 * height as usize]);
    let png = png(&[(b"IHDR", &header), (b"IDAT", &data), (b"IEND", &[])]);
    let pixels = PngReader::new(&png).unwrap().read_rgba().unwrap();

    assert_eq!(pixels, [0, 0, 0, 255].repeat(height as usize));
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

//! GIF89a blocks and LZW strings.
//! <https://www.w3.org/Graphics/GIF/spec-gif89a.txt>

use super::{
  DecodeError,
  DecodeFailure::{self, Malformed, TooLarge, Truncated},
  DecodeResult, DetectedImageFormat, Dispose, FrameInfo, MAX_ANIMATION_TOTAL_PIXELS,
  check_dimensions, check_max_dimensions,
};

const MAX_CODE_BITS: u32 = 12;
/// How far decoding can read beyond the last pixel, in codes including the last one.
const LOOKAHEAD: u32 = 6;
/// The original reader's limit for a stored profile or compressed frame.
const MAX_BUFFER_BYTES: usize = 50_000_000;
const TABLE_SIZE: usize = 1 << MAX_CODE_BITS;

pub(super) struct Reader<'a> {
  pub(super) size: (u32, u32),
  palette: &'a [u8],
  rest: &'a [u8],
  control: [u8; 4],
  pixels: u64,
}

pub(super) struct Frame<'a> {
  pub(super) info: FrameInfo,
  pub(super) palette: &'a [u8],
  pub(super) transparent: Option<u8>,
  pub(super) interlaced: bool,
  color_bits: u32,
  blocks: &'a [u8],
  complete: bool,
  compressed: usize,
}

fn error(cause: DecodeFailure) -> DecodeError {
  DecodeError::format(DetectedImageFormat::Gif, cause)
}

fn number(bytes: [u8; 2]) -> u32 {
  u32::from(u16::from_le_bytes(bytes))
}

fn palette(input: &[u8], flags: u8) -> DecodeResult<(&[u8], &[u8])> {
  let size = if flags & 0x80 == 0 {
    0
  } else {
    6 << (flags & 7)
  };
  input.split_at_checked(size).ok_or_else(|| error(Truncated))
}

impl<'a> Reader<'a> {
  pub(super) fn new(input: &'a [u8]) -> DecodeResult<Self> {
    let (signature, rest) = input.split_first_chunk().ok_or_else(|| error(Truncated))?;
    if !matches!(signature, b"GIF87a" | b"GIF89a") {
      return Err(error(Malformed));
    }
    let (&[w0, w1, h0, h1, flags, _, _], rest) =
      rest.split_first_chunk().ok_or_else(|| error(Truncated))?;
    let (palette, rest) = palette(rest, flags)?;
    let size = (number([w0, w1]), number([h0, h1]));
    let mut reader = Self {
      size,
      palette,
      rest,
      control: [0; 4],
      pixels: 0,
    };
    if rest.len() < 2 {
      return Err(error(Truncated));
    }
    reader.extensions(true)?;
    check_dimensions(size.0, size.1)?;
    Ok(reader)
  }

  fn extensions(&mut self, header: bool) -> DecodeResult<()> {
    while let [0x21, label, data @ ..] = self.rest {
      if !matches!(*label, 0x01 | 0xF9 | 0xFE | 0xFF) {
        return Err(error(Malformed));
      }
      let mut rest = data;
      let mut last = &[][..];
      let mut profile = None;
      let mut stored = 0;
      loop {
        let (&length, tail) = rest.split_first().ok_or_else(|| error(Truncated))?;
        if length == 0 {
          self.rest = tail;
          break;
        }
        let first = last.is_empty();
        (last, rest) = tail
          .split_at_checked(usize::from(length))
          .ok_or_else(|| error(Truncated))?;
        if header && *label == 0xFF {
          if first {
            // XMP retains sub-block lengths. ICC stores only the payload.
            profile = match last {
              b"XMP DataXMP" => Some(1),
              b"ICCRGBG1012" => Some(0),
              _ => None,
            };
          } else if let Some(overhead) = profile {
            stored += last.len() + overhead;
            if stored > MAX_BUFFER_BYTES {
              return Err(error(TooLarge));
            }
          }
        }
      }
      if *label == 0xF9 {
        self.control = last.try_into().map_err(|_| error(Malformed))?;
      }
    }
    if self.rest.len() < 2 && !self.at_end() {
      return Err(error(Truncated));
    }
    Ok(())
  }

  pub(super) fn at_end(&self) -> bool {
    self.rest.first() == Some(&0x3B)
  }

  fn within_budget(&mut self, frame: &Frame) -> DecodeResult<bool> {
    let (_, _, width, height) = frame.info.rect;
    check_max_dimensions(width, height)?;
    let screen = u64::from(self.size.0) * u64::from(self.size.1);
    self.pixels += screen.max(u64::from(width) * u64::from(height));
    Ok(self.pixels <= MAX_ANIMATION_TOTAL_PIXELS)
  }

  pub(super) fn next_info(&mut self) -> DecodeResult<Option<FrameInfo>> {
    let Some(frame) = self.read()? else {
      return Ok(None);
    };
    // The timeline consumes the whole compressed frame before checking dimensions.
    if !frame.complete {
      return Err(error(Truncated));
    }
    if frame.compressed >= MAX_BUFFER_BYTES {
      return Err(error(TooLarge));
    }
    Ok(self.within_budget(&frame)?.then_some(frame.info))
  }

  pub(super) fn next(&mut self) -> DecodeResult<Option<Frame<'a>>> {
    let Some(frame) = self.read()? else {
      return Ok(None);
    };
    Ok(self.within_budget(&frame)?.then_some(frame))
  }

  pub(super) fn read(&mut self) -> DecodeResult<Option<Frame<'a>>> {
    if self.at_end() {
      return Ok(None);
    }
    self.extensions(false)?;
    let rest = match self.rest {
      [0x2C, rest @ ..] => rest,
      [0x3B, ..] => return Ok(None),
      _ => return Err(error(Malformed)),
    };
    let (&[x0, x1, y0, y1, w0, w1, h0, h1, flags], rest) =
      rest.split_first_chunk().ok_or_else(|| error(Truncated))?;
    let (local, rest) = palette(rest, flags)?;
    let palette = if local.is_empty() {
      self.palette
    } else {
      local
    };
    let (&color_bits, blocks) = rest.split_first().ok_or_else(|| error(Truncated))?;
    if blocks.is_empty() {
      return Err(error(Truncated));
    }
    if palette.is_empty() || !(1..MAX_CODE_BITS).contains(&u32::from(color_bits)) {
      return Err(error(Malformed));
    }
    let (width, height) = (number([w0, w1]), number([h0, h1]));

    // A complete picture can survive a missing terminator. The timeline needs the whole block.
    // The first length is read with the descriptor. An empty first block leads into the next length.
    let blocks = blocks.strip_prefix(&[0]).unwrap_or(blocks);
    let mut rest = blocks;
    let mut compressed = 0;
    while let Some((&length, tail)) = rest.split_first() {
      if length == 0 {
        break;
      }
      compressed += usize::from(length);
      rest = tail.get(usize::from(length)..).unwrap_or_default();
    }
    self.rest = rest.get(1..).unwrap_or_default();
    let [control, d0, d1, index] = self.control;
    self.control = [0; 4];
    let transparent = (control & 1 != 0).then_some(index);
    Ok(Some(Frame {
      info: FrameInfo {
        rect: (number([x0, x1]), number([y0, y1]), width, height),
        duration_ms: (number([d0, d1]) * 10).max(1),
        blends: transparent.is_some(),
        dispose: match control >> 2 & 7 {
          2 => Dispose::Background,
          3 => Dispose::Previous,
          _ => Dispose::Keep,
        },
      },
      palette,
      transparent,
      interlaced: flags & 0x40 != 0,
      color_bits: color_bits.into(),
      blocks: &blocks[..blocks.len() - rest.len()],
      complete: !rest.is_empty(),
      compressed,
    }))
  }
}

#[derive(Default)]
pub(super) struct Lzw {
  indices: Vec<u8>,
  starts: Vec<u32>,
}

/// A sub-block can end in the middle of a code. Bits left over go below the next bytes.
struct Codes<'a> {
  blocks: &'a [u8],
  data: &'a [u8],
  ahead: u64,
  bits: u32,
}

impl Codes<'_> {
  fn resume(&mut self, complete: bool) -> DecodeResult<()> {
    if self.data.is_empty() {
      if let Some((&length, tail)) = self.blocks.split_first() {
        (self.data, self.blocks) = tail.split_at(tail.len().min(usize::from(length)));
      }
      if self.data.is_empty() && !complete {
        return Err(error(Truncated));
      }
    }
    Ok(())
  }

  #[inline(always)]
  fn refill(&mut self) {
    let bytes = (64 - self.bits) as usize / 8;
    if let Some(word) = self.data.first_chunk() {
      self.ahead |= u64::from_le_bytes(*word) << self.bits;
      self.data = &self.data[bytes..];
      self.bits += bytes as u32 * 8;
    } else {
      let n = bytes.min(self.data.len());
      let mut word = [0; 8];
      word[..n].copy_from_slice(&self.data[..n]);
      self.ahead |= u64::from_le_bytes(word) << self.bits;
      self.bits += n as u32 * 8;
      self.data = &self.data[n..];
    }
  }

  #[inline(always)]
  fn take(&mut self, size: u32) -> usize {
    let code = self.ahead as usize & ((1 << size) - 1);
    self.bits -= size;
    self.ahead >>= size;
    code
  }
}

impl Lzw {
  #[optimize(speed)]
  pub(super) fn decode(&mut self, frame: &Frame) -> DecodeResult<&[u8]> {
    let (_, _, width, height) = frame.info.rect;
    let count = (width * height) as usize;
    let exhausted = if frame.complete { Malformed } else { Truncated };
    let mut input = Codes {
      blocks: frame.blocks,
      data: &[],
      ahead: 0,
      bits: 0,
    };
    let clear = 1usize << frame.color_bits;
    let mut size = frame.color_bits + 1;
    let mut next = clear + 2;
    self.indices.resize(count, 0);
    self.starts.resize(TABLE_SIZE + 1, 0);
    let indices = &mut self.indices;
    let starts = &mut self.starts;
    let mut at = 0;
    let row = if frame.interlaced {
      width as usize
    } else {
      count
    };
    // 'at' includes the string in progress. 'written' only counts pixels that
    // fit in the current output row, or the whole frame when not interlaced.
    let mut written = 0;
    if count == 0 {
      return if frame.interlaced && height == 0 {
        Ok(indices)
      } else {
        Err(error(exhausted))
      };
    }
    loop {
      input.resume(frame.complete)?;
      let end = (written / row + 1) * row;
      let started = written;
      let bytes = input.data.len();
      let continuing = next != clear + 2 && written == at;
      // Any tail of the previous string is delivered first.
      written = at.min(end);
      if at > end {
        if written == count {
          break;
        }
        continue;
      }
      if next == clear + 2 {
        if input.bits < size {
          input.refill();
        }
        if input.bits < size {
          if input.blocks.is_empty() {
            return Err(error(exhausted));
          }
          continue;
        }
        let code = input.take(size);
        if code == clear {
          continue;
        }
        if code == clear + 1 {
          return Err(error(exhausted));
        }
        if code > clear {
          return Err(error(Malformed));
        }
        starts[next] = at as u32;
        next += 1;
        indices[at] = code as u8;
        at += 1;
        written = at;
      }

      // A group of independent codes shares a width and a dictionary. Keep the
      // same lookahead at an output boundary, including on malformed streams.
      loop {
        input.refill();
        if input.bits < size {
          if input.blocks.is_empty() {
            if at == count {
              return Ok(indices);
            }
            return Err(error(exhausted));
          }
          break;
        }
        let available = next - 1;
        let group = LOOKAHEAD
          .min(input.bits / size)
          .min((1usize << size).saturating_sub(available).max(1) as u32);
        for _ in 0..group {
          let code = input.take(size);
          if code >= next {
            return Err(error(Malformed));
          }
          if at == count {
            return Ok(indices);
          }
          if code == clear + 1 {
            return Err(error(exhausted));
          }
          if code == clear {
            next = clear + 2;
            size = frame.color_bits + 1;
            break;
          }

          if next <= TABLE_SIZE {
            starts[next] = at as u32;
          }
          if code < clear {
            indices[at] = code as u8;
            at += 1;
          } else {
            // A dictionary entry is a previous string and the next string's first byte.
            let start = starts[code] as usize;
            let stop = starts[code + 1] as usize;
            let len = stop - start + 1;
            if stop == at {
              indices[at] = indices[start];
            }
            indices.copy_within(start..start + len.min(count - at), at);
            at += len;
          }
          if at <= end {
            written = at;
          }
          if next <= TABLE_SIZE {
            next += 1;
            if next > 1 << size && size < MAX_CODE_BITS {
              size += 1;
            }
          }
          if code >= available || at > end {
            break;
          }
        }
        if next == clear + 2 || at >= end {
          break;
        }
      }
      if written == count {
        break;
      }
      // Without a pending string, a continuation that consumes no bytes ends
      // the current sub-block even if it delivered pixels from buffered bits.
      if continuing && bytes == input.data.len() {
        if bytes == 0 && written == started {
          return Err(error(Malformed));
        }
        input.data = &[];
      }
    }
    Ok(indices)
  }
}

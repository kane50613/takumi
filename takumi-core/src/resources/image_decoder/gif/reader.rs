//! GIF89a blocks and LZW strings.
//! <https://www.w3.org/Graphics/GIF/spec-gif89a.txt>

use super::{
  DecodeError,
  DecodeFailure::{self, Malformed, TooLarge, Truncated},
  DecodeResult, DetectedImageFormat, Dispose, FrameInfo, ImageLimits,
};
use crate::{bytes::Bytes, resources::bits::Bits};
use std::num::NonZeroU32;

const MAX_CODE_BITS: u32 = 12;
/// How far decoding can read beyond the last pixel, in codes including the last one.
const LOOKAHEAD: u32 = 6;
/// The original reader's limit for a stored profile or compressed frame.
const MAX_BUFFER_BYTES: usize = 50_000_000;
const TABLE_SIZE: usize = 1 << MAX_CODE_BITS;

pub(super) struct Gif<'a> {
  pub(super) size: (u32, u32),
  palette: &'a [u8],
  input: Bytes<'a>,
  control: [u8; 4],
  frames: usize,
  pixels: u64,
  limits: ImageLimits,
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

fn palette<'a>(input: &mut Bytes<'a>, flags: u8) -> DecodeResult<&'a [u8]> {
  let size = if flags & 0x80 == 0 {
    0
  } else {
    6 << (flags & 7)
  };
  input.take(size).map_err(|_| error(Truncated))
}

impl<'a> Gif<'a> {
  pub(super) fn new(input: &'a [u8], limits: ImageLimits) -> DecodeResult<Self> {
    let mut fields = Bytes::new(input);
    let signature = fields.take(6).map_err(|_| error(Truncated))?;
    if !matches!(signature, b"GIF87a" | b"GIF89a") {
      return Err(error(Malformed));
    }
    let mut screen = fields.sub(7).map_err(|_| error(Truncated))?;
    let width = screen.u16_le().map_err(|_| error(Truncated))?;
    let height = screen.u16_le().map_err(|_| error(Truncated))?;
    let flags = screen.u8().map_err(|_| error(Truncated))?;
    let palette = palette(&mut fields, flags)?;
    let size = (width.into(), height.into());
    let mut reader = Self {
      size,
      palette,
      input: fields,
      control: [0; 4],
      frames: 0,
      pixels: 0,
      limits,
    };
    if fields.len() < 2 {
      return Err(error(Truncated));
    }
    reader.extensions(true)?;
    limits.check(size.0, size.1)?;
    Ok(reader)
  }

  fn extensions(&mut self, header: bool) -> DecodeResult<()> {
    while let [0x21, label, data @ ..] = self.input.rest() {
      if !matches!(*label, 0x01 | 0xF9 | 0xFE | 0xFF) {
        return Err(error(Malformed));
      }
      let mut rest = Bytes::new(data);
      let mut last = &[][..];
      let mut profile = None;
      let mut stored = 0;
      loop {
        let length = rest.u8().map_err(|_| error(Truncated))?;
        if length == 0 {
          self.input = rest;
          break;
        }
        let first = last.is_empty();
        last = rest.take(length.into()).map_err(|_| error(Truncated))?;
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
    if self.input.len() < 2 && !self.at_end() {
      return Err(error(Truncated));
    }
    Ok(())
  }

  fn at_end(&self) -> bool {
    {
      let mut input = self.input;
      input.u8() == Ok(0x3B)
    }
  }

  fn within_budget(&mut self, frame: &Frame) -> DecodeResult<bool> {
    let (_, _, width, height) = frame.info.rect;
    self.limits.check_frame(width, height)?;
    let screen = u64::from(self.size.0) * u64::from(self.size.1);
    let cost = screen.max(u64::from(width) * u64::from(height));
    self.frames += 1;
    self.pixels += cost;
    if self.frames <= self.limits.max_animation_frames
      && self.pixels <= self.limits.max_animation_pixels
    {
      return Ok(true);
    }
    if self.frames > 1 {
      return Ok(false);
    }

    // GIF has no frame count. Look ahead only if an animation would lose its first frame.
    if matches!(self.read(), Ok(Some(_))) {
      return Err(DecodeError::OverBudget(width, height));
    }
    Ok(true)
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

  fn read(&mut self) -> DecodeResult<Option<Frame<'a>>> {
    if self.at_end() {
      return Ok(None);
    }
    self.extensions(false)?;
    let mut fields = self.input;
    match fields.u8() {
      Ok(0x2C) => {}
      Ok(0x3B) => return Ok(None),
      _ => return Err(error(Malformed)),
    }
    let mut word = || fields.u16_le().map(u32::from).map_err(|_| error(Truncated));
    let (x, y, width, height) = (word()?, word()?, word()?, word()?);
    let flags = fields.u8().map_err(|_| error(Truncated))?;
    let local = palette(&mut fields, flags)?;
    let palette = if local.is_empty() {
      self.palette
    } else {
      local
    };
    let color_bits = fields.u8().map_err(|_| error(Truncated))?;
    let blocks = fields.rest();
    if blocks.is_empty() {
      return Err(error(Truncated));
    }
    if palette.is_empty() || !(1..MAX_CODE_BITS).contains(&u32::from(color_bits)) {
      return Err(error(Malformed));
    }

    // A complete picture can survive a missing terminator. The timeline needs the whole block.
    // The first length is read with the descriptor. An empty first block leads into the next length.
    let blocks = blocks.strip_prefix(&[0]).unwrap_or(blocks);
    let mut remaining = Bytes::new(blocks);
    let mut compressed = 0;
    let mut complete = false;
    while let Ok(length) = remaining.u8() {
      if length == 0 {
        complete = true;
        break;
      }
      compressed += usize::from(length);
      if remaining.skip(length.into()).is_err() {
        remaining = Bytes::new(&[]);
        break;
      }
    }
    self.input = remaining;
    let consumed = blocks.len() - self.input.len() - usize::from(complete);
    let [control, d0, d1, index] = self.control;
    self.control = [0; 4];
    let transparent = (control & 1 != 0).then_some(index);
    Ok(Some(Frame {
      info: FrameInfo {
        rect: (x, y, width, height),
        duration_ms: (u32::from(
          Bytes::new(&[d0, d1])
            .u16_le()
            .map_err(|_| error(Truncated))?,
        ) * 10)
          .max(1),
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
      blocks: blocks.get(..consumed).ok_or_else(|| error(Truncated))?,
      complete,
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
  blocks: Bytes<'a>,
  bits: Bits<'a>,
}

impl Codes<'_> {
  fn resume(&mut self) {
    if self.bits.input.is_empty()
      && let Ok(length) = self.blocks.u8()
    {
      self.bits.input = self
        .blocks
        .sub(length.into())
        .unwrap_or_else(|_| std::mem::replace(&mut self.blocks, Bytes::new(&[])));
    }
  }
}

impl Lzw {
  #[optimize(speed)]
  pub(super) fn decode(&mut self, frame: &Frame, screen: (u32, u32)) -> DecodeResult<&[u8]> {
    let (_, _, width, height) = frame.info.rect;
    // Nothing past the last pixel the screen shows is decoded. A frame beside the screen still has
    // to open with one.
    let shown = frame
      .rows(screen)
      .map(|(source, _, columns)| source + columns);
    let count = ((width * height) as usize).min(shown.max().unwrap_or(1));
    let exhausted = if frame.complete { Malformed } else { Truncated };
    let mut input = Codes {
      blocks: Bytes::new(frame.blocks),
      bits: Bits::new(&[]),
    };
    let clear = 1usize << frame.color_bits;
    let initial = NonZeroU32::new(frame.color_bits + 1).ok_or_else(|| error(Malformed))?;
    let mut size = initial;
    let mut next = clear + 2;
    let mut limit = 1usize << initial.get();
    self.indices.resize(count, 0);
    self.starts.resize(TABLE_SIZE + 1, 0);
    let indices = &mut self.indices;
    let starts = self
      .starts
      .first_chunk_mut::<{ TABLE_SIZE + 1 }>()
      .ok_or_else(|| error(Malformed))?;
    let mut at = 0;
    if count == 0 {
      return if frame.interlaced && height == 0 {
        Ok(indices)
      } else {
        Err(error(exhausted))
      };
    }
    loop {
      input.resume();
      if next == clear + 2 {
        if input.bits.count < size.get() {
          input.bits.refill_available();
        }
        if input.bits.count < size.get() {
          if input.blocks.is_empty() {
            return Err(error(exhausted));
          }
          continue;
        }
        let code = input.bits.take(size.get());
        if code == clear {
          continue;
        }
        if code == clear + 1 {
          return Err(error(exhausted));
        }
        if code > clear {
          return Err(error(Malformed));
        }
        *starts.get_mut(next).ok_or_else(|| error(Malformed))? = at as u32;
        next += 1;
        *indices.get_mut(at).ok_or_else(|| error(Malformed))? = code as u8;
        at += 1;
        if at == count {
          return Ok(indices);
        }
      }

      // A group of independent codes shares a width and a dictionary.
      loop {
        input.bits.refill_available();
        if input.bits.count < size.get() {
          if input.blocks.is_empty() {
            return Err(error(exhausted));
          }
          break;
        }
        let available = next - 1;
        let group = LOOKAHEAD
          .min(input.bits.count / size)
          .min(limit.saturating_sub(available).max(1) as u32);
        for _ in 0..group {
          let code = input.bits.take(size.get());
          if code >= next {
            return Err(error(Malformed));
          }
          if code == clear + 1 {
            return Err(error(exhausted));
          }
          if code == clear {
            next = clear + 2;
            size = initial;
            limit = 1usize << initial.get();
            break;
          }

          if next <= TABLE_SIZE {
            *starts.get_mut(next).ok_or_else(|| error(Malformed))? = at as u32;
          }
          if code < clear {
            *indices.get_mut(at).ok_or_else(|| error(Malformed))? = code as u8;
            at += 1;
          } else {
            // A dictionary entry is a previous string and the next string's first byte.
            let code = code & (TABLE_SIZE - 1);
            let start = *starts.get(code).ok_or_else(|| error(Malformed))? as usize;
            let stop = *starts.get(code + 1).ok_or_else(|| error(Malformed))? as usize;
            let len = (stop - start + 1).min(count - at);
            if stop == at {
              *indices.get_mut(at).ok_or_else(|| error(Malformed))? =
                *indices.get(start).ok_or_else(|| error(Malformed))?;
            }
            indices.copy_within(start..start + len, at);
            at += len;
          }
          if next <= TABLE_SIZE {
            next += 1;
            if next > limit && limit < TABLE_SIZE {
              limit *= 2;
              size = size.saturating_add(1);
            }
          }
          if at >= count {
            return Ok(indices);
          }
          if code >= available {
            break;
          }
        }
        if next == clear + 2 {
          break;
        }
      }
    }
  }
}

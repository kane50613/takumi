//! The frames of a GIF, as its [specification](https://www.w3.org/Graphics/GIF/spec-gif89a.txt)
//! describes them.

use crate::resources::{
  bits::Bits,
  image_decoder::{
    DecodeFailure::{self, Malformed, Truncated},
    Dispose,
  },
};

const MAX_CODE_SIZE: u32 = 12;

/// A GIF file, which gives its frames one after another.
pub(crate) struct GifReader<'a> {
  pub(crate) width: u32,
  pub(crate) height: u32,
  /// The colors of frames that have none of their own.
  palette: &'a [u8],
  /// What follows the frames read so far.
  rest: &'a [u8],
}

/// A frame's picture and how it joins the canvas.
pub(crate) struct GifFrame<'a> {
  pub(crate) left: u32,
  pub(crate) top: u32,
  pub(crate) width: u32,
  pub(crate) height: u32,
  /// Hundredths of a second.
  pub(crate) delay: u16,
  pub(crate) dispose: Dispose,
  /// The color that lets what is under the frame show through.
  pub(crate) transparent: Option<u8>,
  palette: &'a [u8],
  is_interlaced: bool,
  /// The bits that a color takes at first.
  color_bits: u32,
  /// The blocks of the compressed colors, each after its length.
  blocks: &'a [u8],
}

impl<'a> GifReader<'a> {
  pub(crate) fn new(input: &'a [u8]) -> Result<Self, DecodeFailure> {
    let (signature, rest) = input.split_first_chunk().ok_or(Truncated)?;

    if !matches!(signature, b"GIF87a" | b"GIF89a") {
      return Err(Malformed);
    }

    let (&[w0, w1, h0, h1, flags, _, _], rest) = rest.split_first_chunk().ok_or(Truncated)?;
    let (palette, rest) = split_palette(rest, flags)?;

    Ok(Self {
      width: number([w0, w1]),
      height: number([h0, h1]),
      palette,
      rest,
    })
  }

  /// Reads up to the end of the next frame, `None` after the last.
  pub(crate) fn next_frame(&mut self) -> Result<Option<GifFrame<'a>>, DecodeFailure> {
    let mut control = [0; 4];

    loop {
      let (&block, rest) = self.rest.split_first().ok_or(Truncated)?;

      match block {
        // An extension, of which only the graphic control matters here.
        0x21 => {
          let (&label, rest) = rest.split_first().ok_or(Truncated)?;
          let (blocks, rest) = split_blocks(rest)?;

          if let (0xF9, Some(&[_, fields @ ..])) = (label, blocks.first_chunk::<5>()) {
            control = fields;
          }
          self.rest = rest;
        }
        0x2C => {
          let (&[x0, x1, y0, y1, w0, w1, h0, h1, flags], rest) =
            rest.split_first_chunk().ok_or(Truncated)?;
          let (palette, rest) = split_palette(rest, flags)?;
          let (&color_bits, rest) = rest.split_first().ok_or(Truncated)?;
          let (blocks, rest) = split_blocks(rest)?;
          let palette = if flags & 0x80 == 0 {
            self.palette
          } else {
            palette
          };
          let [control, d0, d1, transparent] = control;

          if palette.is_empty() || !(1..=8).contains(&color_bits) {
            return Err(Malformed);
          }

          self.rest = rest;
          return Ok(Some(GifFrame {
            left: number([x0, x1]),
            top: number([y0, y1]),
            width: number([w0, w1]),
            height: number([h0, h1]),
            delay: u16::from_le_bytes([d0, d1]),
            dispose: match control >> 2 & 7 {
              2 => Dispose::Background,
              3 => Dispose::Previous,
              _ => Dispose::Keep,
            },
            transparent: (control & 1 != 0).then_some(transparent),
            palette,
            is_interlaced: flags & 0x40 != 0,
            color_bits: u32::from(color_bits),
            blocks,
          }));
        }
        0x3B => return Ok(None),
        _ => return Err(Malformed),
      }
    }
  }
}

impl GifFrame<'_> {
  /// Reads the frame as rows of RGBA, whose alpha is 0 or 255.
  pub(crate) fn read_rgba(&self) -> Result<Vec<u8>, DecodeFailure> {
    let (width, height) = (self.width as usize, self.height as usize);
    let indices = self.read_indices(width * height)?;
    let mut colors = [[0; 4]; 256];
    let mut pixels = vec![[0; 4]; indices.len()];

    for (color, &[red, green, blue]) in colors.iter_mut().zip(self.palette.as_chunks().0) {
      *color = [red, green, blue, 255];
    }
    if let Some(transparent) = self.transparent {
      colors[usize::from(transparent)] = [0; 4];
    }

    if width > 0 {
      let mut rows = indices.chunks_exact(width);
      let passes: &[(usize, usize)] = if self.is_interlaced {
        &[(0, 8), (4, 8), (2, 4), (1, 2)]
      } else {
        &[(0, 1)]
      };

      for &(first, step) in passes {
        for (row, indices) in (first..height).step_by(step).zip(&mut rows) {
          for (pixel, &index) in pixels[row * width..].iter_mut().zip(indices) {
            *pixel = colors[usize::from(index)];
          }
        }
      }
    }
    Ok(pixels.into_flattened())
  }

  /// Reads `count` color indices, compressed with a table of the strings seen so far.
  #[cfg_attr(takumi_wasm_release, optimize(speed), inline(never))]
  fn read_indices(&self, count: usize) -> Result<Vec<u8>, DecodeFailure> {
    let mut data = Vec::with_capacity(self.blocks.len());
    let mut blocks = self.blocks;

    while let Some((&length, rest)) = blocks.split_first() {
      let (block, rest) = rest.split_at(rest.len().min(usize::from(length)));

      data.extend_from_slice(block);
      blocks = rest;
    }

    let clear = 1 << self.color_bits;
    let mut bits = Bits::new(&data, 0);
    let mut indices = vec![0; count];
    let mut at = 0;
    // Where the string of each code past the first two starts in `indices`, and its length. Each is
    // the string before with one more index, which is the next one written.
    let mut strings = vec![(0_u32, 0_u32); 1 << MAX_CODE_SIZE];
    let mut next = clear + 2;
    let mut size = self.color_bits + 1;
    let mut previous = (0, 0);

    while at < count {
      bits.refill();

      let code = bits.take(size);

      if bits.has_overrun() || code == clear + 1 {
        return Err(Malformed);
      }
      if code == clear {
        next = clear + 2;
        size = self.color_bits + 1;
        previous = (0, 0);
        continue;
      }

      if previous.1 > 0 && next < strings.len() {
        strings[next] = (previous.0, previous.1 + 1);
        next += 1;
        if next.is_power_of_two() && size < MAX_CODE_SIZE {
          size += 1;
        }
      }

      let start = at;

      if code < clear {
        indices[at] = code as u8;
        at += 1;
      } else if code < next {
        let (from, length) = strings[code];
        let from = from as usize;
        let length = (length as usize).min(count - at);

        if from + length <= at {
          indices.copy_within(from..from + length, at);
        } else {
          for index in 0..length {
            indices[at + index] = indices[from + index];
          }
        }
        at += length;
      } else {
        return Err(Malformed);
      }
      previous = (start as u32, (at - start) as u32);
    }
    Ok(indices)
  }
}

fn number(bytes: [u8; 2]) -> u32 {
  u32::from(u16::from_le_bytes(bytes))
}

/// The colors at the start of `input` when `flags` declare any, and what follows.
fn split_palette(input: &[u8], flags: u8) -> Result<(&[u8], &[u8]), DecodeFailure> {
  let size = if flags & 0x80 == 0 {
    0
  } else {
    6 << (flags & 7)
  };

  input.split_at_checked(size).ok_or(Truncated)
}

/// The blocks at the start of `input`, each after its length, and what follows the empty one that
/// ends them.
fn split_blocks(input: &[u8]) -> Result<(&[u8], &[u8]), DecodeFailure> {
  let mut end = 0;

  loop {
    match *input.get(end).ok_or(Truncated)? {
      0 => return Ok((&input[..end], &input[end + 1..])),
      length => end += 1 + usize::from(length),
    }
  }
}

#[cfg(test)]
mod tests {
  use std::io::Cursor;

  use gif::{ColorOutput, DecodeOptions, Encoder, Frame};

  use super::GifReader;
  use crate::resources::image_decoder::DecodeFailure;

  const SIZE: (u16, u16) = (150, 97);

  fn encoded(frames: &[Frame<'_>]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut encoder = Encoder::new(&mut output, SIZE.0, SIZE.1, &[9, 8, 7, 200, 100, 50]).unwrap();

    for frame in frames {
      encoder.write_frame(frame).unwrap();
    }
    drop(encoder);
    output
  }

  /// A frame of `colors` colors, in a pattern that `index` gives.
  fn frame(colors: usize, index: impl Fn(usize) -> usize) -> Frame<'static> {
    Frame {
      width: SIZE.0,
      height: SIZE.1,
      buffer: (0..usize::from(SIZE.0) * usize::from(SIZE.1))
        .map(|pixel| (index(pixel) % colors) as u8)
        .collect(),
      palette: (colors > 2).then(|| (0..3 * colors).map(|level| (level * 37) as u8).collect()),
      transparent: Some(1),
      ..Frame::default()
    }
  }

  #[test]
  fn frames_read_as_the_gif_crate_reads_them() {
    let noise = |pixel: usize| pixel.wrapping_mul(2_654_435_761) >> 13;
    let mut frames = vec![
      // One long run, whose codes stand for strings that end in themselves.
      frame(2, |_| 0),
      frame(2, |pixel| pixel / 7),
      frame(5, |pixel| pixel * pixel / 90),
      // More strings than the table holds.
      frame(256, noise),
      frame(64, noise),
    ];

    for index in 0..frames.len() {
      frames.push(Frame {
        interlaced: true,
        ..frames[index].clone()
      });
    }

    let bytes = encoded(&frames);
    let mut options = DecodeOptions::new();

    options.set_color_output(ColorOutput::RGBA);

    let mut expected = options.read_info(Cursor::new(&bytes)).unwrap();
    let mut reader = GifReader::new(&bytes).unwrap();
    let mut count = 0;

    while let Some(frame) = reader.next_frame().unwrap() {
      let mut expected = expected.read_next_frame().unwrap().unwrap().buffer.to_vec();

      for pixel in expected.as_chunks_mut::<4>().0 {
        if pixel[3] == 0 {
          *pixel = [0; 4];
        }
      }
      assert!(frame.read_rgba() == Ok(expected), "frame {count}");
      count += 1;
    }
    assert_eq!(count, frames.len());
  }

  #[test]
  fn a_file_cut_short_is_truncated() {
    let bytes = encoded(&[frame(5, |pixel| pixel / 3)]);

    for end in 0..bytes.len() - 1 {
      let failure = GifReader::new(&bytes[..end]).and_then(|mut reader| reader.next_frame());

      assert_eq!(
        failure.err(),
        Some(DecodeFailure::Truncated),
        "cut at {end}"
      );
    }
  }

  #[test]
  fn colors_wider_than_a_byte_are_malformed() {
    let mut bytes = encoded(&[frame(2, |pixel| pixel / 7)]);
    let descriptor = bytes.iter().position(|&byte| byte == 0x2C).unwrap();

    bytes[descriptor + 10] = 9;
    assert_eq!(
      GifReader::new(&bytes).unwrap().next_frame().err(),
      Some(DecodeFailure::Malformed)
    );
  }

  #[test]
  fn colors_that_end_early_are_malformed() {
    let mut bytes = encoded(&[frame(2, |pixel| pixel / 7)]);
    let data = bytes.len() - 6;

    bytes[data..data + 2].fill(0xFF);

    let frame = GifReader::new(&bytes)
      .unwrap()
      .next_frame()
      .unwrap()
      .unwrap();

    assert_eq!(frame.read_rgba(), Err(DecodeFailure::Malformed));
  }
}

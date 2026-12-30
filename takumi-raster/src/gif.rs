//! Animated GIF, each frame writing only the pixels that changed.
//! <https://www.w3.org/Graphics/GIF/spec-gif89a.txt>

use std::{borrow::Borrow, io::Write, iter::Fuse};

use crate::{
  AnimatedGifOptions, AnimationFrame, Bitmap, Result,
  error::Error,
  palette::Palette,
  write::{FrameRegion, Sink},
};

/// What a frame leaves on the canvas for the next one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Disposal {
  Keep = 1,
  /// Clears the frame's region to transparent.
  Clear = 2,
}

/// The pixels a frame writes, and what it leaves behind.
#[derive(Clone, Copy)]
struct Placement {
  region: FrameRegion,
  disposal: Disposal,
}

impl Placement {
  /// The placement of `current`, which follows `previous` as it was placed and precedes `next`.
  ///
  /// GIF cannot write a transparent pixel over an opaque one. Where `next` needs that, `current`
  /// covers those pixels too and clears itself.
  fn new(previous: Option<(&Bitmap, Self)>, current: &Bitmap, next: Option<&Bitmap>) -> Self {
    let changed = match previous {
      None => FrameRegion::full(current.width(), current.height()),
      Some((image, placement)) => {
        let changed = FrameRegion::changed(image, current, shown_alike);

        match placement.disposal {
          Disposal::Keep => changed.unwrap_or(FrameRegion::ORIGIN),
          Disposal::Clear => {
            changed.map_or(placement.region, |changed| changed.union(placement.region))
          }
        }
      }
    };
    let cleared = next.and_then(|next| {
      FrameRegion::changed(current, next, |before, after| {
        before[3] == 0 || after[3] != 0
      })
    });

    match cleared {
      None => Self {
        region: changed,
        disposal: Disposal::Keep,
      },
      Some(cleared) => Self {
        region: changed.union(cleared),
        disposal: Disposal::Clear,
      },
    }
  }
}

/// `pixel` as a GIF shows it, where any alpha above zero is opaque.
fn shown(pixel: [u8; 4]) -> u32 {
  let [red, green, blue, alpha] = pixel;

  if alpha == 0 {
    0
  } else {
    u32::from_le_bytes([red, green, blue, u8::MAX])
  }
}

/// Whether two pixels look the same in a GIF.
fn shown_alike(a: &[u8; 4], b: &[u8; 4]) -> bool {
  shown(*a) == shown(*b)
}

/// The pixels `current` writes in its region: opaque where it changes the canvas, and transparent
/// where the canvas already shows the pixel or nothing.
fn written_pixels(
  previous: Option<(&Bitmap, Placement)>,
  current: &Bitmap,
  region: FrameRegion,
) -> Bitmap {
  let mut written = current.crop_inside(region.x, region.y, region.width, region.height);

  for pixel in written.pixels_mut() {
    *pixel = shown(*pixel).to_le_bytes();
  }

  let Some((previous, placement)) = previous else {
    return written;
  };
  let columns = region.x as usize..(region.x + region.width) as usize;

  for ((row, written), kept) in (region.y..)
    .zip(written.pixels_mut().chunks_exact_mut(columns.len()))
    .zip(previous.rows().skip(region.y as usize))
  {
    let kept = &kept.as_chunks::<4>().0[columns.clone()];
    let cleared = match placement.disposal {
      Disposal::Keep => 0..0,
      Disposal::Clear => placement.region.columns_within(region, row),
    };

    for part in [0..cleared.start, cleared.end..columns.len()] {
      for (written, kept) in written[part.clone()].iter_mut().zip(&kept[part]) {
        let pixel = u32::from_le_bytes(*written);

        *written = if pixel == shown(*kept) { 0 } else { pixel }.to_le_bytes();
      }
    }
  }
  written
}

/// Writes `frames`, each with its delay in hundredths of a second, as one GIF.
#[cfg_attr(target_arch = "wasm32", optimize(size))]
pub(crate) fn write_gif<F: Borrow<AnimationFrame> + Sync>(
  frames: impl Iterator<Item = Result<(F, u16)>>,
  (width, height): (u16, u16),
  destination: &mut Sink<'_>,
  options: AnimatedGifOptions,
) -> Result<()> {
  let mut header = b"GIF89a".to_vec();

  header.extend(width.to_le_bytes());
  header.extend(height.to_le_bytes());
  header.extend([0; 3]);
  if options.loop_count != Some(0) {
    header.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01");
    header.extend(options.loop_count.unwrap_or(0).to_le_bytes());
    header.push(0);
  }
  destination.write_all(&header).map_err(Error::encode)?;

  let mut batches = Batches {
    frames: frames.fuse(),
    pending: Vec::new(),
    size: (u32::from(width), u32::from(height)),
  };
  let mut last: Option<(F, Placement)> = None;

  while let count @ 1.. = batches.fill()? {
    let mut placements: Vec<Placement> = Vec::with_capacity(count);

    for index in 0..count {
      let previous = previous_frame(&batches.pending, &placements, last.as_ref(), index);
      let next = batches
        .pending
        .get(index + 1)
        .map(|(frame, _)| &frame.borrow().image);

      placements.push(Placement::new(
        previous,
        &batches.pending[index].0.borrow().image,
        next,
      ));
    }

    let encode = |index: usize| {
      let (frame, delay) = &batches.pending[index];
      let previous = previous_frame(&batches.pending, &placements, last.as_ref(), index);

      frame_blocks(
        &written_pixels(previous, &frame.borrow().image, placements[index].region),
        placements[index],
        *delay,
      )
    };

    #[cfg(feature = "rayon")]
    let encoded: Vec<Vec<u8>> = {
      use rayon::prelude::*;

      (0..count).into_par_iter().map(encode).collect()
    };
    #[cfg(not(feature = "rayon"))]
    let encoded = (0..count).map(encode);

    for blocks in encoded {
      destination.write_all(&blocks).map_err(Error::encode)?;
    }
    last = batches
      .pending
      .drain(..count)
      .next_back()
      .map(|(frame, _)| frame)
      .zip(placements.pop());
  }
  destination.write_all(&[0x3b]).map_err(Error::encode)
}

/// The frame before the one at `index` of a batch, and how it was placed.
fn previous_frame<'a, F: Borrow<AnimationFrame>>(
  batch: &'a [(F, u16)],
  placements: &[Placement],
  last: Option<&'a (F, Placement)>,
  index: usize,
) -> Option<(&'a Bitmap, Placement)> {
  match index.checked_sub(1) {
    Some(before) => Some((&batch[before].0.borrow().image, placements[before])),
    None => last.map(|(frame, placement)| (&frame.borrow().image, *placement)),
  }
}

/// Frames read a batch at a time, with the one after the batch.
struct Batches<I, F> {
  frames: Fuse<I>,
  pending: Vec<(F, u16)>,
  size: (u32, u32),
}

impl<I, F> Batches<I, F>
where
  I: Iterator<Item = Result<(F, u16)>>,
  F: Borrow<AnimationFrame>,
{
  /// Reads the next batch and gives the number of frames in it, leaving out the one after it.
  fn fill(&mut self) -> Result<usize> {
    #[cfg(feature = "rayon")]
    let count = crate::write::frame_batch_len();
    #[cfg(not(feature = "rayon"))]
    let count = 1;

    while self.pending.len() <= count {
      let Some(frame) = self.frames.next().transpose()? else {
        return Ok(self.pending.len());
      };

      if frame.0.borrow().image.dimensions() != self.size {
        return Err(Error::MixedAnimationFrameDimensions);
      }
      self.pending.push(frame);
    }
    Ok(count)
  }
}

/// The blocks of one frame: its delay and disposal, its place, its colors and its pixels.
fn frame_blocks(pixels: &Bitmap, placement: Placement, delay: u16) -> Vec<u8> {
  let palette = Palette::of(pixels).unwrap_or_else(|| Palette::reduce(pixels));
  let transparent = palette.transparent();
  let color_bits = palette.color_bits();
  let mut blocks = vec![
    0x21,
    0xf9,
    4,
    (placement.disposal as u8) << 2 | u8::from(transparent.is_some()),
  ];

  blocks.extend(delay.to_le_bytes());
  blocks.extend([transparent.unwrap_or(0), 0, 0x2c]);
  for side in [
    placement.region.x,
    placement.region.y,
    placement.region.width,
    placement.region.height,
  ] {
    blocks.extend((side as u16).to_le_bytes());
  }
  blocks.push(0x80 | (color_bits - 1) as u8);

  let mut colors = palette.rgb();

  colors.resize(3 << color_bits, 0);
  blocks.extend(colors);

  let code_bits = color_bits.max(2);

  blocks.push(code_bits as u8);
  for block in lzw(&palette.indices, code_bits).chunks(usize::from(u8::MAX)) {
    blocks.push(block.len() as u8);
    blocks.extend_from_slice(block);
  }
  blocks.push(0);
  blocks
}

/// Longest LZW code, in bits.
const MAX_CODE_BITS: u32 = 12;

/// `indices` in GIF's variable-length LZW, for indices of `index_bits`.
fn lzw(indices: &[u8], index_bits: u32) -> Vec<u8> {
  let clear = 1_u32 << index_bits;
  let end = clear + 1;
  let mut codes = CodeTable::default();
  let mut output = BitWriter::default();
  let mut width = index_bits + 1;
  let mut next = end + 1;

  output.push(clear, width);

  let Some((&first, rest)) = indices.split_first() else {
    output.push(end, width);
    return output.finish();
  };
  let mut prefix = u32::from(first);

  for &index in rest {
    match codes.find(prefix, index) {
      Ok(code) => prefix = code,
      Err(slot) => {
        output.push(prefix, width);
        if next == 1 << MAX_CODE_BITS {
          output.push(clear, width);
          codes.clear();
          width = index_bits + 1;
          next = end + 1;
        } else {
          if next == 1 << width {
            width += 1;
          }
          codes.insert(slot, prefix, index, next);
          next += 1;
        }
        prefix = u32::from(index);
      }
    }
  }
  output.push(prefix, width);
  // The decoder adds an entry for the last code too, which can widen the one after it.
  if next == 1 << width && width < MAX_CODE_BITS {
    width += 1;
  }
  output.push(end, width);
  output.finish()
}

/// The code of each sequence seen so far, by its prefix's code and last index, by open addressing.
struct CodeTable {
  /// The prefix, the index and the code, from the high bits down.
  entries: Box<[u32; Self::SLOTS]>,
}

impl Default for CodeTable {
  fn default() -> Self {
    Self {
      entries: Box::new([Self::EMPTY; Self::SLOTS]),
    }
  }
}

impl CodeTable {
  /// Two per code.
  const SLOTS: usize = 2 << MAX_CODE_BITS;

  /// No entry holds this, since a code is always above its prefix.
  const EMPTY: u32 = u32::MAX;

  /// The code of `prefix` followed by `index`, or the slot to insert it at.
  fn find(&self, prefix: u32, index: u8) -> std::result::Result<u32, usize> {
    let key = prefix << 8 | u32::from(index);
    let mut slot = (key.wrapping_mul(0x9e37_79b1) >> (31 - MAX_CODE_BITS)) as usize;

    loop {
      let entry = self.entries[slot % Self::SLOTS];

      if entry == Self::EMPTY {
        return Err(slot % Self::SLOTS);
      }
      if entry >> MAX_CODE_BITS == key {
        return Ok(entry & ((1 << MAX_CODE_BITS) - 1));
      }
      slot += 1;
    }
  }

  fn insert(&mut self, slot: usize, prefix: u32, index: u8, code: u32) {
    self.entries[slot] = (prefix << 8 | u32::from(index)) << MAX_CODE_BITS | code;
  }

  fn clear(&mut self) {
    self.entries.fill(Self::EMPTY);
  }
}

/// Codes packed from the low bit up.
#[derive(Default)]
struct BitWriter {
  bytes: Vec<u8>,
  bits: u64,
  held: u32,
}

impl BitWriter {
  fn push(&mut self, code: u32, width: u32) {
    self.bits |= u64::from(code) << self.held;
    self.held += width;
    if self.held >= u32::BITS {
      self.bytes.extend((self.bits as u32).to_le_bytes());
      self.bits >>= u32::BITS;
      self.held -= u32::BITS;
    }
  }

  fn finish(mut self) -> Vec<u8> {
    let left = self.held.div_ceil(u8::BITS) as usize;

    self.bytes.extend(&self.bits.to_le_bytes()[..left]);
    self.bytes
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use std::{borrow::Cow, slice::from_ref};

  use takumi_core::{resources::image::ImageSource, style::ImageScalingAlgorithm};

  use crate::{AnimatedGifOptions, AnimationFrame, Bitmap, write_animated_gif};

  pub(crate) struct Shown {
    pub(crate) rect: [u16; 4],
    pub(crate) delay: u16,
    pub(crate) pixels: Vec<[u8; 4]>,
  }

  /// Read the fields the writer emits and sample the animation at each frame boundary.
  pub(crate) fn play(bytes: &[u8]) -> Vec<Shown> {
    let ImageSource::Animated(gif) = ImageSource::from_bytes(bytes).unwrap() else {
      panic!("expected an animation")
    };
    let (width, height) = gif.dimensions();
    let mut rest = &bytes[13..];
    if rest.starts_with(&[0x21, 0xff]) {
      rest = &rest[19..];
    }
    let mut shown = Vec::new();
    let mut time = 0;
    while rest != [0x3b] {
      assert_eq!(&rest[..3], &[0x21, 0xf9, 4]);
      assert_eq!(rest[8], 0x2c);
      let delay = u16::from_le_bytes([rest[4], rest[5]]);
      let rect = [9, 11, 13, 15].map(|i| u16::from_le_bytes([rest[i], rest[i + 1]]));
      let image = gif
        .sample(
          time,
          width,
          height,
          ImageScalingAlgorithm::Auto,
          None,
          &takumi_core::diagnostics::Warnings::empty(),
        )
        .0;
      shown.push(Shown {
        rect,
        delay,
        pixels: image.data().as_chunks::<4>().0.to_vec(),
      });
      time += u64::from(delay) * 10;
      rest = &rest[19 + (6 << (rest[17] & 7))..];
      while rest[0] != 0 {
        rest = &rest[1 + usize::from(rest[0])..];
      }
      rest = &rest[1..];
    }
    shown
  }

  fn encode(images: &[Bitmap]) -> Vec<u8> {
    let frames: Vec<_> = images
      .iter()
      .map(|image| AnimationFrame::new(image.clone(), 40))
      .collect();
    let mut bytes = Vec::new();

    write_animated_gif(
      Cow::Owned(frames),
      &mut bytes,
      AnimatedGifOptions::default(),
    )
    .unwrap();
    bytes
  }

  /// A square of `color` at `(x, y)` on `background`.
  fn square(background: [u8; 4], color: [u8; 4], x: u32, y: u32) -> Bitmap {
    Bitmap::from_fn(40, 30, |column, row| {
      if (x..x + 6).contains(&column) && (y..y + 6).contains(&row) {
        color
      } else {
        background
      }
    })
  }

  #[test]
  fn frames_write_only_what_changed() {
    let white = [255, 255, 255, 255];
    let images = [
      square(white, [255, 0, 0, 255], 4, 4),
      square(white, [255, 0, 0, 255], 8, 5),
    ];
    let shown = play(&encode(&images));

    assert_eq!(shown.len(), images.len());
    assert_eq!(shown[0].rect, [0, 0, 40, 30]);
    assert_eq!(shown[1].rect, [4, 4, 10, 7]);
    for (frame, image) in shown.iter().zip(&images) {
      assert_eq!(frame.pixels, image.pixels());
    }
  }

  #[test]
  fn a_moving_shape_leaves_no_trail_on_a_transparent_canvas() {
    let images: Vec<_> = [(0, 0), (3, 2), (30, 20), (30, 20), (12, 20)]
      .iter()
      .enumerate()
      .map(|(index, &(x, y))| square([0; 4], [index as u8 / 3 * 90, 200, 40, 255], x, y))
      .collect();
    let shown = play(&encode(&images));
    let mut distinct = images.clone();

    distinct.dedup_by(|a, b| a.as_raw() == b.as_raw());
    assert_eq!(shown.len(), distinct.len());
    for (frame, image) in shown.iter().zip(&distinct) {
      assert_eq!(frame.pixels, image.pixels());
    }
  }

  /// Every length around a code growing wider or the table filling up reads back.
  #[test]
  fn pixels_read_back_at_every_code_width() {
    let mut state = 1_u32;
    let mut noise = |colors: u32| {
      state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
      let value = ((state >> 16) % colors) as u8;

      [value, value.wrapping_mul(7), 9, 255]
    };

    for (width, height, colors) in [
      (1, 1, 1),
      (3, 1, 2),
      (17, 1, 3),
      (200, 90, 2),
      (200, 90, 5),
      (200, 90, 256),
    ] {
      let pixels = (0..width * height).flat_map(|_| noise(colors)).collect();
      let image = Bitmap::from_raw(width, height, pixels).unwrap();

      assert_eq!(play(&encode(from_ref(&image)))[0].pixels, image.pixels());
    }
    for length in 1..600 {
      let pixels = (0..length).flat_map(|_| noise(4)).collect();
      let image = Bitmap::from_raw(length, 1, pixels).unwrap();

      assert_eq!(play(&encode(from_ref(&image)))[0].pixels, image.pixels());
    }
  }

  /// A gradient of a few hundred close colors fills the palette, so no band is wider than one step.
  #[test]
  fn a_long_gradient_stays_within_one_step() {
    let pixels: Vec<u8> = (0..400_u32)
      .flat_map(|step| {
        let base = (step / 3) as u8;

        [
          base,
          base + u8::from(step % 3 > 0),
          base + u8::from(step % 3 > 1),
          u8::MAX,
        ]
      })
      .collect();
    let gradient = Bitmap::from_raw(400, 1, pixels).unwrap();
    let shown = &play(&encode(from_ref(&gradient)))[0].pixels;

    for (shown, wanted) in shown.iter().zip(gradient.pixels()) {
      assert!(
        shown.iter().zip(wanted).all(|(a, b)| a.abs_diff(*b) <= 1),
        "{shown:?} for {wanted:?}"
      );
    }
  }

  #[test]
  fn more_colors_than_a_palette_holds_stay_close() {
    let image = Bitmap::from_fn(128, 128, |x, y| [(x * 2) as u8, (y * 2) as u8, 160, 255]);
    let shown = play(&encode(from_ref(&image)));

    for (shown, pixel) in shown[0].pixels.iter().zip(image.pixels()) {
      assert!(
        shown.iter().zip(pixel).all(|(a, b)| a.abs_diff(*b) <= 16),
        "{shown:?} for {pixel:?}"
      );
    }
  }
}

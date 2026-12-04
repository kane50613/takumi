//! The `glyf` transform: rebuilding `glyf` and `loca` from their seven substreams, per
//! <https://www.w3.org/TR/WOFF2/#glyf_table_format>. Flags and coordinates are encoded the way
//! Google's decoder encodes them, so a rebuilt `glyf` matches its output byte for byte.

use std::ops::{Deref, DerefMut};

use super::{
  Cursor,
  Woff2Error::{self, Malformed, TooLarge},
};

const FLAG_ON_CURVE: u8 = 1 << 0;
const FLAG_X_SHORT: u8 = 1 << 1;
const FLAG_Y_SHORT: u8 = 1 << 2;
const FLAG_REPEAT: u8 = 1 << 3;
const FLAG_X_SAME: u8 = 1 << 4;
const FLAG_Y_SAME: u8 = 1 << 5;
const FLAG_OVERLAP_SIMPLE: u8 = 1 << 6;

const COMPOSITE_ARGS_ARE_WORDS: u16 = 1 << 0;
const COMPOSITE_HAVE_SCALE: u16 = 1 << 3;
const COMPOSITE_MORE_COMPONENTS: u16 = 1 << 5;
const COMPOSITE_HAVE_X_AND_Y_SCALE: u16 = 1 << 6;
const COMPOSITE_HAVE_TWO_BY_TWO: u16 = 1 << 7;
const COMPOSITE_HAVE_INSTRUCTIONS: u16 = 1 << 8;

/// Appends to a fixed slice, failing with `TooLarge` once it is full.
pub(super) struct GlyfWriter<'a> {
  buf: &'a mut [u8],
  len: usize,
}

impl<'a> GlyfWriter<'a> {
  pub(super) fn new(buf: &'a mut [u8]) -> Self {
    Self { buf, len: 0 }
  }

  fn extend_from_slice(&mut self, data: &[u8]) -> Result<(), Woff2Error> {
    let end = self.len + data.len();

    self
      .buf
      .get_mut(self.len..end)
      .ok_or(TooLarge)?
      .copy_from_slice(data);
    self.len = end;

    Ok(())
  }

  /// Zero-pads to a multiple of four bytes.
  fn pad(&mut self) -> Result<(), Woff2Error> {
    let end = self.len.next_multiple_of(4);

    self.buf.get_mut(self.len..end).ok_or(TooLarge)?.fill(0);
    self.len = end;

    Ok(())
  }
}

impl Deref for GlyfWriter<'_> {
  type Target = [u8];

  fn deref(&self) -> &[u8] {
    &self.buf[..self.len]
  }
}

impl DerefMut for GlyfWriter<'_> {
  fn deref_mut(&mut self) -> &mut [u8] {
    &mut self.buf[..self.len]
  }
}

/// Whether bit `index` of a big-endian bitmap is set.
fn bit(bitmap: &[u8], index: usize) -> bool {
  bitmap[index >> 3] & (0x80 >> (index & 7)) != 0
}

/// The substreams of a transformed `glyf` table.
pub(super) struct Glyphs<'a> {
  num_glyphs: u16,
  index_format: u16,
  contour_counts: Cursor<'a>,
  point_counts: Cursor<'a>,
  flags: Cursor<'a>,
  glyphs: Cursor<'a>,
  composites: Cursor<'a>,
  bbox_bitmap: &'a [u8],
  bboxes: Cursor<'a>,
  instructions: Cursor<'a>,
  overlap_bitmap: Option<&'a [u8]>,
}

impl<'a> Glyphs<'a> {
  pub(super) fn parse(data: &'a [u8]) -> Result<Self, Woff2Error> {
    let mut cursor = Cursor { data };
    let _reserved = cursor.u16()?;
    let options = cursor.u16()?;
    let num_glyphs = cursor.u16()?;
    let index_format = cursor.u16()?;
    let mut sizes = [0; 7];

    for size in &mut sizes {
      *size = cursor.u32()? as usize;
    }

    let [
      contour_counts,
      point_counts,
      flags,
      glyphs,
      composites,
      bbox_stream,
      instructions,
    ] = sizes.map(|size| cursor.bytes(size));
    let (bbox_bitmap, bboxes) = bbox_stream?
      .split_at_checked(usize::from(num_glyphs).div_ceil(32) * 4)
      .ok_or(Malformed)?;
    let overlap_bitmap = if options & 1 != 0 {
      Some(cursor.bytes(usize::from(num_glyphs).div_ceil(8))?)
    } else {
      None
    };

    Ok(Self {
      num_glyphs,
      index_format,
      contour_counts: Cursor {
        data: contour_counts?,
      },
      point_counts: Cursor {
        data: point_counts?,
      },
      flags: Cursor { data: flags? },
      glyphs: Cursor { data: glyphs? },
      composites: Cursor { data: composites? },
      bbox_bitmap,
      bboxes: Cursor { data: bboxes },
      instructions: Cursor {
        data: instructions?,
      },
      overlap_bitmap,
    })
  }

  /// Rebuilds `glyf` into `glyf` and `loca` into `loca`, returning each glyph's `xMin` and the
  /// rebuilt `glyf` length.
  pub(super) fn rebuild(
    mut self,
    mut glyf: GlyfWriter<'_>,
    loca: &mut [u8],
  ) -> Result<(Vec<i16>, usize), Woff2Error> {
    let num_glyphs = usize::from(self.num_glyphs);
    let long_loca = self.index_format != 0;

    if loca.len() != (num_glyphs + 1) * if long_loca { 4 } else { 2 } {
      return Err(Malformed);
    }

    let mut x_mins = vec![0; num_glyphs];
    let mut outline = Outline::default();
    let mut write_loca = |glyph: usize, offset: usize| -> Result<(), Woff2Error> {
      if long_loca {
        loca[glyph * 4..][..4].copy_from_slice(&(offset as u32).to_be_bytes());
      } else {
        let half = u16::try_from(offset / 2).map_err(|_| Malformed)?;

        loca[glyph * 2..][..2].copy_from_slice(&half.to_be_bytes());
      }

      Ok(())
    };

    for (glyph, x_min) in x_mins.iter_mut().enumerate() {
      write_loca(glyph, glyf.len())?;

      let contours = self.contour_counts.u16()?;
      let has_bbox = bit(self.bbox_bitmap, glyph);

      if contours == 0xFFFF {
        if !has_bbox {
          return Err(Malformed);
        }

        *x_min = self.rebuild_composite(&mut glyf)?;
      } else if contours > 0 {
        let overlaps = self.overlap_bitmap.is_some_and(|bitmap| bit(bitmap, glyph));

        *x_min = self.rebuild_simple(&mut glyf, contours, has_bbox, overlaps, &mut outline)?;
      } else if has_bbox {
        return Err(Malformed);
      }

      glyf.pad()?;
    }

    write_loca(num_glyphs, glyf.len())?;

    Ok((x_mins, glyf.len()))
  }

  /// Rebuilds a composite glyph, returning its `xMin`.
  fn rebuild_composite(&mut self, glyf: &mut GlyfWriter<'_>) -> Result<i16, Woff2Error> {
    let mut scan = Cursor {
      data: self.composites.data,
    };
    let mut size = 0;
    let mut has_instructions = false;
    let mut flags = COMPOSITE_MORE_COMPONENTS;

    while flags & COMPOSITE_MORE_COMPONENTS != 0 {
      flags = scan.u16()?;
      has_instructions |= flags & COMPOSITE_HAVE_INSTRUCTIONS != 0;

      let mut args = if flags & COMPOSITE_ARGS_ARE_WORDS != 0 {
        6
      } else {
        4
      };

      if flags & COMPOSITE_HAVE_SCALE != 0 {
        args += 2;
      } else if flags & COMPOSITE_HAVE_X_AND_Y_SCALE != 0 {
        args += 4;
      } else if flags & COMPOSITE_HAVE_TWO_BY_TWO != 0 {
        args += 8;
      }

      scan.bytes(args)?;
      size += 2 + args;
    }

    let bbox = self.bboxes.bytes(8)?;

    glyf.extend_from_slice(&(-1i16).to_be_bytes())?;
    glyf.extend_from_slice(bbox)?;
    glyf.extend_from_slice(self.composites.bytes(size)?)?;

    if has_instructions {
      let instruction_len = self.glyphs.u255()?;

      glyf.extend_from_slice(&instruction_len.to_be_bytes())?;
      glyf.extend_from_slice(self.instructions.bytes(usize::from(instruction_len))?)?;
    }

    Ok(i16::from_be_bytes([bbox[0], bbox[1]]))
  }

  /// Rebuilds a simple glyph, returning its `xMin`.
  fn rebuild_simple(
    &mut self,
    glyf: &mut GlyfWriter<'_>,
    contours: u16,
    has_bbox: bool,
    overlaps: bool,
    outline: &mut Outline,
  ) -> Result<i16, Woff2Error> {
    let start = glyf.len();
    let mut points: u32 = 0;

    glyf.extend_from_slice(&contours.to_be_bytes())?;
    glyf.extend_from_slice(if has_bbox {
      self.bboxes.bytes(8)?
    } else {
      &[0; 8]
    })?;

    for _ in 0..contours {
      points += u32::from(self.point_counts.u255()?);

      let end = points
        .checked_sub(1)
        .and_then(|end| u16::try_from(end).ok())
        .ok_or(Malformed)?;

      glyf.extend_from_slice(&end.to_be_bytes())?;
    }

    let flags = self.flags.bytes(points as usize)?;
    let triplets_len = flags
      .iter()
      .map(|&flag| usize::from(TRIPLETS[usize::from(flag & 0x7F)].len))
      .sum();
    let triplets = self.glyphs.bytes(triplets_len)?;
    let instruction_len = self.glyphs.u255()?;

    glyf.extend_from_slice(&instruction_len.to_be_bytes())?;
    glyf.extend_from_slice(self.instructions.bytes(usize::from(instruction_len))?)?;

    let bbox = outline.decode(flags, triplets, overlaps)?;

    if !has_bbox {
      for (index, value) in bbox.into_iter().enumerate() {
        glyf[start + 2 + 2 * index..][..2].copy_from_slice(&(value as i16).to_be_bytes());
      }
    }

    glyf.extend_from_slice(&outline.flags)?;
    glyf.extend_from_slice(&outline.xs)?;
    glyf.extend_from_slice(&outline.ys)?;

    Ok(i16::from_be_bytes([glyf[start + 2], glyf[start + 3]]))
  }
}

/// One row of the triplet encoding table: how many data bytes a point takes, how many bits of
/// them each coordinate uses, what to add to them, and each coordinate's sign.
#[derive(Clone, Copy)]
struct Triplet {
  len: u8,
  x_bits: u8,
  y_bits: u8,
  x_base: i16,
  y_base: i16,
  x_positive: bool,
  y_positive: bool,
}

impl Triplet {
  /// The point's coordinate deltas, from its data bytes as the high bytes of `word`.
  fn delta(self, word: u32) -> (i32, i32) {
    let x_raw = (u64::from(word) << self.x_bits >> 32) as i32;
    let y_raw = (u64::from((u64::from(word) << self.x_bits) as u32) << self.y_bits >> 32) as i32;
    let x = if self.x_bits == 0 {
      0
    } else {
      i32::from(self.x_base) + x_raw
    };
    let y = if self.y_bits == 0 {
      0
    } else {
      i32::from(self.y_base) + y_raw
    };

    (
      if self.x_positive { x } else { -x },
      if self.y_positive { y } else { -y },
    )
  }
}

/// The triplet encoding table, indexed by a flag's low seven bits, from
/// <https://www.w3.org/TR/WOFF2/#triplet_decoding>.
const TRIPLETS: [Triplet; 128] = {
  let mut table = [Triplet {
    len: 0,
    x_bits: 0,
    y_bits: 0,
    x_base: 0,
    y_base: 0,
    x_positive: false,
    y_positive: false,
  }; 128];
  let mut flag = 0;

  while flag < 128 {
    let index = flag as i16;
    let x_positive = flag & 1 != 0;
    let y_positive = flag & 2 != 0;

    table[flag] = match flag {
      0..10 => Triplet {
        len: 1,
        x_bits: 0,
        y_bits: 8,
        x_base: 0,
        y_base: (index & 14) << 7,
        x_positive,
        y_positive: x_positive,
      },
      10..20 => Triplet {
        len: 1,
        x_bits: 8,
        y_bits: 0,
        x_base: ((index - 10) & 14) << 7,
        y_base: 0,
        x_positive,
        y_positive,
      },
      20..84 => Triplet {
        len: 1,
        x_bits: 4,
        y_bits: 4,
        x_base: 1 + ((index - 20) & 0x30),
        y_base: 1 + (((index - 20) & 0x0C) << 2),
        x_positive,
        y_positive,
      },
      84..120 => Triplet {
        len: 2,
        x_bits: 8,
        y_bits: 8,
        x_base: 1 + (((index - 84) / 12) << 8),
        y_base: 1 + ((((index - 84) % 12) >> 2) << 8),
        x_positive,
        y_positive,
      },
      120..124 => Triplet {
        len: 3,
        x_bits: 12,
        y_bits: 12,
        x_base: 0,
        y_base: 0,
        x_positive,
        y_positive,
      },
      _ => Triplet {
        len: 4,
        x_bits: 16,
        y_bits: 16,
        x_base: 0,
        y_base: 0,
        x_positive,
        y_positive,
      },
    };
    flag += 1;
  }

  table
};

/// A simple glyph's encoded flags and coordinates, reused from glyph to glyph.
#[derive(Default)]
struct Outline {
  flags: Vec<u8>,
  xs: Vec<u8>,
  ys: Vec<u8>,
}

impl Outline {
  /// Decodes each point's triplet, run-length encodes the `glyf` flags and encodes the coordinate
  /// deltas, and returns the bounding box.
  fn decode(
    &mut self,
    flags: &[u8],
    mut triplets: &[u8],
    overlaps: bool,
  ) -> Result<[i32; 4], Woff2Error> {
    let (mut x, mut y) = (0i32, 0i32);
    let mut bbox = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
    let mut last_flag: Option<u8> = None;
    let mut repeat: u8 = 0;

    self.flags.clear();
    self.xs.clear();
    self.ys.clear();

    for &raw in flags {
      let triplet = TRIPLETS[usize::from(raw & 0x7F)];
      let word = match triplets.first_chunk::<4>() {
        Some(bytes) => u32::from_be_bytes(*bytes),
        None => {
          let mut bytes = [0; 4];

          bytes[..triplets.len()].copy_from_slice(triplets);
          u32::from_be_bytes(bytes)
        }
      };
      let (dx, dy) = triplet.delta(word);

      triplets = &triplets[usize::from(triplet.len)..];
      x = x.checked_add(dx).ok_or(Malformed)?;
      y = y.checked_add(dy).ok_or(Malformed)?;
      bbox = [
        bbox[0].min(x),
        bbox[1].min(y),
        bbox[2].max(x),
        bbox[3].max(y),
      ];

      let mut glyf_flag = if raw >> 7 == 0 { FLAG_ON_CURVE } else { 0 };

      glyf_flag |= encode_coordinate(&mut self.xs, dx, FLAG_X_SHORT, FLAG_X_SAME);
      glyf_flag |= encode_coordinate(&mut self.ys, dy, FLAG_Y_SHORT, FLAG_Y_SAME);

      match last_flag {
        None if overlaps => glyf_flag |= FLAG_OVERLAP_SIMPLE,
        Some(last) if last == glyf_flag && repeat < 255 => repeat += 1,
        Some(last) => {
          push_flag(&mut self.flags, last, repeat);
          repeat = 0;
        }
        None => {}
      }

      last_flag = Some(glyf_flag);
    }

    if let Some(last) = last_flag {
      push_flag(&mut self.flags, last, repeat);
    }

    Ok(bbox)
  }
}

/// Appends a coordinate delta as `glyf` stores it, returning its flag bits: same as the previous
/// point when zero, a short with its sign in the same bit when it fits a byte, a word otherwise.
fn encode_coordinate(out: &mut Vec<u8>, delta: i32, short: u8, same: u8) -> u8 {
  if delta == 0 {
    return same;
  }

  if delta > -256 && delta < 256 {
    out.push(delta.unsigned_abs() as u8);

    return short | if delta > 0 { same } else { 0 };
  }

  out.extend_from_slice(&(delta as i16).to_be_bytes());

  0
}

fn push_flag(out: &mut Vec<u8>, flag: u8, repeat: u8) {
  if repeat > 0 {
    out.extend_from_slice(&[flag | FLAG_REPEAT, repeat]);
  } else {
    out.push(flag);
  }
}

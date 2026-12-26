//! Sections 5.3 to 5.9: what a stream says about itself before the first block.

use super::Error;

/// Reads the headers, most significant bit first. Past the end it reads zeros and remembers that it did.
pub struct Bits<'a> {
  data: &'a [u8],
  at: usize,
}

impl<'a> Bits<'a> {
  pub fn new(data: &'a [u8]) -> Self {
    Self { data, at: 0 }
  }

  pub fn read(&mut self, count: u32) -> u32 {
    (0..count).fold(0, |value, _| {
      let byte = self.data.get(self.at >> 3).copied().unwrap_or(0);
      let bit = byte >> (7 - (self.at & 7)) & 1;
      self.at += 1;
      value << 1 | u32::from(bit)
    })
  }

  pub fn flag(&mut self) -> bool {
    self.read(1) == 1
  }

  fn signed(&mut self, count: u32) -> i32 {
    let value = self.read(count) as i32;
    if value >> (count - 1) & 1 == 1 {
      value - (1 << count)
    } else {
      value
    }
  }

  fn delta(&mut self) -> i32 {
    if self.flag() { self.signed(7) } else { 0 }
  }

  fn below(&mut self, count: u32) -> u32 {
    let width = count.ilog2() + 1;
    let short = (1 << width) - count;
    let value = self.read(width - 1);
    if value < short {
      value
    } else {
      (value << 1) - short + self.read(1)
    }
  }

  fn leb128(&mut self) -> Result<usize, Error> {
    let mut value = 0u64;
    for index in 0..8 {
      let byte = self.read(8);
      value |= u64::from(byte & 0x7f) << (index * 7);
      if byte & 0x80 == 0 {
        break;
      }
    }
    u32::try_from(value)
      .map(|value| value as usize)
      .map_err(|_| Error::Malformed)
  }

  /// The bytes from the next whole one on.
  pub fn rest(&self) -> Result<&'a [u8], Error> {
    self.data.get(self.at.div_ceil(8)..).ok_or(Error::Truncated)
  }

  fn complete(&self) -> Result<(), Error> {
    if self.at.div_ceil(8) > self.data.len() {
      Err(Error::Truncated)
    } else {
      Ok(())
    }
  }
}

#[derive(Clone, Default, Debug)]
pub struct Sequence {
  still_header: bool,
  width_bits: u32,
  height_bits: u32,
  width: u32,
  height: u32,
  frame_id_bits: Option<u32>,
  equal_interval: bool,
  removal_time_bits: Option<u32>,
  presentation_time_bits: u32,
  operating_points: Vec<(u32, bool)>,
  pub large_superblocks: bool,
  pub filter_intra: bool,
  pub edge_filter: bool,
  order_hint_bits: u32,
  screen_content: u32,
  integer_mv: u32,
  superres: bool,
  cdef: bool,
  restoration: bool,
  pub bit_depth: u32,
  pub planes: usize,
  pub sub_x: usize,
  pub sub_y: usize,
  separate_uv_delta: bool,
  grain: bool,
  pub primaries: u32,
  pub transfer: u32,
  pub matrix: u32,
  pub full_range: bool,
}

const SELECT: u32 = 2;

impl Sequence {
  fn parse(bits: &mut Bits) -> Result<Self, Error> {
    let mut seq = Self::default();
    let profile = bits.read(3);
    if profile > 2 {
      return Err(Error::Unsupported);
    }
    bits.read(1);
    seq.still_header = bits.flag();
    if seq.still_header {
      bits.read(5);
      seq.operating_points.push((0, false));
    } else {
      let mut delay_bits = 0;
      if bits.flag() {
        bits.read(32);
        bits.read(32);
        seq.equal_interval = bits.flag();
        if seq.equal_interval {
          let zeros = (0..32).take_while(|_| !bits.flag()).count() as u32;
          bits.read(zeros.min(31));
        }
        if bits.flag() {
          delay_bits = bits.read(5) + 1;
          bits.read(32);
          seq.removal_time_bits = Some(bits.read(5) + 1);
          seq.presentation_time_bits = bits.read(5) + 1;
        }
      }
      let display_delay = bits.flag();
      for _ in 0..=bits.read(5) {
        let point = bits.read(12);
        if bits.read(5) > 7 {
          bits.read(1);
        }
        let model = seq.removal_time_bits.is_some() && bits.flag();
        if model {
          bits.read(delay_bits);
          bits.read(delay_bits);
          bits.read(1);
        }
        if display_delay && bits.flag() {
          bits.read(4);
        }
        seq.operating_points.push((point, model));
      }
    }
    seq.width_bits = bits.read(4) + 1;
    seq.height_bits = bits.read(4) + 1;
    seq.width = bits.read(seq.width_bits) + 1;
    seq.height = bits.read(seq.height_bits) + 1;
    if !seq.still_header && bits.flag() {
      let delta = bits.read(4);
      seq.frame_id_bits = Some(delta + bits.read(3) + 3);
    }
    seq.large_superblocks = bits.flag();
    seq.filter_intra = bits.flag();
    seq.edge_filter = bits.flag();
    seq.screen_content = SELECT;
    seq.integer_mv = SELECT;
    if !seq.still_header {
      bits.read(4);
      let order_hint = bits.flag();
      if order_hint {
        bits.read(2);
      }
      if !bits.flag() {
        seq.screen_content = bits.read(1);
      }
      if seq.screen_content > 0 && !bits.flag() {
        seq.integer_mv = bits.read(1);
      }
      if order_hint {
        seq.order_hint_bits = bits.read(3) + 1;
      }
    }
    seq.superres = bits.flag();
    seq.cdef = bits.flag();
    seq.restoration = bits.flag();
    seq.color(profile, bits);
    seq.grain = bits.flag();
    bits.complete()?;
    Ok(seq)
  }

  fn color(&mut self, profile: u32, bits: &mut Bits) {
    let high = bits.flag();
    self.bit_depth = match (high, profile == 2 && high && bits.flag()) {
      (_, true) => 12,
      (true, _) => 10,
      _ => 8,
    };
    let mono = profile != 1 && bits.flag();
    self.planes = if mono { 1 } else { 3 };
    (self.primaries, self.transfer, self.matrix) = if bits.flag() {
      (bits.read(8), bits.read(8), bits.read(8))
    } else {
      (2, 2, 2)
    };
    if mono {
      self.full_range = bits.flag();
      (self.sub_x, self.sub_y) = (1, 1);
      return;
    }
    if (self.primaries, self.transfer, self.matrix) == (1, 13, 0) {
      self.full_range = true;
    } else {
      self.full_range = bits.flag();
      (self.sub_x, self.sub_y) = match profile {
        0 => (1, 1),
        1 => (0, 0),
        _ if self.bit_depth == 12 => {
          let sub_x = bits.flag();
          (usize::from(sub_x), usize::from(sub_x && bits.flag()))
        }
        _ => (1, 0),
      };
      if self.sub_y == 1 {
        bits.read(2);
      }
    }
    self.separate_uv_delta = bits.flag();
  }
}

#[derive(Clone, Default, Debug)]
pub struct Segments {
  pub enabled: bool,
  /// For each segment and feature, the value when the feature is on.
  pub features: [[Option<i32>; 8]; 8],
  pub skip_first: bool,
  pub last: usize,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Strength {
  pub primary: i32,
  pub secondary: i32,
}

pub const RESTORE_NONE: u8 = 0;
pub const RESTORE_WIENER: u8 = 1;
pub const RESTORE_GUIDED: u8 = 2;

#[derive(Clone, Default, Debug)]
pub struct Frame {
  /// The width that is coded, before `superres` stretches it to `upscaled_width`.
  pub width: usize,
  pub upscaled_width: usize,
  pub height: usize,
  pub superres_denominator: usize,
  /// The size in blocks of four luma samples, always even.
  pub cols: usize,
  pub rows: usize,
  pub adapt: bool,
  pub screen_content: bool,
  pub intra_copy: bool,
  pub base_index: i32,
  /// What to add to the quantizer index, for the first coefficient and the others of each plane.
  pub index_delta: [[i32; 2]; 3],
  pub matrices: Option<[usize; 3]>,
  pub segments: Segments,
  pub delta_q: Option<u32>,
  pub delta_lf: Option<(u32, bool)>,
  pub lossless: [bool; 8],
  pub all_blocks_lossless: bool,
  pub deblock: [i32; 4],
  pub sharpness: i32,
  pub intra_delta: Option<i32>,
  pub cdef_damping: i32,
  pub cdef_bits: Option<u32>,
  pub cdef: [[Strength; 2]; 8],
  pub restoration: [u8; 3],
  pub restoration_size: [usize; 3],
  pub select_tx: bool,
  pub reduced_tx: bool,
  pub tile_cols: Vec<usize>,
  pub tile_rows: Vec<usize>,
  tile_bits: u32,
  tile_size_bytes: usize,
}

impl Frame {
  /// Section 7.12.2: the quantizer index of a segment, from the frame or from `current`.
  pub fn index(&self, segment: usize, current: Option<i32>) -> i32 {
    let base = current.unwrap_or(self.base_index);
    match self.segments.features[segment][0] {
      Some(delta) => (base + delta).clamp(0, 255),
      None => base,
    }
  }

  /// Returns `None` for a frame that is predicted from another one.
  fn parse(
    seq: &Sequence,
    bits: &mut Bits,
    layer: Option<(u32, u32)>,
  ) -> Result<Option<Self>, Error> {
    let mut frame = Self::default();
    let mut key = true;
    let mut shown = true;
    let mut showable = false;
    let mut resilient = true;
    if !seq.still_header {
      if bits.flag() {
        return Ok(None);
      }
      let kind = bits.read(2);
      if kind != 0 && kind != 2 {
        return Ok(None);
      }
      key = kind == 0;
      shown = bits.flag();
      if shown && seq.removal_time_bits.is_some() && !seq.equal_interval {
        bits.read(seq.presentation_time_bits);
      }
      if !shown {
        showable = bits.flag();
      }
      resilient = key && shown || bits.flag();
    }
    let fixed_cdfs = bits.flag();
    frame.adapt = !fixed_cdfs;
    frame.screen_content = if seq.screen_content == SELECT {
      bits.flag()
    } else {
      seq.screen_content == 1
    };
    if frame.screen_content && seq.integer_mv == SELECT {
      bits.read(1);
    }
    if let Some(count) = seq.frame_id_bits {
      bits.read(count);
    }
    let own_size = !seq.still_header && bits.flag();
    bits.read(seq.order_hint_bits);
    if let Some(count) = seq.removal_time_bits
      && bits.flag()
    {
      for &(point, model) in &seq.operating_points {
        let (temporal, spatial) = layer.unwrap_or((0, 0));
        if model && (point == 0 || point >> temporal & 1 == 1 && point >> (spatial + 8) & 1 == 1) {
          bits.read(count);
        }
      }
    }
    let refresh = if key && shown { 0xff } else { bits.read(8) };
    if refresh != 0xff && resilient && seq.order_hint_bits > 0 {
      for _ in 0..8 {
        bits.read(seq.order_hint_bits);
      }
    }
    frame.size(seq, own_size, bits)?;
    if frame.screen_content && frame.upscaled_width == frame.width {
      frame.intra_copy = bits.flag();
    }
    if !seq.still_header && !fixed_cdfs {
      bits.read(1);
    }
    frame.tiles(seq, bits)?;
    frame.quantizer(seq, bits);
    frame.segments(bits);
    if frame.base_index > 0 && bits.flag() {
      frame.delta_q = Some(bits.read(2));
      if !frame.intra_copy && bits.flag() {
        frame.delta_lf = Some((bits.read(2), bits.flag()));
      }
    }
    let same = frame.index_delta.iter().flatten().all(|&delta| delta == 0);
    for segment in 0..8 {
      frame.lossless[segment] = same && frame.index(segment, None) == 0;
    }
    frame.all_blocks_lossless = frame.lossless == [true; 8];
    frame.filters(seq, bits);
    frame.select_tx = !frame.all_blocks_lossless && bits.flag();
    frame.reduced_tx = bits.flag();
    if seq.grain && (shown || showable) {
      skip_grain(seq, bits);
    }
    bits.complete()?;
    Ok(Some(frame))
  }

  fn size(&mut self, seq: &Sequence, own_size: bool, bits: &mut Bits) -> Result<(), Error> {
    let (width, height) = if own_size {
      (
        bits.read(seq.width_bits) + 1,
        bits.read(seq.height_bits) + 1,
      )
    } else {
      (seq.width, seq.height)
    };
    self.upscaled_width = width as usize;
    self.height = height as usize;
    self.superres_denominator = if seq.superres && bits.flag() {
      bits.read(3) as usize + 9
    } else {
      8
    };
    self.width =
      (self.upscaled_width * 8 + self.superres_denominator / 2) / self.superres_denominator;
    self.cols = 2 * self.width.div_ceil(8);
    self.rows = 2 * self.height.div_ceil(8);
    if bits.flag() {
      bits.read(32);
    }
    Ok(())
  }

  fn tiles(&mut self, seq: &Sequence, bits: &mut Bits) -> Result<(), Error> {
    let shift = if seq.large_superblocks { 5 } else { 4 };
    let (cols, rows) = (
      self.cols.div_ceil(1 << shift),
      self.rows.div_ceil(1 << shift),
    );
    let most_width = 4096 >> (shift + 2);
    let most_area = (4096 * 2304) >> (2 * (shift + 2));
    let log2 = |unit: usize, target: usize| (0..).find(|&k| unit << k >= target).unwrap_or(0);
    let least_cols: u32 = log2(most_width, cols);
    let least: u32 = least_cols.max(log2(most_area, rows * cols));
    let (cols_log2, rows_log2);
    if bits.flag() {
      let mut spread = |mut size: u32, count: usize| {
        while size < log2(1, count.min(64)) && bits.flag() {
          size += 1;
        }
        let step = (count + (1 << size) - 1) >> size;
        (
          size,
          (0..count)
            .step_by(step)
            .map(|start| start << shift)
            .collect::<Vec<_>>(),
        )
      };
      (cols_log2, self.tile_cols) = spread(least_cols, cols);
      (rows_log2, self.tile_rows) = spread(least.saturating_sub(cols_log2), rows);
    } else {
      let mut widest = 0;
      let mut spread = |count: usize, most: usize, widest: &mut usize| {
        let mut starts = Vec::new();
        let mut start = 0;
        while start < count {
          starts.push(start << shift);
          let size = bits.below((count - start).min(most) as u32) as usize + 1;
          *widest = size.max(*widest);
          start += size;
        }
        starts
      };
      self.tile_cols = spread(cols, most_width, &mut widest);
      let area = if least > 0 {
        (rows * cols) >> (least + 1)
      } else {
        rows * cols
      };
      self.tile_rows = spread(rows, (area / widest).max(1), &mut 0);
      cols_log2 = log2(1, self.tile_cols.len());
      rows_log2 = log2(1, self.tile_rows.len());
    }
    if self.tile_cols.len() > 64 || self.tile_rows.len() > 64 {
      return Err(Error::Malformed);
    }
    self.tile_cols.push(self.cols);
    self.tile_rows.push(self.rows);
    self.tile_bits = cols_log2 + rows_log2;
    if self.tile_bits > 0 {
      bits.read(self.tile_bits);
      self.tile_size_bytes = bits.read(2) as usize + 1;
    }
    Ok(())
  }

  fn quantizer(&mut self, seq: &Sequence, bits: &mut Bits) {
    self.base_index = bits.read(8) as i32;
    self.index_delta[0][0] = bits.delta();
    if seq.planes > 1 {
      let different = seq.separate_uv_delta && bits.flag();
      self.index_delta[1] = [bits.delta(), bits.delta()];
      self.index_delta[2] = if different {
        [bits.delta(), bits.delta()]
      } else {
        self.index_delta[1]
      };
    }
    if bits.flag() {
      let (y, u) = (bits.read(4) as usize, bits.read(4) as usize);
      let v = if seq.separate_uv_delta {
        bits.read(4) as usize
      } else {
        u
      };
      self.matrices = Some([y, u, v]);
    }
  }

  fn segments(&mut self, bits: &mut Bits) {
    const SIZE: [(u32, i32); 8] = [
      (8, 255),
      (6, 63),
      (6, 63),
      (6, 63),
      (6, 63),
      (3, 7),
      (0, 0),
      (0, 0),
    ];
    self.segments.enabled = bits.flag();
    if !self.segments.enabled {
      return;
    }
    for segment in 0..8 {
      for (feature, (width, limit)) in SIZE.into_iter().enumerate() {
        if !bits.flag() {
          continue;
        }
        let value = if feature < 5 {
          bits.signed(1 + width).clamp(-limit, limit)
        } else {
          (bits.read(width) as i32).min(limit)
        };
        self.segments.features[segment][feature] = Some(value);
        self.segments.last = segment;
        self.segments.skip_first |= feature >= 5;
      }
    }
  }

  fn filters(&mut self, seq: &Sequence, bits: &mut Bits) {
    self.intra_delta = Some(1);
    if !self.all_blocks_lossless && !self.intra_copy {
      self.deblock = [bits.read(6) as i32, bits.read(6) as i32, 0, 0];
      if seq.planes > 1 && self.deblock != [0; 4] {
        self.deblock[2] = bits.read(6) as i32;
        self.deblock[3] = bits.read(6) as i32;
      }
      self.sharpness = bits.read(3) as i32;
      if !bits.flag() {
        self.intra_delta = None;
      } else if bits.flag() {
        for index in 0..10 {
          if bits.flag() {
            let value = bits.signed(7);
            if index == 0 {
              self.intra_delta = Some(value);
            }
          }
        }
      }
      if seq.cdef {
        self.cdef_damping = bits.read(2) as i32 + 3;
        let count = bits.read(2);
        self.cdef_bits = Some(count);
        for strengths in &mut self.cdef[..1 << count] {
          for strength in &mut strengths[..seq.planes.min(2)] {
            let (primary, secondary) = (bits.read(4) as i32, bits.read(2) as i32);
            *strength = Strength {
              primary,
              secondary: secondary + i32::from(secondary == 3),
            };
          }
        }
      }
    }
    let lossless = self.all_blocks_lossless && self.width == self.upscaled_width;
    if lossless || self.intra_copy || !seq.restoration {
      return;
    }
    for kind in &mut self.restoration[..seq.planes] {
      *kind = [RESTORE_NONE, 3, RESTORE_WIENER, RESTORE_GUIDED][bits.read(2) as usize];
    }
    if self.restoration == [RESTORE_NONE; 3] {
      return;
    }
    let mut shift = bits.read(1);
    if seq.large_superblocks {
      shift += 1;
    } else if shift == 1 {
      shift += bits.read(1);
    }
    let chroma = self.restoration[1..] != [RESTORE_NONE; 2];
    let smaller = seq.sub_x == 1 && seq.sub_y == 1 && chroma && bits.flag();
    let size = 64 << shift;
    self.restoration_size = [size, size >> u32::from(smaller), size >> u32::from(smaller)];
  }
}

/// The grain itself is not drawn. Its fields are read only to see that the header is whole.
fn skip_grain(seq: &Sequence, bits: &mut Bits) {
  if !bits.flag() {
    return;
  }
  bits.read(16);
  let points = |bits: &mut Bits| {
    let count = bits.read(4);
    (0..count).for_each(|_| _ = bits.read(16));
    count
  };
  let luma = points(bits);
  let mono = seq.planes == 1;
  let from_luma = !mono && bits.flag();
  let (cb, cr) = if mono || from_luma || seq.sub_x == 1 && seq.sub_y == 1 && luma == 0 {
    (0, 0)
  } else {
    (points(bits), points(bits))
  };
  bits.read(2);
  let lag = bits.read(2);
  let around = 2 * lag * (lag + 1);
  let chroma = around + u32::from(luma > 0);
  for count in [
    if luma > 0 { around } else { 0 },
    if from_luma || cb > 0 { chroma } else { 0 },
    if from_luma || cr > 0 { chroma } else { 0 },
  ] {
    (0..count).for_each(|_| _ = bits.read(8));
  }
  bits.read(4);
  for used in [cb, cr] {
    if used > 0 {
      bits.read(25);
    }
  }
  bits.read(2);
}

/// The headers of the first picture and the bytes of its tiles, in raster order.
pub struct Picture<'a> {
  pub sequence: Sequence,
  pub frame: Frame,
  pub tiles: Vec<&'a [u8]>,
}

/// Section 5.3: finds the first picture that needs no other one.
pub fn read<'a>(mut data: &'a [u8], config: &'a [u8]) -> Result<Picture<'a>, Error> {
  let mut sequence = first_sequence(config);
  let mut frame: Option<Frame> = None;
  let mut tiles = Vec::new();
  while !data.is_empty() {
    let (kind, layer, payload, rest) = unit(data)?;
    data = rest;
    if let (Some(seq), Some((temporal, spatial))) = (&sequence, layer) {
      let point = seq.operating_points.first().map_or(0, |point| point.0);
      if kind != 1 && point != 0 && !(point >> temporal & 1 == 1 && point >> (spatial + 8) & 1 == 1)
      {
        continue;
      }
    }
    let mut bits = Bits::new(payload);
    // The header of a picture is read with the sequence before it, and so are its tiles.
    if kind == 1 && frame.is_none() {
      sequence = Some(Sequence::parse(&mut bits)?);
    }
    let Some(seq) = &sequence else { continue };
    if matches!(kind, 3 | 6) && frame.is_none() {
      frame = Frame::parse(seq, &mut bits, layer)?;
      if frame.is_none() {
        return Err(Error::Unsupported);
      }
    }
    if let (4 | 6, Some(header)) = (kind, &frame) {
      let group = if kind == 6 { bits.rest()? } else { payload };
      tile_group(header, group, &mut tiles)?;
      if tiles.len() == (header.tile_cols.len() - 1) * (header.tile_rows.len() - 1) {
        let (Some(sequence), Some(frame)) = (sequence, frame) else {
          break;
        };
        return Ok(Picture {
          sequence,
          frame,
          tiles,
        });
      }
    }
  }
  Err(Error::Truncated)
}

fn first_sequence(config: &[u8]) -> Option<Sequence> {
  let (kind, _, payload, _) = unit(config.get(4..)?).ok()?;
  (kind == 1)
    .then(|| Sequence::parse(&mut Bits::new(payload)).ok())
    .flatten()
}

type Unit<'a> = (u32, Option<(u32, u32)>, &'a [u8], &'a [u8]);

fn unit(data: &[u8]) -> Result<Unit<'_>, Error> {
  let mut bits = Bits::new(data);
  bits.read(1);
  let kind = bits.read(4);
  let (extended, sized) = (bits.flag(), bits.flag());
  bits.read(1);
  let layer = extended.then(|| {
    let layer = (bits.read(3), bits.read(2));
    bits.read(3);
    layer
  });
  let size = if sized { Some(bits.leb128()?) } else { None };
  let rest = bits.rest()?;
  let (payload, rest) = rest
    .split_at_checked(size.unwrap_or(rest.len()))
    .ok_or(Error::Truncated)?;
  Ok((kind, layer, payload, rest))
}

fn tile_group<'a>(frame: &Frame, group: &'a [u8], tiles: &mut Vec<&'a [u8]>) -> Result<(), Error> {
  let count = (frame.tile_cols.len() - 1) * (frame.tile_rows.len() - 1);
  let mut bits = Bits::new(group);
  let (first, last) = if count > 1 && bits.flag() {
    (
      bits.read(frame.tile_bits) as usize,
      bits.read(frame.tile_bits) as usize,
    )
  } else {
    (0, count - 1)
  };
  if first != tiles.len() || last < first || last >= count {
    return Err(Error::Malformed);
  }
  let mut data = bits.rest()?;
  for _ in first..last {
    let (size, rest) = data
      .split_at_checked(frame.tile_size_bytes)
      .ok_or(Error::Truncated)?;
    let size = size
      .iter()
      .rev()
      .fold(0, |size, &byte| size << 8 | usize::from(byte));
    let size = size.checked_add(1).ok_or(Error::Truncated)?;
    let (tile, rest) = rest.split_at_checked(size).ok_or(Error::Truncated)?;
    tiles.push(tile);
    data = rest;
  }
  tiles.push(data);
  Ok(())
}

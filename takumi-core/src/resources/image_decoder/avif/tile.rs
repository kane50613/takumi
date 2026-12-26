//! Sections 5.10 and 5.11: the blocks of one tile, predicted and corrected as they are read.

use super::{
  Blocks, Error, Planes,
  copy::{self, Neighbour, Place, Vector},
  header::{Frame, RESTORE_GUIDED, RESTORE_NONE, RESTORE_WIENER, Sequence},
  intra::{self, CHROMA_FROM_LUMA, Prediction},
  restore::Unit,
  symbol::Symbols,
  tables::*,
  transform::{Coefficients, IDENTITY, Target},
};

const BLOCK_8X8: usize = 3;
const BLOCK_64X64: usize = 12;
const BLOCK_128X128: usize = 15;
const TX_4X4: usize = 0;
const TX_16X16: usize = 2;
const TX_32X32: usize = 3;
const NO_BLOCK: u8 = 22;

/// What a block leaves behind for its neighbours, in one direction.
#[derive(Clone, Copy, Default)]
struct Side {
  size_log2: u8,
  tx_log2: u8,
  skip: bool,
  y_mode: u8,
  uv_mode: u8,
  palette: [u8; 2],
  is_copy: bool,
}

type Colors = [[u16; 8]; 2];

struct Block {
  row: usize,
  col: usize,
  size: usize,
  w4: usize,
  h4: usize,
  chroma: bool,
  up: bool,
  left: bool,
  up_chroma: bool,
  left_chroma: bool,
  skip: bool,
  segment: usize,
  lossless: bool,
  y_mode: u8,
  uv_mode: u8,
  turn: [i32; 2],
  cfl: [i32; 2],
  filter: Option<usize>,
  palette: [usize; 2],
  tx: usize,
  smooth_around: [bool; 2],
  luma_end: (usize, usize),
  copy: Option<Vector>,
}

pub struct Tile<'a> {
  seq: &'a Sequence,
  frame: &'a Frame,
  planes: &'a mut Planes,
  blocks: &'a mut Blocks,
  symbols: Symbols<'a>,
  cdfs: Box<Cdfs>,
  coefs: Box<CoefCdfs>,
  row_start: usize,
  row_end: usize,
  col_start: usize,
  col_end: usize,
  above: Vec<Side>,
  left: [Side; 32],
  /// For each four samples, the sum of the levels and in bits 6 and 7 the sign of the first one.
  above_coefs: [Vec<u8>; 3],
  left_coefs: [[u8; 32]; 3],
  above_colors: Vec<Colors>,
  left_colors: [Colors; 32],
  colors: [[u16; 8]; 3],
  color_map: [Vec<u8>; 2],
  /// The parts of the superblock that are drawn, one bit for four samples. Both start one before it.
  drawn: [[u64; 34]; 3],
  index: i32,
  read_deltas: bool,
  delta_lf: [i32; 4],
  last_unit: [Unit; 3],
  levels: Box<[u8; 2048]>,
  found: Box<[u16; 1024]>,
  coefficients: Coefficients,
  /// For each four samples of a block that was copied, the size of its transform and then the type.
  copy_tx: Vec<u8>,
  copy_kind: Vec<u8>,
}

impl<'a> Tile<'a> {
  pub fn decode(
    seq: &'a Sequence,
    frame: &'a Frame,
    planes: &'a mut Planes,
    blocks: &'a mut Blocks,
    data: &'a [u8],
    (tile_row, tile_col): (usize, usize),
  ) -> Result<(), Error> {
    let coefs = match frame.base_index {
      0..=20 => 0,
      21..=60 => 1,
      61..=120 => 2,
      _ => 3,
    };
    let mut tile = Self {
      seq,
      frame,
      symbols: Symbols::new(data, frame.adapt),
      cdfs: Box::new(CDFS.clone()),
      coefs: Box::new(COEF_CDFS[coefs].clone()),
      row_start: frame.tile_rows[tile_row],
      row_end: frame.tile_rows[tile_row + 1],
      col_start: frame.tile_cols[tile_col],
      col_end: frame.tile_cols[tile_col + 1],
      above: vec![Side::default(); frame.cols + 32],
      left: [Side::default(); 32],
      above_coefs: [0; 3].map(|_| vec![0; frame.cols + 32]),
      left_coefs: [[0; 32]; 3],
      above_colors: vec![
        Colors::default();
        if frame.screen_content {
          frame.cols + 32
        } else {
          0
        }
      ],
      left_colors: [Colors::default(); 32],
      colors: [[0; 8]; 3],
      color_map: [0; 2].map(|_| vec![0; if frame.screen_content { 64 * 64 } else { 0 }]),
      drawn: [[0; 34]; 3],
      index: frame.base_index,
      read_deltas: false,
      delta_lf: [0; 4],
      last_unit: [Unit::default(); 3],
      levels: Box::new([0; 2048]),
      found: Box::new([0; 1024]),
      coefficients: Coefficients::default(),
      copy_tx: vec![0; if frame.intra_copy { 32 * 32 } else { 0 }],
      copy_kind: vec![0; if frame.intra_copy { 32 * 32 } else { 0 }],
      planes,
      blocks,
    };
    let size = if seq.large_superblocks {
      BLOCK_128X128
    } else {
      BLOCK_64X64
    };
    let step = if seq.large_superblocks { 32 } else { 16 };
    for row in (tile.row_start..tile.row_end).step_by(step) {
      tile.left_coefs = [[0; 32]; 3];
      for col in (tile.col_start..tile.col_end).step_by(step) {
        tile.read_deltas = frame.delta_q.is_some();
        tile.clear_drawn(row, col, step);
        tile.restoration_units(row, col, step);
        tile.partition(row, col, size)?;
      }
    }
    Ok(())
  }

  fn sub(&self, plane: usize) -> (usize, usize) {
    if plane == 0 {
      (0, 0)
    } else {
      (self.seq.sub_x, self.seq.sub_y)
    }
  }

  fn clear_drawn(&mut self, row: usize, col: usize, step: usize) {
    for plane in 0..self.seq.planes {
      let (sub_x, sub_y) = self.sub(plane);
      let (cols, rows) = ((self.col_end - col) >> sub_x, (self.row_end - row) >> sub_y);
      let (across, down) = (step >> sub_x, step >> sub_y);
      let drawn = &mut self.drawn[plane];
      drawn.fill(0);
      // Bit 0 is the column to the left.
      drawn[0] = (1u64 << (cols.min(across + 1) + 1)) - 1;
      for (y, line) in drawn[1..].iter_mut().enumerate().take(down) {
        *line = u64::from(y < rows);
      }
    }
  }

  fn restoration_units(&mut self, row: usize, col: usize, step: usize) {
    if self.frame.intra_copy {
      return;
    }
    for plane in 0..self.seq.planes {
      let kind = self.frame.restoration[plane];
      if kind == RESTORE_NONE {
        continue;
      }
      let (sub_x, sub_y) = self.sub(plane);
      let size = self.frame.restoration_size[plane];
      let (cols, rows) = self.blocks.unit_count[plane];
      let denominator = self.frame.superres_denominator;
      let (over, under) = if denominator > 8 {
        ((4 >> sub_x) * denominator, size * 8)
      } else {
        (4 >> sub_x, size)
      };
      let down = |row: usize| (row * (4 >> sub_y)).div_ceil(size).min(rows);
      let across = |col: usize| (col * over).div_ceil(under).min(cols);
      for unit_row in down(row)..down(row + step) {
        for unit_col in across(col)..across(col + step) {
          let unit = self.restoration_unit(plane, kind);
          self.blocks.units[plane][unit_row * cols + unit_col] = unit;
        }
      }
    }
  }

  fn restoration_unit(&mut self, plane: usize, frame_kind: u8) -> Unit {
    let kind = match frame_kind {
      RESTORE_WIENER if self.symbols.flag(&mut self.cdfs.wiener) => RESTORE_WIENER,
      RESTORE_GUIDED if self.symbols.flag(&mut self.cdfs.sgrproj) => RESTORE_GUIDED,
      RESTORE_WIENER | RESTORE_GUIDED => RESTORE_NONE,
      _ => self.symbols.symbol(&mut self.cdfs.restoration) as u8,
    };
    let last = &mut self.last_unit[plane];
    last.kind = kind;
    if kind == RESTORE_WIENER {
      for taps in &mut last.taps {
        for (index, (low, high, k)) in [(-5, 11, 1), (-23, 9, 2), (-17, 47, 3)]
          .into_iter()
          .enumerate()
        {
          if index > 0 || plane == 0 {
            taps[index] = self.symbols.near(low, high, k, taps[index]);
          }
        }
      }
    } else if kind == RESTORE_GUIDED {
      last.set = self.symbols.bits(4) as usize;
      let radii = SGR_PARAMS[last.set];
      last.weights[0] = if radii[0] > 0 {
        self.symbols.near(-96, 32, 4, last.weights[0])
      } else {
        0
      };
      last.weights[1] = if radii[2] > 0 {
        self.symbols.near(-32, 96, 4, last.weights[1])
      } else {
        (128 - last.weights[0]).clamp(-32, 95)
      };
    }
    let mut unit = *last;
    if plane > 0 {
      unit.taps.iter_mut().for_each(|taps| taps[0] = 0);
    }
    unit
  }

  fn partition(&mut self, row: usize, col: usize, size: usize) -> Result<(), Error> {
    if row >= self.frame.rows || col >= self.frame.cols {
      return Ok(());
    }
    let log2 = MI_WIDTH_LOG2[size];
    let half = 1 << log2 >> 1;
    let quarter = half >> 1;
    let (has_rows, has_cols) = (row + half < self.frame.rows, col + half < self.frame.cols);
    let kind = if size < BLOCK_8X8 {
      0
    } else {
      let above = row > self.row_start && self.above[col].size_log2 < log2;
      let left = col > self.col_start && self.left[row & 31].size_log2 < log2;
      let context = usize::from(left) * 2 + usize::from(above);
      let cdfs = &mut *self.cdfs;
      if has_rows && has_cols {
        match log2 {
          1 => self.symbols.symbol(&mut cdfs.partition8[context]),
          5 => self.symbols.symbol(&mut cdfs.partition128[context]),
          _ => self
            .symbols
            .symbol(&mut cdfs.partition[usize::from(log2) - 2][context]),
        }
      } else if has_rows || has_cols {
        let (cdf, count): (&[u16], usize) = match log2 {
          1 => (&cdfs.partition8[context], 4),
          5 => (&cdfs.partition128[context], 8),
          _ => (&cdfs.partition[usize::from(log2) - 2][context], 10),
        };
        let from = |kind: usize| {
          if kind + 1 < count {
            u32::from(cdf[kind])
          } else {
            0
          }
        };
        let kinds: &[usize] = if has_cols {
          &[2, 3, 4, 6, 7, 9]
        } else {
          &[1, 3, 4, 5, 6, 8]
        };
        let split = kinds
          .iter()
          .filter(|&&kind| kind < count)
          .map(|&kind| from(kind - 1) - from(kind))
          .sum();
        if self.symbols.chance(split) {
          3
        } else if has_cols {
          1
        } else {
          2
        }
      } else {
        3
      }
    };
    let part = usize::from(PARTITION_SUBSIZE[kind][size]);
    let split = usize::from(PARTITION_SUBSIZE[3][size]);
    if part == usize::from(NO_BLOCK) {
      return Err(Error::Malformed);
    }
    let (below, right) = (row + half, col + half);
    match kind {
      0 => self.block(row, col, part)?,
      1 => {
        self.block(row, col, part)?;
        if has_rows {
          self.block(below, col, part)?;
        }
      }
      2 => {
        self.block(row, col, part)?;
        if has_cols {
          self.block(row, right, part)?;
        }
      }
      3 => {
        for (row, col) in [(row, col), (row, right), (below, col), (below, right)] {
          self.partition(row, col, part)?;
        }
      }
      4 => {
        self.block(row, col, split)?;
        self.block(row, right, split)?;
        self.block(below, col, part)?;
      }
      5 => {
        self.block(row, col, part)?;
        self.block(below, col, split)?;
        self.block(below, right, split)?;
      }
      6 => {
        self.block(row, col, split)?;
        self.block(below, col, split)?;
        self.block(row, right, part)?;
      }
      7 => {
        self.block(row, col, part)?;
        self.block(row, right, split)?;
        self.block(below, right, split)?;
      }
      8 => {
        for row in (row..self.frame.rows).step_by(quarter).take(4) {
          self.block(row, col, part)?;
        }
      }
      _ => {
        for col in (col..self.frame.cols).step_by(quarter).take(4) {
          self.block(row, col, part)?;
        }
      }
    }
    Ok(())
  }

  fn block(&mut self, row: usize, col: usize, size: usize) -> Result<(), Error> {
    let (w4, h4) = (1 << MI_WIDTH_LOG2[size], 1 << MI_HEIGHT_LOG2[size]);
    let (sub_x, sub_y) = self.sub(1);
    let chroma = self.seq.planes > 1
      && !(h4 == 1 && sub_y == 1 && row & 1 == 0)
      && !(w4 == 1 && sub_x == 1 && col & 1 == 0);
    if chroma && SUBSAMPLED_SIZE[size][sub_x][sub_y] == NO_BLOCK {
      return Err(Error::Malformed);
    }
    let (up, left) = (row > self.row_start, col > self.col_start);
    let mut block = Block {
      row,
      col,
      size,
      w4,
      h4,
      chroma,
      up,
      left,
      up_chroma: chroma
        && if sub_y == 1 && h4 == 1 {
          row >= self.row_start + 2
        } else {
          up
        },
      left_chroma: chroma
        && if sub_x == 1 && w4 == 1 {
          col >= self.col_start + 2
        } else {
          left
        },
      skip: false,
      segment: 0,
      lossless: false,
      y_mode: 0,
      uv_mode: 0,
      turn: [0; 2],
      cfl: [0; 2],
      filter: None,
      palette: [0; 2],
      tx: 0,
      smooth_around: [false; 2],
      luma_end: (0, 0),
      copy: None,
    };
    self.modes(&mut block)?;
    for plane in 0..2 {
      if block.palette[plane] > 0 {
        self.palette_map(&block, plane);
      }
    }
    self.tx_size(&mut block);
    self.leave(&block);
    if block.skip {
      for plane in 0..if chroma { 3 } else { 1 } {
        let (sub_x, sub_y) = self.sub(plane);
        self.above_coefs[plane][col >> sub_x..(col + w4).div_ceil(1 << sub_x)].fill(0);
        let row = row & 31;
        self.left_coefs[plane][row >> sub_y..(row + h4).div_ceil(1 << sub_y)].fill(0);
      }
    }
    self.residual(&mut block);
    Ok(())
  }

  fn modes(&mut self, block: &mut Block) -> Result<(), Error> {
    let (row, col) = (block.row, block.col);
    let above = if block.up {
      self.above[col]
    } else {
      Side::default()
    };
    let left = if block.left {
      self.left[row & 31]
    } else {
      Side::default()
    };
    let segments = &self.frame.segments;
    if segments.skip_first {
      self.segment(block);
    }
    block.skip = segments.skip_first && segments.features[block.segment][6].is_some()
      || self
        .symbols
        .flag(&mut self.cdfs.skip[usize::from(above.skip) + usize::from(left.skip)]);
    if !segments.skip_first {
      self.segment(block);
    }
    block.lossless = self.frame.lossless[block.segment];
    self.cdef_index(block);
    self.deltas(block);
    if self.frame.intra_copy && self.symbols.flag(&mut self.cdfs.intra_copy) {
      block.copy = Some(self.copy_vector(block)?);
      return Ok(());
    }

    let contexts =
      [above, left].map(|side| usize::from(INTRA_MODE_CONTEXT[usize::from(side.y_mode)]));
    block.y_mode = self
      .symbols
      .symbol(&mut self.cdfs.y_mode[contexts[0]][contexts[1]]) as u8;
    block.turn[0] = self.turn(block, block.y_mode);
    block.smooth_around[0] = intra::is_smooth(above.y_mode) || intra::is_smooth(left.y_mode);
    if block.chroma {
      let (sub_x, sub_y) = self.sub(1);
      let small = block.w4.max(block.h4) <= 8;
      let from_luma = if block.lossless {
        SUBSAMPLED_SIZE[block.size][sub_x][sub_y] == 0
      } else {
        small
      };
      let mode = usize::from(block.y_mode);
      block.uv_mode = if from_luma {
        self.symbols.symbol(&mut self.cdfs.uv_mode_cfl[mode])
      } else {
        self.symbols.symbol(&mut self.cdfs.uv_mode[mode])
      } as u8;
      if block.uv_mode == CHROMA_FROM_LUMA {
        block.cfl = self.cfl();
      }
      block.turn[1] = self.turn(block, block.uv_mode);
      block.smooth_around[1] = block.up_chroma && intra::is_smooth(self.above[col | sub_x].uv_mode)
        || block.left_chroma && intra::is_smooth(self.left[(row | sub_y) & 31].uv_mode);
    }
    if self.frame.screen_content && block.size >= BLOCK_8X8 && block.w4 <= 16 && block.h4 <= 16 {
      self.palettes(block, above, left);
    }
    if self.seq.filter_intra
      && block.y_mode == 0
      && block.palette[0] == 0
      && block.w4.max(block.h4) <= 8
      && self.symbols.flag(&mut self.cdfs.filter_intra[block.size])
    {
      block.filter = Some(self.symbols.symbol(&mut self.cdfs.filter_intra_mode));
    }
    Ok(())
  }

  fn copy_vector(&mut self, block: &Block) -> Result<Vector, Error> {
    let place = Place {
      row: block.row,
      col: block.col,
      w4: block.w4,
      h4: block.h4,
      rows: self.row_start..self.row_end,
      cols: self.col_start..self.col_end,
      picture_rows: self.frame.rows,
      picture_cols: self.frame.cols,
      neighbours: &self.blocks.neighbours,
    };
    let sub = block.chroma.then_some((self.seq.sub_x, self.seq.sub_y));
    let superblock = if self.seq.large_superblocks { 32 } else { 16 };
    let vector = place.read(&mut self.symbols, &mut self.cdfs, sub, superblock)?;
    for plane in 0..if block.chroma { 3 } else { 1 } {
      let at = (block.row, block.col, block.size);
      let sub = self.sub(plane);
      copy::copy(
        &mut self.planes[plane],
        at,
        sub,
        vector,
        (self.frame.cols, self.frame.rows),
      );
    }
    Ok(vector)
  }

  fn turn(&mut self, block: &Block, mode: u8) -> i32 {
    if block.size >= BLOCK_8X8 && intra::is_directional(mode) {
      self
        .symbols
        .symbol(&mut self.cdfs.angle_delta[usize::from(mode) - 1]) as i32
        - 3
    } else {
      0
    }
  }

  fn cfl(&mut self) -> [i32; 2] {
    let signs = self.symbols.symbol(&mut self.cdfs.cfl_sign) + 1;
    let signs = [signs / 3, signs % 3];
    [0, 1].map(|index| {
      let (sign, other) = (signs[index], signs[1 - index]);
      if sign == 0 {
        return 0;
      }
      let value = self
        .symbols
        .symbol(&mut self.cdfs.cfl_alpha[(sign - 1) * 3 + other]) as i32
        + 1;
      if sign == 1 { -value } else { value }
    })
  }

  fn segment(&mut self, block: &mut Block) {
    if !self.frame.segments.enabled {
      return;
    }
    let (at, stride) = (block.row * self.frame.cols + block.col, self.frame.cols);
    let map = &self.blocks.segments;
    let up = block.up.then(|| usize::from(map[at - stride]));
    let left = block.left.then(|| usize::from(map[at - 1]));
    let corner = (block.up && block.left).then(|| usize::from(map[at - stride - 1]));
    let near = match (up, left) {
      (None, left) => left.unwrap_or(0),
      (Some(up), None) => up,
      (Some(up), Some(left)) => {
        if corner == Some(up) {
          up
        } else {
          left
        }
      }
    };
    block.segment = near;
    if !block.skip {
      let context = match corner {
        None => 0,
        _ if corner == up && corner == left => 2,
        _ => usize::from(corner == up || corner == left || up == left),
      };
      let read = self.symbols.symbol(&mut self.cdfs.segment_id[context]);
      let last = self.frame.segments.last;
      block.segment = unfold(read, near, last + 1).min(last);
    }
    let cols = block.w4.min(stride - block.col);
    for line in self.blocks.segments[at..].chunks_mut(stride).take(block.h4) {
      line[..cols].fill(block.segment as u8);
    }
  }

  fn cdef_index(&mut self, block: &Block) {
    let (Some(count), false) = (self.frame.cdef_bits, block.skip) else {
      return;
    };
    let stride = self.frame.cols.div_ceil(16);
    let (row, col) = (block.row >> 4, block.col >> 4);
    if self.blocks.cdef[row * stride + col].is_some() {
      return;
    }
    let index = Some(self.symbols.bits(count) as u8);
    for row in row..row + block.h4.div_ceil(16) {
      for col in col..(col + block.w4.div_ceil(16)).min(stride) {
        if let Some(out) = self.blocks.cdef.get_mut(row * stride + col) {
          *out = index;
        }
      }
    }
  }

  fn deltas(&mut self, block: &Block) {
    let whole = if self.seq.large_superblocks {
      BLOCK_128X128
    } else {
      BLOCK_64X64
    };
    let read = std::mem::take(&mut self.read_deltas);
    if !read || block.size == whole && block.skip {
      return;
    }
    if let Some(step) = self.frame.delta_q {
      let delta = self.delta(None);
      if delta != 0 {
        self.index = (self.index + (delta << step)).clamp(1, 255);
      }
    }
    if let Some((step, several)) = self.frame.delta_lf {
      let count = if !several {
        1
      } else if self.seq.planes > 1 {
        4
      } else {
        2
      };
      for index in 0..count {
        let delta = self.delta(Some(if several { index + 1 } else { 0 }));
        self.delta_lf[index] = (self.delta_lf[index] + (delta << step)).clamp(-63, 63);
      }
    }
  }

  /// A change of the quantizer, or of the filter level that `deblock` names.
  fn delta(&mut self, deblock: Option<usize>) -> i32 {
    let cdf = match deblock {
      Some(index) => &mut self.cdfs.delta_lf[index],
      None => &mut self.cdfs.delta_q,
    };
    let mut value = self.symbols.symbol(cdf) as i32;
    if value == 3 {
      let width = self.symbols.bits(3) + 1;
      value = self.symbols.bits(width) as i32 + (1 << width) + 1;
    }
    if value != 0 && self.symbols.bit() {
      -value
    } else {
      value
    }
  }

  fn palettes(&mut self, block: &mut Block, above: Side, left: Side) {
    let context = usize::from(MI_WIDTH_LOG2[block.size] + MI_HEIGHT_LOG2[block.size]) - 2;
    if block.y_mode == 0 {
      let near = usize::from(above.palette[0] > 0) + usize::from(left.palette[0] > 0);
      if self.symbols.flag(&mut self.cdfs.palette_y[context][near]) {
        let count = self.symbols.symbol(&mut self.cdfs.palette_size[0][context]) + 2;
        self.palette_colors(block, 0, count, above, left);
      }
    }
    if block.chroma
      && block.uv_mode == 0
      && self
        .symbols
        .flag(&mut self.cdfs.palette_uv[usize::from(block.palette[0] > 0)])
    {
      let count = self.symbols.symbol(&mut self.cdfs.palette_size[1][context]) + 2;
      self.palette_colors(block, 1, count, above, left);
      self.palette_colors_v(count);
    }
  }

  fn palette_colors(
    &mut self,
    block: &mut Block,
    plane: usize,
    count: usize,
    above: Side,
    left: Side,
  ) {
    block.palette[plane] = count;
    let depth = self.seq.bit_depth;
    let mut cache = Vec::with_capacity(16);
    if block.row % 16 != 0 {
      cache.extend_from_slice(
        &self.above_colors[block.col][plane][..usize::from(above.palette[plane])],
      );
    }
    cache.extend_from_slice(
      &self.left_colors[block.row & 31][plane][..usize::from(left.palette[plane])],
    );
    cache.sort_unstable();
    cache.dedup();
    let colors = &mut self.colors[plane];
    let mut known = 0;
    for color in cache {
      if known == count {
        break;
      }
      if self.symbols.bit() {
        colors[known] = color;
        known += 1;
      }
    }
    if known < count {
      colors[known] = self.symbols.bits(depth) as u16;
      known += 1;
      let mut width = if known < count {
        depth - 3 + self.symbols.bits(2)
      } else {
        0
      };
      let least = u32::from(plane == 0);
      while known < count {
        let color =
          (u32::from(colors[known - 1]) + self.symbols.bits(width) + least).min((1 << depth) - 1);
        colors[known] = color as u16;
        let range = (1 << depth) - color - least;
        width = width.min(if range < 2 {
          0
        } else {
          (range - 1).ilog2() + 1
        });
        known += 1;
      }
    }
    colors[..count].sort_unstable();
  }

  fn palette_colors_v(&mut self, count: usize) {
    let depth = self.seq.bit_depth;
    let colors = &mut self.colors[2][..count];
    if self.symbols.bit() {
      let width = depth - 4 + self.symbols.bits(2);
      let all = 1 << depth;
      let mut value = self.symbols.bits(depth) as i32;
      colors[0] = value as u16;
      for color in &mut colors[1..] {
        let delta = self.symbols.bits(width) as i32;
        let delta = if delta != 0 && self.symbols.bit() {
          -delta
        } else {
          delta
        };
        value += delta;
        if value < 0 {
          value += all;
        }
        if value >= all {
          value -= all;
        }
        value = value.clamp(0, all - 1);
        *color = value as u16;
      }
    } else {
      for color in colors {
        *color = self.symbols.bits(depth) as u16;
      }
    }
  }

  fn palette_map(&mut self, block: &Block, plane: usize) {
    let count = block.palette[plane];
    let (sub_x, sub_y) = self.sub(plane);
    let (w, h) = ((block.w4 * 4) >> sub_x, (block.h4 * 4) >> sub_y);
    let known_w = w.min(((self.frame.cols - block.col) * 4) >> sub_x);
    let known_h = h.min(((self.frame.rows - block.row) * 4) >> sub_y);
    let grow = |size: usize| if size < 4 { 2 } else { 0 };
    let (w, known_w, h, known_h) = (
      w + grow(w),
      known_w + grow(w),
      h + grow(h),
      known_h + grow(h),
    );
    let cdfs = if plane == 0 {
      &mut self.cdfs.palette_color_y
    } else {
      &mut self.cdfs.palette_color_uv
    };
    let map = &mut self.color_map[plane];
    map[0] = self.symbols.below(count as u32) as u8;
    for diagonal in 1..known_h + known_w - 1 {
      for col in (diagonal.saturating_sub(known_h - 1)..=diagonal.min(known_w - 1)).rev() {
        let row = diagonal - col;
        let at = row * 64 + col;
        let mut scores = [0u8; 8];
        let mut order = [0, 1, 2, 3, 4, 5, 6, 7];
        if col > 0 {
          scores[usize::from(map[at - 1] & 7)] += 2;
        }
        if row > 0 && col > 0 {
          scores[usize::from(map[at - 65] & 7)] += 1;
        }
        if row > 0 {
          scores[usize::from(map[at - 64] & 7)] += 2;
        }
        for first in 0..3 {
          let mut best = first;
          for index in first + 1..count {
            if scores[index] > scores[best] {
              best = index;
            }
          }
          scores[first..=best].rotate_right(1);
          order[first..=best].rotate_right(1);
        }
        let hash = scores[0] + 2 * scores[1] + 2 * scores[2];
        let context = PALETTE_COLOR_CONTEXT[usize::from(hash)].max(0) as usize;
        map[at] = order[self.symbols.symbol_of(&mut cdfs[count - 2][context], count)];
      }
    }
    for line in map.chunks_mut(64).take(known_h) {
      let last = line[known_w - 1];
      line[known_w..w].fill(last);
    }
    for row in known_h..h {
      map.copy_within((known_h - 1) * 64..(known_h - 1) * 64 + w, row * 64);
    }
  }

  fn tx_size(&mut self, block: &mut Block) {
    if block.lossless {
      block.tx = TX_4X4;
      return;
    }
    block.tx = usize::from(MAX_TX_SIZE_RECT[block.size]);
    if block.size == 0 || !self.frame.select_tx || block.copy.is_some() && block.skip {
      return;
    }
    if block.copy.is_some() {
      let (w4, h4) = (
        1 << (TX_WIDTH_LOG2[block.tx] - 2),
        1 << (TX_HEIGHT_LOG2[block.tx] - 2),
      );
      for row in (0..block.h4).step_by(h4) {
        for col in (0..block.w4).step_by(w4) {
          self.split_tx(block, row, col, block.tx, 0);
        }
      }
      return;
    }
    let reach = |side: Side| {
      if side.is_copy {
        side.size_log2 + 2
      } else {
        side.tx_log2
      }
    };
    let above = block.up && reach(self.above[block.col]) >= TX_WIDTH_LOG2[block.tx];
    let left = block.left && reach(self.left[block.row & 31]) >= TX_HEIGHT_LOG2[block.tx];
    let context = usize::from(above) + usize::from(left);
    let depth = match MAX_TX_DEPTH[block.size] {
      0 | 1 => self.symbols.symbol(&mut self.cdfs.tx8[context]),
      most => self
        .symbols
        .symbol(&mut self.cdfs.tx[usize::from(most) - 2][context]),
    };
    for _ in 0..depth {
      block.tx = usize::from(SPLIT_TX_SIZE[block.tx]);
    }
  }

  /// Section 5.11.17: the transforms of a copied block form a tree, at `row` and `col` within the block.
  fn split_tx(&mut self, block: &Block, row: usize, col: usize, tx: usize, depth: usize) {
    if block.row + row >= self.frame.rows || block.col + col >= self.frame.cols {
      return;
    }
    let (w_log2, h_log2) = (TX_WIDTH_LOG2[tx], TX_HEIGHT_LOG2[tx]);
    let (w4, h4) = (1usize << (w_log2 - 2), 1usize << (h_log2 - 2));
    let (above_at, left_at) = (block.col + col, (block.row + row) & 31);
    if tx != TX_4X4 && depth < 2 {
      let above = (row > 0 || block.up) && self.above[above_at].tx_log2 < w_log2;
      let left = (col > 0 || block.left) && self.left[left_at].tx_log2 < h_log2;
      let largest = usize::from(
        MI_WIDTH_LOG2[block.size]
          .max(MI_HEIGHT_LOG2[block.size])
          .min(4),
      );
      let smaller = usize::from(usize::from(TX_SIZE_SQR_UP[tx]) != largest);
      let context = smaller * 3 + (4 - largest) * 6 + usize::from(above) + usize::from(left);
      if self.symbols.flag(&mut self.cdfs.tx_split[context]) {
        let part = usize::from(SPLIT_TX_SIZE[tx]);
        let (step_x, step_y) = (
          1 << (TX_WIDTH_LOG2[part] - 2),
          1 << (TX_HEIGHT_LOG2[part] - 2),
        );
        for down in (0..h4).step_by(step_y) {
          for right in (0..w4).step_by(step_x) {
            self.split_tx(block, row + down, col + right, part, depth + 1);
          }
        }
        return;
      }
    }
    for line in self.copy_tx[row * 32 + col..].chunks_mut(32).take(h4) {
      line[..w4].fill(tx as u8);
    }
    self.above[above_at..above_at + w4]
      .iter_mut()
      .for_each(|side| side.tx_log2 = w_log2);
    self.left[left_at..left_at + h4]
      .iter_mut()
      .for_each(|side| side.tx_log2 = h_log2);
  }

  /// Tells the blocks after this one, and the filters, what it is.
  fn leave(&mut self, block: &Block) {
    let (row, col) = (block.row & 31, block.col);
    let is_split = block.copy.is_some()
      && !block.skip
      && !block.lossless
      && self.frame.select_tx
      && block.size > 0;
    if block.copy.is_some() && !is_split {
      self.copy_tx.fill(block.tx as u8);
    }
    let leave = |sides: &mut [Side], size_log2: u8, tx_log2| {
      for side in sides {
        *side = Side {
          size_log2,
          tx_log2: match block.copy {
            Some(_) if block.skip => size_log2 + 2,
            Some(_) if is_split => side.tx_log2,
            _ => tx_log2,
          },
          is_copy: block.copy.is_some(),
          skip: block.skip,
          y_mode: block.y_mode,
          uv_mode: if block.chroma {
            block.uv_mode
          } else {
            side.uv_mode
          },
          palette: block.palette.map(|count| count as u8),
        };
      }
    };
    leave(
      &mut self.above[col..col + block.w4],
      MI_WIDTH_LOG2[block.size],
      TX_WIDTH_LOG2[block.tx],
    );
    leave(
      &mut self.left[row..row + block.h4],
      MI_HEIGHT_LOG2[block.size],
      TX_HEIGHT_LOG2[block.tx],
    );
    if self.frame.screen_content {
      let colors = [self.colors[0], self.colors[1]];
      self.above_colors[col..col + block.w4].fill(colors);
      self.left_colors[row..row + block.h4].fill(colors);
    }
    let cols = block.w4.min(self.frame.cols - col);
    if self.frame.intra_copy {
      let neighbour = Neighbour {
        is_written: true,
        w4: block.w4 as u8,
        h4: block.h4 as u8,
        vector: block.copy,
      };
      let at = block.row * self.frame.cols + col;
      for line in self.blocks.neighbours[at..]
        .chunks_mut(self.frame.cols)
        .take(block.h4)
      {
        line[..cols].fill(neighbour);
      }
    }
    if !self.blocks.levels.is_empty() {
      let levels = [0, 1, 2, 3].map(|index| {
        let change = match self.frame.delta_lf {
          Some((_, several)) => self.delta_lf[if several { index } else { 0 }],
          None => 0,
        };
        super::deblock::level(self.frame, index, block.segment, change)
      });
      let at = block.row * self.frame.cols + col;
      for line in self.blocks.levels[at..]
        .chunks_mut(self.frame.cols)
        .take(block.h4)
      {
        line[..cols].fill(levels);
      }
    }
    if !block.skip {
      let stride = self.frame.cols / 2;
      let at = (block.row / 2) * stride + col / 2;
      for line in self.blocks.coded[at..]
        .chunks_mut(stride)
        .take(block.h4.div_ceil(2))
      {
        line[..cols.div_ceil(2)].fill(true);
      }
    }
  }

  fn residual(&mut self, block: &mut Block) {
    let current = self.frame.delta_q.map(|_| self.index);
    let index = self.frame.index(block.segment, current);
    let depth = (self.seq.bit_depth as usize - 8) / 2;
    let quantizers = [0, 1, 2].map(|plane| {
      let [first, rest] =
        self.frame.index_delta[plane].map(|delta| (index + delta).clamp(0, 255) as usize);
      [
        u32::from(DC_QLOOKUP[depth][first]),
        u32::from(AC_QLOOKUP[depth][rest]),
      ]
    });
    let (wide, tall) = (block.w4 > 16, block.h4 > 16);
    let part = if wide || tall {
      BLOCK_64X64
    } else {
      block.size
    };
    for part_row in (0..block.h4).step_by(16) {
      for part_col in (0..block.w4).step_by(16) {
        for plane in 0..if block.chroma { 3 } else { 1 } {
          let (sub_x, sub_y) = self.sub(plane);
          if plane == 0 && block.copy.is_some() && !block.lossless {
            let (w4, h4) = (block.w4.min(16), block.h4.min(16));
            self.copied_transforms(block, (part_col, part_row), (w4, h4), quantizers[0]);
            continue;
          }
          let tx = if block.lossless {
            TX_4X4
          } else {
            plane_tx(block, plane, (sub_x, sub_y))
          };
          let size = usize::from(SUBSAMPLED_SIZE[part][sub_x][sub_y]);
          let (w4, h4) = (1 << MI_WIDTH_LOG2[size], 1 << MI_HEIGHT_LOG2[size]);
          let (step_x, step_y) = (1 << (TX_WIDTH_LOG2[tx] - 2), 1 << (TX_HEIGHT_LOG2[tx] - 2));
          for y in (0..h4).step_by(step_y) {
            for x in (0..w4).step_by(step_x) {
              let at = (x + (part_col >> sub_x), y + (part_row >> sub_y));
              self.transform_block(block, plane, tx, at, quantizers[plane]);
            }
          }
        }
      }
    }
  }

  /// Section 5.11.36, in units of four samples from the start of the block.
  fn copied_transforms(
    &mut self,
    block: &mut Block,
    (x, y): (usize, usize),
    (w4, h4): (usize, usize),
    quantizer: [u32; 2],
  ) {
    if block.col + x >= self.frame.cols || block.row + y >= self.frame.rows {
      return;
    }
    let tx = usize::from(self.copy_tx[y * 32 + x]);
    let (tx_w4, tx_h4) = (1 << (TX_WIDTH_LOG2[tx] - 2), 1 << (TX_HEIGHT_LOG2[tx] - 2));
    if w4 <= tx_w4 && h4 <= tx_h4 {
      let is_same =
        |&tx: &usize| 4 * w4 == 1 << TX_WIDTH_LOG2[tx] && 4 * h4 == 1 << TX_HEIGHT_LOG2[tx];
      let tx = (0..TX_WIDTH_LOG2.len()).find(is_same).unwrap_or(tx);
      return self.transform_block(block, 0, tx, (x, y), quantizer);
    }
    let (step_x, step_y) = (
      if w4 >= h4 { w4 / 2 } else { w4 },
      if h4 >= w4 { h4 / 2 } else { h4 },
    );
    for down in (0..h4).step_by(step_y) {
      for right in (0..w4).step_by(step_x) {
        self.copied_transforms(block, (x + right, y + down), (step_x, step_y), quantizer);
      }
    }
  }

  fn transform_block(
    &mut self,
    block: &mut Block,
    plane: usize,
    tx: usize,
    (x, y): (usize, usize),
    quantizer: [u32; 2],
  ) {
    let (sub_x, sub_y) = self.sub(plane);
    let (x4, y4) = ((block.col >> sub_x) + x, (block.row >> sub_y) + y);
    let limit = (self.frame.cols >> sub_x, self.frame.rows >> sub_y);
    if x4 >= limit.0 || y4 >= limit.1 {
      return;
    }
    let (w4, h4) = (1 << (TX_WIDTH_LOG2[tx] - 2), 1 << (TX_HEIGHT_LOG2[tx] - 2));
    let mask = if self.seq.large_superblocks { 31 } else { 15 };
    let (in_x, in_y) = (x4 & (mask >> sub_x), y4 & (mask >> sub_y));
    let max = (1 << self.seq.bit_depth) - 1;
    let palette = block.palette[plane.min(1)];
    if block.copy.is_some() {
      // The whole block was copied when its vector was read.
    } else if palette > 0 {
      let colors = &self.colors[plane];
      let map = &self.color_map[plane.min(1)];
      let target = &mut self.planes[plane];
      for row in 0..h4 * 4 {
        let out = &mut target.data[(y4 * 4 + row) * target.stride + x4 * 4..][..w4 * 4];
        for (out, &color) in out.iter_mut().zip(&map[(y * 4 + row) * 64 + x * 4..]) {
          *out = colors[usize::from(color & 7)];
        }
      }
    } else {
      let drawn = &self.drawn[plane];
      let chroma = usize::from(plane > 0);
      let mode = if plane == 0 {
        block.y_mode
      } else {
        block.uv_mode
      };
      let from_luma = plane > 0 && mode == CHROMA_FROM_LUMA;
      let (left, up) = if plane == 0 {
        (block.left, block.up)
      } else {
        (block.left_chroma, block.up_chroma)
      };
      let prediction = Prediction {
        x: x4 * 4,
        y: y4 * 4,
        width: w4 * 4,
        height: h4 * 4,
        have_left: left || x > 0,
        have_above: up || y > 0,
        have_above_right: drawn[in_y] >> (in_x + w4 + 1) & 1 == 1,
        have_below_left: drawn[in_y + h4 + 1] >> in_x & 1 == 1,
        limit: (limit.0 * 4, limit.1 * 4),
        mode: if from_luma { intra::DC } else { mode },
        turn: block.turn[chroma],
        filter: block.filter.filter(|_| plane == 0),
        edge_filter: self.seq.edge_filter,
        smooth_around: block.smooth_around[chroma],
      };
      prediction.draw(&mut self.planes[plane], max);
      if from_luma {
        let (luma, chroma) = self.planes.split_at_mut(1);
        intra::chroma_from_luma(
          &luma[0],
          &mut chroma[plane - 1],
          (x4 * 4, y4 * 4),
          (w4 * 4, h4 * 4),
          (sub_x, sub_y),
          block.luma_end,
          block.cfl[plane - 1],
          max,
        );
      }
    }
    if plane == 0 {
      block.luma_end = ((x4 + w4) * 4, (y4 + h4) * 4);
    }
    if !block.skip
      && let Some(kind) = self.coefficients(block, plane, tx, (x4, y4), quantizer)
    {
      let mut target = Target {
        plane: &mut self.planes[plane],
        x: x4 * 4,
        y: y4 * 4,
        bit_depth: self.seq.bit_depth,
      };
      target.add(&mut self.coefficients, tx, kind, block.lossless);
    }
    let bits = ((1u64 << w4) - 1) << (in_x + 1);
    for line in &mut self.drawn[plane][in_y + 1..][..h4] {
      *line |= bits;
    }
    let sizes = &mut self.blocks.tx[plane][y4 * limit.0 + x4..];
    for line in sizes.chunks_mut(limit.0).take(h4) {
      line[..w4.min(limit.0 - x4)].fill(tx as u8);
    }
  }

  /// Reads the coefficients of one transform and returns its type, or `None` when all are zero.
  #[inline(never)]
  fn coefficients(
    &mut self,
    block: &Block,
    plane: usize,
    tx: usize,
    (x4, y4): (usize, usize),
    quantizer: [u32; 2],
  ) -> Option<usize> {
    let (sub_x, sub_y) = self.sub(plane);
    // Where the luma block that this one covers keeps its type, for the chroma of a copied block.
    let kind_at = |x4: usize, y4: usize| {
      ((y4 << sub_y).saturating_sub(block.row) & 31) * 32
        + ((x4 << sub_x).saturating_sub(block.col) & 31)
    };
    let kind_at = kind_at(x4, y4);
    let (w_log2, h_log2) = (TX_WIDTH_LOG2[tx] as usize, TX_HEIGHT_LOG2[tx] as usize);
    let (w4, h4) = (1 << (w_log2 - 2), 1 << (h_log2 - 2));
    let (square, square_up) = (
      usize::from(TX_SIZE_SQR[tx]),
      usize::from(TX_SIZE_SQR_UP[tx]),
    );
    let size = (square + square_up + 1) >> 1;
    let chroma = usize::from(plane > 0);
    let y4 = y4 & (31 >> sub_y);
    let known_w = w4.min((self.frame.cols >> sub_x) - x4);
    let known_h = h4.min((self.frame.rows >> sub_y) - ((block.row >> sub_y) & !(31 >> sub_y)) - y4);
    let above = &self.above_coefs[plane][x4..x4 + known_w];
    let left = &self.left_coefs[plane][y4..y4 + known_h];

    let context = if plane == 0 {
      let most = |side: &[u8]| side.iter().map(|&value| value & 63).max().unwrap_or(0);
      let (top, left) = (most(above), most(left));
      if block.w4 == w4 && block.h4 == h4 {
        0
      } else {
        match (top.min(left), top.max(left)) {
          (_, 0) => 1,
          (0, most) => 2 + usize::from(most > 3),
          (_, ..=3) => 4,
          (..=3, _) => 5,
          _ => 6,
        }
      }
    } else {
      let any = |side: &[u8]| usize::from(side.iter().any(|&value| value != 0));
      let whole = usize::from(SUBSAMPLED_SIZE[block.size][sub_x][sub_y]);
      let larger =
        MI_WIDTH_LOG2[whole] + MI_HEIGHT_LOG2[whole] + 4 > TX_WIDTH_LOG2[tx] + TX_HEIGHT_LOG2[tx];
      7 + any(above) + any(left) + if larger { 3 } else { 0 }
    };
    let sign: i32 = above
      .iter()
      .chain(left)
      .map(|&value| [0, -1, 1, 0][usize::from(value >> 6)])
      .sum();
    let sign_context = if sign < 0 {
      1
    } else {
      usize::from(sign > 0) * 2
    };

    if self.symbols.flag(&mut self.coefs.skip[size][context]) {
      self.above_coefs[plane][x4..x4 + w4].fill(0);
      self.left_coefs[plane][y4..y4 + h4].fill(0);
      if plane == 0 && block.copy.is_some() {
        self.leave_kind(kind_at, (w4, h4), 0);
      }
      return None;
    }

    let kind = if block.copy.is_none() {
      self.transform_type(block, plane, square, square_up)
    } else if plane == 0 {
      let kind = self.copied_type(block, square, square_up);
      self.leave_kind(kind_at, (w4, h4), kind);
      kind
    } else {
      let kind = usize::from(self.copy_kind[kind_at]);
      let allowed = TX_TYPE_IN_SET_INTER[self.copied_set(square, square_up)][kind] == 1;
      if allowed && !block.lossless { kind } else { 0 }
    };
    let class = match kind {
      11 | 13 | 15 => 1,
      10 | 12 | 14 => 2,
      _ => 0,
    };
    let (w_log2, h_log2) = (w_log2.min(5), h_log2.min(5));
    let group = w_log2 + h_log2 - 4;
    let cdf = &mut self.coefs.eob[group][chroma][usize::from(class != 0)];
    let step = self.symbols.symbol_of(cdf, 5 + group) + 1;
    let mut count = if step < 2 {
      step
    } else {
      (1 << (step - 2)) + 1
    };
    if step > 2 {
      let width = step as u32 - 3;
      if self
        .symbols
        .flag(&mut self.coefs.eob_extra[size][chroma][width as usize])
      {
        count += 1 << width;
      }
      count += self.symbols.bits(width) as usize;
    }

    let scan = &self.blocks.derived.scan[usize::from(SCAN_AT[tx])..][..1 << (w_log2 + h_log2)];
    let read = Levels {
      symbols: &mut self.symbols,
      base: &mut self.coefs.base[size][chroma],
      base_eob: &mut self.coefs.base_eob[size][chroma],
      more: &mut self.coefs.br[size.min(3)][chroma],
      levels: &mut self.levels,
      offsets: &COEFF_BASE_CTX_OFFSET[tx],
      w_log2,
      h_log2,
    };
    let nonzero = match class {
      0 => read.read::<0>(scan, count, &mut self.found),
      1 => read.read::<1>(scan, count, &mut self.found),
      _ => read.read::<2>(scan, count, &mut self.found),
    };

    let matrix = &self.blocks.derived.matrices[plane];
    let is_weighted = !matrix.is_empty() && !block.lossless && kind < IDENTITY;
    let matrix = is_weighted.then(|| &matrix[usize::from(QM_OFFSET[tx])..]);
    let shift = match tx {
      3 | 9 | 10 | 17 | 18 => 1,
      4 | 11 | 12 => 2,
      _ => 0,
    };
    let top = (1i32 << (7 + self.seq.bit_depth)) - 1;
    let stride = (1 << w_log2) + 4;
    let (mut total, mut first_sign) = (0, 0);
    let (mut last_row, mut last_col) = (0, 0);
    for &position in self.found[..nonzero].iter().rev() {
      let position = usize::from(position);
      let (row, col) = (position >> w_log2, position & ((1 << w_log2) - 1));
      let negative = if position == 0 {
        let negative = self
          .symbols
          .flag(&mut self.coefs.dc_sign[chroma][sign_context]);
        first_sign = if negative { 1 << 6 } else { 2 << 6 };
        negative
      } else {
        self.symbols.bit()
      };
      let mut level = u32::from(self.levels[(row * stride + col) & 2047] & 63);
      if level == 15 {
        level = self.symbols.golomb().wrapping_add(14) & 0xfffff;
      }
      total = (total + level).min(63);
      let mut scale = quantizer[usize::from(position > 0)];
      if let Some(matrix) = matrix {
        scale = (scale * u32::from(matrix[position]) + 16) >> 5;
      }
      let value = ((level.wrapping_mul(scale) & 0xffffff) >> shift) as i32;
      self.coefficients.values[position & 1023] = if negative {
        -value.min(top + 1)
      } else {
        value.min(top)
      };
      last_row = last_row.max(row);
      last_col = last_col.max(col);
    }
    (self.coefficients.last_row, self.coefficients.last_col) = (last_row, last_col);
    self.levels[..(last_row + 1) * stride].fill(0);
    let left = total as u8 | first_sign;
    self.above_coefs[plane][x4..x4 + w4].fill(left);
    self.left_coefs[plane][y4..y4 + h4].fill(left);
    Some(kind)
  }

  fn leave_kind(&mut self, at: usize, (w4, h4): (usize, usize), kind: usize) {
    for line in self.copy_kind[at..].chunks_mut(32).take(h4) {
      line[..w4].fill(kind as u8);
    }
  }

  /// Which types the transform of a copied block may have.
  fn copied_set(&self, square: usize, square_up: usize) -> usize {
    match square_up {
      4 => 0,
      TX_32X32 => 3,
      _ if self.frame.reduced_tx => 3,
      _ if square == TX_16X16 => 2,
      _ => 1,
    }
  }

  fn copied_type(&mut self, block: &Block, square: usize, square_up: usize) -> usize {
    if block.lossless || self.frame.index(block.segment, None) == 0 {
      return 0;
    }
    usize::from(match self.copied_set(square, square_up) {
      0 => 0,
      1 => {
        TX_TYPE_INTER_INV_SET1[self
          .symbols
          .symbol(&mut self.cdfs.inter_tx_set1[square & 1])]
      }
      2 => TX_TYPE_INTER_INV_SET2[self.symbols.symbol(&mut self.cdfs.inter_tx_set2)],
      _ => {
        TX_TYPE_INTER_INV_SET3[self
          .symbols
          .symbol(&mut self.cdfs.inter_tx_set3[square & 3])]
      }
    })
  }

  /// Sections 5.11.40 and 5.11.47.
  fn transform_type(
    &mut self,
    block: &Block,
    plane: usize,
    square: usize,
    square_up: usize,
  ) -> usize {
    if block.lossless || square_up >= TX_32X32 {
      return 0;
    }
    let small_set = self.frame.reduced_tx || square == TX_16X16;
    if plane > 0 {
      let kind = usize::from(MODE_TO_TXFM[usize::from(block.uv_mode)]);
      let allowed = TX_TYPE_IN_SET_INTRA[if small_set { 2 } else { 1 }][kind] == 1;
      return if allowed { kind } else { 0 };
    }
    if self.frame.index(block.segment, None) == 0 {
      return 0;
    }
    let mode = match block.filter {
      Some(filter) => FILTER_INTRA_MODE_TO_INTRA_DIR[filter],
      None => block.y_mode,
    };
    usize::from(if small_set {
      TX_TYPE_INTRA_INV_SET2[self
        .symbols
        .symbol(&mut self.cdfs.tx_set2[square][usize::from(mode)])]
    } else {
      TX_TYPE_INTRA_INV_SET1[self
        .symbols
        .symbol(&mut self.cdfs.tx_set1[square][usize::from(mode)])]
    })
  }
}

struct Levels<'a, 'b> {
  symbols: &'a mut Symbols<'b>,
  base: &'a mut [[u16; 4]; 42],
  base_eob: &'a mut [[u16; 3]; 4],
  more: &'a mut [[u16; 4]; 21],
  levels: &'a mut [u8; 2048],
  offsets: &'a [[u8; 5]; 5],
  w_log2: usize,
  h_log2: usize,
}

impl Levels<'_, '_> {
  /// Reads from the last coefficient to the first, and lists where the ones are that are not zero.
  ///
  /// Each byte holds the level in its lower six bits and the level up to three in its upper two. A sum of
  /// neighbours then holds both sums that the contexts need.
  fn read<const CLASS: usize>(self, scan: &[u16], count: usize, found: &mut [u16; 1024]) -> usize {
    let (width, height) = (1 << self.w_log2, 1 << self.h_log2);
    let stride = width + 4;
    let mut nonzero = 0;
    for index in (0..count).rev() {
      let position = match CLASS {
        0 => usize::from(scan[index]),
        1 => (index & (height - 1)) << self.w_log2 | index >> self.h_log2,
        _ => index,
      };
      let (row, col) = (position >> self.w_log2, position & (width - 1));
      let at = row * stride + col;
      let near = |offset: usize| u32::from(self.levels[(at + offset) & 2047]);
      let mut sum = near(1) + near(stride);
      sum += match CLASS {
        0 => near(stride + 1),
        1 => near(2),
        _ => near(2 * stride),
      };
      let mut level = if index + 1 == count {
        let area = width * height;
        let context = if index == 0 {
          0
        } else {
          1 + usize::from(index > area / 8) + usize::from(index > area / 4)
        };
        self.symbols.symbol(&mut self.base_eob[context]) + 1
      } else {
        let all = sum
          + match CLASS {
            0 => near(2) + near(2 * stride),
            1 => near(3) + near(4),
            _ => near(3 * stride) + near(4 * stride),
          };
        let amount = ((all + 64) >> 7).min(4) as usize;
        let context = match CLASS {
          0 if position == 0 => 0,
          0 => amount + usize::from(self.offsets[row.min(4)][col.min(4)]),
          1 => amount + 26 + 5 * col.min(2),
          _ => amount + 26 + 5 * row.min(2),
        };
        self.symbols.symbol(&mut self.base[context.min(41)])
      };
      if level == 0 {
        continue;
      }
      if level > 2 {
        let amount = (((sum & 63) + 1) >> 1).min(6) as usize;
        let context = amount
          + match CLASS {
            _ if position == 0 => 0,
            0 if row < 2 && col < 2 => 7,
            1 if col == 0 => 7,
            2 if row == 0 => 7,
            _ => 14,
          };
        let cdf = &mut self.more[context];
        for _ in 0..4 {
          let more = self.symbols.symbol(cdf);
          level += more;
          if more < 3 {
            break;
          }
        }
      }
      self.levels[at & 2047] = level as u8 | (level.min(3) as u8) << 6;
      found[nonzero & 1023] = position as u16;
      nonzero += 1;
    }
    nonzero
  }
}

fn plane_tx(block: &Block, plane: usize, (sub_x, sub_y): (usize, usize)) -> usize {
  if plane == 0 {
    return block.tx;
  }
  match usize::from(MAX_TX_SIZE_RECT[usize::from(SUBSAMPLED_SIZE[block.size][sub_x][sub_y])]) {
    4 | 11 | 12 => TX_32X32,
    17 => 9,
    18 => 10,
    tx => tx,
  }
}

/// Section 5.11.9: a segment is stored as its distance from the one that was expected.
fn unfold(read: usize, near: usize, count: usize) -> usize {
  let alternate = |read: usize| {
    if read & 1 == 1 {
      near + read.div_ceil(2)
    } else {
      near - (read >> 1)
    }
  };
  if near == 0 {
    read
  } else if near >= count - 1 {
    count.saturating_sub(read + 1)
  } else if 2 * near < count {
    if read <= 2 * near {
      alternate(read)
    } else {
      read
    }
  } else if read <= 2 * (count - near - 1) {
    alternate(read)
  } else {
    count.saturating_sub(read + 1)
  }
}

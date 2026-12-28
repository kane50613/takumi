//! Writes lossless WebP files, whose
//! [data](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification)
//! uses predictors, color caches and backward references.

use std::{
  array,
  cmp::Ordering,
  collections::{BinaryHeap, HashMap},
};

use super::pixel_runs::equal;

type Pixel = [u8; 4];

/// The symbols of green are 256 levels, then 24 lengths of runs.
const LEVELS: usize = 256;
/// Limits cache trials to a byte of index per color.
const CACHE_BITS: u32 = u8::BITS;
const SYMBOLS: usize = CACHE_BASE + (1 << CACHE_BITS);
const CACHE_BASE: usize = LEVELS + 24;
const BLOCK: usize = 32;
const MAX_DISTANCE: usize = (1 << 20) - 120;

/// The longest run one length stands for.
const MAX_RUN: usize = 4096;

/// The longest code of a color, and of the length of one.
const MAX_CODE_LENGTH: usize = 15;
const MAX_LENGTH_CODE_LENGTH: usize = 7;

/// The most pixels a file has across or down.
pub const MAX_SIDE: u32 = 1 << 14;

/// The order a code's header lists code length code lengths in.
const LENGTH_ORDER: [u8; 19] = [
  17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

/// A WebP file of rows of RGBA, of which `has_alpha` says whether some pixels are not opaque. `None`
/// unless the rows have 1 to [`MAX_SIDE`] pixels across and down.
pub fn encode_webp_lossless(
  rgba: &[u8],
  (width, height): (u32, u32),
  has_alpha: bool,
) -> Option<Vec<u8>> {
  let sides = 1..=MAX_SIDE;

  if !sides.contains(&width)
    || !sides.contains(&height)
    || rgba.len() != width as usize * height as usize * 4
  {
    return None;
  }

  // A one-symbol prefix code consumes no bits, so the same literal fills the entire canvas.
  let solid = rgba[4..] == rgba[..rgba.len() - 4];
  let source = if solid { &rgba[..4] } else { rgba };
  let mut pixels = source.as_chunks::<4>().0.to_vec();

  for [red, green, blue, _] in &mut pixels {
    *red = red.wrapping_sub(*green);
    *blue = blue.wrapping_sub(*green);
  }

  let width = width as usize;
  let mut bits = Bits::new(b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0".to_vec());

  bits.write(0x2F, 8);
  bits.write(width as u32 - 1, 14);
  bits.write(height - 1, 14);
  bits.write(has_alpha as u32, 4);
  bits.write(0b101, 3);

  let (modes, stream) = if solid {
    (Vec::new(), Stream::Runs)
  } else {
    predictors(&pixels, width)
  };

  let indexed = (!solid && modes.is_empty())
    .then(|| palette(&pixels, width, &bits))
    .flatten();
  if !modes.is_empty() {
    bits.write(1 | ((BLOCK.ilog2() - 2) << 3), 6);
    bits.stream(
      &modes,
      width.div_ceil(BLOCK).min(modes.len()),
      Stream::Metadata,
    );
    subtract_predictions(&mut pixels, width, &modes);
  }

  bits.write(0, 1);
  bits.stream(&pixels, width, stream);

  let mut file = bits.finish();
  if let Some(indexed) = indexed {
    let candidate = indexed.finish();
    if candidate.len() < file.len() {
      file = candidate;
    }
  }
  let data = file.len() - 20;

  if data % 2 == 1 {
    file.push(0);
  }

  let size = file.len() - 8;

  file[4..8].copy_from_slice(&(size as u32).to_le_bytes());
  file[16..20].copy_from_slice(&(data as u32).to_le_bytes());
  Some(file)
}

/// A byte per palette index. Smaller palettes require packing several indices per pixel.
#[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
fn palette(pixels: &[Pixel], width: usize, header: &Bits) -> Option<Bits> {
  let mut indices = HashMap::new();
  let mut colors = Vec::new();
  let mut previous = None;
  for &pixel in pixels {
    if previous == Some(pixel) {
      continue;
    }
    previous = Some(pixel);
    if indices.insert(pixel, 0).is_none() {
      if colors.len() == LEVELS {
        return None;
      }
      colors.push(pixel);
    }
  }
  if colors.len() <= 16 {
    return None;
  }
  colors.sort_unstable_by_key(|&color| (color[1], color));
  for (index, &color) in colors.iter().enumerate() {
    indices.insert(color, index as u8);
  }
  let mut indexed = Vec::with_capacity(pixels.len());
  let mut last = pixels[0];
  let mut index = indices[&last];
  for &pixel in pixels {
    if pixel != last {
      last = pixel;
      index = indices[&pixel];
    }
    indexed.push([0, index, 0, 255]);
  }
  for i in (1..colors.len()).rev() {
    colors[i] = array::from_fn(|channel| colors[i][channel].wrapping_sub(colors[i - 1][channel]));
  }
  let mut bits = header.clone();
  bits.write(7, 3);
  bits.write(colors.len() as u32 - 1, 8);
  bits.stream(&colors, colors.len(), Stream::Metadata);
  bits.write(0, 1);
  bits.stream(&indexed, width, Stream::Image);
  Some(bits)
}

/// Subtracts each prediction before its neighbors are changed.
#[optimize(speed)]
fn subtract_predictions(pixels: &mut [Pixel], width: usize, modes: &[Pixel]) {
  let stride = width.div_ceil(BLOCK);

  let from_above = modes.len() == 1 && modes[0][1] == 2;

  let mut output = vec![[0; 4]; if from_above { 0 } else { width }];
  for row in (1..pixels.len() / width).rev() {
    let start = row * width;

    if from_above {
      let (before, current) = pixels.split_at_mut(start);
      let above = before[start - width..].as_flattened();

      for (value, &prediction) in current[..width].as_flattened_mut().iter_mut().zip(above) {
        *value = value.wrapping_sub(prediction);
      }

      continue;
    }

    let (before, current) = pixels.split_at_mut(start);
    let above = &before[start - width..];
    let source = &current[..width];
    let modes = &modes[row / BLOCK * stride..];

    output[0] = array::from_fn(|i| source[0][i].wrapping_sub(above[0][i]));

    for (block, mode) in modes[..stride].iter().enumerate() {
      let from = (block * BLOCK).max(1);
      let end = ((block + 1) * BLOCK).min(width);
      let here = &source[from..end];
      let left = &source[from - 1..end - 1];
      let up = &above[from..end];
      let residual = &mut output[from..end];

      match mode[1] {
        1 | 2 => {
          let prediction = if mode[1] == 1 { left } else { up };

          if here == prediction {
            residual.fill([0; 4]);
          } else {
            for ((output, &value), &estimate) in residual
              .as_flattened_mut()
              .iter_mut()
              .zip(here.as_flattened())
              .zip(prediction.as_flattened())
            {
              *output = value.wrapping_sub(estimate);
            }
          }
        }
        7 => {
          for (((output, &value), &horizontal), &vertical) in residual
            .as_flattened_mut()
            .iter_mut()
            .zip(here.as_flattened())
            .zip(left.as_flattened())
            .zip(up.as_flattened())
          {
            *output = value.wrapping_sub(average(horizontal, vertical));
          }
        }
        other => {
          for (column, output) in (from..end).zip(residual) {
            let left = source[column - 1];
            let corner = above[column - 1];
            let top = above[column];
            let prediction = match other {
              // VP8L wraps the upper right neighbor to the start of this row.
              3 => above.get(column + 1).copied().unwrap_or(source[0]),
              4 => corner,
              11 => select(left, top, corner),
              _ => array::from_fn(|i| gradient(left[i], top[i], corner[i])),
            };

            *output = array::from_fn(|i| source[column][i].wrapping_sub(prediction[i]));
          }
        }
      }
    }

    current[..width].copy_from_slice(&output);
  }

  for column in (1..width).rev() {
    pixels[column] =
      array::from_fn(|channel| pixels[column][channel].wrapping_sub(pixels[column - 1][channel]));
  }

  pixels[0][3] = pixels[0][3].wrapping_sub(255);
}

/// The mean rounded down, per the lossless format.
fn average(left: u8, above: u8) -> u8 {
  ((u16::from(left) + u16::from(above)) / 2) as u8
}

/// Extrapolates the change from the upper left to both neighbors.
fn gradient(left: u8, above: u8, corner: u8) -> u8 {
  (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8
}

/// How the image or its metadata can refer to earlier pixels.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
  Metadata,
  Image,
  Runs,
}

/// The copy estimate allows one bit for each channel of a literal.
const LITERAL_BITS: usize = size_of::<Pixel>();

/// Compares sampled residuals with the original colors, discounting repeated pixels.
#[optimize(speed)]
fn predictors(pixels: &[Pixel], width: usize) -> (Vec<Pixel>, Stream) {
  let height = pixels.len() / width;
  let mut modes = Vec::new();
  let mut direct = Histogram::new();
  let mut horizontal = Histogram::new();
  let mut vertical = Histogram::new();

  const MAX_TRIAL_ROWS_PER_BLOCK: usize = 4;
  const ROW_STEP: usize = BLOCK / MAX_TRIAL_ROWS_PER_BLOCK;
  const SAMPLE_STEP: usize = 2;
  const SAMPLE_MASK: u32 = u32::MAX / ((1 << SAMPLE_STEP) - 1);
  const MODES: [u8; 7] = [1, 2, 7, 11, 12, 3, 4];

  let sampled = (height - 1).div_ceil(ROW_STEP) * (width - 1);
  let mut matches = Matches::new(sampled);
  let mut prefixes = 0;
  let mut misses = 0;
  let mut vertical_runs = 0;

  for row in (1..height).step_by(ROW_STEP) {
    let mut previous = [0; 4];
    for column in 1..width {
      let index = row * width + column;
      let pixel = pixels[index];
      let left = pixels[index - 1];
      let above = pixels[index - width];

      if pixel != left {
        horizontal.add(Token::Literal(array::from_fn(|channel| {
          pixel[channel].wrapping_sub(left[channel])
        })));

        if pixel != above {
          direct.add(Token::Literal(pixel));

          if let Some(key) = matches.key(pixels, index) {
            prefixes += 1;
            misses += u32::from(!matches.repeated(pixels, index, key));
            matches.insert(key, index);
          }
        }
      }

      let residual = array::from_fn(|channel| pixel[channel].wrapping_sub(above[channel]));
      vertical_runs += usize::from(residual == previous && pixel != above);
      previous = residual;
      if pixel != above {
        vertical.add(Token::Literal(residual));
      }
    }
  }

  // A single predictor keeps repeated differences in one run across block boundaries.
  if vertical_runs > sampled - vertical_runs {
    return (vec![[0, 2, 0, 255]], Stream::Image);
  }

  let cost = horizontal.bits().min(vertical.bits());

  if cost + 6.0 >= direct.bits() {
    return (modes, Stream::Image);
  }

  // Discount repeated strings before comparing with the literal estimate.
  // A tiled texture can have large residuals and still be cheap to copy.
  if cost * f64::from(misses) > (sampled * LITERAL_BITS) as f64 * f64::from(prefixes) {
    // A single-symbol code repeats the same predictor over the entire map.
    modes.push([0, 2, 0, 255]);
    return (modes, Stream::Runs);
  }

  for top in (0..height).step_by(BLOCK) {
    for start in (0..width).step_by(BLOCK) {
      let mut scores = [0_u32; MODES.len()];

      for row in (top.max(1)..(top + BLOCK).min(height)).step_by(SAMPLE_STEP) {
        let first = start + (row / SAMPLE_STEP) % SAMPLE_STEP;

        let from = first.max(1);
        let end = (start + BLOCK).min(width);
        let index = row * width + from;
        let mut changed = if from < end {
          let (left, above) = equal(pixels, index, width);
          !(left & above) & (u32::MAX >> (BLOCK - (end - from))) & SAMPLE_MASK
        } else {
          0
        };

        while changed != 0 {
          let index = index + changed.trailing_zeros() as usize;
          changed &= changed - 1;

          let pixel = pixels[index];
          let left = pixels[index - 1];
          let above = pixels[index - width];
          let corner = pixels[index - width - 1];
          let upper_right = pixels[index - width + 1];
          let selected = select(left, above, corner);

          for channel in 0..4 {
            let horizontal = left[channel];
            let vertical = above[channel];
            let estimates = [
              horizontal,
              vertical,
              average(horizontal, vertical),
              selected[channel],
              gradient(horizontal, vertical, corner[channel]),
              upper_right[channel],
              corner[channel],
            ];

            for (mode, estimate) in estimates.into_iter().enumerate() {
              let error = pixel[channel].wrapping_sub(estimate);

              scores[mode] += (u32::from((error as i8).unsigned_abs()) * 2 + 1).ilog2();
            }
          }
        }
      }

      if scores == [0; MODES.len()] {
        let previous = if start == 0 { width.div_ceil(BLOCK) } else { 1 };
        modes.push(if modes.is_empty() {
          [0, 1, 0, 255]
        } else {
          modes[modes.len() - previous]
        });
        continue;
      }

      let best = (0..scores.len())
        .min_by_key(|&mode| scores[mode])
        .unwrap_or_default();

      modes.push([0, MODES[best], 0, 255]);
    }
  }

  (modes, Stream::Image)
}

/// The symbol of a run's length, with the number of extra bits and their value.
#[inline]
fn run_symbol(length: usize) -> (usize, u32, u32) {
  let length = length as u32 - 1;

  if length < 4 {
    return (length as usize, 0, 0);
  }

  let extra = length.ilog2() - 1;

  (
    (2 * extra + (length >> extra)) as usize,
    extra,
    length & ((1 << extra) - 1),
  )
}

/// A Huffman code, all of whose bits are in the order they are written.
struct Code {
  lengths: [u8; SYMBOLS],
  codes: [u16; SYMBOLS],
}

/// A tree of symbols by how often they come, the rarest first in a heap.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Node {
  count: u32,
  index: usize,
}

impl Ord for Node {
  fn cmp(&self, other: &Self) -> Ordering {
    other.count.cmp(&self.count)
  }
}

impl PartialOrd for Node {
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl Code {
  /// A code for symbols that come as often as `counts` says, none longer than `limit`. A symbol
  /// alone takes no bits.
  fn new(counts: &[u32], limit: usize) -> Self {
    let mut code = Self {
      lengths: [0; SYMBOLS],
      codes: [0; SYMBOLS],
    };
    let mut nodes: BinaryHeap<Node> = counts
      .iter()
      .enumerate()
      .filter(|&(_, &count)| count > 0)
      .map(|(index, &count)| Node { count, index })
      .collect();
    let mut branches = Vec::new();

    while nodes.len() > 1 {
      if let (Some(first), Some(mut second)) = (nodes.pop(), nodes.peek_mut()) {
        branches.push([first.index, second.index]);
        *second = Node {
          count: first.count + second.count,
          index: counts.len() + branches.len() - 1,
        };
      }
    }

    // A branch comes after those it holds, so its depth is known before theirs.
    let mut depths = vec![0_u8; branches.len()];

    for (index, branch) in branches.iter().enumerate().rev() {
      let depth = depths[index] + 1;

      for &node in branch {
        match node.checked_sub(counts.len()) {
          Some(branch) => depths[branch] = depth,
          None => code.lengths[node] = depth,
        }
      }
    }

    if code
      .lengths
      .iter()
      .any(|&length| usize::from(length) > limit)
    {
      code.shorten(&branches, counts.len(), limit);
    }

    let mut next = 0_u16;

    for length in 1..=limit as u8 {
      for (symbol, _) in code
        .lengths
        .iter()
        .enumerate()
        .filter(|&(_, &symbol_length)| symbol_length == length)
      {
        code.codes[symbol] = next.reverse_bits() >> (16 - length);
        next = next.wrapping_add(1);
      }
      next = next.wrapping_shl(1);
    }

    code
  }

  /// Limits the lengths, longest for the rarest symbols.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn shorten(&mut self, branches: &[[usize; 2]], symbols: usize, limit: usize) {
    let mut with_length = [0_u32; MAX_CODE_LENGTH + 1];

    for &length in &self.lengths[..symbols] {
      with_length[usize::from(length).min(limit)] += 1;
    }

    let mut used: u32 = (1..=limit)
      .map(|length| with_length[length] << (limit - length))
      .sum();

    while used > 1 << limit {
      let mut length = limit - 1;

      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      with_length[limit] -= 1;
      with_length[length + 1] += 2;
      used -= 1;
    }

    let mut length = limit;

    // Each pair records the two least frequent nodes removed from the heap.
    for &symbol in branches.as_flattened() {
      if symbol >= symbols {
        continue;
      }

      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      self.lengths[symbol] = length as u8;
    }
  }
}

/// Chooses the closer neighbor in the format’s Manhattan distance.
fn select(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
  let delta = (0..4)
    .map(|channel| {
      i32::from(above[channel].abs_diff(corner[channel]))
        - i32::from(left[channel].abs_diff(corner[channel]))
    })
    .sum::<i32>();

  if delta < 0 { left } else { above }
}

/// The earlier strings starting with the same pixels, newest first.
struct Matches {
  table: Vec<[u32; 2]>,
  lookahead: Option<(usize, usize, usize)>,
}

impl Matches {
  /// Bounds the work spent indexing the interior of one copy.
  const MAX_INSERTIONS: usize = 512;
  const MAX_BUCKETS: usize = 1 << 16;
  const PREFIX: usize = 3;

  fn new(length: usize) -> Self {
    let capacity = length.next_power_of_two();

    Self {
      lookahead: None,
      table: vec![[0; 2]; capacity.min(Self::MAX_BUCKETS)],
    }
  }

  /// Only positions with a complete prefix participate in either lookup or insertion.
  fn key(&self, pixels: &[Pixel], at: usize) -> Option<usize> {
    let [first, second, third] = pixels[at..].first_chunk::<{ Self::PREFIX }>()?;
    let hash = u32::from_le_bytes(*first)
      .wrapping_mul(0x1E35_A7BD)
      .wrapping_add(u32::from_le_bytes(*second).wrapping_mul(0x9E37_79B9))
      .wrapping_add(u32::from_le_bytes(*third).rotate_left(13));

    Some((hash ^ (hash >> 16)) as usize & (self.table.len() - 1))
  }

  fn repeated(&self, pixels: &[Pixel], at: usize, key: usize) -> bool {
    let previous = self.table[key][0] as usize;

    previous != 0
      && pixels[at..at + Self::PREFIX] == pixels[previous - 1..previous - 1 + Self::PREFIX]
  }

  fn insert(&mut self, key: usize, at: usize) {
    self.table[key] = [at as u32 + 1, self.table[key][0]];
  }

  /// Finds the longest copy, preferring a neighbor on ties.
  #[optimize(speed)]
  fn longest(
    &self,
    pixels: &[Pixel],
    at: usize,
    width: usize,
    key: usize,
    mut best: usize,
  ) -> Option<(usize, usize)> {
    let [recent, earlier] = self.table[key];
    let mut distance = 0;
    let limit = (pixels.len() - at).min(MAX_RUN);

    for offset in [
      width,
      1,
      at + 1 - recent as usize,
      at + 1 - earlier as usize,
    ] {
      if best >= limit {
        break;
      }

      if offset > at || offset > MAX_DISTANCE || pixels[at + best] != pixels[at + best - offset] {
        continue;
      }

      let mut length = 0;

      let (a, b) = (
        &pixels[at..at + limit],
        &pixels[at - offset..at - offset + limit],
      );
      while length + 4 <= limit && a[length..length + 4] == b[length..length + 4] {
        length += 4;
      }
      while length < limit && a[length] == b[length] {
        length += 1;
      }

      if length > best {
        best = length;
        distance = offset;
      }
    }

    (distance != 0).then_some((best, distance))
  }

  /// Compares a copy with a literal and the next copy, allowing a bit per channel.
  #[optimize(speed)]
  fn find(&mut self, pixels: &[Pixel], at: usize, width: usize) -> Option<(usize, usize)> {
    let lookahead = self.lookahead.take();

    let (key, found) = if let Some((key, length, distance)) = lookahead {
      (key, Some((length, distance)))
    } else {
      let key = self.key(pixels, at)?;

      (key, self.longest(pixels, at, width, key, Self::PREFIX - 1))
    };

    self.insert(key, at);

    let (length, distance) = found?;

    if length < MAX_RUN
      && let Some(next) = self.key(pixels, at + 1)
      && let Some((longer, offset)) = self.longest(pixels, at + 1, width, next, length)
      && copy_cost(longer, offset, width)
        < copy_cost(length, distance, width) + (longer - length) * LITERAL_BITS
    {
      self.lookahead = Some((next, longer, offset));
      return None;
    }

    if distance != 1
      && distance != width
      && copy_cost(length, distance, width) >= length * LITERAL_BITS
    {
      return None;
    }

    if length < Self::MAX_INSERTIONS {
      for index in at + 1..at + length {
        if let Some(key) = self.key(pixels, index) {
          self.insert(key, index);
        }
      }
    }

    Some((length, distance))
  }
}

/// A literal, a reference to a recent color or a copy of earlier pixels.
#[derive(Clone, Copy)]
enum Token {
  Literal(Pixel),
  Cached(u16),
  Copy { length: u16, distance: u32 },
}

/// Extra bits plus the bits for a length and a distance from their alphabets.
fn copy_cost(length: usize, distance: usize, width: usize) -> usize {
  let (length_symbol, length_bits, _) = run_symbol(length);
  let (distance_symbol, distance_bits, _) = run_symbol(distance_code(distance, width));

  (length_bits + distance_bits + (length_symbol + 1).ilog2() + (distance_symbol + 1).ilog2())
    as usize
}

/// Gives adjacent pixels the short distances reserved for them.
fn distance_code(distance: usize, width: usize) -> usize {
  if distance == width {
    1
  } else if distance == 1 {
    2
  } else if distance == width + 1 {
    3
  } else if distance + 1 == width {
    4
  } else if distance == 2 * width {
    5
  } else if distance == 2 {
    6
  } else {
    distance + 120
  }
}

/// Frequencies of green, red, blue, alpha and distance symbols.
#[derive(Clone)]
struct Histogram {
  counts: [u32; SYMBOLS + 3 * LEVELS + 40],
}

impl Histogram {
  fn new() -> Self {
    Self {
      counts: [0; SYMBOLS + 3 * LEVELS + 40],
    }
  }

  fn add(&mut self, token: Token) {
    match token {
      Token::Literal([red, green, blue, alpha]) => {
        self.counts[usize::from(green)] += 1;
        self.counts[SYMBOLS + usize::from(red)] += 1;
        self.counts[SYMBOLS + LEVELS + usize::from(blue)] += 1;
        self.counts[SYMBOLS + 2 * LEVELS + usize::from(alpha)] += 1;
      }
      Token::Cached(index) => self.counts[CACHE_BASE + usize::from(index)] += 1,
      Token::Copy { length, distance } => {
        self.counts[LEVELS + run_symbol(usize::from(length)).0] += 1;
        self.counts[SYMBOLS + 3 * LEVELS + run_symbol(distance as usize).0] += 1;
      }
    }
  }

  fn channels(&self) -> [&[u32]; 5] {
    let (green, rest) = self.counts.split_at(SYMBOLS);
    let (red, rest) = rest.split_at(LEVELS);
    let (blue, rest) = rest.split_at(LEVELS);
    let (alpha, distance) = rest.split_at(LEVELS);

    [green, red, blue, alpha, distance]
  }

  /// Entropy of the symbols plus an allowance for the lengths in the code header.
  fn bits(&self) -> f64 {
    let mut bits = 0.0;

    for channel in self.channels() {
      let mut total = 0.0;
      let mut used = 0;

      for &count in channel {
        if count != 0 {
          let frequency = f64::from(count);

          used += 1;
          total += frequency;
          bits += 3.0 - frequency * frequency.log2();
        }
      }

      bits += if used > 2 {
        (4 + 3 * LENGTH_ORDER.len()) as f64
      } else {
        4.0
      };

      if total > 0.0 {
        bits += total * total.log2();
      }
    }

    bits
  }
}

/// Estimates cache savings on literals without expanding copies for each trial.
#[optimize(speed)]
fn cache_size(tokens: &[Token]) -> u32 {
  const MAX_TRIAL_TOKENS: usize = 1 << 12;

  let mut best = 0;
  let mut cost = f64::INFINITY;

  for bits in 0..=CACHE_BITS {
    let mut colors = [[0; 4]; 1 << CACHE_BITS];
    let mut frequencies = Histogram::new();

    for &token in tokens.iter().take(MAX_TRIAL_TOKENS) {
      frequencies.add(token.cached(&mut colors, bits));
    }

    let estimate = frequencies.bits() + if bits == 0 { 0.0 } else { 4.0 };

    if estimate < cost {
      best = bits;
      cost = estimate;
    }
  }

  best
}

impl Token {
  fn length(self) -> usize {
    match self {
      Self::Copy { length, .. } => usize::from(length),
      _ => 1,
    }
  }

  /// Replaces a literal with its cache index on a hit.
  fn cached(self, colors: &mut [Pixel], bits: u32) -> Self {
    if bits != 0
      && let Self::Literal(pixel) = self
    {
      let index = color_hash(pixel, bits);

      if colors[index] == pixel {
        return Self::Cached(index as u16);
      }

      colors[index] = pixel;
    }

    self
  }
}

/// The lossless format takes the upper bits of the product in ARGB order.
fn color_hash([red, green, blue, alpha]: Pixel, bits: u32) -> usize {
  (u32::from_be_bytes([alpha, red, green, blue]).wrapping_mul(0x1E35_A7BD) >> (32 - bits)) as usize
}

/// Splits blocks by their estimated bits per pixel while the saved bits pay for the map.
#[optimize(speed)]
fn groups(
  tokens: &[Token],
  width: usize,
  height: usize,
  main: bool,
) -> (Vec<Pixel>, Vec<Histogram>) {
  const MAX_GROUPS: usize = 4;
  let stride = width.div_ceil(BLOCK);
  let mut map = vec![[0, 0, 0, 255]; stride * height.div_ceil(BLOCK)];
  let mut whole = Histogram::new();

  for &token in tokens {
    whole.add(token);
  }

  if !main || map.len() == 1 {
    return (map, vec![whole]);
  }

  let mut prices = [0_u8; SYMBOLS + 3 * LEVELS + 40];
  let mut offset = 0;

  for channel in whole.channels() {
    let total = channel.iter().sum::<u32>();

    for &count in channel {
      if count > 0 {
        prices[offset] = (total.div_ceil(count)).ilog2() as u8;
      }

      offset += 1;
    }
  }

  let mut costs = vec![0_u32; map.len()];
  let mut at = 0;

  for &token in tokens {
    let cost = match token {
      Token::Literal([red, green, blue, alpha]) => {
        prices[usize::from(green)]
          + prices[SYMBOLS + usize::from(red)]
          + prices[SYMBOLS + LEVELS + usize::from(blue)]
          + prices[SYMBOLS + 2 * LEVELS + usize::from(alpha)]
      }
      Token::Cached(index) => prices[CACHE_BASE + usize::from(index)],
      Token::Copy { length, distance } => {
        let (length, length_bits, _) = run_symbol(usize::from(length));
        let (distance, distance_bits, _) = run_symbol(distance as usize);
        prices[LEVELS + length]
          + prices[SYMBOLS + 3 * LEVELS + distance]
          + (length_bits + distance_bits) as u8
      }
    };

    costs[at / width / BLOCK * stride + at % width / BLOCK] += u32::from(cost);
    at += token.length();
  }

  let mut best = whole.bits();
  let mut histograms = vec![whole];

  while histograms.len() < MAX_GROUPS {
    let mut sums = [(0_u64, 0_u64); MAX_GROUPS];

    for (pixel, &cost) in map.iter().zip(&costs) {
      let (sum, count) = &mut sums[usize::from(pixel[1])];

      *sum += u64::from(cost);
      *count += 1;
    }

    let mut split = map.clone();

    for (pixel, &cost) in split.iter_mut().zip(&costs) {
      let (sum, count) = sums[usize::from(pixel[1])];
      pixel[1] = 2 * pixel[1] + u8::from(u64::from(cost) * count > sum);
    }

    let mut trial = vec![Histogram::new(); histograms.len() * 2];
    let mut at = 0;

    for &token in tokens {
      let block = at / width / BLOCK * stride + at % width / BLOCK;
      trial[usize::from(split[block][1])].add(token);
      at += token.length();
    }

    let estimate = trial.iter().map(Histogram::bits).sum::<f64>()
      + (split.len() * trial.len().ilog2() as usize) as f64;

    if estimate >= best {
      break;
    }

    best = estimate;
    histograms = trial;
    map = split;
  }

  // VP8L infers the number of tables from the largest index in the map.
  let last = map.iter().map(|pixel| pixel[1]).max().unwrap_or(0);

  histograms.truncate(usize::from(last) + 1);
  (map, histograms)
}

/// Bits written after the bytes of `output`, lowest first.
#[derive(Clone)]
struct Bits {
  output: Vec<u8>,
  pending: u64,
  /// How many bits are pending, less than 32 between writes.
  count: u32,
}

impl Bits {
  fn new(output: Vec<u8>) -> Self {
    Self {
      output,
      pending: 0,
      count: 0,
    }
  }

  /// Writes the low `count` bits of `bits`, whose others are 0, at most 32.
  #[inline]
  fn write(&mut self, bits: u32, count: u32) {
    self.pending |= u64::from(bits) << self.count;
    self.count += count;

    if self.count >= 32 {
      self
        .output
        .extend_from_slice(&(self.pending as u32).to_le_bytes());
      self.pending >>= 32;
      self.count -= 32;
    }
  }

  fn finish(mut self) -> Vec<u8> {
    let bytes = self.count.div_ceil(8) as usize;

    self
      .output
      .extend_from_slice(&self.pending.to_le_bytes()[..bytes]);
    self.output
  }

  /// Writes a code of one symbol below 256.
  fn write_lone_symbol(&mut self, symbol: usize) {
    self.write(1, 2);

    if symbol <= 1 {
      self.write((symbol as u32) << 1, 2);
    } else {
      self.write((symbol as u32) << 1 | 1, 9);
    }
  }

  /// Writes the tokens with the selected cache and one set of codes per group.
  #[optimize(speed)]
  fn stream(&mut self, pixels: &[Pixel], width: usize, stream: Stream) {
    let mut matches = (stream != Stream::Runs).then(|| Matches::new(pixels.len()));
    let mut tokens = Vec::with_capacity(if stream == Stream::Runs {
      pixels.len()
    } else {
      0
    });
    let mut at = 0;

    while at < pixels.len() {
      let found = if let Some(index) = &mut matches {
        index.find(pixels, at, width)
      } else if at > 0 && pixels[at] == pixels[at - 1] {
        let mut length = 1;

        while length < MAX_RUN && at + length < pixels.len() && pixels[at + length] == pixels[at] {
          length += 1;
        }

        Some((length, 1))
      } else {
        None
      };

      let token = if let Some((length, distance)) = found {
        Token::Copy {
          length: length as u16,
          distance: distance_code(distance, width) as u32,
        }
      } else {
        Token::Literal(pixels[at])
      };

      at += token.length();
      tokens.push(token);
    }

    let cache_bits = if stream == Stream::Image {
      cache_size(&tokens)
    } else {
      0
    };
    let mut symbols = CACHE_BASE;

    self.write(u32::from(cache_bits != 0), 1);

    if cache_bits != 0 {
      self.write(cache_bits, 4);
      symbols += 1 << cache_bits;

      let mut colors = [[0; 4]; 1 << CACHE_BITS];
      let mut start = 0;

      for token in &mut tokens {
        let end = start + token.length();

        if let Token::Copy { distance, .. } = *token {
          // Replaying the final period leaves exactly the same colors in the cache.
          let period = match distance {
            2 => 1,
            1 => width,
            _ => end - start,
          };
          let copied = &pixels[end.saturating_sub(period).max(start)..end];

          for &pixel in copied {
            colors[color_hash(pixel, cache_bits)] = pixel;
          }
        } else {
          *token = token.cached(&mut colors, cache_bits);
        }

        start = end;
      }
    }

    let (map, histograms) = groups(
      &tokens,
      width,
      pixels.len() / width,
      stream == Stream::Image,
    );
    let stride = width.div_ceil(BLOCK);

    if stream != Stream::Metadata {
      self.write(u32::from(histograms.len() > 1), 1);

      if histograms.len() > 1 {
        self.write(BLOCK.ilog2() - 2, 3);
        self.stream(&map, stride, Stream::Metadata);
      }
    }

    let mut codes = Vec::new();

    for histogram in histograms {
      let [green, red, blue, alpha, distances] = histogram.channels();

      codes.push([
        self.write_code(&green[..symbols]),
        self.write_code(red),
        self.write_code(blue),
        self.write_code(alpha),
        self.write_code(distances),
      ]);
    }

    let mut at = 0;

    for token in tokens {
      let group = if codes.len() == 1 {
        0
      } else {
        usize::from(map[at / width / BLOCK * stride + at % width / BLOCK][1])
      };
      let [green, red, blue, alpha, distances] = &codes[group];

      at += token.length();

      match token {
        Token::Cached(index) => self.symbol(green, CACHE_BASE + usize::from(index)),
        Token::Literal([r, g, b, a]) => {
          // Two codes of at most 15 bits fit in one write.
          for (first, second, low, high) in [(green, red, g, r), (blue, alpha, b, a)] {
            let low = usize::from(low);
            let high = usize::from(high);
            let shift = u32::from(first.lengths[low]);
            self.write(
              u32::from(first.codes[low]) | (u32::from(second.codes[high]) << shift),
              shift + u32::from(second.lengths[high]),
            );
          }
        }
        Token::Copy { length, distance } => {
          for (code, number, offset) in [
            (green, usize::from(length), LEVELS),
            (distances, distance as usize, 0),
          ] {
            let (symbol, bits, value) = run_symbol(number);

            self.symbol(code, symbol + offset);
            self.write(value, bits);
          }
        }
      }
    }
  }

  /// Writes one symbol of an already declared code.
  fn symbol(&mut self, code: &Code, symbol: usize) {
    self.write(
      u32::from(code.codes[symbol]),
      u32::from(code.lengths[symbol]),
    );
  }

  /// Writes a short code directly or run-length encodes the symbol lengths.
  #[cfg_attr(target_arch = "wasm32", optimize(size), inline(never))]
  fn write_code(&mut self, counts: &[u32]) -> Code {
    let code = Code::new(counts, MAX_CODE_LENGTH);
    let mut header_lengths = code.lengths;
    let mut symbols = counts
      .iter()
      .enumerate()
      .filter(|&(_, &length)| length > 0)
      .map(|(index, _)| index);
    let first = symbols.next().unwrap_or(0);
    let second = symbols.next();

    if first < 256 && second.is_none() {
      self.write_lone_symbol(first);
      return code;
    }

    if second.is_none() {
      header_lengths[first] = 1;
    }

    let lengths = &header_lengths[..counts.len()];

    if let Some(other) = second
      && other < 256
      && symbols.next().is_none()
    {
      self.write(3, 2);
      self.write((first > 1) as u32, 1);
      self.write(first as u32, if first > 1 { 8 } else { 1 });
      self.write(other as u32, 8);
      return code;
    }

    let mut frequencies = [0; 19];
    let mut sequence = Vec::new();
    let mut index = 0;

    while index < lengths.len() {
      let length = lengths[index] as usize;
      let run = lengths[index..]
        .iter()
        .take(if length == 0 { 138 } else { 7 })
        .take_while(|&&next| next as usize == length)
        .count();
      let (symbol, bits, value, consumed) = if length == 0 && run >= 11 {
        (18, 7, run - 11, run)
      } else if length == 0 && run >= 3 {
        (17, 3, run - 3, run)
      } else if length != 0 && run >= 4 {
        frequencies[length] += 1;
        sequence.push((length, 0, 0));
        (16, 2, run - 4, run)
      } else {
        (length, 0, 0, 1)
      };
      sequence.push((symbol, bits, value));
      frequencies[symbol] += 1;
      index += consumed;
    }

    let length_code = Code::new(&frequencies, MAX_LENGTH_CODE_LENGTH);
    let size = LENGTH_ORDER
      .iter()
      .rposition(|&length| frequencies[length as usize] > 0)
      .unwrap_or_default()
      .max(3)
      + 1;
    self.write(0, 1);
    self.write(size as u32 - 4, 4);

    for &symbol in &LENGTH_ORDER[..size] {
      let index = symbol as usize;
      self.write(
        length_code.lengths[index].max((frequencies[index] > 0) as u8) as u32,
        3,
      );
    }

    self.write(0, 1);

    for (symbol, bits, value) in sequence {
      self.symbol(&length_code, symbol);
      self.write(value as u32, bits);
    }

    code
  }
}

#[cfg(feature = "webp")]
pub use super::webp_reader::lossy::writer::encode_webp_lossy;

#[cfg(feature = "webp")]
pub(crate) fn alpha_stream(rgba: &[Pixel], width: usize) -> Vec<u8> {
  let pixels: Vec<_> = rgba.iter().map(|pixel| [0, pixel[3], 0, 255]).collect();
  let mut bits = Bits::new(vec![1]);
  bits.write(0, 1);
  bits.stream(&pixels, width, Stream::Image);
  bits.finish()
}

#[cfg(test)]
mod tests {
  use super::{MAX_RUN, MAX_SIDE, encode_webp_lossless};
  use image_webp::WebPDecoder;
  use std::io::Cursor;

  #[test]
  fn an_unused_last_group_does_not_shift_the_pixels() {
    let mut state = 1_u32;
    let rgba: Vec<u8> = (0..96 * 32)
      .flat_map(|index| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [red, green, blue, _] = state.to_be_bytes();

        match index % 96 / 32 {
          0 => [0, 0, 0, 255],
          1 => [red & 1, green & 1, blue & 1, 255],
          _ => [red, green, blue, 255],
        }
      })
      .collect();
    let encoded = encode_webp_lossless(&rgba, (96, 32), false).unwrap();
    let mut decoder = WebPDecoder::new(Cursor::new(&encoded)).unwrap();
    let mut rgb = vec![0; decoder.output_buffer_size().unwrap()];

    decoder.read_image(&mut rgb).unwrap();
    assert!(
      rgb
        .as_chunks::<3>()
        .0
        .iter()
        .zip(rgba.as_chunks::<4>().0)
        .all(|(pixel, source)| pixel == &source[..3])
    );
    assert_eq!(
      encoded,
      include_bytes!("../../tests/webp/three-groups.webp")
    );
  }

  #[test]
  fn a_single_literal_fills_the_canvas() {
    let pixel = [12, 128, 255, 37];
    let encoded = encode_webp_lossless(&pixel.repeat(257 * 33), (257, 33), true).unwrap();
    let mut reader = WebPDecoder::new(Cursor::new(&encoded)).unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.read_image(&mut pixels).unwrap();
    assert_eq!(pixels, pixel.repeat(257 * 33));
    assert_eq!(encoded, include_bytes!("../../tests/webp/solid.webp"));
  }

  #[test]
  fn repeated_tiles() {
    let rgba: Vec<u8> = (0..32 * 12)
      .flat_map(|index| {
        if (index % 32 / 4 + index / 128) % 2 == 0 {
          [12, 128, 255, 255]
        } else {
          [index as u8, 42, 255, 0]
        }
      })
      .collect();
    assert_eq!(
      encode_webp_lossless(&rgba, (32, 12), true).unwrap(),
      include_bytes!("../../tests/webp/tiles.webp")
    );
  }

  #[test]
  fn lossless_patterns_round_trip() {
    let noise = |index: usize| (index as u32).wrapping_mul(2_654_435_761) >> 11;
    // Numbers whose levels come ever half as often, which need the longest codes there are.
    let rare = |index: usize| (noise(index) | 1 << 24).trailing_zeros() * 9;
    let patterns: [&dyn Fn(usize) -> u32; 6] = [
      &|_| 0x4080_C0FF,
      &|index| (index as u32 / 9).wrapping_mul(0x0102_0304),
      &|index| if index % 5000 < 4600 { 7 } else { noise(index) },
      &noise,
      &|index| rare(index) | rare(index * 3) << 8 | rare(index * 7) << 16,
      &|index| [0x00FF_FFFF, 0x7F00_0000][index / 3 % 2],
    ];

    for (pattern, pixel) in patterns.iter().enumerate() {
      for size in [
        (1, 1),
        (7, 1),
        (1, 9),
        (61, 43),
        (MAX_RUN as u32 + 90, 3),
        (640, 400),
      ] {
        let count = size.0 as usize * size.1 as usize;

        for has_alpha in [true, false] {
          let rgba: Vec<u8> = (0..count)
            .flat_map(|index| {
              let [r, g, b, a] = pixel(index).to_le_bytes();

              [r, g, b, if has_alpha { a } else { 255 }]
            })
            .collect();

          let encoded = encode_webp_lossless(&rgba, size, has_alpha).unwrap();
          let mut reader = WebPDecoder::new(Cursor::new(encoded)).unwrap();
          assert_eq!(reader.dimensions(), size);
          let mut output = vec![0; reader.output_buffer_size().unwrap()];
          reader.read_image(&mut output).unwrap();
          let decoded = if reader.has_alpha() {
            output
          } else {
            output
              .as_chunks::<3>()
              .0
              .iter()
              .flat_map(|p| [p[0], p[1], p[2], 255])
              .collect()
          };
          assert!(
            decoded == rgba,
            "pattern {pattern}, {size:?}, alpha {has_alpha}"
          );
        }
      }
    }
  }

  #[test]
  fn rows_that_do_not_fill_an_image_give_no_file() {
    for (length, size) in [
      (0, (1, 1)),
      (0, (0, 0)),
      (4, (0, 1)),
      (7, (2, 1)),
      (12, (2, 1)),
      (4 * (MAX_SIDE as usize + 1), (MAX_SIDE + 1, 1)),
    ] {
      assert!(encode_webp_lossless(&vec![0; length], size, true).is_none());
    }
  }
}

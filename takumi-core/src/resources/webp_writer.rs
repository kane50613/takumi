//! Writes lossless WebP files, whose
//! [data](https://developers.google.com/speed/webp/docs/webp_lossless_bitstream_specification)
//! uses predictors, color caches and backward references.

use std::{array, cmp::Ordering, collections::BinaryHeap};

type Pixel = [u8; 4];

/// The symbols of green are 256 levels, then 24 lengths of runs.
const LEVELS: usize = 256;
const CACHE_BITS: u32 = 9;
const SYMBOLS: usize = CACHE_BASE + (1 << CACHE_BITS);
const CACHE_BASE: usize = LEVELS + 24;
const BLOCK: usize = 32;
const HISTORY: usize = 1 << 17;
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

  let pixels = rgba.as_chunks::<4>().0;
  let width = width as usize;
  let mut edges = 0_usize;
  let mut gray = 0_usize;
  let mut seen = [false; 2048];
  for pair in pixels.as_chunks::<16>().0 {
    let [red, green, blue, _] = pair[0];
    seen[color_hash(pair[0])] = true;
    gray += usize::from(red == green && green == blue);
    edges += usize::from(pair[0] != pair[1]);
  }
  let samples = pixels.len().div_ceil(16);
  let plans: &[Plan] = if edges * 8 < samples {
    if gray * 2 > samples {
      &[Plan::Gray]
    } else {
      &[Plan::Direct]
    }
  } else if edges * 2 > samples && seen.iter().filter(|&&used| used).count() > seen.len() / 2 {
    &[Plan::Adaptive]
  } else {
    &[Plan::Direct, Plan::Left, Plan::Above, Plan::Adaptive]
  };
  plans
    .iter()
    .map(|plan| plan.encode(pixels, width, has_alpha))
    .min_by_key(Vec::len)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Plan {
  Direct,
  Gray,
  Left,
  Above,
  Adaptive,
  Metadata,
}

impl Plan {
  fn encode(self, pixels: &[Pixel], width: usize, has_alpha: bool) -> Vec<u8> {
    let height = pixels.len() / width;
    let mut bits = Bits::new(b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0".to_vec());
    bits.write(0x2F, 8);
    bits.write(width as u32 - 1, 14);
    bits.write(height as u32 - 1, 14);
    bits.write(has_alpha as u32, 4);
    bits.write(0b101, 3);
    let mut residual = pixels.to_vec();
    for pixel in &mut residual {
      pixel[0] = pixel[0].wrapping_sub(pixel[1]);
      pixel[2] = pixel[2].wrapping_sub(pixel[1]);
    }
    if matches!(self, Self::Left | Self::Above | Self::Adaptive) {
      let modes = if self == Self::Adaptive {
        bits.write(1 | 3 << 3, 6);
        let modes = predictors(&residual, width);
        bits.stream(&modes, width.div_ceil(BLOCK), Self::Metadata);
        modes
      } else {
        bits.write(0b11_1001, 6);
        bits.write(0, 1);
        for symbol in [if self == Self::Left { 1 } else { 2 }, 0, 0, 0, 0] {
          bits.write_lone_symbol(symbol);
        }
        Vec::new()
      };
      for i in (0..residual.len()).rev() {
        let prediction = if i == 0 {
          [0, 0, 0, 255]
        } else if i < width {
          residual[i - 1]
        } else if i % width == 0 || self == Self::Above {
          residual[i - width]
        } else if self == Self::Left {
          residual[i - 1]
        } else {
          let mode = modes[i / width / BLOCK * width.div_ceil(BLOCK) + i % width / BLOCK][1];
          let left = residual[i - 1];
          let above = residual[i - width];
          let corner = residual[i - width - 1];
          match mode {
            1 => left,
            2 => above,
            7 => array::from_fn(|j| average(left[j], above[j])),
            11 => select(left, above, corner),
            _ => array::from_fn(|j| gradient(left[j], above[j], corner[j])),
          }
        };
        residual[i] = array::from_fn(|j| residual[i][j].wrapping_sub(prediction[j]));
      }
    }
    bits.write(0, 1);
    bits.stream(&residual, width, self);
    let mut file = bits.finish();
    let data = file.len() - 20;

    if data % 2 == 1 {
      file.push(0);
    }

    let size = file.len() - 8;

    file[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    file[16..20].copy_from_slice(&(data as u32).to_le_bytes());
    file
  }
}

fn average(left: u8, above: u8) -> u8 {
  ((u16::from(left) + u16::from(above)) / 2) as u8
}

fn gradient(left: u8, above: u8, corner: u8) -> u8 {
  (i16::from(left) + i16::from(above) - i16::from(corner)).clamp(0, 255) as u8
}

#[optimize(speed)]
fn predictors(pixels: &[Pixel], width: usize) -> Vec<Pixel> {
  let height = pixels.len() / width;
  let mut modes = Vec::new();
  for y in (0..height).step_by(BLOCK) {
    for x in (0..width).step_by(BLOCK) {
      let mut scores = [0u32; 5];
      for row in y.max(1)..(y + BLOCK).min(height) {
        for col in x.max(1)..(x + BLOCK).min(width) {
          let i = row * width + col;
          let left = pixels[i - 1];
          let above = pixels[i - width];
          let corner = pixels[i - width - 1];
          let selected = select(left, above, corner);
          for j in 0..3 {
            let l = left[j];
            let u = above[j];
            for (score, predicted) in
              scores
                .iter_mut()
                .zip([l, u, average(l, u), selected[j], gradient(l, u, corner[j])])
            {
              let error = pixels[i][j].wrapping_sub(predicted) as i8;
              *score += (u32::from(error.unsigned_abs()) * 2 + 1).ilog2();
            }
          }
        }
      }
      let best = (1..scores.len()).fold(0, |best, index| {
        if scores[index] < scores[best] {
          index
        } else {
          best
        }
      });
      let mode = [1, 2, 7, 11, 12][best];
      modes.push([0, mode, 0, 255]);
    }
  }
  modes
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
      code.shorten(counts, limit);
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
  fn shorten(&mut self, counts: &[u32], limit: usize) {
    let mut with_length = [0_u32; MAX_CODE_LENGTH + 1];

    for &length in &self.lengths[..counts.len()] {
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

    let mut symbols: Vec<usize> = (0..counts.len())
      .filter(|&symbol| counts[symbol] > 0)
      .collect();
    let mut length = limit;

    symbols.sort_by_key(|&symbol| counts[symbol]);
    for symbol in symbols {
      while with_length[length] == 0 {
        length -= 1;
      }
      with_length[length] -= 1;
      self.lengths[symbol] = length as u8;
    }
  }
}

/// Bits written after the bytes of `output`, lowest first.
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
}

fn select(left: Pixel, above: Pixel, corner: Pixel) -> Pixel {
  let delta = (0..4)
    .map(|i| i32::from(above[i].abs_diff(corner[i])) - i32::from(left[i].abs_diff(corner[i])))
    .sum::<i32>();
  if delta < 0 { left } else { above }
}

fn key(pixels: &[Pixel], i: usize) -> usize {
  let x = u32::from_le_bytes(pixels[i]);
  let y = u32::from_le_bytes(pixels[i + 1]);
  (x.wrapping_mul(0x1E35_A7BD)
    .wrapping_add(y.wrapping_mul(0x9E37_79B9))
    >> 16) as usize
}

struct Matches {
  table: Vec<u32>,
  chain: Vec<u32>,
}

impl Matches {
  fn new() -> Self {
    Self {
      table: vec![0; 1 << 16],
      chain: vec![0; HISTORY],
    }
  }

  fn insert(&mut self, pixels: &[Pixel], at: usize) {
    let hash = key(pixels, at);
    self.chain[at % HISTORY] = self.table[hash];
    self.table[hash] = at as u32;
  }

  fn find(
    &mut self,
    pixels: &[Pixel],
    at: usize,
    width: usize,
    plan: Plan,
  ) -> Option<(usize, usize)> {
    if at + 2 >= pixels.len() {
      return None;
    }
    let mut best = 2;
    let mut distance = 0;

    let k = key(pixels, at);
    let mut previous = self.table[k] as usize;
    let recent = at - previous;
    let max = (pixels.len() - at).min(MAX_RUN);
    let attempts = match plan {
      Plan::Gray => 32,
      Plan::Adaptive => 3,
      _ => 20,
    };
    for step in 0..attempts {
      let offset = match step {
        0 => 1,
        1 => width,
        2 => recent,
        _ => {
          if previous == 0 {
            break;
          }
          let next = self.chain[previous % HISTORY] as usize;
          if next >= previous {
            break;
          }
          previous = next;
          at - previous
        }
      };
      if best >= max {
        break;
      }
      if offset > at || offset > MAX_DISTANCE || pixels[at + best] != pixels[at + best - offset] {
        continue;
      }
      let mut n = 0;
      while n < max && pixels[at + n] == pixels[at + n - offset] {
        n += 1;
      }
      if n > best
        && (offset <= 1 || offset == width || n >= if plan == Plan::Adaptive { 6 } else { 3 })
      {
        best = n;
        distance = offset;
      }
    }
    self.insert(pixels, at);
    if plan == Plan::Gray && distance != 0 && best < 64 && at + best + 2 < pixels.len() {
      let next = at + 1;
      let mut candidate = self.table[key(pixels, next)] as usize;
      for _ in 0..16 {
        if next - candidate > MAX_DISTANCE {
          break;
        }
        if pixels[candidate + best] == pixels[next + best]
          && pixels[candidate..candidate + best + 1] == pixels[next..next + best + 1]
        {
          return None;
        }
        let v = self.chain[candidate % HISTORY] as usize;
        if v >= candidate {
          break;
        }
        candidate = v;
      }
    }

    if distance == 0 {
      return None;
    }
    if best < 512 {
      for j in at + 1..(at + best).min(pixels.len() - 1) {
        self.insert(pixels, j);
      }
    }
    Some((best, distance))
  }
}

#[derive(Clone, Copy)]
enum Token {
  Literal(Pixel),
  Cached(u16),
  Copy { length: u16, distance: u32 },
}

fn distance_code(dist: usize, w: usize) -> usize {
  if dist == w {
    1
  } else if dist == 1 {
    2
  } else if dist == w + 1 {
    3
  } else if dist + 1 == w {
    4
  } else if dist == 2 * w {
    5
  } else if dist == 2 {
    6
  } else {
    dist + 120
  }
}

impl Bits {
  fn stream(&mut self, pixels: &[Pixel], width: usize, plan: Plan) {
    let main = plan != Plan::Metadata;
    let cache_bits = match plan {
      Plan::Metadata => 0,
      Plan::Gray => 2,
      Plan::Adaptive => 6,
      _ => CACHE_BITS,
    };
    let cache = cache_bits > 0;
    let mut colors = [[0; 4]; 1 << CACHE_BITS];
    self.write(cache as u32, 1);
    if cache {
      self.write(cache_bits, 4);
    }
    let groups = main && pixels.len() > 4096 && matches!(plan, Plan::Gray | Plan::Adaptive);
    let stride = width.div_ceil(BLOCK);
    let mut map = vec![[0, 0, 0, 255]; stride * (pixels.len() / width).div_ceil(BLOCK)];
    if groups {
      for (idx, m) in map.iter_mut().enumerate() {
        let x = idx % stride * BLOCK;
        let y = idx / stride * BLOCK;
        let mut total = 0;
        let mut chroma = false;
        for yy in y..(y + BLOCK).min(pixels.len() / width) {
          for v in &pixels[yy * width + x..yy * width + (x + BLOCK).min(width)] {
            chroma |= v[0] != 0 || v[2] != 0;
            total += (v[1] as i8).unsigned_abs() as u32;
          }
        }
        m[1] = if plan != Plan::Adaptive {
          chroma as u8
        } else if total < 1024 {
          0
        } else if total < 4096 {
          1
        } else if total < 12288 {
          2
        } else {
          3
        };
      }
    }
    if main {
      self.write(groups as u32, 1);
      if groups {
        self.write(3, 3);
        self.stream(&map, stride, Plan::Metadata);
      }
    }
    let group_count = map
      .iter()
      .fold(1, |count, pixel| count.max(1 + usize::from(pixel[1])));
    let mut histograms = vec![[[0; SYMBOLS]; 5]; group_count];
    let mut matches = Matches::new();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < pixels.len() {
      let group = if groups {
        map[i / width / BLOCK * stride + i % width / BLOCK][1] as usize
      } else {
        0
      };
      let counts = &mut histograms[group];
      let start = i;
      let mut repeated = false;
      let token = if let Some((length, dist)) = matches.find(pixels, i, width, plan) {
        repeated = dist == 1;
        let distance = distance_code(dist, width);
        counts[1][LEVELS + run_symbol(length).0] += 1;
        counts[4][run_symbol(distance).0] += 1;
        i += length;
        Token::Copy {
          length: length as u16,
          distance: distance as u32,
        }
      } else {
        let pixel = pixels[i];
        i += 1;
        let idx = color_hash(pixel) >> (11 - cache_bits);
        if cache && colors[idx] == pixel {
          counts[1][CACHE_BASE + idx] += 1;
          Token::Cached(idx as u16)
        } else {
          for (channel, value) in counts.iter_mut().zip(pixel) {
            channel[value as usize] += 1;
          }
          Token::Literal(pixel)
        }
      };
      tokens.push((group as u8, token));
      if cache {
        for &v in &pixels[start..if repeated { start + 1 } else { i }] {
          colors[color_hash(v) >> (11 - cache_bits)] = v;
        }
      }
    }
    let codes: Vec<_> = histograms
      .iter()
      .map(|counts| {
        let g = self.write_code(
          &counts[1][..if cache {
            CACHE_BASE + (1 << cache_bits)
          } else {
            CACHE_BASE
          }],
        );
        let r = self.write_code(&counts[0][..LEVELS]);
        let b = self.write_code(&counts[2][..LEVELS]);
        let alpha = self.write_code(&counts[3][..LEVELS]);
        let d = self.write_code(&counts[4][..40]);
        [g, r, b, alpha, d]
      })
      .collect();
    for (group, token) in tokens {
      let [green, red, blue, alpha, distances] = &codes[usize::from(group)];
      match token {
        Token::Cached(index) => self.symbol(green, CACHE_BASE + usize::from(index)),
        Token::Literal([r, g, b, a]) => {
          for (code, value) in [(green, g), (red, r), (blue, b), (alpha, a)] {
            self.symbol(code, usize::from(value));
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

  fn symbol(&mut self, c: &Code, s: usize) {
    self.write(c.codes[s] as u32, c.lengths[s] as u32);
  }
}

fn color_hash([r, g, b, a]: Pixel) -> usize {
  (u32::from_be_bytes([a, r, g, b]).wrapping_mul(0x1E35_A7BD) >> 21) as usize
}

impl Bits {
  fn write_code(&mut self, counts: &[u32]) -> Code {
    let code = Code::new(counts, MAX_CODE_LENGTH);
    let mut header_lengths = code.lengths;
    let mut ids = counts
      .iter()
      .enumerate()
      .filter(|&(_, &v)| v > 0)
      .map(|(i, _)| i);
    let first = ids.next().unwrap_or(0);
    let second = ids.next();
    if first < 256 && second.is_none() {
      self.write_lone_symbol(first);
      return code;
    }
    if second.is_none() {
      header_lengths[first] = 1;
    }
    let lengths = &header_lengths[..counts.len()];
    if let Some(b) = second
      && b < 256
      && ids.next().is_none()
    {
      self.write(3, 2);
      self.write((first > 1) as u32, 1);
      self.write(first as u32, if first > 1 { 8 } else { 1 });
      self.write(b as u32, 8);
      return code;
    }
    let mut freq = [0; 19];
    let mut seq = Vec::new();
    let mut i = 0;
    while i < lengths.len() {
      let v = lengths[i] as usize;
      let n = lengths[i..]
        .iter()
        .take(if v == 0 { 138 } else { 7 })
        .take_while(|&&x| x as usize == v)
        .count();
      let (sym, bits, val, len) = if v == 0 && n >= 11 {
        (18, 7, n - 11, n)
      } else if v == 0 && n >= 3 {
        (17, 3, n - 3, n)
      } else if v != 0 && n >= 4 {
        freq[v] += 1;
        seq.push((v, 0, 0));
        (16, 2, n - 4, n)
      } else {
        (v, 0, 0, 1)
      };
      seq.push((sym, bits, val));
      freq[sym] += 1;
      i += len;
    }
    let lc = Code::new(&freq, MAX_LENGTH_CODE_LENGTH);
    let size = LENGTH_ORDER
      .iter()
      .rposition(|&v| freq[v as usize] > 0)
      .unwrap_or_default()
      .max(3)
      + 1;
    self.write(0, 1);
    self.write(size as u32 - 4, 4);
    for &s in &LENGTH_ORDER[..size] {
      let i = s as usize;
      self.write(lc.lengths[i].max((freq[i] > 0) as u8) as u32, 3);
    }
    self.write(0, 1);
    for (sym, bits, val) in seq {
      self.symbol(&lc, sym);
      self.write(val as u32, bits);
    }
    code
  }
}

#[cfg(test)]
mod tests {
  use super::{MAX_RUN, MAX_SIDE, encode_webp_lossless};
  use image_webp::WebPDecoder;
  use std::io::Cursor;

  #[test]
  fn repeated_tiles() {
    let rgba: Vec<u8> = (0..32 * 12)
      .flat_map(|index| {
        if (index % 32 / 4 + index / 128) % 2 == 0 {
          [12, 128, 255, 255]
        } else {
          [0; 4]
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

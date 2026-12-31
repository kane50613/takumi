//! Pictures as the symbols that a file holds, and what those cost.

use crate::parallel::join;

use super::{
  BLOCK, LEVELS, Pixel, THOROUGH,
  code::Bits,
  matches::{ABOVE_CODE, LEFT_CODE, Matches, common, distance_code},
};

/// Limits cache trials to a byte of index per color.
const CACHE_BITS: u32 = u8::BITS;
const CACHE_BASE: usize = LEVELS + 24;
pub(super) const SYMBOLS: usize = CACHE_BASE + (1 << CACHE_BITS);
/// Where the symbols of distances start among those of all codes.
const DISTANCES: usize = SYMBOLS + 3 * LEVELS;
/// The symbols of all five codes.
const HISTOGRAM: usize = DISTANCES + 40;

/// The longest run one length stands for.
pub(super) const MAX_RUN: usize = 4096;

/// The symbol of a run's length, with the number of extra bits and their value.
#[inline]
pub(super) fn run_symbol(length: usize) -> (usize, u32, u32) {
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

/// How many bits follow the symbol of a length or a distance.
pub(super) fn extra_bits(symbol: usize) -> u32 {
  (symbol as u32 / 2).saturating_sub(1)
}

/// A literal, a reference to a recent color or a copy of earlier pixels.
#[derive(Clone, Copy)]
pub(super) enum Token {
  Literal(Pixel),
  Cached(u16),
  Copy { length: u16, distance: u32 },
}

/// Frequencies of green, red, blue, alpha and distance symbols.
#[derive(Clone)]
pub(super) struct Histogram {
  pub(super) counts: [u32; HISTOGRAM],
}

impl Histogram {
  pub(super) fn new() -> Self {
    Self {
      counts: [0; HISTOGRAM],
    }
  }

  pub(super) fn add(&mut self, token: Token) {
    self.add_times(token, 1);
  }

  #[inline(always)]
  pub(super) fn add_times(&mut self, token: Token, times: u32) {
    match token {
      Token::Literal([red, green, blue, alpha]) => {
        self.counts[usize::from(green)] += times;
        self.counts[SYMBOLS + usize::from(red)] += times;
        self.counts[SYMBOLS + LEVELS + usize::from(blue)] += times;
        self.counts[SYMBOLS + 2 * LEVELS + usize::from(alpha)] += times;
      }
      Token::Cached(index) => self.counts[CACHE_BASE + usize::from(index)] += times,
      Token::Copy { length, distance } => {
        self.counts[LEVELS + run_symbol(usize::from(length)).0] += times;
        self.counts[SYMBOLS + 3 * LEVELS + run_symbol(distance as usize).0] += times;
      }
    }
  }

  fn add_counts(&mut self, counts: &[(u16, u32)]) {
    for &(symbol, count) in counts {
      self.counts[usize::from(symbol)] += count;
    }
  }

  pub(super) fn channels(&self) -> [&[u32]; 5] {
    let (green, rest) = self.counts.split_at(SYMBOLS);
    let (red, rest) = rest.split_at(LEVELS);
    let (blue, rest) = rest.split_at(LEVELS);
    let (alpha, distance) = rest.split_at(LEVELS);

    [green, red, blue, alpha, distance]
  }

  /// About the bits of the symbols, of those that follow lengths and distances, and of the codes'
  /// headers, where runs of unused symbols take little.
  pub(super) fn bits(&self) -> f64 {
    let [green, .., distance] = self.channels();
    let extra = [&green[LEVELS..CACHE_BASE], distance]
      .into_iter()
      .flat_map(|counts| counts.iter().enumerate())
      .map(|(symbol, &count)| f64::from(count) * f64::from(extra_bits(symbol)))
      .sum::<f64>();

    extra + self.channels().into_iter().map(channel_bits).sum::<f64>()
  }
}

#[inline(always)]
fn channel_bits(counts: &[u32]) -> f64 {
  let mut total = 0;
  let mut used = 0;
  let mut wide = false;
  let mut gap = 0;
  let mut peak = 0;
  let mut entropy = 0.0;
  let mut header = 45.0;

  for (symbol, &count) in counts.iter().enumerate() {
    if count == 0 {
      gap += 1;
      continue;
    }

    let frequency = f64::from(count);

    header += match gap {
      0 => 2.2,
      1..=2 => 2.2 + 2.0 * f64::from(gap),
      _ => 2.2 + 5.0,
    };
    gap = 0;
    wide |= symbol > 1;
    used += 1;
    total += count;
    peak = peak.max(count);
    entropy -= frequency * frequency.log2();
  }

  let total = f64::from(total);

  match (used, wide) {
    (0, _) | (1, false) => 4.0,
    (1, true) => 11.0,
    // No symbol takes less than a bit.
    (2, _) => 19.0 + total,
    _ => {
      let peak = f64::from(peak);
      let rest = total - peak;
      // A majority symbol takes one branch of the root. The others still need their own subtree.
      if peak > rest {
        header + total + entropy + peak * peak.log2() + rest * rest.log2()
      } else {
        header + entropy + total * total.log2()
      }
    }
  }
}

/// Estimates cache savings on literals without expanding copies for each trial.
#[optimize(speed)]
pub(super) fn cache_size(tokens: &[Token]) -> u32 {
  const MAX_TRIAL_TOKENS: usize = 1 << 12;

  let mut best = 0;
  let mut cost = f64::INFINITY;
  let mut copies = Histogram::new();
  let mut literals = Vec::new();

  for &token in tokens.iter().take(MAX_TRIAL_TOKENS) {
    match token {
      Token::Literal(pixel) => literals.push(pixel),
      other => copies.add(other),
    }
  }

  if literals.is_empty() {
    return 0;
  }

  let mut histograms: Vec<Histogram> = (0..=CACHE_BITS).map(|_| copies.clone()).collect();
  let mut caches: Vec<Vec<Pixel>> = (1..=CACHE_BITS).map(|b| vec![[0; 4]; 1 << b]).collect();

  for &pixel in &literals {
    let [red, green, blue, alpha] = pixel;
    let g = usize::from(green);
    let r = SYMBOLS + usize::from(red);
    let b = SYMBOLS + LEVELS + usize::from(blue);
    let a = SYMBOLS + 2 * LEVELS + usize::from(alpha);
    histograms[0].counts[g] += 1;
    histograms[0].counts[r] += 1;
    histograms[0].counts[b] += 1;
    histograms[0].counts[a] += 1;

    let mut key = color_hash(pixel, CACHE_BITS);
    for bits in (1..=CACHE_BITS as usize).rev() {
      let slot = &mut caches[bits - 1][key];
      if *slot == pixel {
        histograms[bits].counts[CACHE_BASE + key] += 1;
      } else {
        *slot = pixel;
        histograms[bits].counts[g] += 1;
        histograms[bits].counts[r] += 1;
        histograms[bits].counts[b] += 1;
        histograms[bits].counts[a] += 1;
      }
      key >>= 1;
    }
  }

  for (bits, frequencies) in histograms.iter().enumerate() {
    let estimate = frequencies.bits() + if bits == 0 { 0.0 } else { 4.0 };

    if estimate < cost {
      best = bits as u32;
      cost = estimate;
    }
  }

  best
}

impl Token {
  pub(super) fn length(self) -> usize {
    match self {
      Self::Copy { length, .. } => usize::from(length),
      _ => 1,
    }
  }

  pub(super) fn copy(length: usize, distance: usize) -> Self {
    Self::Copy {
      length: length as u16,
      distance: distance as u32,
    }
  }
}

/// The lossless format takes the upper bits of the product in ARGB order.
pub(super) fn color_hash([red, green, blue, alpha]: Pixel, bits: u32) -> usize {
  (u32::from_be_bytes([alpha, red, green, blue]).wrapping_mul(0x1E35_A7BD) >> (32 - bits)) as usize
}

/// The side of the squares when a finer map would cost more than it saves.
pub(super) const WIDE_BLOCK: usize = 256;

/// Where a token starts, without a division for each of them.
struct Place {
  width: usize,
  /// The logarithm of the side of a square.
  shift: u32,
  column: usize,
  row: usize,
}

impl Place {
  fn new(width: usize, block: usize) -> Self {
    Self {
      width,
      shift: block.ilog2(),
      column: 0,
      row: 0,
    }
  }

  /// The square of its row that this lies in.
  #[inline(always)]
  fn square(&self) -> usize {
    self.column >> self.shift
  }

  #[inline(always)]
  fn advance(&mut self, length: usize) {
    self.column += length;

    if self.column >= self.width {
      self.row += self.column / self.width;
      self.column %= self.width;
    }
  }
}

/// Squares of a picture that share codes.
pub(super) struct Groups {
  /// The group of each square, in green.
  pub(super) map: Vec<Pixel>,
  pub(super) histograms: Vec<Histogram>,
  /// The side of the squares.
  pub(super) block: usize,
  /// The bits of the map and of what the codes stand for, by estimate.
  pub(super) cost: f64,
}

/// The most groups a picture is split into.
const MAX_GROUPS: usize = 32;

/// How often each symbol comes in each square, which is all that grouping asks of the tokens.
pub(super) struct Squares {
  /// The symbols of a histogram that come at all, square by square.
  counts: Vec<(u16, u32)>,
  /// Where the symbols of each square end.
  ends: Vec<usize>,
  /// Squares in a row.
  stride: usize,
  /// The side of a square.
  block: usize,
}

impl Squares {
  #[optimize(speed)]
  pub(super) fn new(tokens: &[Token], width: usize, block: usize) -> Self {
    let mut squares = Self {
      counts: Vec::new(),
      ends: Vec::new(),
      stride: width.div_ceil(block),
      block,
    };
    let mut row = vec![Histogram::new(); squares.stride];
    let mut dirty = vec![0_u64; squares.stride];
    let mut place = Place::new(width, block);

    for &token in tokens {
      while place.row >= block {
        squares.finish_dirty(&mut row, &mut dirty);
        place.row -= block;
      }
      let sq = place.square();
      let hist = &mut row[sq];
      let mask = &mut dirty[sq];
      match token {
        Token::Literal([red, green, blue, alpha]) => {
          let g = usize::from(green);
          let r = SYMBOLS + usize::from(red);
          let b = SYMBOLS + LEVELS + usize::from(blue);
          let a = SYMBOLS + 2 * LEVELS + usize::from(alpha);
          hist.counts[g] += 1;
          hist.counts[r] += 1;
          hist.counts[b] += 1;
          hist.counts[a] += 1;
          *mask |=
            (1_u64 << (g >> 5)) | (1_u64 << (r >> 5)) | (1_u64 << (b >> 5)) | (1_u64 << (a >> 5));
        }
        Token::Cached(index) => {
          let s = CACHE_BASE + usize::from(index);
          hist.counts[s] += 1;
          *mask |= 1_u64 << (s >> 5);
        }
        Token::Copy { length, distance } => {
          let l = LEVELS + run_symbol(usize::from(length)).0;
          let d = SYMBOLS + 3 * LEVELS + run_symbol(distance as usize).0;
          hist.counts[l] += 1;
          hist.counts[d] += 1;
          *mask |= (1_u64 << (l >> 5)) | (1_u64 << (d >> 5));
        }
      }
      place.advance(token.length());
    }
    // One literal stands for a whole picture of one color, and ends within a row.
    let rows = place.row + usize::from(place.column > 0);

    for _ in 0..rows.div_ceil(block) {
      squares.finish_dirty(&mut row, &mut dirty);
    }
    squares
  }

  /// Ends a row of squares, scanning only the 32-symbol slabs touched by tokens.
  #[optimize(speed)]
  fn finish_dirty(&mut self, row: &mut [Histogram], dirty: &mut [u64]) {
    for (histogram, mask) in row.iter_mut().zip(dirty.iter_mut()) {
      let mut m = *mask;
      *mask = 0;
      while m != 0 {
        let slab = m.trailing_zeros() as usize;
        m &= m - 1;
        let base = slab * 32;
        let end = (base + 32).min(HISTOGRAM);
        for (offset, slot) in histogram.counts[base..end].iter_mut().enumerate() {
          let count = *slot;
          if count > 0 {
            self.counts.push(((base + offset) as u16, count));
            *slot = 0;
          }
        }
      }
      self.ends.push(self.counts.len());
    }
  }

  /// The same picture in squares `times` as wide and high.
  #[optimize(speed)]
  pub(super) fn joined(&self, times: usize) -> Self {
    let mut squares = Self {
      counts: Vec::new(),
      ends: Vec::new(),
      stride: self.stride.div_ceil(times),
      block: self.block * times,
    };
    let mut row = vec![Histogram::new(); squares.stride];
    let mut dirty = vec![0_u64; squares.stride];

    for (index, counts) in self.iter().enumerate() {
      if index > 0 && index % (self.stride * times) == 0 {
        squares.finish_dirty(&mut row, &mut dirty);
      }
      if counts.is_empty() {
        continue;
      }
      let sq = index % self.stride / times;
      let hist = &mut row[sq];
      let mask = &mut dirty[sq];
      for &(symbol, count) in counts {
        let s = usize::from(symbol);
        hist.counts[s] += count;
        *mask |= 1_u64 << (s >> 5);
      }
    }
    squares.finish_dirty(&mut row, &mut dirty);
    squares
  }

  fn iter(&self) -> impl Iterator<Item = &[(u16, u32)]> {
    let mut start = 0;

    self.ends.iter().map(move |&end| {
      let counts = &self.counts[start..end];

      start = end;
      counts
    })
  }

  /// The histogram of each group of `map`.
  fn tally(&self, map: &[Pixel], count: usize) -> Vec<Histogram> {
    let mut histograms = vec![Histogram::new(); count];

    for (counts, pixel) in self.iter().zip(map) {
      if !counts.is_empty() {
        histograms[usize::from(pixel[1])].add_counts(counts);
      }
    }
    histograms
  }

  /// Splits the squares by their estimated bits per token while the saved bits pay for the map.
  #[inline(never)]
  #[optimize(speed)]
  pub(super) fn groups(&self) -> Groups {
    const ROUNDS: usize = 3;
    const BIT: f32 = 16.0;

    let n_squares = self.ends.len();
    let mut map = vec![[0, 0, 0, 255]; n_squares];
    let total_hist = self.tally(&map, 1);
    let mut best = total_hist[0].bits();

    let mut used = Vec::new();
    let mut dense_of = [0_u16; HISTOGRAM];
    for symbol in 0..HISTOGRAM {
      if total_hist[0].counts[symbol] > 0 {
        dense_of[symbol] = used.len() as u16;
        used.push(symbol);
      }
    }
    let n_used = used.len();
    if n_squares <= 1 || n_used == 0 {
      return Groups {
        map,
        histograms: total_hist,
        block: self.block,
        cost: best,
      };
    }

    // Channel boundaries in `used` (which is strictly sorted).
    let chan_starts = [
      0,
      SYMBOLS,
      SYMBOLS + LEVELS,
      SYMBOLS + 2 * LEVELS,
      DISTANCES,
      HISTOGRAM,
    ];
    let ch_bounds: [usize; 6] =
      std::array::from_fn(|c| used.partition_point(|&sym| sym < chan_starts[c]));
    let used_local: Vec<usize> = used
      .iter()
      .enumerate()
      .map(|(di, &sym)| {
        let ch = if di < ch_bounds[1] {
          0
        } else if di < ch_bounds[2] {
          1
        } else if di < ch_bounds[3] {
          2
        } else if di < ch_bounds[4] {
          3
        } else {
          4
        };
        sym - chan_starts[ch]
      })
      .collect();
    let used_extra: Vec<u32> = used
      .iter()
      .map(|&sym| match sym {
        LEVELS..CACHE_BASE => extra_bits(sym - LEVELS),
        DISTANCES.. => extra_bits(sym - DISTANCES),
        _ => 0,
      })
      .collect();
    let used_chan: Vec<usize> = (0..n_used)
      .map(|di| {
        if di < ch_bounds[1] {
          0
        } else if di < ch_bounds[2] {
          1
        } else if di < ch_bounds[3] {
          2
        } else if di < ch_bounds[4] {
          3
        } else {
          4
        }
      })
      .collect();

    // Remap non-empty squares to dense symbol indices once.
    let mut dense_counts: Vec<(u16, u32)> = Vec::with_capacity(self.counts.len());
    let mut active_sq: Vec<usize> = Vec::with_capacity(n_squares);
    let mut active_ends: Vec<usize> = Vec::with_capacity(n_squares);
    for (sq_idx, counts) in self.iter().enumerate() {
      if counts.is_empty() {
        continue;
      }
      active_sq.push(sq_idx);
      for &(sym, cnt) in counts {
        dense_counts.push((dense_of[usize::from(sym)], cnt));
      }
      active_ends.push(dense_counts.len());
    }
    let n_active = active_sq.len();

    let dense_tally = |map: &[Pixel], count: usize| -> Vec<u32> {
      let mut h = vec![0_u32; count * n_used];
      let mut start = 0;
      for (&sq, &end) in active_sq.iter().zip(&active_ends) {
        let base = usize::from(map[sq][1]) * n_used;
        for &(dsym, cnt) in &dense_counts[start..end] {
          h[base + usize::from(dsym)] += cnt;
        }
        start = end;
      }
      h
    };

    let dense_costs = |h: &[u32], count: usize| -> Vec<[u32; MAX_GROUPS]> {
      let width = count.next_multiple_of(8);
      let mut prices = vec![0_u32; n_used * width];
      let price_fn = |total: f32, cnt: f32| ((total / cnt).log2() * BIT) as u32;

      for group in 0..count {
        let g = &h[group * n_used..(group + 1) * n_used];
        let mut ch_info = [(1.0_f32, 0_u32); 5];
        for ch in 0..5 {
          let total = g[ch_bounds[ch]..ch_bounds[ch + 1]]
            .iter()
            .sum::<u32>()
            .max(1) as f32;
          ch_info[ch] = (total, price_fn(total, 0.5));
        }
        for di in 0..n_used {
          let (total, unused) = ch_info[used_chan[di]];
          let p = match g[di] {
            0 => unused,
            cnt => price_fn(total, cnt as f32),
          };
          prices[di * width + group] = p + used_extra[di] * BIT as u32;
        }
      }

      #[optimize(speed)]
      fn square_costs(entries: &[(u16, u32)], prices: &[u32], width: usize) -> [u32; MAX_GROUPS] {
        let mut costs = [0_u32; MAX_GROUPS];
        for &(dsym, cnt) in entries {
          let p = &prices[usize::from(dsym) * width..][..width];
          for (cost, &pr) in costs[..width].iter_mut().zip(p) {
            *cost += pr * cnt;
          }
        }
        costs
      }

      if !super::is_parallel() || n_active < 64 || count < 2 {
        let mut out = Vec::with_capacity(n_active);
        for ai in 0..n_active {
          let start = if ai == 0 { 0 } else { active_ends[ai - 1] };
          out.push(square_costs(
            &dense_counts[start..active_ends[ai]],
            &prices,
            width,
          ));
        }
        return out;
      }

      let chunk = n_active.div_ceil(8).max(16);
      let n_chunks = n_active.div_ceil(chunk);
      let slots: Vec<std::sync::Mutex<Vec<[u32; MAX_GROUPS]>>> = (0..n_chunks)
        .map(|_| std::sync::Mutex::new(Vec::new()))
        .collect();
      super::par_index(n_chunks, true, &|bi| {
        let lo = bi * chunk;
        let hi = (lo + chunk).min(n_active);
        let mut part = Vec::with_capacity(hi - lo);
        for ai in lo..hi {
          let start = if ai == 0 { 0 } else { active_ends[ai - 1] };
          part.push(square_costs(
            &dense_counts[start..active_ends[ai]],
            &prices,
            width,
          ));
        }
        *slots[bi]
          .lock()
          .unwrap_or_else(std::sync::PoisonError::into_inner) = part;
      });
      let mut out = Vec::with_capacity(n_active);
      for slot in slots {
        out.extend(
          slot
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
      }
      out
    };

    let dense_group_bits = |g: &[u32]| -> f64 {
      let mut total_bits = 0.0;
      for ch in 0..5 {
        let lo = ch_bounds[ch];
        let hi = ch_bounds[ch + 1];
        let mut total = 0_u32;
        let mut n_sym = 0_u32;
        let mut wide = false;
        let mut prev_local = 0_usize;
        let mut has_prev = false;
        let mut peak = 0_u32;
        let mut entropy = 0.0;
        let mut header = 45.0;

        for di in lo..hi {
          let cnt = g[di];
          if cnt == 0 {
            continue;
          }
          let local = used_local[di];
          let gap = if has_prev {
            local - prev_local - 1
          } else {
            local
          };
          prev_local = local;
          has_prev = true;

          let frequency = f64::from(cnt);
          header += match gap {
            0 => 2.2,
            1..=2 => 2.2 + 2.0 * (gap as f64),
            _ => 2.2 + 5.0,
          };
          wide |= local > 1;
          n_sym += 1;
          total += cnt;
          peak = peak.max(cnt);
          entropy -= frequency * frequency.log2();
          if used_extra[di] > 0 {
            total_bits += frequency * f64::from(used_extra[di]);
          }
        }

        let total_f = f64::from(total);
        total_bits += match (n_sym, wide) {
          (0, _) | (1, false) => 4.0,
          (1, true) => 11.0,
          (2, _) => 19.0 + total_f,
          _ => {
            let peak_f = f64::from(peak);
            let rest_f = total_f - peak_f;
            if peak_f > rest_f {
              header + total_f + entropy + peak_f * peak_f.log2() + rest_f * rest_f.log2()
            } else {
              header + entropy + total_f * total_f.log2()
            }
          }
        };
      }
      total_bits
    };

    let mut group_count = 1_usize;
    let mut dense_h = dense_tally(&map, 1);

    while map.len() > 1 && group_count < MAX_GROUPS {
      let mut sums = [(0_u64, 0_u64); MAX_GROUPS];
      let own = dense_costs(&dense_h, group_count);

      for pixel in &map {
        sums[usize::from(pixel[1])].1 += 1;
      }
      for (&sq, cost) in active_sq.iter().zip(&own) {
        let group = usize::from(map[sq][1]);
        sums[group].0 += u64::from(cost[group]);
      }

      let mut split = map.clone();
      for pixel in &mut split {
        pixel[1] *= 2;
      }
      for (&sq, cost) in active_sq.iter().zip(&own) {
        let group = usize::from(map[sq][1]);
        let (sum, cnt) = sums[group];
        split[sq][1] = 2 * map[sq][1] + u8::from(u64::from(cost[group]) * cnt > sum);
      }

      let count = group_count * 2;

      // Each active square moves to the group whose codes suit it best.
      for _ in 0..ROUNDS {
        let trial_h = dense_tally(&split, count);
        let costs = dense_costs(&trial_h, count);
        let mut changed = false;

        for (&sq, cost) in active_sq.iter().zip(costs) {
          let group = usize::from(split[sq][1]);
          split[sq][1] = (0..count)
            .min_by_key(|&other| (cost[other], other != group))
            .unwrap_or(group) as u8;
          changed |= usize::from(split[sq][1]) != group;
        }
        if !changed {
          break;
        }
      }

      let trial_h = dense_tally(&split, count);
      let mut written = Bits::new(Vec::new());
      written.picture(&split, self.stride);
      let estimate = (0..count)
        .map(|g| dense_group_bits(&trial_h[g * n_used..(g + 1) * n_used]))
        .sum::<f64>()
        + written.len() as f64;

      let threshold = best;
      if estimate >= threshold {
        break;
      }

      best = estimate;
      dense_h = trial_h;
      group_count = count;
      map = split;
    }

    // VP8L infers the number of tables from the largest index in the map.
    let last = map.iter().map(|pixel| pixel[1]).max().unwrap_or(0);
    let histograms = self.tally(&map, usize::from(last) + 1);
    Groups {
      map,
      histograms,
      block: self.block,
      cost: best,
    }
  }
}

/// A picture as literals, references to recent colors and copies.
pub(super) struct Tokens {
  pub(super) tokens: Vec<Token>,
  /// As a power of two, or 0 for no cache.
  pub(super) cache_bits: u32,
}

/// Recent colors by a hash, as a reader keeps them.
pub(super) struct Cache {
  pub(super) colors: [Pixel; 1 << CACHE_BITS],
  pub(super) bits: u32,
}

impl Cache {
  pub(super) fn new(bits: u32) -> Self {
    Self {
      colors: [[0; 4]; 1 << CACHE_BITS],
      bits,
    }
  }

  /// Keeps the names of `pixels`.
  #[inline(always)]
  pub(super) fn insert(&mut self, pixels: &[Pixel], name: impl Fn(Pixel) -> Pixel) {
    if self.bits == 0 {
      return;
    }

    let mut previous = None;
    let (chunks, rest) = pixels.as_chunks::<8>();

    for &chunk in chunks {
      if previous == Some(chunk[0]) && chunk == [chunk[0]; 8] {
        continue;
      }
      for pixel in chunk {
        if previous != Some(pixel) {
          previous = Some(pixel);
          let pixel = name(pixel);

          self.colors[color_hash(pixel, self.bits)] = pixel;
        }
      }
    }
    for &pixel in rest {
      if previous != Some(pixel) {
        previous = Some(pixel);
        let pixel = name(pixel);

        self.colors[color_hash(pixel, self.bits)] = pixel;
      }
    }
  }

  /// The token of a pixel on its own.
  #[inline(always)]
  pub(super) fn token(&self, pixel: Pixel) -> Token {
    if self.bits != 0 {
      let index = color_hash(pixel, self.bits);

      if self.colors[index] == pixel {
        return Token::Cached(index as u16);
      }
    }

    Token::Literal(pixel)
  }
}

impl Tokens {
  /// Copies only the pixel before.
  #[optimize(speed)]
  pub(super) fn runs(pixels: &[Pixel]) -> Self {
    let mut tokens = Vec::new();
    let mut at = 0;

    while at < pixels.len() {
      tokens.push(Token::Literal(pixels[at]));
      at += 1;

      let length = common(pixels, at, 1);

      if length > 0 {
        tokens.push(Token::copy(length, LEFT_CODE));
        at += length;
      }
    }

    Self {
      tokens,
      cache_bits: 0,
    }
  }

  /// Takes the longest copies as they come.
  #[optimize(speed)]
  pub(super) fn new(pixels: &[Pixel], width: usize) -> Self {
    if !THOROUGH {
      return Self::runs(pixels);
    }

    #[cfg(feature = "rayon")]
    if pixels.len() >= 131_072 && width > 0 && pixels.len() / width >= 16 {
      const STRIPES: usize = 4;
      let height = pixels.len() / width;
      let ranges: [(usize, usize); STRIPES] = std::array::from_fn(|s| {
        let start = (s * height / STRIPES) * width;
        let end = if s + 1 == STRIPES {
          pixels.len()
        } else {
          ((s + 1) * height / STRIPES) * width
        };
        (start, end)
      });

      let cross_slots: [std::sync::Mutex<Vec<[u32; 4]>>; STRIPES - 1] =
        std::array::from_fn(|_| std::sync::Mutex::new(Vec::new()));
      super::par_index(STRIPES - 1, true, &|i| {
        let (start, end) = ranges[i];
        *cross_slots[i]
          .lock()
          .unwrap_or_else(std::sync::PoisonError::into_inner) =
          Matches::build_cross_table(pixels, start, end, width);
      });
      let cross: [Vec<[u32; 4]>; STRIPES - 1] = cross_slots.map(|slot| {
        slot
          .into_inner()
          .unwrap_or_else(std::sync::PoisonError::into_inner)
      });

      let part_slots: [std::sync::Mutex<Vec<Token>>; STRIPES] =
        std::array::from_fn(|_| std::sync::Mutex::new(Vec::new()));
      super::par_index(STRIPES, true, &|i| {
        let (start, end) = ranges[i];
        *part_slots[i]
          .lock()
          .unwrap_or_else(std::sync::PoisonError::into_inner) =
          Self::stripe(pixels, start, end, width, &cross[..i], Matches::MAX_KEYS);
      });
      let parts: [Vec<Token>; STRIPES] = part_slots.map(|slot| {
        slot
          .into_inner()
          .unwrap_or_else(std::sync::PoisonError::into_inner)
      });

      let total: usize = parts.iter().map(Vec::len).sum();
      let mut tokens = Vec::with_capacity(total);
      for part in parts {
        tokens.extend_from_slice(&part);
      }
      return Self {
        tokens,
        cache_bits: 0,
      };
    }

    Self {
      tokens: Self::stripe(pixels, 0, pixels.len(), width, &[], Matches::MAX_KEYS),
      cache_bits: 0,
    }
  }

  #[inline(never)]
  #[optimize(speed)]
  fn stripe(
    pixels: &[Pixel],
    start: usize,
    limit: usize,
    width: usize,
    cross: &[Vec<[u32; 4]>],
    max_keys: usize,
  ) -> Vec<Token> {
    /// After this many literals in a row, one more pixel at a time goes by without a search, up to
    /// a block. Photographs hardly repeat, so most of a search there finds nothing.
    const PATIENCE: usize = 64;

    let mut matches = Matches::new_in(limit - start, start, max_keys);
    let mut tokens = Vec::new();
    let mut at = start;
    let mut literals = 0;

    while at < limit {
      if let Some((length, distance)) = matches.find_in(pixels, at, limit, width, cross) {
        tokens.push(Token::copy(length, distance_code(distance, width)));
        at += length;
        literals = 0;
        continue;
      }

      let mut end = at + 1;

      if matches.lookahead.is_none() {
        end = (end + (literals / PATIENCE).min(BLOCK)).min(limit);
      }
      tokens.extend(pixels[at..end].iter().copied().map(Token::Literal));
      literals += end - at;
      at = end;
    }

    tokens
  }

  /// The same copies of a picture whose colors have other names.
  pub(super) fn renamed(
    mut self,
    pixels: &[Pixel],
    width: usize,
    name: impl Fn(Pixel) -> Pixel,
  ) -> Self {
    for token in &mut self.tokens {
      if let Token::Literal(pixel) = token {
        *pixel = name(*pixel);
      }
    }
    self.cache(pixels, width, name);
    self
  }

  pub(super) fn histogram(&self) -> Histogram {
    let mut histogram = Histogram::new();

    for &token in &self.tokens {
      histogram.add(token);
    }

    histogram
  }

  /// Refers to recent colors where that is estimated to save bits. The tokens have the names that
  /// `name` gives to `pixels`.
  #[optimize(speed)]
  #[inline(never)]
  pub(super) fn cache(&mut self, pixels: &[Pixel], width: usize, name: impl Fn(Pixel) -> Pixel) {
    if !THOROUGH {
      return;
    }
    self.cache_bits = cache_size(&self.tokens);
    if self.cache_bits == 0 {
      return;
    }

    let mut cache = Cache::new(self.cache_bits);
    let mut start = 0;

    for token in &mut self.tokens {
      let end = start + token.length();

      if let Token::Copy { distance, .. } = *token {
        // Replaying the final period leaves exactly the same colors in the cache.
        let period = match distance as usize {
          LEFT_CODE => 1,
          ABOVE_CODE => width,
          _ => end - start,
        };

        cache.insert(&pixels[end.saturating_sub(period).max(start)..end], &name);
      } else if let Token::Literal(pixel) = *token {
        *token = cache.token(pixel);
        cache.insert(&[pixel], |pixel| pixel);
      }

      start = end;
    }
  }

  pub(super) fn cache_size(&self) -> usize {
    if self.cache_bits == 0 {
      0
    } else {
      1 << self.cache_bits
    }
  }

  /// Writes the tokens with one set of codes per group. Only the main picture has groups.
  #[optimize(speed)]
  pub(super) fn write(&self, bits: &mut Bits, width: usize, is_main: bool) {
    bits.write(u32::from(self.cache_bits != 0), 1);

    if self.cache_bits != 0 {
      bits.write(self.cache_bits, 4);
    }

    let Groups {
      map,
      histograms,
      block,
      ..
    } = if THOROUGH && is_main {
      let block = BLOCK;
      let squares = Squares::new(&self.tokens, width, block);
      let (fine, wide) = if squares.ends.len() > 64 {
        join(
          || squares.groups(),
          || squares.joined(WIDE_BLOCK / block).groups(),
        )
      } else {
        (
          squares.groups(),
          squares.joined(WIDE_BLOCK / block).groups(),
        )
      };

      if wide.cost < fine.cost { wide } else { fine }
    } else {
      Groups {
        map: Vec::new(),
        histograms: vec![self.histogram()],
        block: BLOCK,
        cost: 0.0,
      }
    };
    let stride = width.div_ceil(block);

    if is_main {
      bits.write(u32::from(histograms.len() > 1), 1);

      if histograms.len() > 1 {
        bits.write(block.ilog2() - 2, 3);
        bits.picture(&map, stride);
      }
    }

    let cache_entries = self.cache_size();
    let codes: Vec<_> = histograms
      .iter()
      .map(|histogram| {
        let [green, red, blue, alpha, distances] = histogram.channels();
        [
          bits.write_code(&green[..CACHE_BASE + cache_entries]),
          bits.write_code(red),
          bits.write_code(blue),
          bits.write_code(alpha),
          bits.write_code(distances),
        ]
      })
      .collect();

    let single = !THOROUGH || codes.len() == 1;
    let mut place = if single {
      None
    } else {
      Some((Place::new(width, block), &map[..]))
    };

    for &token in &self.tokens {
      let group = if let Some((place, squares)) = place.as_mut() {
        while place.row >= block {
          place.row -= block;
          *squares = &squares[stride..];
        }
        let group = usize::from(squares[place.square()][1]);
        place.advance(token.length());
        group
      } else {
        0
      };
      let [green, red, blue, alpha, distances] = &codes[group];

      match token {
        Token::Cached(index) => bits.symbol(green, CACHE_BASE + usize::from(index)),
        Token::Literal([r, g, b, a]) => {
          // Two codes of at most 15 bits fit in one write.
          for (first, second, low, high) in [(green, red, g, r), (blue, alpha, b, a)] {
            let low = usize::from(low);
            let high = usize::from(high);
            let shift = u32::from(first.lengths[low]);
            bits.write(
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
            let (symbol, count, value) = run_symbol(number);

            bits.symbol(code, symbol + offset);
            bits.write(value, count);
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::channel_bits;

  #[test]
  fn a_majority_symbol_leaves_a_subtree_for_the_rest() {
    // With three symbols, each occurrence of the two rarer ones needs a second bit.
    let more = channel_bits(&[96, 2, 2]);
    let fewer = channel_bits(&[98, 1, 1]);
    assert!((more - fewer - 2.0).abs() < 1e-9);
  }
}

//! Pictures as the symbols that a file holds, and what those cost.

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
    let mut bits = [&green[LEVELS..CACHE_BASE], distance]
      .into_iter()
      .flat_map(|counts| counts.iter().enumerate())
      .map(|(symbol, &count)| f64::from(count) * f64::from(extra_bits(symbol)))
      .sum::<f64>();

    for channel in self.channels() {
      let mut total = 0;
      let mut used = 0;
      let mut wide = false;
      let mut gap = 0;
      let mut entropy = 0.0;
      let mut header = 45.0;

      for (symbol, &count) in channel.iter().enumerate() {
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
        entropy -= frequency * frequency.log2();
      }

      let total = f64::from(total);

      bits += match (used, wide) {
        (0, _) | (1, false) => 4.0,
        (1, true) => 11.0,
        // No symbol takes less than a bit.
        (2, _) => 19.0 + total,
        _ => header + (entropy + total * total.log2()).max(total),
      };
    }

    bits
  }
}

/// Estimates cache savings on literals without expanding copies for each trial.
#[optimize(speed)]
pub(super) fn cache_size(tokens: &[Token]) -> u32 {
  const MAX_TRIAL_TOKENS: usize = 1 << 12;

  let mut best = 0;
  let mut cost = f64::INFINITY;

  for bits in 0..=CACHE_BITS {
    let mut cache = Cache::new(bits);
    let mut frequencies = Histogram::new();

    for &token in tokens.iter().take(MAX_TRIAL_TOKENS) {
      frequencies.add(match token {
        Token::Literal(pixel) => {
          let token = cache.token(pixel);

          cache.insert(&[pixel]);
          token
        }
        other => other,
      });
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
const MAX_GROUPS: usize = 8;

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
    let mut bottom = width * block;
    let mut at = 0;

    for &token in tokens {
      while at >= bottom {
        squares.finish(&mut row);
        bottom += width * block;
      }
      row[at % width / block].add(token);
      at += token.length();
    }
    while bottom < at + width * block {
      squares.finish(&mut row);
      bottom += width * block;
    }
    squares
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

    for (index, counts) in self.iter().enumerate() {
      if index > 0 && index % (self.stride * times) == 0 {
        squares.finish(&mut row);
      }
      row[index % self.stride / times].add_counts(counts);
    }
    squares.finish(&mut row);
    squares
  }

  /// Ends a row of squares, and empties its histograms.
  #[optimize(speed)]
  fn finish(&mut self, row: &mut [Histogram]) {
    for histogram in row {
      for (start, counts) in (0..)
        .step_by(8)
        .zip(histogram.counts.as_chunks_mut::<8>().0)
      {
        if *counts == [0; 8] {
          continue;
        }
        self
          .counts
          .extend((start..).zip(*counts).filter(|&(_, count)| count > 0));
        *counts = [0; 8];
      }
      self.ends.push(self.counts.len());
    }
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
      histograms[usize::from(pixel[1])].add_counts(counts);
    }
    histograms
  }

  /// What each square takes with the codes of each group.
  #[optimize(speed)]
  fn costs(&self, histograms: &[Histogram]) -> Vec<[u32; MAX_GROUPS]> {
    let mut prices = vec![[0; MAX_GROUPS]; HISTOGRAM];

    for (group, histogram) in histograms.iter().enumerate() {
      for (symbol, price) in Prices::new(histogram).with_extra_bits().enumerate() {
        prices[symbol][group] = price;
      }
    }

    self
      .iter()
      .map(|counts| {
        let mut costs = [0; MAX_GROUPS];

        for &(symbol, count) in counts {
          for (cost, price) in costs.iter_mut().zip(&prices[usize::from(symbol)]) {
            *cost += price * count;
          }
        }
        costs
      })
      .collect()
  }

  /// Splits the squares by their estimated bits per token while the saved bits pay for the map.
  pub(super) fn groups(&self) -> Groups {
    const ROUNDS: usize = 3;

    let mut map = vec![[0, 0, 0, 255]; self.ends.len()];
    let mut histograms = self.tally(&map, 1);
    let mut best = histograms[0].bits();

    while map.len() > 1 && histograms.len() < MAX_GROUPS {
      let mut sums = [(0_u64, 0_u64); MAX_GROUPS];
      let own = self.costs(&histograms);

      for (pixel, cost) in map.iter().zip(&own) {
        let group = usize::from(pixel[1]);

        sums[group].0 += u64::from(cost[group]);
        sums[group].1 += 1;
      }

      let mut split = map.clone();

      for (pixel, cost) in split.iter_mut().zip(&own) {
        let group = usize::from(pixel[1]);
        let (sum, count) = sums[group];

        pixel[1] = 2 * pixel[1] + u8::from(u64::from(cost[group]) * count > sum);
      }

      let count = histograms.len() * 2;

      // Each square then moves to the group whose codes suit it best.
      for _ in 0..ROUNDS {
        let costs = self.costs(&self.tally(&split, count));

        for (pixel, cost) in split.iter_mut().zip(costs) {
          let group = usize::from(pixel[1]);

          pixel[1] = (0..count)
            .min_by_key(|&other| (cost[other], other != group))
            .unwrap_or(group) as u8;
        }
      }

      let trial = self.tally(&split, count);
      let mut written = Bits::new(Vec::new());

      written.picture(&split, self.stride);

      let estimate = trial.iter().map(Histogram::bits).sum::<f64>() + written.len() as f64;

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

  pub(super) fn insert(&mut self, pixels: &[Pixel]) {
    if self.bits == 0 {
      return;
    }

    let mut previous = None;

    for &pixel in pixels {
      if previous != Some(pixel) {
        previous = Some(pixel);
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

    let mut matches = Matches::new(pixels.len(), Matches::DEPTH);
    let mut tokens = Vec::new();
    let mut at = 0;

    while at < pixels.len() {
      let token = match matches.find(pixels, at, width) {
        Some((length, distance)) => Token::copy(length, distance_code(distance, width)),
        None => Token::Literal(pixels[at]),
      };

      at += token.length();
      tokens.push(token);
    }

    Self {
      tokens,
      cache_bits: 0,
    }
  }

  /// The same copies of a picture whose colors have other names.
  pub(super) fn renamed(&self, pixels: &[Pixel]) -> Self {
    let mut at = 0;
    let tokens = self
      .tokens
      .iter()
      .map(|&token| {
        let token = match token {
          Token::Literal(_) => Token::Literal(pixels[at]),
          other => other,
        };

        at += token.length();
        token
      })
      .collect();

    Self {
      tokens,
      cache_bits: self.cache_bits,
    }
  }

  pub(super) fn histogram(&self) -> Histogram {
    let mut histogram = Histogram::new();

    for &token in &self.tokens {
      histogram.add(token);
    }

    histogram
  }

  /// Refers to recent colors where that is estimated to save bits.
  pub(super) fn cache(&mut self, pixels: &[Pixel], width: usize) {
    if THOROUGH {
      self.cache_bits = cache_size(&self.tokens);
    }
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

        cache.insert(&pixels[end.saturating_sub(period).max(start)..end]);
      } else {
        *token = cache.token(pixels[start]);
        cache.insert(&pixels[start..end]);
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

  /// The cheapest path through the picture at the prices that these tokens set.
  #[optimize(speed)]
  pub(super) fn refined(self, pixels: &[Pixel], width: usize) -> Self {
    const MAX_TOKENS: usize = 1 << 17;
    /// The search keeps a step for each pixel.
    const MAX_PIXELS: usize = 1 << 24;

    #[derive(Clone, Copy, Default)]
    struct Step {
      /// The price of the way here, or 0 when none is known.
      price: u32,
      distance: u32,
      length: u16,
    }

    if !THOROUGH || self.tokens.len() > MAX_TOKENS || pixels.len() > MAX_PIXELS {
      return self;
    }

    let histogram = self.histogram();
    let prices = Prices::new(&histogram);
    let mut cache = Cache::new(self.cache_bits);
    let mut matches = Matches::new(pixels.len(), Matches::THOROUGH);
    let mut steps = vec![Step::default(); pixels.len() + 1];
    let reach = |steps: &mut [Step], to: usize, price: u32, length: usize, distance: usize| {
      let step = &mut steps[to];

      if step.price == 0 || price < step.price {
        *step = Step {
          price,
          distance: distance as u32,
          length: length as u16,
        };
      }
    };
    let mut at = 0;

    steps[0].price = 1;

    while at < pixels.len() {
      let here = steps[at].price;
      let alone = here + prices.token(cache.token(pixels[at]));
      let mut next = at + 1;

      reach(&mut steps, at + 1, alone, 1, 0);

      let key = matches.key(pixels, at);
      let mut longest = 0;

      for (index, offset) in matches.offsets(at, width, key).enumerate() {
        let is_neighbor = index < Matches::NEIGHBORS;

        if !is_neighbor
          && pixels.get(at + longest) != (at + longest).checked_sub(offset).map(|at| &pixels[at])
        {
          continue;
        }

        let length = common(pixels, at, offset);

        if length == 0 || (!is_neighbor && length <= longest) {
          continue;
        }

        let code = distance_code(offset, width);
        let price = here + prices.distance(code);
        let first = if is_neighbor { 1 } else { longest + 1 };

        for (length, extra) in prices.lengths[..=length.min(LONG)]
          .iter()
          .enumerate()
          .skip(first)
        {
          reach(&mut steps, at + length, price + extra, length, code);
        }
        if length > LONG {
          reach(
            &mut steps,
            at + length,
            price + prices.length(length),
            length,
            code,
          );
        }
        longest = longest.max(length);
      }

      if longest > LONG {
        next = at + longest;
      }
      if let Some(key) = key {
        matches.insert(key, at);
        matches.insert_within(pixels, at, next - at);
      }
      cache.insert(&pixels[at..next]);
      at = next;
    }

    let mut tokens = Vec::new();

    while at > 0 {
      let Step {
        length, distance, ..
      } = steps[at];

      at -= usize::from(length);
      tokens.push(if distance == 0 {
        Token::Literal(pixels[at])
      } else {
        Token::Copy { length, distance }
      });
    }
    tokens.reverse();

    let mut refined = Self { tokens, ..self };

    refined.cache(pixels, width);

    if refined.histogram().bits() < histogram.bits() {
      refined
    } else {
      self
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
      let squares = Squares::new(&self.tokens, width, BLOCK);
      let fine = squares.groups();
      let wide = squares.joined(WIDE_BLOCK / BLOCK).groups();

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

    let mut codes = Vec::new();

    for histogram in histograms {
      let [green, red, blue, alpha, distances] = histogram.channels();

      codes.push([
        bits.write_code(&green[..CACHE_BASE + self.cache_size()]),
        bits.write_code(red),
        bits.write_code(blue),
        bits.write_code(alpha),
        bits.write_code(distances),
      ]);
    }

    let mut at = 0;

    for &token in &self.tokens {
      let group = if codes.len() == 1 {
        0
      } else {
        usize::from(map[at / width / block * stride + at % width / block][1])
      };
      let [green, red, blue, alpha, distances] = &codes[group];

      at += token.length();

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

/// A copy longer than this is taken whole.
pub(super) const LONG: usize = 32;

/// What each symbol takes in sixteenths of a bit, by how often it came.
pub(super) struct Prices {
  pub(super) symbols: [u32; HISTOGRAM],
  pub(super) lengths: [u32; LONG + 1],
}

impl Prices {
  pub(super) const BIT: f32 = 16.0;

  pub(super) fn new(histogram: &Histogram) -> Self {
    let mut symbols = [0; HISTOGRAM];
    let mut prices = symbols.iter_mut();

    for channel in histogram.channels() {
      let total = channel.iter().sum::<u32>().max(1) as f32;
      let price = |count: f32| ((total / count).log2() * Self::BIT) as u32;
      // A symbol that never came would lengthen the codes of the others.
      let unused = price(0.5);

      for (&count, out) in channel.iter().zip(&mut prices) {
        *out = if count == 0 {
          unused
        } else {
          price(count as f32)
        };
      }
    }

    let mut prices = Self {
      symbols,
      lengths: [0; LONG + 1],
    };

    for length in 1..prices.lengths.len() {
      prices.lengths[length] = prices.length(length);
    }
    prices
  }

  /// What each symbol takes with the bits that follow it.
  fn with_extra_bits(&self) -> impl Iterator<Item = u32> {
    self.symbols.iter().enumerate().map(|(symbol, price)| {
      let extra = match symbol {
        LEVELS..CACHE_BASE => extra_bits(symbol - LEVELS),
        DISTANCES.. => extra_bits(symbol - DISTANCES),
        _ => 0,
      };

      price + extra * Self::BIT as u32
    })
  }

  pub(super) fn run(&self, first: usize, number: usize) -> u32 {
    let (symbol, bits, _) = run_symbol(number);

    self.symbols[first + symbol] + bits * Self::BIT as u32
  }

  pub(super) fn length(&self, length: usize) -> u32 {
    self.run(LEVELS, length)
  }

  pub(super) fn distance(&self, code: usize) -> u32 {
    self.run(SYMBOLS + 3 * LEVELS, code)
  }

  #[inline(always)]
  pub(super) fn token(&self, token: Token) -> u32 {
    match token {
      Token::Literal([red, green, blue, alpha]) => {
        self.symbols[usize::from(green)]
          + self.symbols[SYMBOLS + usize::from(red)]
          + self.symbols[SYMBOLS + LEVELS + usize::from(blue)]
          + self.symbols[SYMBOLS + 2 * LEVELS + usize::from(alpha)]
      }
      Token::Cached(index) => self.symbols[CACHE_BASE + usize::from(index)],
      Token::Copy { length, distance } => {
        self.length(usize::from(length)) + self.distance(distance as usize)
      }
    }
  }
}

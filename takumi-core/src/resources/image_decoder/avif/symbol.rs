//! Section 8.2: the arithmetic decoder.
//!
//! The specification keeps a 15-bit value and reads one bit at a time. Here the value sits at the top of a
//! 64-bit window with the bits that follow it, all of them inverted as the specification asks.

pub struct Symbols<'a> {
  data: &'a [u8],
  pos: usize,
  window: u64,
  range: u32,
  /// Bits of the window that hold data, counted from bit 62 down.
  valid: i32,
  adapt: bool,
}

const HEAD: u32 = 48;

impl<'a> Symbols<'a> {
  pub fn new(data: &'a [u8], adapt: bool) -> Self {
    let mut symbols = Self {
      data,
      pos: 0,
      window: 0,
      range: 1 << 15,
      valid: 0,
      adapt,
    };
    symbols.refill();
    symbols
  }

  #[inline]
  fn refill(&mut self) {
    let next = match self
      .data
      .get(self.pos..)
      .and_then(|rest| rest.first_chunk::<8>())
    {
      Some(bytes) => !u64::from_be_bytes(*bytes),
      None => self.last_bytes(),
    };
    self.window |= (next >> 1) >> self.valid;
    let bytes = (63 - self.valid) >> 3;
    self.pos += bytes as usize;
    self.valid += bytes * 8;
  }

  #[cold]
  fn last_bytes(&self) -> u64 {
    let mut bytes = [0; 8];
    let rest = self.data.get(self.pos..).unwrap_or(&[]);
    bytes[..rest.len()].copy_from_slice(rest);
    !u64::from_be_bytes(bytes)
  }

  #[inline(always)]
  fn take(&mut self, range: u32, below: u32) {
    let shift = range.leading_zeros() - 16;
    self.window = (self.window - (u64::from(below) << HEAD)) << shift;
    self.range = range << shift;
    self.valid -= shift as i32;
    if self.valid < 15 {
      self.refill();
    }
  }

  /// Reads one of `N` values. The last entry of `cdf` counts how often it was used.
  #[inline(always)]
  pub fn symbol<const N: usize>(&mut self, cdf: &mut [u16; N]) -> usize {
    let head = (self.window >> HEAD) as u32;
    let scale = self.range >> 8;
    let mut above = self.range;
    let mut symbol = 0;
    let below = loop {
      let below = if symbol == N - 1 {
        0
      } else {
        ((scale * u32::from(cdf[symbol] >> 6)) >> 1) + 4 * (N - 1 - symbol) as u32
      };
      if head >= below || symbol == N - 1 {
        break below;
      }
      above = below;
      symbol += 1;
    };
    self.take(above - below, below);
    if self.adapt {
      let rate = 3 + (N.ilog2()).min(2) as u16;
      adapt(cdf, symbol, rate);
    }
    symbol
  }

  /// [`Self::symbol`] for the rare tables, whose size is not worth a copy of the code.
  #[inline(never)]
  pub fn symbol_of(&mut self, cdf: &mut [u16], count: usize) -> usize {
    let cdf = &mut cdf[..count];
    let head = (self.window >> HEAD) as u32;
    let scale = self.range >> 8;
    let mut above = self.range;
    let mut symbol = 0;
    let mut below = 0;
    for (index, &probability) in cdf[..count - 1].iter().enumerate() {
      below = ((scale * u32::from(probability >> 6)) >> 1) + 4 * (count - 1 - index) as u32;
      if head >= below {
        break;
      }
      above = below;
      below = 0;
      symbol += 1;
    }
    self.take(above - below, below);
    if self.adapt {
      adapt(cdf, symbol, 3 + (count.ilog2()).min(2) as u16);
    }
    symbol
  }

  #[inline(always)]
  pub fn flag(&mut self, cdf: &mut [u16; 2]) -> bool {
    self.symbol(cdf) == 1
  }

  /// A yes or no whose probability is computed and does not adapt.
  #[inline(always)]
  pub fn chance(&mut self, probability: u32) -> bool {
    let head = (self.window >> HEAD) as u32;
    let below = (((self.range >> 8) * (probability >> 6)) >> 1) + 4;
    if head >= below {
      self.take(self.range - below, below);
      false
    } else {
      self.take(below, 0);
      true
    }
  }

  #[inline(always)]
  pub fn bit(&mut self) -> bool {
    self.chance(1 << 14)
  }

  pub fn bits(&mut self, count: u32) -> u32 {
    (0..count).fold(0, |value, _| value << 1 | u32::from(self.bit()))
  }

  /// A number below `count`, where each is about as likely.
  pub fn below(&mut self, count: u32) -> u32 {
    let width = count.ilog2() + 1;
    let short = (1 << width) - count;
    let value = self.bits(width - 1);
    if value < short {
      value
    } else {
      (value << 1) - short + u32::from(self.bit())
    }
  }

  /// The length of an Exp-Golomb code and its value, as the large coefficients use it.
  pub fn golomb(&mut self) -> u32 {
    let mut length = 0;
    while !self.bit() {
      length += 1;
      if length == 32 {
        return 0;
      }
    }
    (0..length).fold(1u32, |value, _| value << 1 | u32::from(self.bit()))
  }

  /// Section 5.11.58: a number near `reference`.
  pub fn near(&mut self, low: i32, high: i32, k: u32, reference: i32) -> i32 {
    let (count, reference) = ((high - low) as u32, (reference - low) as u32);
    let mut start = 0;
    let mut step = 0;
    let value = loop {
      let width = if step > 0 { k + step - 1 } else { k };
      if count <= start + 3 * (1 << width) {
        break self.below(count - start) + start;
      }
      if !self.bit() {
        break self.bits(width) + start;
      }
      step += 1;
      start += 1 << width;
    };
    let unfold = |reference: u32, value: u32| {
      if value > 2 * reference {
        value
      } else if value & 1 == 1 {
        reference - value.div_ceil(2)
      } else {
        reference + (value >> 1)
      }
    };
    low
      + if reference << 1 <= count {
        unfold(reference, value) as i32
      } else {
        (count - 1 - unfold(count - 1 - reference, value)) as i32
      }
  }
}

#[inline(always)]
fn adapt(cdf: &mut [u16], symbol: usize, rate: u16) {
  let Some((count, cdf)) = cdf.split_last_mut() else {
    return;
  };
  let rate = rate + u16::from(*count > 15) + u16::from(*count > 31);
  for (index, value) in cdf.iter_mut().enumerate() {
    *value = if index < symbol {
      *value + ((32768 - *value) >> rate)
    } else {
      *value - (*value >> rate)
    };
  }
  *count += u16::from(*count < 32);
}

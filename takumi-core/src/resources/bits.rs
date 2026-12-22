//! The bits of a stream that fills its bytes from the lowest bit, as DEFLATE and WebP do.

/// Bits read lowest first. Past the end of the input come zeros. Loops keep a copy, which the
/// compiler holds in locals.
#[derive(Clone, Copy)]
pub(super) struct Bits<'a> {
  pub(super) input: &'a [u8],
  /// Bytes read into `ahead`, counting the zeros that stand in for input past its end.
  pub(super) position: usize,
  /// The next 64 bits, `count` of them from bytes before `position`.
  pub(super) ahead: u64,
  pub(super) count: u32,
}

impl<'a> Bits<'a> {
  pub(super) fn new(input: &'a [u8], position: usize) -> Self {
    Self {
      input,
      position,
      ahead: 0,
      count: 0,
    }
  }

  /// Reads ahead at least 56 bits, which leaves the low ones as they are.
  #[inline(always)]
  pub(super) fn refill(&mut self) {
    let next = match self
      .input
      .get(self.position..)
      .and_then(<[u8]>::first_chunk)
    {
      Some(next) => *next,
      None => self.last_bytes(),
    };

    self.ahead |= u64::from_le_bytes(next) << self.count;
    self.position += (63 - self.count as usize) / 8;
    self.count |= 56;
  }

  #[cold]
  fn last_bytes(&self) -> [u8; 8] {
    let mut bytes = [0; 8];

    for (byte, &input) in bytes.iter_mut().zip(self.input.iter().skip(self.position)) {
      *byte = input;
    }
    bytes
  }

  #[inline(always)]
  pub(super) fn take(&mut self, count: u32) -> usize {
    let bits = self.ahead & ((1 << count) - 1);

    self.ahead >>= count;
    self.count = self.count.wrapping_sub(count);
    bits as usize
  }

  /// Whether input ends before the bits read ahead.
  #[inline(always)]
  pub(super) fn is_past_input(&self) -> bool {
    self.position > self.input.len()
  }

  /// Whether bits past the end of input were taken.
  #[inline(always)]
  pub(super) fn has_overrun(&self) -> bool {
    self.is_past_input() && self.position * 8 - self.count as usize > self.input.len() * 8
  }
}

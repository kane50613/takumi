//! GIF and WebP read the low bits of each byte first.

#![cfg_attr(not(test), deny(clippy::indexing_slicing, clippy::string_slice))]
use crate::bytes::Bytes;

#[derive(Clone, Copy)]
pub(super) struct Bits<'a> {
  pub(super) input: Bytes<'a>,
  pub(super) ahead: u64,
  pub(super) count: u32,
  #[cfg(feature = "webp-reader")]
  padding: usize,
}

impl<'a> Bits<'a> {
  pub(super) fn new(input: &'a [u8]) -> Self {
    Self {
      input: Bytes::new(input),
      ahead: 0,
      count: 0,
      #[cfg(feature = "webp-reader")]
      padding: 0,
    }
  }

  /// GIF codes can span sub-blocks. WebP pads the last word with zeros.
  #[inline(always)]
  fn append(&mut self, bytes: u32) -> u32 {
    let mut lookahead = self.input;
    let word = lookahead.u64_le().unwrap_or_else(|_| self.last_bytes());
    self.ahead |= word << self.count;
    let taken = (bytes as usize).min(self.input.len()) as u32;
    let _ = self.input.skip(taken);
    taken
  }

  #[cfg(feature = "gif")]
  #[inline(always)]
  pub(super) fn refill_available(&mut self) {
    self.count += 8 * self.append((64 - self.count) / 8);
  }

  #[cfg(feature = "webp-reader")]
  #[inline(always)]
  pub(super) fn refill(&mut self) {
    let bytes = (63 - self.count) / 8;
    self.padding += (bytes - self.append(bytes)) as usize;
    self.count |= 56;
  }

  #[cold]
  fn last_bytes(&self) -> u64 {
    let mut word = [0; 8];
    for (byte, &input) in word.iter_mut().zip(self.input.rest()) {
      *byte = input;
    }
    u64::from_le_bytes(word)
  }

  #[inline(always)]
  pub(super) fn take(&mut self, count: u32) -> usize {
    let bits = self.ahead & ((1 << count) - 1);
    self.ahead >>= count;
    self.count = self.count.wrapping_sub(count);
    bits as usize
  }

  #[cfg(feature = "webp-reader")]
  #[inline(always)]
  pub(super) fn has_overrun(&self) -> bool {
    self.padding > self.count as usize / 8
  }
}

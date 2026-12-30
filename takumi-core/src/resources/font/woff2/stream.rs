//! The brotli stream of a WOFF2 file, through the `brotli-decompressor` crate.

use brotli_decompressor::{
  Allocator, BrotliDecompressStream, BrotliResult, BrotliState, SliceWrapper, SliceWrapperMut,
};

/// The heap, as the brotli decoder asks for it.
#[derive(Clone, Copy, Default)]
struct Heap;

struct HeapSlice<T>(Box<[T]>);

impl<T> Default for HeapSlice<T> {
  fn default() -> Self {
    Self(Box::default())
  }
}

impl<T> SliceWrapper<T> for HeapSlice<T> {
  fn slice(&self) -> &[T] {
    &self.0
  }
}

impl<T> SliceWrapperMut<T> for HeapSlice<T> {
  fn slice_mut(&mut self) -> &mut [T] {
    &mut self.0
  }
}

impl<T: Clone + Default> Allocator<T> for Heap {
  type AllocatedMemory = HeapSlice<T>;

  fn alloc_cell(&mut self, len: usize) -> HeapSlice<T> {
    HeapSlice(vec![T::default(); len].into_boxed_slice())
  }

  fn free_cell(&mut self, _: HeapSlice<T>) {}
}

/// The brotli stream, decompressed into one destination slice at a time.
pub(super) struct Stream<'a> {
  input: &'a [u8],
  input_offset: usize,
  state: BrotliState<Heap, Heap, Heap>,
}

impl<'a> Stream<'a> {
  /// The stream `input`, which takes no length, since it is decompressed table by table.
  pub(super) fn new(input: &'a [u8], _: usize) -> Option<Self> {
    Some(Self {
      input,
      input_offset: 0,
      state: BrotliState::new_strict(Heap, Heap, Heap),
    })
  }

  fn step(&mut self, out: &mut [u8], output_offset: &mut usize) -> BrotliResult {
    let mut available_in = self.input.len() - self.input_offset;
    let mut available_out = out.len() - *output_offset;
    let mut total_out = 0;

    BrotliDecompressStream(
      &mut available_in,
      &mut self.input_offset,
      self.input,
      &mut available_out,
      output_offset,
      out,
      &mut total_out,
      &mut self.state,
    )
  }

  /// Fills `out` exactly from the stream.
  pub(super) fn fill(&mut self, out: &mut [u8]) -> Option<()> {
    let mut output_offset = 0;

    while output_offset < out.len() {
      match self.step(out, &mut output_offset) {
        BrotliResult::NeedsMoreOutput => {}
        BrotliResult::ResultSuccess if output_offset == out.len() => {}
        _ => return None,
      }
    }

    Some(())
  }

  /// Checks that the stream ends after the last table.
  pub(super) fn finish(&mut self) -> Option<()> {
    match self.step(&mut [], &mut 0) {
      BrotliResult::ResultSuccess => Some(()),
      _ => None,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::Stream;

  /// An empty stream with a 2^30 window, which only Brotli's large window extension has.
  #[test]
  fn a_window_brotli_does_not_have_is_refused() {
    let mut stream = Stream::new(&[0x11, 0xde], 0).unwrap();

    assert!(stream.finish().is_none());
  }
}

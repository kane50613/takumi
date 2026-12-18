//! Grapheme cluster and word boundaries, per <https://www.unicode.org/reports/tr29/>, from ICU4X,
//! or in a WebAssembly build with the `host-text` feature, from the host's `Intl.Segmenter`.

#[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
use icu_segmenter::{GraphemeClusterSegmenter, WordSegmenter, options::WordBreakInvariantOptions};
#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
use js_sys::Intl::SegmenterGranularity;

/// The grapheme cluster boundaries of `text` as byte offsets, from 0 to its length.
#[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
pub(crate) fn grapheme_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
  GraphemeClusterSegmenter::new().segment_str(text)
}

/// The word boundaries of `text` as byte offsets, from 0 to its length. The breaks skip the
/// dictionaries of complex scripts, which have no case.
#[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
pub(crate) fn word_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
  WordSegmenter::new_for_non_complex_scripts(WordBreakInvariantOptions::default()).segment_str(text)
}

/// The grapheme cluster boundaries of `text` as byte offsets, from 0 to its length.
#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
pub(crate) fn grapheme_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
  host::boundaries(text, SegmenterGranularity::Grapheme).into_iter()
}

/// The word boundaries of `text` as byte offsets, from 0 to its length.
#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
pub(crate) fn word_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
  host::boundaries(text, SegmenterGranularity::Word).into_iter()
}

#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
mod host {
  use js_sys::{
    Array,
    Intl::{SegmentData, Segmenter, SegmenterGranularity, SegmenterOptions},
    JsString, try_iter,
  };
  use wasm_bindgen::JsCast;

  /// The locale the segmenters follow, whose rules are the root ones ICU4X follows.
  const LOCALE: &str = "en";

  /// The boundaries of `text` at `granularity` as byte offsets, from 0 to its length.
  pub(super) fn boundaries(text: &str, granularity: SegmenterGranularity) -> Vec<usize> {
    let options = SegmenterOptions::new();

    options.set_granularity(granularity);

    let segmenter = Segmenter::new(&Array::of1(&JsString::from(LOCALE)), &options);
    let mut starts = Vec::new();

    if let Ok(Some(segments)) = try_iter(&segmenter.segment(text)) {
      // A segment is a plain object, which no `instanceof` check recognizes.
      for segment in segments.flatten() {
        starts.push(segment.unchecked_into::<SegmentData>().index() as usize);
      }
    }

    starts.push(text.encode_utf16().count());

    utf8_offsets(text, &starts)
  }

  /// The byte offsets in `text` of `utf16`, ascending UTF-16 offsets.
  fn utf8_offsets(text: &str, utf16: &[usize]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(utf16.len());
    let mut wanted = utf16.iter().copied().peekable();
    let mut units = 0;

    offsets.push(0);
    wanted.next_if_eq(&0);

    for (byte, character) in text.char_indices() {
      while wanted.next_if(|&offset| offset <= units).is_some() {
        offsets.push(byte);
      }

      units += character.len_utf16();
    }

    offsets.extend(wanted.map(|_| text.len()));
    offsets
  }
}

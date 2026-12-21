//! Grapheme cluster and word boundaries, per <https://www.unicode.org/reports/tr29/>, from ICU4X,
//! or in a WebAssembly build with the `host-text` feature, from the host's `Intl.Segmenter`.

#[cfg(not(all(target_arch = "wasm32", feature = "host-text")))]
use icu_segmenter::{GraphemeClusterSegmenter, WordSegmenter, options::WordBreakInvariantOptions};

#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
pub(crate) use host::{grapheme_boundaries, word_boundaries};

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

#[cfg(all(target_arch = "wasm32", feature = "host-text"))]
mod host {
  use std::{iter, thread::LocalKey};

  use js_sys::{
    Array,
    Intl::{SegmentData, Segmenter, SegmenterGranularity, SegmenterOptions},
    JsString, try_iter,
  };
  use wasm_bindgen::JsCast;

  thread_local! {
    static GRAPHEME: Segmenter = segmenter(SegmenterGranularity::Grapheme);
    static WORD: Segmenter = segmenter(SegmenterGranularity::Word);
  }

  fn segmenter(granularity: SegmenterGranularity) -> Segmenter {
    let options = SegmenterOptions::new();

    options.set_granularity(granularity);

    Segmenter::new(&Array::of1(&JsString::from("en")), &options)
  }

  /// Grapheme boundaries as UTF-8 offsets, including both ends of the text.
  pub(crate) fn grapheme_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    // CRLF is the only ASCII grapheme cluster that spans more than one byte.
    let ascii = text.is_ascii() && !text.as_bytes().contains(&b'\r');

    boundaries(text, (!ascii).then_some(&GRAPHEME))
  }

  /// Word boundaries as UTF-8 offsets, including both ends of the text.
  pub(crate) fn word_boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    boundaries(text, Some(&WORD))
  }

  fn boundaries<'a>(
    text: &'a str,
    segmenter: Option<&'static LocalKey<Segmenter>>,
  ) -> impl Iterator<Item = usize> + 'a {
    let mut starts = segmenter.and_then(|key| {
      let segments = key.with(|segmenter| try_iter(&segmenter.segment(text)).ok().flatten())?;

      Some(segments.flatten())
    });
    let mut chars = text.chars();
    let mut units = 0;
    let mut fallback = 0..text.len();

    // Without a host iterator only the two end boundaries remain.
    if segmenter.is_some() && starts.is_none() {
      fallback.end = fallback.end.min(1);
    }

    iter::from_fn(move || {
      let Some(starts) = &mut starts else {
        return fallback.next();
      };

      // A segment is a plain object, which no `instanceof` check recognizes.
      let start = starts.next()?.unchecked_into::<SegmentData>().index() as usize;

      while units < start {
        units += chars.next()?.len_utf16();
      }

      Some(text.len() - chars.as_str().len())
    })
    .chain(iter::once(text.len()))
  }
}

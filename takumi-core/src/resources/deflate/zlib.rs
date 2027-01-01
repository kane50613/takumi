//! zlib streams compressed a segment at a time, so the segments compress at once, as
//! [pigz](https://zlib.net/pigz/pigz.pdf) does.

use std::{ops::Range, sync::Arc};

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::{
  content_key::ContentKey,
  resources::{
    cache::{Cache, HeapSize},
    deflate::{Deflate, Search, WINDOW, ZLIB_HEADER, adler32, adler32_combine},
  },
};

/// Bytes of rows a segment writes out and feeds the compressor at a time.
const BATCH: usize = 16 * 1024;

/// A deflated segment: its raw DEFLATE body, and the Adler-32 and length of what it holds.
pub(crate) struct Segment {
  body: Vec<u8>,
  adler: u32,
  len: u64,
}

impl HeapSize for Segment {
  fn heap_bytes(&self) -> usize {
    self.body.capacity()
  }
}

pub(crate) struct SegmentCache<'a> {
  pub(crate) cache: &'a Cache,
  pub(crate) key: &'a (dyn Fn(bool, Range<usize>, Range<usize>, bool) -> ContentKey + Sync),
}

/// Compresses `rows` into one zlib stream of up to `segments` primed DEFLATE segments.
pub fn compress_segmented(
  rows: usize,
  row_len: usize,
  search: Search,
  segments: usize,
  append: impl Fn(Range<usize>, &mut Vec<u8>) + Sync,
) -> Vec<u8> {
  compress_segments(
    rows,
    row_len,
    search,
    segments,
    None,
    None,
    |rows, out, _: &mut ()| append(rows, out),
  )
}

#[cfg(not(target_family = "wasm"))]
struct Lease<'a>(Option<Deflate>, Option<&'a Cache>);

#[cfg(not(target_family = "wasm"))]
impl Drop for Lease<'_> {
  fn drop(&mut self) {
    if let (Some(deflate), Some(cache)) = (self.0.take(), self.1) {
      cache.put_deflate(deflate);
    }
  }
}

pub(crate) fn compress_segments<S: Default>(
  rows: usize,
  row_len: usize,
  search: Search,
  segments: usize,
  reuse: Option<SegmentCache<'_>>,
  #[cfg_attr(target_family = "wasm", allow(unused_variables))] scratch_cache: Option<&Cache>,
  append: impl Fn(Range<usize>, &mut Vec<u8>, &mut S) + Sync,
) -> Vec<u8> {
  let per_segment = rows.div_ceil(segments.max(1)).max(1);
  let starts: Vec<_> = (0..rows).step_by(per_segment).collect();
  let last = starts.len().saturating_sub(1);
  let rules = |index: usize, start: usize| {
    (
      start.saturating_sub(WINDOW.div_ceil(row_len))..start,
      start..(start + per_segment).min(rows),
      index == last,
    )
  };
  let encode = |(deflate, batch, scratch): &mut (_, Vec<u8>, S),
                (index, &start): (usize, &usize)| {
    let (primed, rows, last) = rules(index, start);
    #[cfg(not(target_family = "wasm"))]
    let Lease(slot, cache) = deflate;
    #[cfg(not(target_family = "wasm"))]
    let deflate = slot.get_or_insert_with(|| Cache::take_deflate(*cache, search));
    deflate_segment(
      deflate,
      |rows, out| append(rows, out, scratch),
      batch,
      primed,
      rows,
      row_len,
      last,
    )
  };
  #[cfg(not(target_family = "wasm"))]
  let init = || (Lease(None, scratch_cache), Vec::new(), S::default());
  #[cfg(target_family = "wasm")]
  let init = || (Deflate::new(search), Vec::new(), S::default());

  let mut kept: Vec<Option<Arc<Segment>>> = Vec::new();
  let mut misses = Vec::new();
  let mut admit = Vec::new();

  let mut made: Vec<Segment> = if let Some(reuse) = &reuse {
    let pool = reuse.cache.png_segment_pool();
    kept.reserve(starts.len());
    for (index, &start) in starts.iter().enumerate() {
      let (primed, rows, last) = rules(index, start);
      let sample = (reuse.key)(true, primed.clone(), rows.clone(), last);
      let key = pool
        .saw_sample(sample)
        .then(|| (reuse.key)(false, primed, rows, last));
      let segment = key.and_then(|key| pool.get(key));
      if segment.is_none() {
        misses.push((index, start));
        // A first full sight only marks the key so a one-off body stays out of the pool.
        admit.push(key.filter(|key| pool.seen(*key)));
      }
      kept.push(segment);
    }
    if misses.is_empty() {
      Vec::new()
    } else {
      #[cfg(feature = "rayon")]
      let segments = misses
        .par_iter()
        .map_init(init, |state, (index, start)| encode(state, (*index, start)))
        .collect();
      #[cfg(not(feature = "rayon"))]
      let segments = {
        let mut state = init();
        misses
          .iter()
          .map(|(index, start)| encode(&mut state, (*index, start)))
          .collect()
      };
      segments
    }
  } else {
    #[cfg(feature = "rayon")]
    let segments = starts
      .par_iter()
      .enumerate()
      .map_init(init, encode)
      .collect();
    #[cfg(not(feature = "rayon"))]
    let segments = {
      let mut state = init();
      starts
        .iter()
        .enumerate()
        .map(|item| encode(&mut state, item))
        .collect()
    };
    segments
  };

  if let Some(reuse) = &reuse
    && admit.iter().any(Option::is_some)
  {
    let mut uncached = Vec::with_capacity(made.len());
    for ((index, _), (segment, key)) in misses.into_iter().zip(made.into_iter().zip(admit)) {
      if let Some(key) = key {
        let segment = Arc::new(segment);
        reuse
          .cache
          .png_segment_pool()
          .insert(key, Arc::clone(&segment));
        kept[index] = Some(segment);
      } else {
        uncached.push(segment);
      }
    }
    made = uncached;
  }
  let parts = || {
    let kept = &kept;
    let mut made = made.iter();
    (0..starts.len()).filter_map(move |index| {
      kept
        .get(index)
        .and_then(Option::as_deref)
        .or_else(|| made.next())
    })
  };
  let adler = parts()
    .map(|segment| (segment.adler, segment.len))
    .reduce(|(adler, _), (next, len)| (adler32_combine(adler, next, len), 0))
    .map_or(1, |(adler, _)| adler);
  let mut stream = Vec::with_capacity(parts().map(|segment| segment.body.len()).sum::<usize>() + 6);

  stream.extend_from_slice(&ZLIB_HEADER);
  let mut made = made.into_iter();
  for index in 0..starts.len() {
    if let Some(segment) = kept.get_mut(index).and_then(Option::take) {
      stream.extend_from_slice(&segment.body);
    } else if let Some(segment) = made.next() {
      stream.extend_from_slice(&segment.body);
    }
  }
  stream.extend_from_slice(&adler.to_be_bytes());
  stream
}

/// Raw DEFLATE of `rows` primed with the rows before, ending on a whole byte unless `last`.
fn deflate_segment(
  deflate: &mut Deflate,
  mut append: impl FnMut(Range<usize>, &mut Vec<u8>),
  batch: &mut Vec<u8>,
  primed: Range<usize>,
  rows: Range<usize>,
  row_len: usize,
  last: bool,
) -> Segment {
  let mut adler = 1;
  let batch_rows = (BATCH / row_len).max(1);

  if !primed.is_empty() {
    batch.clear();
    append(primed, batch);
    deflate.prime(batch);
  }
  for start in rows.clone().step_by(batch_rows) {
    batch.clear();
    append(start..(start + batch_rows).min(rows.end), batch);
    adler = adler32(adler, batch);
    deflate.push(batch);
  }

  Segment {
    body: deflate.finish(last),
    adler,
    len: (rows.len() * row_len) as u64,
  }
}

#[cfg(all(test, feature = "png"))]
mod tests {
  use super::compress_segmented;
  use crate::resources::deflate::Search;

  #[test]
  fn more_segments_than_rows_still_inflate() {
    let data = [9u8; 30];
    let search = Search {
      good: 4,
      lazy: 8,
      nice: 258,
      chain: 128,
    };
    let stream = compress_segmented(3, 10, search, 8, |rows, out| {
      out.extend_from_slice(&data[rows.start * 10..rows.end * 10]);
    });

    assert_eq!(fdeflate::decompress_to_vec(&stream).unwrap(), data);
  }
}

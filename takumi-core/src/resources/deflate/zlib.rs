//! zlib streams compressed a segment at a time, so the segments compress at once, as
//! [pigz](https://zlib.net/pigz/pigz.pdf) does.

use std::ops::Range;

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::resources::deflate::{Deflate, Search, WINDOW, ZLIB_HEADER, adler32, adler32_combine};

/// Bytes of rows a segment writes out and feeds the compressor at a time.
const BATCH: usize = 16 * 1024;

/// A deflated segment: its raw DEFLATE body, and the Adler-32 and length of what it holds.
struct Segment {
  body: Vec<u8>,
  adler: u32,
  len: u64,
}

/// Compresses `rows` into one zlib stream of up to `segments` primed DEFLATE segments.
pub fn compress_segmented(
  rows: usize,
  row_len: usize,
  search: Search,
  segments: usize,
  append: impl Fn(Range<usize>, &mut Vec<u8>) + Sync,
) -> Vec<u8> {
  let per_segment = rows.div_ceil(segments.max(1)).max(1);
  let starts: Vec<usize> = (0..rows).step_by(per_segment).collect();
  let last = starts.len().saturating_sub(1);
  let segment = |deflate: &mut Deflate, (index, &start): (usize, &usize)| {
    let primed = start.saturating_sub(WINDOW.div_ceil(row_len))..start;

    deflate_segment(
      deflate,
      &append,
      primed,
      start..(start + per_segment).min(rows),
      row_len,
      index == last,
    )
  };

  #[cfg(feature = "rayon")]
  let segments: Vec<Segment> = starts
    .par_iter()
    .enumerate()
    .map_init(|| Deflate::new(search), segment)
    .collect();
  #[cfg(not(feature = "rayon"))]
  let segments: Vec<Segment> = {
    let mut deflate = Deflate::new(search);

    starts
      .iter()
      .enumerate()
      .map(|start| segment(&mut deflate, start))
      .collect()
  };

  let adler = segments
    .iter()
    .map(|segment| (segment.adler, segment.len))
    .reduce(|(adler, _), (next, len)| (adler32_combine(adler, next, len), 0))
    .map_or(1, |(adler, _)| adler);
  let mut stream = Vec::with_capacity(
    segments
      .iter()
      .map(|segment| segment.body.len())
      .sum::<usize>()
      + 6,
  );

  stream.extend_from_slice(&ZLIB_HEADER);
  for segment in &segments {
    stream.extend_from_slice(&segment.body);
  }
  stream.extend_from_slice(&adler.to_be_bytes());
  stream
}

/// Raw DEFLATE of `rows` primed with the rows before, ending on a whole byte unless `last`.
fn deflate_segment(
  deflate: &mut Deflate,
  append: &impl Fn(Range<usize>, &mut Vec<u8>),
  primed: Range<usize>,
  rows: Range<usize>,
  row_len: usize,
  last: bool,
) -> Segment {
  let mut batch = Vec::new();
  let mut adler = 1;
  let batch_rows = (BATCH / row_len).max(1);

  if !primed.is_empty() {
    append(primed, &mut batch);
    deflate.prime(&batch);
  }
  for start in rows.clone().step_by(batch_rows) {
    batch.clear();
    append(start..(start + batch_rows).min(rows.end), &mut batch);
    adler = adler32(adler, &batch);
    deflate.push(&batch);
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

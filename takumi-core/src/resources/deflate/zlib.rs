//! zlib streams compressed a segment at a time, so the segments compress at once, as
//! [pigz](https://zlib.net/pigz/pigz.pdf) does.

use std::ops::Range;
#[cfg(feature = "png")]
use std::sync::Arc;

#[cfg(feature = "rayon")]
use rayon::prelude::*;

use crate::resources::{
  cache::HeapSize,
  deflate::{Deflate, Search, WINDOW, ZLIB_HEADER, adler32, adler32_combine},
};
#[cfg(feature = "png")]
use crate::{
  content_key::ContentKey,
  resources::{
    cache::Cache,
    deflate::{
      PngDeflate,
      png::{PRIME_WINDOW, SUB_PRIME_WINDOW},
    },
  },
};

/// Bytes of rows a segment writes out and feeds the compressor at a time.
const BATCH: usize = 16 * 1024;
#[cfg(feature = "png")]
const PNG_BATCH: usize = 64 * 1024;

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

#[cfg(feature = "png")]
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
  let per_segment = rows.div_ceil(segments.max(1)).max(1);
  let starts: Vec<_> = (0..rows).step_by(per_segment).collect();
  let last = starts.len().saturating_sub(1);
  let prime_rows = WINDOW.div_ceil(row_len);
  let batch_rows = BATCH.div_ceil(row_len);
  let one = |index: usize, start: usize| {
    let end = (start + per_segment).min(rows);
    let mut deflate = Deflate::new(search);
    let mut scratch = Vec::with_capacity(BATCH + row_len);
    if start > 0 {
      append(start.saturating_sub(prime_rows)..start, &mut scratch);
      deflate.prime(&scratch);
      scratch.clear();
    }
    let mut adler = 1;
    let mut len = 0;
    for batch_start in (start..end).step_by(batch_rows) {
      append(
        batch_start..(batch_start + batch_rows).min(end),
        &mut scratch,
      );
      deflate.push(&scratch);
      adler = adler32(adler, &scratch);
      len += scratch.len() as u64;
      scratch.clear();
    }
    Segment {
      body: deflate.finish(index == last),
      adler,
      len,
    }
  };

  let done: Vec<Segment> = {
    #[cfg(feature = "rayon")]
    if starts.len() > 1 {
      starts
        .into_par_iter()
        .enumerate()
        .map(|(index, start)| one(index, start))
        .collect()
    } else {
      starts
        .into_iter()
        .enumerate()
        .map(|(index, start)| one(index, start))
        .collect()
    }
    #[cfg(not(feature = "rayon"))]
    {
      starts
        .into_iter()
        .enumerate()
        .map(|(index, start)| one(index, start))
        .collect()
    }
  };

  let body_len: usize = done.iter().map(|s| s.body.len()).sum();
  let mut stream = Vec::with_capacity(ZLIB_HEADER.len() + body_len + 4);
  stream.extend_from_slice(&ZLIB_HEADER);
  let mut adler = 1;
  for segment in &done {
    stream.extend_from_slice(&segment.body);
    adler = adler32_combine(adler, segment.adler, segment.len);
  }
  stream.extend_from_slice(&adler.to_be_bytes());
  stream
}

#[cfg(feature = "png")]
struct Lease<'a>(Option<PngDeflate>, Option<&'a Cache>);

#[cfg(feature = "png")]
impl Lease<'_> {
  fn get_or_init(&mut self, search: Search) -> &mut PngDeflate {
    let cache = self.1;
    self.0.get_or_insert_with(|| {
      let mut d = cache
        .and_then(|c| c.png_segment_pool().take_deflate(search))
        .unwrap_or_else(|| PngDeflate::new(search));
      d.prepare_tables();
      d
    })
  }
}

#[cfg(feature = "png")]
impl Drop for Lease<'_> {
  fn drop(&mut self) {
    if let (Some(deflate), Some(cache)) = (self.0.take(), self.1) {
      cache.png_segment_pool().put_deflate(deflate);
    }
  }
}

#[cfg(feature = "png")]
struct SegmentJob {
  primed: Range<usize>,
  rows: Range<usize>,
  row_len: usize,
  last: bool,
}

#[cfg(feature = "png")]
fn prime_rows_for(search: Search, row_len: usize) -> usize {
  let prime_window = if search.chain == 0 {
    0
  } else if search.nice <= 8 {
    SUB_PRIME_WINDOW
  } else {
    PRIME_WINDOW
  };
  if prime_window == 0 {
    0
  } else {
    prime_window.div_ceil(row_len)
  }
}

#[cfg(feature = "png")]
#[inline(always)]
fn lookup_segment(
  reuse: Option<&SegmentCache<'_>>,
  job: &SegmentJob,
) -> (Option<Arc<Segment>>, Option<ContentKey>) {
  let Some(reuse) = reuse else {
    return (None, None);
  };
  let pool = reuse.cache.png_segment_pool();
  let sample = (reuse.key)(true, job.primed.clone(), job.rows.clone(), job.last);
  let Some(key) = pool
    .saw_sample(sample)
    .then(|| (reuse.key)(false, job.primed.clone(), job.rows.clone(), job.last))
  else {
    return (None, None);
  };
  if let Some(hit) = pool.get(key) {
    return (Some(hit), None);
  }
  // A first full sight only marks the key so a one-off body stays out of the pool.
  (None, pool.seen(key).then_some(key))
}

#[cfg(feature = "png")]
#[inline(never)]
pub(crate) fn compress_segments<S: Default>(
  rows: usize,
  row_len: usize,
  search: Search,
  segments: usize,
  reuse: Option<SegmentCache<'_>>,
  scratch: Option<&Cache>,
  append: impl Fn(Range<usize>, &mut Vec<u8>, &mut S) + Sync,
) -> Vec<u8> {
  let per_segment = rows.div_ceil(segments.max(1)).max(1);
  let count = rows.div_ceil(per_segment);
  let prime_rows = prime_rows_for(search, row_len);
  let job = |index: usize| {
    let start = index * per_segment;
    SegmentJob {
      primed: start.saturating_sub(prime_rows)..start,
      rows: start..(start + per_segment).min(rows),
      row_len,
      last: index + 1 == count,
    }
  };

  #[cfg(feature = "rayon")]
  if count > 1 {
    let mut kept = Vec::with_capacity(count);
    let mut todo = Vec::with_capacity(count);
    for index in 0..count {
      let (cached, admit) = lookup_segment(reuse.as_ref(), &job(index));
      if cached.is_none() {
        todo.push((index, admit));
      }
      kept.push(cached);
    }

    let encode = |(deflate, batch, state): &mut (Lease<'_>, Vec<u8>, S),
                  &(index, _): &(usize, Option<ContentKey>)| {
      deflate_png_segment(
        deflate.get_or_init(search),
        batch,
        &mut |r, out| append(r, out, state),
        job(index),
      )
    };
    let init = || (Lease(None, scratch), Vec::new(), S::default());
    let made: Vec<Segment> = if todo.len() > 1 {
      todo.par_iter().map_init(init, encode).collect()
    } else {
      let mut state = init();
      todo.iter().map(|item| encode(&mut state, item)).collect()
    };

    let mut uncached: Vec<Option<Segment>> = (0..count).map(|_| None).collect();
    for ((index, admit), segment) in todo.into_iter().zip(made) {
      if let (Some(reuse), Some(key)) = (&reuse, admit) {
        let segment = Arc::new(segment);
        reuse
          .cache
          .png_segment_pool()
          .insert(key, Arc::clone(&segment));
        kept[index] = Some(segment);
      } else {
        uncached[index] = Some(segment);
      }
    }

    let seg = |i: usize| kept[i].as_deref().or(uncached[i].as_ref());
    let mut adler = 1;
    let mut first = true;
    let mut body_len = ZLIB_HEADER.len() + 4;
    for index in 0..count {
      if let Some(segment) = seg(index) {
        adler = if first {
          first = false;
          segment.adler
        } else {
          adler32_combine(adler, segment.adler, segment.len)
        };
        body_len += segment.body.len();
      }
    }
    let mut stream = Vec::with_capacity(body_len);
    stream.extend_from_slice(&ZLIB_HEADER);
    for index in 0..count {
      if let Some(segment) = seg(index) {
        stream.extend_from_slice(&segment.body);
      }
    }
    stream.extend_from_slice(&adler.to_be_bytes());
    return stream;
  }

  let mut lease = Lease(None, scratch);
  let mut batch = Vec::new();
  let mut state = S::default();
  let mut stream = Vec::with_capacity(ZLIB_HEADER.len() + 64);
  stream.extend_from_slice(&ZLIB_HEADER);
  let mut adler = 1;
  let mut first = true;

  for index in 0..count {
    let seg_job = job(index);
    let (cached, admit) = lookup_segment(reuse.as_ref(), &seg_job);
    let mut append_seg = |segment: &Segment| {
      stream.extend_from_slice(&segment.body);
      adler = if first {
        first = false;
        segment.adler
      } else {
        adler32_combine(adler, segment.adler, segment.len)
      };
    };

    if let Some(segment) = cached {
      append_seg(&segment);
    } else {
      let segment = deflate_png_segment(
        lease.get_or_init(search),
        &mut batch,
        &mut |r, out| append(r, out, &mut state),
        seg_job,
      );
      append_seg(&segment);
      if let (Some(reuse), Some(key)) = (&reuse, admit) {
        reuse
          .cache
          .png_segment_pool()
          .insert(key, Arc::new(segment));
      }
    }
  }

  stream.extend_from_slice(&adler.to_be_bytes());
  stream
}

#[cfg(feature = "png")]
#[inline(never)]
fn deflate_png_segment(
  deflate: &mut PngDeflate,
  batch: &mut Vec<u8>,
  append: &mut dyn FnMut(Range<usize>, &mut Vec<u8>),
  job: SegmentJob,
) -> Segment {
  deflate.row_len = job.row_len;
  let mut adler = 1;
  let batch_rows = (PNG_BATCH / job.row_len).max(1);

  if !job.primed.is_empty() {
    batch.clear();
    append(job.primed, batch);
    deflate.prime(batch);
  }
  for start in job.rows.clone().step_by(batch_rows) {
    batch.clear();
    append(start..(start + batch_rows).min(job.rows.end), batch);
    deflate.push(batch);
    adler = adler32(adler, batch);
  }

  Segment {
    body: deflate.finish(job.last),
    adler,
    len: (job.rows.len() * job.row_len) as u64,
  }
}

#[cfg(all(test, feature = "png"))]
mod tests {
  use super::*;

  #[test]
  fn more_segments_than_rows_still_inflate() {
    let data = [9u8; 30];
    let search = Search {
      good: 3,
      lazy: 0,
      nice: 16,
      chain: 2,
    };
    let stream = compress_segments::<()>(3, 10, search, 8, None, None, |rows, out, _| {
      out.extend_from_slice(&data[rows.start * 10..rows.end * 10]);
    });
    assert_eq!(fdeflate::decompress_to_vec(&stream).unwrap(), data);
  }
}

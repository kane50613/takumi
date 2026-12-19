//! Values built from zlib streams, which a build without `zlib` leaves its host to deflate.

use std::{mem::take, vec::IntoIter};

use thiserror::Error;

#[cfg(feature = "zlib")]
use crate::resources::png_encoder::compress;

/// Data deflated into a zlib stream at a zlib compression `level`.
#[derive(Debug, PartialEq, Eq)]
pub struct Deflate {
  /// The data to deflate.
  pub data: Vec<u8>,
  /// The zlib level, from 0 to 9, that a host deflating with zlib uses.
  pub level: u8,
}

/// Why the streams a host deflated cannot finish a [`Deflating`].
#[derive(Error, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeflateError {
  /// Not one stream for each data.
  #[error("expected {expected} deflated streams, got {actual}")]
  Count {
    /// The data deflated.
    expected: usize,
    /// The streams given.
    actual: usize,
  },
  /// A stream longer than its data deflates to.
  #[error("a deflated stream of {len} bytes is longer than the {max} bytes its data deflates to")]
  TooLong {
    /// The stream's length.
    len: usize,
    /// The most bytes its data deflates to.
    max: usize,
  },
  /// A stream that is not a zlib stream.
  #[error("a deflated stream does not start with a zlib header")]
  NotZlib,
}

/// How a [`Deflating`] finishes from its streams, taking one for each of its data in order.
type Finish<T> = Box<dyn FnOnce(&mut IntoIter<Vec<u8>>) -> T + Send>;

/// A value finished from the zlib streams of the data it deflates. A build with `zlib` deflates
/// as it encodes, so its values deflate nothing and finish at once.
pub struct Deflating<T> {
  needs: Vec<Deflate>,
  /// The length of each data deflated, which bounds its stream.
  lens: Vec<usize>,
  finish: Finish<T>,
}

impl<T: Send + 'static> Deflating<T> {
  /// `value`, which deflates nothing.
  pub fn ready(value: T) -> Self {
    Self {
      needs: Vec::new(),
      lens: Vec::new(),
      finish: Box::new(|_| value),
    }
  }

  /// This value passed through `map` once it finishes.
  pub fn map<U: Send + 'static>(self, map: impl FnOnce(T) -> U + Send + 'static) -> Deflating<U> {
    let finish = self.finish;

    Deflating {
      needs: self.needs,
      lens: self.lens,
      finish: Box::new(move |streams| map(finish(streams))),
    }
  }

  /// Every one of `values`, deflating their data in order.
  pub fn all(values: impl IntoIterator<Item = Self>) -> Deflating<Vec<T>> {
    let mut needs = Vec::new();
    let mut lens = Vec::new();
    let mut finishes = Vec::new();

    for value in values {
      needs.extend(value.needs);
      lens.extend(value.lens);
      finishes.push(value.finish);
    }

    Deflating {
      needs,
      lens,
      finish: Box::new(move |streams| finishes.into_iter().map(|finish| finish(streams)).collect()),
    }
  }

  /// The value, which a build with `zlib` deflated as it encoded, since only a build without it
  /// makes a value that deflates data.
  #[cfg(feature = "zlib")]
  pub fn into_ready(self) -> T {
    (self.finish)(&mut Vec::new().into_iter())
  }

  /// The value when it deflates nothing, and otherwise itself.
  pub fn try_ready(self) -> Result<T, Self> {
    if self.is_ready() {
      Ok((self.finish)(&mut Vec::new().into_iter()))
    } else {
      Err(self)
    }
  }

  /// Whether the value deflates nothing, so it finishes from no streams.
  pub fn is_ready(&self) -> bool {
    self.lens.is_empty()
  }

  /// The data to deflate, in the order [`Self::finish`] takes their streams, which it no longer
  /// holds.
  pub fn take_needs(&mut self) -> Vec<Deflate> {
    take(&mut self.needs)
  }

  /// The value, from a zlib stream of each data in order, as long as its data can deflate to.
  pub fn finish(self, streams: Vec<Vec<u8>>) -> Result<T, DeflateError> {
    if streams.len() != self.lens.len() {
      return Err(DeflateError::Count {
        expected: self.lens.len(),
        actual: streams.len(),
      });
    }

    for (stream, &len) in streams.iter().zip(&self.lens) {
      let max = max_deflated_len(len);

      if stream.len() > max {
        return Err(DeflateError::TooLong {
          len: stream.len(),
          max,
        });
      }
      if !is_zlib_header(stream) {
        return Err(DeflateError::NotZlib);
      }
    }

    Ok((self.finish)(&mut streams.into_iter()))
  }
}

impl Deflating<Vec<u8>> {
  /// The zlib stream `deflate` deflates to, which a build with `zlib` deflates at once, so
  /// [`Self::into_ready`] holds the stream.
  pub fn stream(deflate: Deflate) -> Self {
    #[cfg(feature = "zlib")]
    if let Ok(stream) = compress(&deflate.data, u32::from(deflate.level)) {
      return Self::ready(stream);
    }

    Self {
      lens: vec![deflate.data.len()],
      needs: vec![deflate],
      finish: Box::new(|streams| streams.next().unwrap_or_default()),
    }
  }
}

/// The most bytes `len` bytes of data deflate to in a zlib stream: zlib-ng's `compressBound`, the
/// loosest bound of the deflaters a host runs, since its quick strategy writes no stored blocks.
/// <https://github.com/zlib-ng/zlib-ng/blob/develop/compress.c>
fn max_deflated_len(len: usize) -> usize {
  len.saturating_add(len.div_ceil(8)).saturating_add(11)
}

/// Whether `stream` starts with a zlib header for DEFLATE without a preset dictionary.
/// <https://www.rfc-editor.org/rfc/rfc1950#section-2.2>
fn is_zlib_header(stream: &[u8]) -> bool {
  let [method, flags, ..] = *stream else {
    return false;
  };

  method & 0x0F == 8
    && method >> 4 <= 7
    && flags & 0x20 == 0
    && (u16::from(method) << 8 | u16::from(flags)).is_multiple_of(31)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(feature = "zlib")]
  #[test]
  fn a_zlib_build_deflates_a_stream_at_once() {
    use zlib_rs::{InflateConfig, ReturnCode, decompress_slice};

    for data in [Vec::new(), b"takumi".repeat(5000)] {
      let stream = Deflating::stream(Deflate {
        data: data.clone(),
        level: 6,
      })
      .into_ready();
      let mut inflated = vec![0; data.len()];
      let (inflated, code) = decompress_slice(&mut inflated, &stream, InflateConfig::default());

      assert_eq!(code, ReturnCode::Ok);
      assert_eq!(inflated, data.as_slice());
    }
  }

  /// A value finished from one stream, as an image's data is.
  fn one_stream(len: usize) -> Deflating<Vec<u8>> {
    Deflating {
      needs: vec![Deflate {
        data: vec![0; len],
        level: 6,
      }],
      lens: vec![len],
      finish: Box::new(|streams| streams.next().unwrap_or_default()),
    }
  }

  const STREAM: [u8; 8] = [0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01];

  #[test]
  fn values_finish_in_the_order_they_deflate() {
    let mut all = Deflating::all([
      one_stream(1),
      Deflating::ready(b"ready".to_vec()),
      one_stream(2),
    ])
    .map(|parts| parts.concat());
    let needs = all.take_needs();
    let second = [&STREAM[..], b"!"].concat();

    assert_eq!(needs.len(), 2);
    assert_eq!(needs[1].data.len(), 2);
    assert_eq!(
      all.finish(vec![STREAM.to_vec(), second.clone()]).unwrap(),
      [&STREAM[..], b"ready", &second].concat()
    );
  }

  #[test]
  fn a_ready_value_finishes_from_no_streams() {
    let ready = Deflating::ready(7);

    assert!(ready.is_ready());
    assert_eq!(ready.finish(Vec::new()), Ok(7));
  }

  #[test]
  fn streams_that_do_not_fit_their_data_reject() {
    assert_eq!(
      one_stream(1).finish(Vec::new()).unwrap_err(),
      DeflateError::Count {
        expected: 1,
        actual: 0
      }
    );
    assert_eq!(
      one_stream(0).finish(vec![vec![0x78; 12]]).unwrap_err(),
      DeflateError::TooLong { len: 12, max: 11 }
    );
    assert_eq!(
      one_stream(8).finish(vec![vec![0x1F, 0x8B]]).unwrap_err(),
      DeflateError::NotZlib
    );
  }
}

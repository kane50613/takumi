//! Content streams and compression.

use std::cell::RefCell;
#[cfg(feature = "rayon")]
use std::collections::VecDeque;
use std::mem::replace;
#[cfg(feature = "rayon")]
use std::mem::take;
#[cfg(feature = "rayon")]
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use pdf_writer::Chunk;
use takumi_core::{
  geometry::Rect,
  resources::deflate::{Deflate, Search, ZLIB_HEADER, adler32},
  style::Affine,
};

use crate::writer::{
  configure::ValidationError, resource::ResourceDictionary, serialize::SerializeContext,
  surface::Surface,
};

#[derive(Debug, Default, Hash, Eq, PartialEq)]
pub struct Stream {
  pub(crate) content: Vec<u8>,
  pub(crate) bbox: Rect<f32>,
  // Every object that uses a stream must forward its validation errors to `SerializeContext`.
  pub(crate) validation_errors: Vec<ValidationError>,
  pub(crate) resource_dictionary: ResourceDictionary,
  pub(crate) uses_mask: bool,
}

impl Stream {
  pub(crate) fn register_errors(&self, sc: &mut SerializeContext) {
    for error in self.validation_errors.iter().cloned() {
      sc.register_validation_error(error);
    }
  }

  pub(crate) fn draw(sc: &mut SerializeContext, draw: impl FnOnce(&mut Surface)) -> Self {
    let mut stream = Self::default();
    let mut surface = Surface::new(sc, Affine::IDENTITY, true, None, &mut stream);
    draw(&mut surface);
    surface.finish();
    stream
  }
}

impl SerializeContext<'_> {
  /// Writes `header` as a stream object of `content` deflated. The first page goes out at once, so
  /// that a writer has something to send while the rest is laid out.
  pub(crate) fn deflated(&mut self, header: Chunk, content: Vec<u8>) {
    #[cfg(feature = "rayon")]
    if !self.page_infos().is_empty() {
      return self.output.wait_for(header, content);
    }
    let data = self.compress(&content);
    self.output.stream(header, &data);
  }

  pub(super) fn compress(&mut self, data: &[u8]) -> Vec<u8> {
    deflate_encode(data)
  }
}

thread_local! {
  static COMPRESSOR: RefCell<Option<Compressor>> = const { RefCell::new(None) };
}

pub(crate) fn deflate_encode(data: &[u8]) -> Vec<u8> {
  let mut compressor = Compressor::take();
  let encoded = compressor.complete(data);
  compressor.recycle();
  encoded
}

/// Compresses one zlib stream after another.
pub(super) struct Compressor {
  deflate: Deflate,
  adler: u32,
}

impl Compressor {
  /// Target size for a batch of pages or a segment of an object stream.
  pub(super) const BATCH: usize = 1 << 16;

  /// About zlib's level 6 in time and size.
  pub(super) const SEARCH: Search = Search {
    good: 4,
    lazy: 12,
    nice: 64,
    chain: 64,
  };

  pub(super) fn new() -> Self {
    Self {
      deflate: Deflate::new(Self::SEARCH),
      adler: 1,
    }
  }

  pub(super) fn take() -> Self {
    COMPRESSOR
      .with(|slot| slot.borrow_mut().take())
      .unwrap_or_else(Self::new)
  }

  pub(super) fn recycle(self) {
    let _ = COMPRESSOR.try_with(|slot| {
      let mut slot = slot.borrow_mut();
      if slot.is_none() {
        *slot = Some(self);
      }
    });
  }

  pub(super) fn push(&mut self, input: &[u8]) {
    self.adler = adler32(self.adler, input);
    self.deflate.push(input);
  }

  pub(super) fn complete(&mut self, tail: &[u8]) -> Vec<u8> {
    self.push(tail);

    let body = self.deflate.finish(true);
    let adler = replace(&mut self.adler, 1);

    [&ZLIB_HEADER[..], &body, &adler.to_be_bytes()].concat()
  }
}

/// The objects behind a stream that other threads still deflate, in the order of the file.
#[cfg(feature = "rayon")]
#[derive(Default)]
pub(super) struct Waiting {
  objects: VecDeque<(Chunk, Option<Arc<Deflating>>)>,
  /// The undeflated bytes of `objects`.
  size: usize,
  /// The streams no thread was told about yet, and their bytes.
  batch: Vec<Arc<Deflating>>,
  batch_size: usize,
  idle: Arc<Mutex<Vec<Compressor>>>,
}

#[cfg(feature = "rayon")]
impl Waiting {
  /// The undeflated bytes that wait at most, so a long document takes no more memory than a short one.
  const CAPACITY: usize = 1 << 20;

  pub(super) fn is_empty(&self) -> bool {
    self.objects.is_empty()
  }

  /// Whether the next object has to be written, or can be without a wait.
  pub(super) fn is_due(&self) -> bool {
    self.size > Self::CAPACITY
      || self.objects.front().is_some_and(|(_, job)| {
        job
          .as_ref()
          .is_none_or(|job| matches!(*lock(&job.state), DeflatingState::Done(_)))
      })
  }

  pub(super) fn object(&mut self, object: Chunk) {
    self.objects.push_back((object, None));
  }

  pub(super) fn stream(&mut self, header: Chunk, content: Vec<u8>) {
    self.size += content.len();
    let job = Arc::new(Deflating {
      len: content.len(),
      state: Mutex::new(DeflatingState::Queued(content)),
      done: Condvar::new(),
    });
    self.batch_size += job.len;
    self.batch.push(job.clone());
    self.objects.push_back((header, Some(job)));
    if self.batch_size >= Compressor::BATCH {
      self.batch_size = 0;
      let batch = take(&mut self.batch);
      let idle = self.idle.clone();
      rayon::spawn(move || {
        for job in batch {
          job.run(&idle);
        }
      });
    }
  }

  /// The next object in the file, with its data if it is a stream.
  pub(super) fn next(&mut self) -> Option<(Chunk, Option<Vec<u8>>)> {
    let (object, job) = self.objects.pop_front()?;
    let data = job.map(|job| {
      self.size -= job.len;
      job.finish(&self.idle)
    });
    Some((object, data))
  }
}

#[cfg(feature = "rayon")]
struct Deflating {
  len: usize,
  state: Mutex<DeflatingState>,
  done: Condvar,
}

#[cfg(feature = "rayon")]
enum DeflatingState {
  Queued(Vec<u8>),
  Running,
  Done(Vec<u8>),
}

#[cfg(feature = "rayon")]
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(feature = "rayon")]
impl Deflating {
  /// Deflates the content unless another thread has begun to.
  fn run(&self, idle: &Mutex<Vec<Compressor>>) {
    let content = {
      let mut state = lock(&self.state);
      let DeflatingState::Queued(content) = &mut *state else {
        return;
      };
      let content = take(content);
      *state = DeflatingState::Running;
      content
    };
    let mut compressor = lock(idle).pop().unwrap_or_else(Compressor::new);
    let data = compressor.complete(&content);
    lock(idle).push(compressor);
    *lock(&self.state) = DeflatingState::Done(data);
    self.done.notify_one();
  }

  /// The deflated content. A caller that comes before any worker does the work itself, so a busy
  /// pool never holds up a document.
  fn finish(&self, idle: &Mutex<Vec<Compressor>>) -> Vec<u8> {
    self.run(idle);
    let mut state = lock(&self.state);
    loop {
      if let DeflatingState::Done(data) = &mut *state {
        return take(data);
      }
      state = self
        .done
        .wait(state)
        .unwrap_or_else(PoisonError::into_inner);
    }
  }
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "rayon")]
  use pdf_writer::Ref;

  use super::*;

  #[test]
  fn unwind_after_partial_push_does_not_pollute_next_stream() {
    let _ = deflate_encode(b"seed thread-local compressor");

    let unwound = std::panic::catch_unwind(|| {
      let mut compressor = Compressor::take();
      compressor.push(b"partial stream before unwind");
      panic!("simulated unwind before complete");
    });
    assert!(unwound.is_err());

    let payload = b"clean stream after unwind";
    let encoded = deflate_encode(payload);
    assert_eq!(fdeflate::decompress_to_vec(&encoded).unwrap(), payload);
  }

  #[cfg(feature = "rayon")]
  #[test]
  fn streams_leave_in_order_while_every_thread_is_busy() {
    let gate = Arc::new(Mutex::new(()));
    let closed = lock(&gate);
    for _ in 0..rayon::current_num_threads() {
      let gate = gate.clone();
      rayon::spawn(move || drop(lock(&gate)));
    }

    let mut waiting = Waiting::default();
    let contents: Vec<Vec<u8>> = (0..40u8).map(|n| vec![n; 10_000]).collect();
    for content in &contents {
      let mut chunk = Chunk::new();
      chunk.stream(Ref::new(1), &[]);
      waiting.stream(chunk, content.clone());
    }
    waiting.object(Chunk::new());

    for content in &contents {
      let data = waiting.next().and_then(|(_, data)| data).unwrap();
      assert_eq!(&fdeflate::decompress_to_vec(&data).unwrap(), content);
    }
    assert!(matches!(waiting.next(), Some((_, None))));
    assert!(waiting.next().is_none());
    drop(closed);
  }
}

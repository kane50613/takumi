//! Content streams and compression.

#[cfg(feature = "rayon")]
use std::collections::VecDeque;
use std::mem::take;
#[cfg(feature = "rayon")]
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use pdf_writer::Chunk;
use takumi_core::{geometry::Rect, style::Affine};
use zlib_rs::{Deflate, DeflateConfig, DeflateFlush, Status, compress_bound};

use crate::writer::{
  configure::ValidationError, content::ContentBuilder, resource::ResourceDictionary,
  serialize::SerializeContext, surface::Surface,
};

#[derive(Debug, Hash, Eq, PartialEq)]
pub struct Stream {
  pub(crate) content: Vec<u8>,
  pub(crate) bbox: Rect<f32>,
  // Important: Each object that uses a stream must ensure to pass on the validation
  // errors to the `SerializeContext` at some point. Currently, only `Mask`,
  // `TilingPattern`, `InternalPage` and `XObject` require that.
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
  pub(crate) fn new(
    content: Vec<u8>,
    bbox: Rect<f32>,
    validation_errors: Vec<ValidationError>,
    resource_dictionary: ResourceDictionary,
    uses_mask: bool,
  ) -> Self {
    Self {
      content,
      bbox,
      validation_errors,
      resource_dictionary,
      uses_mask,
    }
  }

  pub(crate) fn is_empty(&self) -> bool {
    self.content.is_empty()
  }

  pub(crate) fn empty() -> Self {
    Self {
      content: vec![],
      bbox: Rect::default(),
      validation_errors: vec![],
      resource_dictionary: ResourceDictionary::default(),
      uses_mask: false,
    }
  }
}

impl Stream {
  pub(crate) fn draw(sc: &mut SerializeContext, draw: impl FnOnce(&mut Surface)) -> Self {
    let mut stream = Self::empty();
    let root = ContentBuilder::new(Affine::IDENTITY, true, sc);
    let mut surface = Surface::new(sc, root, None, &mut stream);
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
    self.compressor().complete(data)
  }

  pub(super) fn compressor(&mut self) -> &mut Compressor {
    match &mut self.compressor {
      Some(state) => {
        state.deflate.reset();
        state
      }
      slot @ None => slot.insert(Compressor::new()),
    }
  }
}

pub(crate) fn deflate_encode(data: &[u8]) -> Vec<u8> {
  Compressor::new().complete(data)
}

pub(super) struct Compressor {
  deflate: Deflate,
  encoded: Vec<u8>,
}

impl Compressor {
  pub(super) fn new() -> Self {
    Self {
      deflate: Deflate::new_with_config(DeflateConfig::new(6)),
      encoded: Vec::new(),
    }
  }

  pub(super) fn push(&mut self, input: &[u8]) {
    self.encode(input, DeflateFlush::NoFlush);
  }

  pub(super) fn complete(&mut self, tail: &[u8]) -> Vec<u8> {
    self.encode(tail, DeflateFlush::Finish);
    self.encoded.truncate(self.deflate.total_out() as usize);
    take(&mut self.encoded)
  }

  fn encode(&mut self, mut input: &[u8], flush: DeflateFlush) {
    let deflate = &mut self.deflate;
    // Deflate writes straight into the returned allocation. Keep its spare
    // output across rows until Finish, including when a row emits no bytes.
    if self.encoded.is_empty() {
      self
        .encoded
        .resize(compress_bound(input.len().min(32 * 1024)), 0);
    }
    loop {
      let written = deflate.total_out() as usize;
      if written == self.encoded.len() {
        self.encoded.reserve(1);
        self.encoded.resize(self.encoded.capacity(), 0);
      }
      let read = deflate.total_in();
      let status = deflate.compress(input, &mut self.encoded[written..], flush);
      input = &input[(deflate.total_in() - read) as usize..];
      if !matches!(status, Ok(Status::Ok)) || (flush == DeflateFlush::NoFlush && input.is_empty()) {
        break;
      }
    }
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
  /// Waking a thread costs more than deflating a short page, so pages go out together. A document
  /// smaller than this stays on its own thread.
  const BATCH: usize = 1 << 16;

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
    if self.batch_size >= Self::BATCH {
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
    compressor.deflate.reset();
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

#[cfg(all(test, feature = "rayon"))]
mod tests {
  use pdf_writer::Ref;
  use zlib_rs::{InflateConfig, decompress_slice};

  use super::*;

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
      let mut inflated = vec![0; content.len()];
      let (inflated, _) = decompress_slice(&mut inflated, &data, InflateConfig::default());
      assert_eq!(inflated, content);
    }
    assert!(matches!(waiting.next(), Some((_, None))));
    assert!(waiting.next().is_none());
    drop(closed);
  }
}

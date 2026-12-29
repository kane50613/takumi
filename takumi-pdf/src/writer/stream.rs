//! Content streams and compression.

use std::mem::take;
use takumi_core::{geometry::Rect, style::Affine};
use zlib_rs::{Deflate, DeflateConfig, DeflateFlush, Status, compress_bound};

use crate::writer::{
  configure::ValidationError, content::ContentBuilder, resource::ResourceDictionary,
  serialize::SerializeContext, surface::Surface,
};

/// A stream.
///
/// See the module description for an explanation of its purpose.
// The only reason we implement clone for this type is that in some cases,
// we might need to clone a pattern (including its stream)
#[derive(Debug, Hash, Eq, PartialEq, Clone)]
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

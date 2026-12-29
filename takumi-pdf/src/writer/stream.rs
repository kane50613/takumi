//! Drawing to a non-page context.
//!
//! In 90% of the cases, you will not have to use streams. In most cases,
//! all you need to do when using this crate is to first construct a document,
//! and then add new pages to the document and use the [`Page::surface`] method to get
//! access to the drawing context. However, there are cases when you don't want to
//! draw on the main page surface, but instead you want to create a "sub-surface"
//! where you can draw independently of the main page contents. This is what streams
//! are there for. Currently, there are only two situations where you need to do that:
//!
//! - When using masks and defining the contents of the mask.
//! - When using a pattern fill or stroke and defining the contents of the pattern.
//!
//! If you want to do any of the two above, you need to call the [`Surface::stream_builder`] method
//! of the current surface. The stream builder represents a kind of sub-context that is
//! independent of the main surface you are working with. Once you have a stream builder, you
//! can once again invoke the [`StreamBuilder::surface`] method, and use this new surface to define the contents
//! of your mask/pattern. In the end, you can call [`StreamBuilder::finish`] which will return a [`Stream`] object.
//! This [`Stream`] object contains the encoded instructions of the mask/pattern, which you can
//! then use to create new [`Pattern`]/[`Mask`] objects.
//!
//! [`Page::surface`]: crate::writer::page::Page::surface
//! [`Surface::stream_builder`]: crate::writer::surface::Surface::stream_builder
//! [`Pattern`]: crate::writer::graphics::paint::Pattern
//! [`Mask`]: crate::writer::graphics::mask::Mask

use std::mem::take;
use takumi_core::{geometry::Rect, style::Affine};
use zlib_rs::{Deflate, DeflateConfig, DeflateFlush, Status};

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

/// A builder to create streams.
pub struct StreamBuilder<'a, 'w> {
  sc: &'a mut SerializeContext<'w>,
  stream: Stream,
}

impl<'a, 'w> StreamBuilder<'a, 'w> {
  pub(crate) fn new(sc: &'a mut SerializeContext<'w>) -> Self {
    Self {
      sc,
      stream: Stream::empty(),
    }
  }

  /// Get the surface of the stream builder.
  pub fn surface(&mut self) -> Surface<'_, 'w> {
    // Stream builders cannot have any tags since we always pass a dummy
    // identifier. Only main page content streams can have one.
    let finish_fn = Box::new(|stream, _| {
      self.stream = stream;
    });

    Surface::new(
      self.sc,
      ContentBuilder::new(Affine::IDENTITY, true, self.sc),
      None,
      finish_fn,
    )
  }

  /// Turn the stream builder into a stream.
  pub fn finish(self) -> Stream {
    self.stream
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
  scratch: Box<[u8]>,
  encoded: Vec<u8>,
}

impl Compressor {
  pub(super) fn new() -> Self {
    Self {
      deflate: Deflate::new_with_config(DeflateConfig::new(6)),
      scratch: vec![0; 32 * 1024].into_boxed_slice(),
      encoded: Vec::new(),
    }
  }

  pub(super) fn push(&mut self, input: &[u8]) {
    self.encode(input, DeflateFlush::NoFlush);
  }

  pub(super) fn complete(&mut self, tail: &[u8]) -> Vec<u8> {
    self.encode(tail, DeflateFlush::Finish);
    take(&mut self.encoded)
  }

  fn encode(&mut self, mut input: &[u8], flush: DeflateFlush) {
    let deflate = &mut self.deflate;
    let chunk = &mut self.scratch;
    loop {
      let (read, written) = (deflate.total_in(), deflate.total_out());
      let status = deflate.compress(input, chunk, flush);
      self
        .encoded
        .extend_from_slice(&chunk[..(deflate.total_out() - written) as usize]);
      input = &input[(deflate.total_in() - read) as usize..];
      if !matches!(status, Ok(Status::Ok)) || (flush == DeflateFlush::NoFlush && input.is_empty()) {
        break;
      }
    }
  }
}

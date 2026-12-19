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

use std::{borrow::Cow, ops::DerefMut};

#[cfg(feature = "zlib")]
use flate2::{Compression, write::ZlibEncoder};
#[cfg(feature = "images")]
use pdf_writer::Finish;
use pdf_writer::{Dict, Name};
#[cfg(not(feature = "zlib"))]
use takumi_core::resources::deflate::Deflate;
use takumi_core::resources::deflate::Deflating;
use takumi_core::{geometry::Rect, style::Affine};

use crate::writer::{
  chunk_container::ChunkContainer,
  configure::ValidationError,
  content::ContentBuilder,
  resource::{ResourceDictionary, ResourceDictionaryBuilder},
  serialize::SerializeContext,
  surface::Surface,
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
      resource_dictionary: ResourceDictionaryBuilder::new().finish(),
      uses_mask: false,
    }
  }
}

/// A builder to create streams.
pub struct StreamBuilder<'a> {
  sc: &'a mut SerializeContext,
  chunk_container: &'a mut ChunkContainer,
  stream: Stream,
}

impl<'a> StreamBuilder<'a> {
  pub(crate) fn new(sc: &'a mut SerializeContext, chunk_container: &'a mut ChunkContainer) -> Self {
    Self {
      sc,
      chunk_container,
      stream: Stream::empty(),
    }
  }

  /// Get the surface of the stream builder.
  pub fn surface(&mut self) -> Surface<'_> {
    // Stream builders cannot have any tags since we always pass a dummy
    // identifier. Only main page content streams can have one.
    let finish_fn = Box::new(|stream, _| {
      self.stream = stream;
    });

    Surface::new(
      self.sc,
      self.chunk_container,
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

/// A PDF stream filter.
#[derive(Debug, Copy, Clone)]
enum StreamFilter {
  Flate,
  #[cfg(feature = "images")]
  Dct,
}

impl StreamFilter {
  pub(crate) fn to_name(self) -> Name<'static> {
    match self {
      Self::Flate => Name(b"FlateDecode"),
      #[cfg(feature = "images")]
      Self::Dct => Name(b"DCTDecode"),
    }
  }
}

/// A stream filter together with the `/DecodeParms` entry it needs.
#[derive(Debug, Copy, Clone)]
struct Filter {
  kind: StreamFilter,
  #[cfg(feature = "images")]
  decode_params: Option<DecodeParams>,
}

impl Filter {
  fn new(kind: StreamFilter) -> Self {
    Self {
      kind,
      #[cfg(feature = "images")]
      decode_params: None,
    }
  }

  #[cfg(feature = "images")]
  fn with_decode_params(mut self, decode_params: DecodeParams) -> Self {
    self.decode_params = Some(decode_params);
    self
  }
}

#[cfg(feature = "images")]
#[derive(Debug, Copy, Clone)]
enum DecodeParams {
  PngPredictor {
    colors: i32,
    bits_per_component: i32,
    columns: i32,
  },
}

#[cfg(feature = "images")]
impl DecodeParams {
  fn write(self, mut dict: Dict<'_>) {
    match self {
      Self::PngPredictor {
        colors,
        bits_per_component,
        columns,
      } => {
        dict.pair(Name(b"Predictor"), 15);
        dict.pair(Name(b"Colors"), colors);
        dict.pair(Name(b"BitsPerComponent"), bits_per_component);
        dict.pair(Name(b"Columns"), columns);
      }
    }

    dict.finish();
  }
}

pub(crate) struct FilterStream<'a> {
  content: Cow<'a, [u8]>,
  filter: Option<Filter>,
}

impl FilterStream<'static> {
  /// `content` deflated.
  pub(crate) fn deflate<'c>(content: impl Into<Cow<'c, [u8]>>) -> Deflating<Self> {
    deflated(content.into())
      .map(|data| Self::filtered(Cow::Owned(data), Filter::new(StreamFilter::Flate)))
  }

  /// `content` deflated, or as it is when deflating saves under a quarter of it.
  pub(crate) fn new_auto_compressed(content: &[u8]) -> Deflating<Self> {
    const MAX_COMPRESSED_SIZE: usize = 75;

    let len = content.len();
    let content = content.to_vec();

    if len == 0 {
      return Deflating::ready(Self::new_from_uncompressed(content));
    }

    deflated(Cow::Borrowed(&content)).map(move |data| {
      if 100 * data.len() / len > MAX_COMPRESSED_SIZE {
        Self::new_from_uncompressed(content)
      } else {
        Self::filtered(Cow::Owned(data), Filter::new(StreamFilter::Flate))
      }
    })
  }
}

impl<'a> FilterStream<'a> {
  fn unfiltered(content: Cow<'a, [u8]>) -> Self {
    Self {
      content,
      filter: None,
    }
  }

  fn filtered(content: Cow<'a, [u8]>, filter: Filter) -> Self {
    Self {
      content,
      filter: Some(filter),
    }
  }

  pub(crate) fn new_from_deflated(content: &'a [u8]) -> Self {
    Self::filtered(Cow::Borrowed(content), Filter::new(StreamFilter::Flate))
  }

  pub(crate) fn new_from_uncompressed(content: impl Into<Cow<'a, [u8]>>) -> Self {
    Self::unfiltered(content.into())
  }

  #[cfg(feature = "images")]
  pub(crate) fn new_from_jpeg_data(content: &'a [u8]) -> Self {
    // JPEG data already is DCT encoded.
    Self::filtered(Cow::Borrowed(content), Filter::new(StreamFilter::Dct))
  }

  /// A PNG IDAT stream, already deflated with the PNG row predictors applied.
  #[cfg(feature = "images")]
  pub(crate) fn new_from_png_data(
    content: &'a [u8],
    colors: i32,
    bits_per_component: i32,
    columns: i32,
  ) -> Self {
    Self::filtered(
      Cow::Borrowed(content),
      Filter::new(StreamFilter::Flate).with_decode_params(DecodeParams::PngPredictor {
        colors,
        bits_per_component,
        columns,
      }),
    )
  }

  pub(crate) fn encoded_data(&self) -> &[u8] {
    &self.content
  }

  pub(crate) fn write_filters<'b, T>(&self, mut dict: T)
  where
    T: DerefMut<Target = Dict<'b>>,
  {
    let Some(filter) = self.filter else {
      return;
    };

    dict
      .deref_mut()
      .pair(Name(b"Filter"), filter.kind.to_name());

    #[cfg(feature = "images")]
    if let Some(params) = filter.decode_params {
      params.write(dict.deref_mut().insert(Name(b"DecodeParms")).dict());
    }
  }
}

/// `data` as a zlib stream: deflated at once with zlib-rs, or by the host in a build without `zlib`.
pub(crate) fn deflated(data: Cow<'_, [u8]>) -> Deflating<Vec<u8>> {
  #[cfg(feature = "zlib")]
  return Deflating::ready(deflate_encode(&data));

  #[cfg(not(feature = "zlib"))]
  Deflating::stream(Deflate {
    data: data.into_owned(),
    level: 6,
  })
}

#[cfg(feature = "zlib")]
pub(crate) fn deflate_encode(data: &[u8]) -> Vec<u8> {
  use std::io::Write;

  const COMPRESSION_LEVEL: u8 = 6;
  let mut e = ZlibEncoder::new(Vec::new(), Compression::new(COMPRESSION_LEVEL as u32));
  // Writing into a `Vec` cannot fail.
  let _ = e.write_all(data);
  e.finish().unwrap_or_default()
}

mod alpha;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
mod animated;
#[cfg(any(
  feature = "png",
  feature = "woff",
  feature = "webp-reader",
  feature = "gif"
))]
mod bits;
pub mod cache;
pub mod color_glyph;
/// Values built from zlib streams, which the host deflates in a build without `zlib`.
pub mod deflate;
/// Font loading and processing functionality
pub mod font;
#[cfg(feature = "gif")]
mod gif_reader;
/// Glyph rasterization: shaped glyph ids to bitmaps or vector outlines.
pub mod glyph;
pub mod glyph_cache;
#[doc(hidden)]
pub mod held_fonts;
/// Image state and resource management
pub mod image;
/// Backend-agnostic decoded-image buffer
pub mod image_buffer;
pub(crate) mod image_decoder;
mod image_resampler;
#[cfg(any(feature = "png", feature = "woff"))]
mod inflate;
#[doc(hidden)]
pub mod jpeg_reader;
#[doc(hidden)]
pub mod jpeg_writer;
/// PNG files as takumi writes them, shared by `ImageBuffer::encode_png` and the raster backend.
#[cfg(feature = "png")]
pub mod png_encoder;
#[cfg(feature = "png")]
#[doc(hidden)]
pub mod png_reader;
#[cfg(feature = "svg-sizing")]
pub(crate) mod svg_size;
/// `@font-face` `unicode-range` coverage
pub mod unicode_range;
#[cfg(feature = "webp-reader")]
#[doc(hidden)]
pub mod webp_reader;
#[doc(hidden)]
pub mod webp_writer;

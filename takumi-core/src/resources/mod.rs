#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
mod animated;
#[cfg(feature = "webp-reader")]
mod bits;
pub mod cache;
pub mod color_glyph;
/// `data:` URLs
pub mod data_url;
/// Compressing with DEFLATE, for PNG files and PDF streams.
pub mod deflate;
/// Font loading and processing functionality
pub mod font;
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
#[cfg(any(feature = "webp-reader", target_arch = "wasm32", test))]
mod pixel_runs;
/// PNG image data as takumi writes it, shared by `ImageBuffer::encode_png` and the raster backend.
#[cfg(feature = "png")]
pub mod png_encoder;
/// PNG and APNG files as takumi reads them, for `ImageSource` and the PDF writer.
#[cfg(feature = "png")]
pub mod png_reader;
#[cfg(feature = "svg-sizing")]
pub(crate) mod svg_size;
/// `@font-face` `unicode-range` coverage
pub mod unicode_range;
#[cfg(any(feature = "webp-reader", target_arch = "wasm32", test))]
mod vp8l;
#[cfg(feature = "webp-reader")]
pub mod webp_reader;
#[cfg(any(feature = "webp-reader", target_arch = "wasm32", test))]
pub mod webp_writer;

#![cfg_attr(takumi_wasm_release, feature(optimize_attribute))]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]
#![cfg_attr(
  test,
  allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
  )
)]
#![deny(missing_docs)]
//! The layout engine shared by every takumi output. It holds the node tree, the CSS cascade,
//! layout, text shaping, and font and image resources. Its block, inline, flexbox, grid, and
//! table layout port Chromium's Blink.
//!
//! Each backend builds on these types: [`takumi-raster`](https://docs.rs/takumi-raster) for
//! images, [`takumi-svg`](https://docs.rs/takumi-svg) for SVG, and the PDF and paint-tree
//! builds behind the `takumi-pdf` and `takumi-paint` npm packages.
//!
//! Depend on the [`takumi`](https://docs.rs/takumi) crate instead. Its prelude re-exports the
//! stable subset of these types.

/// Style resolution and box/inline layout.
pub mod layout;

/// Gaussian blur of pixels by decimation, as filtra runs it.
pub mod blur;
/// Render context threading style, sizing, and resources through layout.
pub mod context;
mod decimal;
/// The warnings a render gives, collected for the render that gave them.
pub mod diagnostics;
/// A CSS `filter` function as a colour matrix.
pub mod filter;
/// Font style resolved against a sizing context.
pub mod font_style;
/// Fonts and text shaped with them, after Blink.
pub(crate) mod fonts;
/// Box, text, and inset shadow resolution.
pub mod shadow;
/// Unicode facts about characters, after Blink.
pub(crate) mod text;

/// Error types.
pub mod error;
/// HTML form control state, read from attributes.
pub mod form_control;
pub mod geometry;
#[cfg(feature = "html")]
pub mod html;
/// `@keyframes` rules and animation timing.
pub mod keyframes;
pub(crate) mod layout_unit;
/// Selector matching against an abstract node tree.
pub(crate) mod matching;
pub mod math;
/// A render tree laid out a page at a time, painted from the pages that settle.
#[cfg(feature = "fragmentation")]
pub mod page_stream;
pub mod paint_chunk;
pub mod paint_property;
#[cfg(feature = "paint-tree")]
pub mod paint_tree;
pub mod painter;
pub mod path;
pub mod path_data;
/// Font and image resource management.
pub mod resources;
pub mod scene;
pub mod skcms;
pub(crate) mod sort_key;
/// CSS value types, parsing, and the cascade.
pub mod style;
pub mod units;
/// Viewport dimensions and device-pixel-ratio resolution.
pub mod viewport;

/// SVG documents laid out through the CSS cascade.
#[cfg(feature = "svg")]
pub(crate) mod svg;
#[cfg(feature = "svg")]
mod svg_vector;
/// The SVG filter primitives a raster backend runs.
#[cfg(feature = "svg-raster")]
pub mod svg_filter {
  pub use crate::svg::filter::*;
}

/// Backend painting helpers (gradient LUTs, tile positioning) shared with the raster and SVG
/// renderers.
pub mod paint {
  pub use crate::style::properties::{
    conic_gradient::ConicGradientTile,
    gradient_utils::{ColorLut, SpreadMethod, SrgbStop},
    linear_gradient::LinearGradientGeometry,
    radial_gradient::RadialGradientGeometry,
  };
}

use std::collections::HashSet;

pub use error::{Error, Result};
use xxhash_rust::xxh3::{Xxh3Default, Xxh3DefaultBuilder};

pub use crate::resources::{cache::Cache, font::Fonts};

/// Type alias for HashSet using XXH3 hasher
pub(crate) type Xxh3HashSet<T> = HashSet<T, Xxh3DefaultBuilder>;

/// The XXH3 64-bit hash of `bytes`, through the one streaming hasher the binaries carry.
pub(crate) fn hash64(bytes: &[u8]) -> u64 {
  let mut hasher = Xxh3Default::new();

  hasher.update(bytes);
  hasher.digest()
}

/// The XXH3 128-bit hash of `bytes`, through the one streaming hasher the binaries carry.
pub(crate) fn hash128(bytes: &[u8]) -> u128 {
  let mut hasher = Xxh3Default::new();

  hasher.update(bytes);
  hasher.digest128()
}

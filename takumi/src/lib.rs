#![doc(
  html_logo_url = "https://raw.githubusercontent.com/kane50613/takumi/master/assets/images/takumi.svg",
  html_favicon_url = "https://raw.githubusercontent.com/kane50613/takumi/master/assets/images/takumi.svg"
)]
#![deny(missing_docs)]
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
//! Takumi lays out a node tree with CSS and renders it to an image, an animation, or SVG,
//! without a browser. Its text and inline layout port Chromium's Blink.
//!
//! This crate is the stable entry point. The render functions live at the crate root, and the
//! types to build a tree and configure a render live in [`prelude`]. PDF output and the paint
//! tree ship as the npm packages [`takumi-pdf`](https://www.npmjs.com/package/takumi-pdf) and
//! [`takumi-paint`](https://www.npmjs.com/package/takumi-paint).
//!
//! # Example
//!
//! Build a node tree, register a font, and render a 1200 × 630 PNG:
//!
//! ```rust
//! use takumi::prelude::*;
//! use takumi::{render, write_image};
//!
//! # fn main() -> takumi::prelude::Result<()> {
//! let node = Node::container([Node::text("Hello, world!").with_style(
//!   Style::default().font_size(32.0.px()),
//! )]);
//!
//! // Takumi loads no system fonts. Register fonts once and reuse `fonts` across renders.
//! let mut fonts = Fonts::default();
//! fonts.register(FontResource::new(include_bytes!(
//!   "../../assets/fonts/geist/Geist[wght].woff2"
//! )))?;
//!
//! let options = RenderOptions::builder()
//!   .viewport(Viewport::new((1200, 630)))
//!   .node(node)
//!   .fonts(&fonts)
//!   .build();
//!
//! let image = render(options)?;
//!
//! let mut png = Vec::new();
//! write_image(&image, &mut png, OutputFormat::Png)?;
//! # Ok(())
//! # }
//! ```
//!
//! # Entry points
//!
//! - [`render`] draws one frame. [`write_image`] encodes it as PNG, JPEG, WebP, or ICO.
//! - [`render_animation`] renders every frame of a scene timeline at a fixed frame rate.
//!   [`write_animation`] streams the frames into animated WebP, APNG, or GIF instead.
//! - [`measure`] lays out the tree and returns box sizes and text runs without drawing.
//! - [`uncovered_characters`] lists the characters no registered font draws.
//! - [`needs`] reports the images and `@font-face` files a tree loads, for the host to fetch
//!   before it renders.
//! - `render_svg` writes vector SVG. It needs the `svg-backend` feature.
//! - `from_html` parses HTML into a node tree. It needs the `from-html` feature.
//!
//! # Stack size
//!
//! Layout and paint recurse once per level of the tree, and a tree can nest 512 levels. Call the
//! render functions on a thread with a stack of [`RENDER_STACK_SIZE`](prelude::RENDER_STACK_SIZE),
//! set by [`std::thread::Builder::stack_size`] or by the option of your thread pool or async
//! runtime. The 2 MiB that Rust and Tokio give a thread by default hold about 450 nested blocks or
//! 150 nested inline tables, and a deeper tree ends the process.
//!
//! # Feature flags
//!
//! - `raster-backend` (default) enables the raster rendering backend.
//! - `svg-source` (default) enables SVG image sources in the core and raster backend.
//! - `svg-backend` enables the vector SVG output backend (`render_svg`).
//! - `from-html` enables HTML parsing (`from_html`).
//! - `font-face` (default) applies `@font-face` rules, loading the files `needs` reports.
//! - `woff2` (default) enables WOFF2 font support.
//! - `woff` (default) enables WOFF font support.
//! - `image-decoding` (default) enables `png`, `jpeg`, `webp` and `gif` together.
//! - `png`, `jpeg`, `webp`, and `gif` each enable one image source format. A source whose
//!   decoder is off still lays out from its header size.
//! - `rayon` (default) adds parallelism in the raster backend. It needs `raster-backend`.
//! - `unstable` re-exports the backend crates with no semver guarantee.

/// The curated, stable data structures for building a node tree and configuring a
/// render.
///
/// A glob import (`use takumi::prelude::*;`) brings the types into scope; call the
/// entry-point functions (e.g. [`render`], [`write_image`]) from the crate root.
/// The glob pulls in common names like `Error`, `Result`, `Style`, and `Color`;
/// that breadth is intentional for a prelude.
pub mod prelude {
  #[cfg(feature = "from-html")]
  pub use takumi_core::html::{
    FromHtml, FromHtmlOptions, HtmlError, ParsedHtml, StyleElement, StylePresets, StyleSheetLink,
  };
  #[cfg(feature = "from-html")]
  pub use takumi_core::layout::node::MAXIMUM_DOM_TREE_DEPTH as DEFAULT_MAX_DEPTH;
  pub use takumi_core::layout::node::RENDER_STACK_SIZE;
  pub use takumi_core::{
    Cache, Error, Fonts, Result,
    layout::{
      inline::GraphemeImages,
      node::{ImageData, ImageSourceInput, Node, NodeKind, RgbaImage, TextData},
    },
    resources::{
      cache::{CacheKindStats, CacheMemoryStats, CacheOptions, CacheStats},
      font::{FontError, FontOverride, FontResource, FontSource, GenericFamily, RegisteredFamily},
      image::{ImageCacheMode, ImageLimits, ImageSource},
      unicode_range::{UnicodeRange, UnicodeRangeSet},
    },
    style::*,
    viewport::{ColorScheme, Viewport},
  };
  #[cfg(feature = "raster-backend")]
  pub use takumi_raster::{
    AnimatedGifOptions, AnimatedPngOptions, AnimatedWebpOptions, AnimationFormat, AnimationFrame,
    Bitmap, DitheringAlgorithm, MeasuredNode, MeasuredTextRun, OutputFormat, Quality, RenderNeeds,
    RenderOptions, SequentialScene,
  };
  #[cfg(feature = "svg-backend")]
  pub use takumi_svg::SvgOptions;
}

#[cfg(any(feature = "from-html", feature = "raster-backend"))]
use takumi_core::diagnostics::Warnings;

/// Runs `output` and hands what it warned of to the logger.
#[cfg(any(feature = "raster-backend", feature = "svg-backend"))]
fn logged<'g, T>(
  options: takumi_core::RenderOptions<'g>,
  output: impl FnOnce(takumi_core::RenderOptions<'g>) -> T,
) -> T {
  let warnings = options.warnings.clone();
  let result = output(options);

  warnings.log();
  result
}

#[cfg(feature = "from-html")]
pub use takumi_core::html::from_html;
#[cfg(feature = "from-html")]
/// Parse HTML and keep the stylesheets alongside the document.
pub fn parse_html(
  source: &str,
  options: prelude::FromHtmlOptions,
) -> Result<prelude::ParsedHtml, prelude::HtmlError> {
  Warnings::logged(|w| takumi_core::html::parse_html(source, options, w))
}
#[cfg(feature = "raster-backend")]
pub use takumi_raster::{write_animated_gif, write_animated_png, write_animated_webp, write_image};
#[cfg(feature = "svg-backend")]
/// Render a node tree as SVG.
pub fn render_svg(options: prelude::SvgOptions<'_>) -> prelude::Result<String> {
  logged(options, takumi_svg::render)
}

#[cfg(feature = "raster-backend")]
/// Render a node tree to a bitmap.
pub fn render(options: prelude::RenderOptions<'_>) -> prelude::Result<prelude::Bitmap> {
  logged(options, takumi_raster::render)
}
#[cfg(feature = "raster-backend")]
/// Measure the layout of a node.
pub fn measure(options: prelude::RenderOptions<'_>) -> prelude::Result<prelude::MeasuredNode> {
  logged(options, takumi_raster::measure)
}
#[cfg(feature = "raster-backend")]
/// Return the resources a node needs to render.
pub fn needs(options: prelude::RenderOptions<'_>) -> prelude::RenderNeeds {
  logged(options, takumi_raster::needs)
}
#[cfg(feature = "raster-backend")]
/// Return each character the registered fonts cannot draw.
pub fn uncovered_characters(options: prelude::RenderOptions<'_>) -> prelude::Result<Vec<char>> {
  logged(options, takumi_raster::uncovered_characters)
}
#[cfg(feature = "raster-backend")]
/// Render all frames of a timeline at a fixed frame rate.
pub fn render_animation(
  scenes: &[prelude::SequentialScene<'_>],
  fps: u32,
) -> prelude::Result<Vec<prelude::AnimationFrame>> {
  Warnings::logged(|w| takumi_raster::render_animation(scenes, fps, w))
}
#[cfg(feature = "raster-backend")]
/// Encode a timeline as its frames render. All scenes must have the same size.
pub fn write_animation<W: std::io::Write>(
  scenes: &[prelude::SequentialScene<'_>],
  fps: u32,
  format: prelude::AnimationFormat,
  destination: &mut W,
) -> prelude::Result<()> {
  Warnings::logged(|w| takumi_raster::write_animation(scenes, fps, format, destination, w))
}

/// Unstable, semver-exempt access to the backend crates in full.
///
/// Everything here is implementation surface that may change or disappear in any
/// release. Prefer the curated [`prelude`] and crate-root functions.
#[cfg(feature = "unstable")]
pub mod unstable {
  pub use takumi_core as base;
  #[cfg(feature = "from-html")]
  pub use takumi_core::html;
  #[cfg(feature = "raster-backend")]
  pub use takumi_raster as raster;
  #[cfg(feature = "svg-backend")]
  pub use takumi_svg as svg;
}

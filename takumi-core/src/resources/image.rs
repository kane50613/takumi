//! Image sources, their decoding, and the cache of decoded resources.

#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
use super::animated::AnimatedFormat;
#[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
pub use super::animated::AnimatedSource;
#[cfg(feature = "svg-sizing")]
use std::str::FromStr;
#[cfg(feature = "svg")]
use std::{borrow::Cow, hash::Hash};
use std::{str::from_utf8, sync::Arc};

use serde::Deserialize;
use thiserror::Error;
use typed_builder::TypedBuilder;
#[cfg(feature = "svg")]
use xxhash_rust::xxh3::Xxh3Default;
use xxhash_rust::xxh3::xxh3_64;

#[cfg(feature = "html-svg-nodes")]
use crate::layout::node::Node;
#[cfg(any(feature = "svg-raster", doc))]
use crate::resources::cache::Cache;
pub use crate::resources::image_decoder::{DecodeFailure, Orientation};
#[cfg(all(feature = "svg-sizing", any(test, not(feature = "svg"))))]
use crate::resources::svg_size::SvgSize;
#[cfg(feature = "svg-raster")]
use crate::style::Affine;
#[cfg(feature = "svg")]
use crate::style::{AbsoluteColor, ToCss};
#[cfg(feature = "svg-raster")]
use crate::svg::filter::SvgFilter;
#[cfg(feature = "svg")]
use crate::svg::{HostReads, SvgDocument, SvgHost};
#[cfg(feature = "svg")]
pub use crate::svg_vector::{
  SvgFill, SvgFilters, SvgGradient, SvgGradientStop, SvgImageData, SvgOp, SvgOpPaint,
  SvgRasterizer, SvgStrokeStyle,
};
use crate::{
  context::BoxStyle,
  resources::{
    image_buffer::ImageBuffer,
    image_decoder::{DecodeError, DecodeTarget, DetectedImageFormat, detect_image_format},
  },
  style::{ImageScalingAlgorithm, IntrinsicSizing, SizingContext},
};
#[cfg(feature = "svg")]
use crate::{
  diagnostics::{Warning, Warnings},
  geometry::Size,
};
#[cfg(feature = "svg-raster")]
use crate::{geometry::Point, resources::cache::SizedKey};

/// The most pixels an image, a canvas or a filter buffer may hold, 256 MiB at 4 bytes per pixel.
pub const MAX_RASTER_PIXELS: u64 = 64 << 20;

/// Whether `width` by `height` pixels fit [`MAX_RASTER_PIXELS`].
pub fn within_raster_pixel_budget(width: u32, height: u32) -> bool {
  u64::from(width) * u64::from(height) <= MAX_RASTER_PIXELS
}

/// Limits on one encoded bitmap and the animation timeline retained for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TypedBuilder)]
#[serde(default, rename_all = "camelCase")]
#[non_exhaustive]
pub struct ImageLimits {
  /// Longest edge in pixels, normally 8192.
  #[builder(default, setter(strip_option))]
  pub max_dimension: Option<u32>,
  /// Pixels per image or frame, also bounded by [`MAX_RASTER_PIXELS`].
  #[builder(default = MAX_RASTER_PIXELS)]
  pub max_pixels: u64,
  /// Total canvas pixels across frames in an animation.
  #[builder(default = 4 * MAX_RASTER_PIXELS)]
  pub max_animation_pixels: u64,
  /// Frames retained on one timeline.
  #[builder(default = 1024)]
  pub max_animation_frames: usize,
}

impl Default for ImageLimits {
  fn default() -> Self {
    Self::builder().build()
  }
}

/// Represents the state of an image resource.
pub(crate) type ImageResult = Result<ImageSource, ImageError>;

#[derive(Debug, Clone)]
/// Represents the source of an image.
#[non_exhaustive]
pub enum ImageSource {
  /// An svg image source
  #[cfg(feature = "svg-sizing")]
  Svg(Arc<SvgSource>),
  /// A bitmap image source
  Bitmap(Arc<ImageBuffer>),
  /// An animated image source.
  #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
  Animated(AnimatedSource),
  /// An encoded bitmap decoded lazily at the size it is drawn at.
  Encoded(Arc<EncodedBitmap>),
}

/// The resolved SVG source. Without the `svg` feature it holds the markup and its
/// root-element size only, so it lays out but cannot be drawn.
#[cfg(feature = "svg-sizing")]
#[derive(Debug)]
pub struct SvgSource {
  /// Original SVG source, for embedding directly in a vector backend.
  source: Box<str>,
  /// Canvas size and CSS intrinsic sizing read from the root element.
  #[cfg(not(feature = "svg"))]
  sizing: SvgSize,
  /// The document, drawn through the CSS cascade.
  #[cfg(feature = "svg")]
  document: Arc<SvgDocument>,
  #[cfg(feature = "svg")]
  pub(crate) warnings: Vec<Warning>,
  /// Whether the document is an inline `svg` element, which draws in the style of its box.
  #[cfg(feature = "svg")]
  inline: bool,
  /// The key the cache keeps its pictures under, none for a source no cache holds and for an
  /// inline `svg`, which draws in the style of its box.
  #[cfg(feature = "svg")]
  key: Option<u64>,
}

/// An SVG laid out at one viewport in one host: its drawing ops, and the key every host that draws
/// it the same shares.
#[cfg(feature = "svg")]
#[derive(Debug)]
pub struct SvgPicture {
  warnings: Vec<Warning>,
  reads: HostReads,
  ops: Vec<SvgOp>,
  key: Option<u64>,
}

#[cfg(feature = "svg")]
impl SvgPicture {
  /// The drawing ops, in the SVG's canvas coordinates.
  pub fn ops(&self) -> &[SvgOp] {
    &self.ops
  }

  /// The key every picture that draws the same ops shares, none for one laid out in the style of
  /// an inline `svg`'s box or from a source no cache holds.
  pub fn key(&self) -> Option<u64> {
    self.key
  }

  /// The pixels of `raster`, drawn by `rasterizer`.
  #[cfg(feature = "svg-raster")]
  fn rasterize(
    &self,
    raster: SvgRaster,
    rasterizer: &dyn SvgRasterizer,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    let SvgRaster {
      origin,
      size,
      width,
      height,
      ..
    } = raster;

    if width == 0
      || height == 0
      || !within_raster_pixel_budget(width, height)
      || size.width <= 0.0
      || size.height <= 0.0
    {
      return Err(ImageError::InvalidPixmapSize);
    }

    let sx = width as f32 / size.width;
    let sy = height as f32 / size.height;
    let transform = Affine {
      a: sx,
      b: 0.0,
      c: 0.0,
      d: sy,
      x: -origin.x * sx,
      y: -origin.y * sy,
    };

    rasterizer
      .rasterize(&self.ops, transform, width, height)
      .map(Arc::new)
      .ok_or(ImageError::TooManyPixels)
  }

  /// The bytes the picture retains, for cache budgeting.
  pub(crate) fn estimated_bytes(&self) -> usize {
    size_of::<Self>() + SvgOp::estimated_bytes(&self.ops) + Warning::list_bytes(&self.warnings)
  }

  /// The key of the source `source` laid out at `viewport` in `host`, from the host state `reads`
  /// names.
  fn key_of(source: u64, viewport: Size<f32>, reads: HostReads, host: &BoxStyle) -> u64 {
    let mut hasher = Xxh3Default::new();

    hasher.update(&source.to_le_bytes());
    hasher.update(&viewport.width.to_bits().to_le_bytes());
    hasher.update(&viewport.height.to_bits().to_le_bytes());

    if reads.color {
      host.current_color.key().hash(&mut hasher);
    }

    if reads.fonts {
      host.resources.fonts().hash_selection(&mut hasher);
    }

    hasher.digest()
  }
}

#[cfg(feature = "svg-sizing")]
impl SvgSource {
  /// The SVG canvas dimensions in pixels, from the root `width`/`height` or
  /// `viewBox`.
  #[cfg(feature = "svg")]
  pub fn dimensions(&self) -> (f32, f32) {
    self.document.canvas_size()
  }

  /// The SVG canvas dimensions in pixels, from the root `width`/`height` or
  /// `viewBox`.
  #[cfg(not(feature = "svg"))]
  pub fn dimensions(&self) -> (f32, f32) {
    (self.sizing.width, self.sizing.height)
  }

  #[cfg(not(feature = "svg"))]
  fn document_bytes(&self) -> usize {
    0
  }

  /// The original SVG markup, for embedding directly in a vector backend.
  pub fn source(&self) -> &str {
    &self.source
  }

  fn intrinsic_sizing(&self) -> IntrinsicSizing {
    #[cfg(feature = "svg")]
    {
      self.document.intrinsic_sizing()
    }
    #[cfg(not(feature = "svg"))]
    {
      self.sizing.intrinsic
    }
  }
}

#[cfg(all(feature = "svg-sizing", not(feature = "svg")))]
impl SvgSource {
  fn parse(src: &str, _key: Option<u64>) -> Result<Self, ImageError> {
    Ok(SvgSource {
      source: Box::from(src),
      sizing: SvgSize::parse(src).map_err(ImageError::svg_parse)?,
    })
  }
}

#[cfg(feature = "svg")]
impl SvgSource {
  /// Markup for embedding in a vector backend, drawn at `viewport`, with `host`'s color as a root
  /// presentation attribute when the document's layout there reads it and the root sets none. An
  /// attribute it does not read would still change what a `[color]` selector matches.
  pub fn embedded_source(&self, host: &BoxStyle, viewport: Size<f32>) -> Cow<'_, str> {
    if !self.reads_color(host, viewport) {
      return Cow::Borrowed(&self.source);
    }

    self.with_color_attribute(&host.current_color)
  }

  /// Whether the layout at `viewport` in `host` reads the host's color, from the reads a cached
  /// picture recorded when the source has one, so a repeated image is not laid out again.
  fn reads_color(&self, host: &BoxStyle, viewport: Size<f32>) -> bool {
    self.picture(host, viewport).reads.color
  }

  /// The markup with `color` as a root presentation attribute, unless the root sets one, which a
  /// second would make malformed.
  fn with_color_attribute(&self, color: &AbsoluteColor) -> Cow<'_, str> {
    if self.document.has_color() {
      return Cow::Borrowed(&self.source);
    }

    let Some(insert_at) = svg_root_name_end(self.source.as_bytes()) else {
      return Cow::Borrowed(&self.source);
    };

    let mut markup = String::with_capacity(self.source.len() + 32);

    markup.push_str(&self.source[..insert_at]);
    markup.push_str(" color=\"");
    let _ = color.to_css(&mut markup);
    markup.push('"');
    markup.push_str(&self.source[insert_at..]);
    Cow::Owned(markup)
  }

  /// The parsed SVG tree and its stylesheet.
  fn document_bytes(&self) -> usize {
    self.document.estimated_bytes() + Warning::list_bytes(&self.warnings)
  }

  /// The SVG laid out at `viewport`, the size it is drawn at in device pixels, in the box `host`
  /// styles, from `host`'s cache when a box that draws it the same laid it out before.
  pub fn picture(&self, host: &BoxStyle, viewport: Size<f32>) -> Arc<SvgPicture> {
    let cache = host.resources.cache();
    let lay_out = || {
      let ((ops, reads), warnings) = Warnings::collect(|warnings| {
        self
          .document
          .ops(self.host(host, warnings), viewport)
          .unwrap_or_default()
      });
      let key = self
        .key
        .map(|source| SvgPicture::key_of(source, viewport, reads, host));
      SvgPicture {
        ops,
        reads,
        warnings,
        key,
      }
    };
    let picture = if let Some(source) = self.key {
      if let Some(reads) = cache.host_reads(source, viewport, host.svg_element) {
        cache.picture(SvgPicture::key_of(source, viewport, reads, host), lay_out)
      } else {
        let picture = lay_out();
        cache.keep_host_reads(source, viewport, host.svg_element, picture.reads);
        cache.picture(
          SvgPicture::key_of(source, viewport, picture.reads, host),
          || picture,
        )
      }
    } else {
      Arc::new(lay_out())
    };
    host.resources.warnings().replay(&picture.warnings);
    picture
  }

  /// The box the document draws in when the box `host` styles shows it, `warnings` taking what an
  /// image gives.
  fn host<'a>(&self, host: &'a BoxStyle, warnings: &'a Warnings) -> SvgHost<'a> {
    if self.inline {
      SvgHost::Inline(host)
    } else {
      SvgHost::Image {
        current_color: host.svg_element.then_some(host.current_color),
        fonts: Some(host.resources.fonts()),
        cache: Some(host.resources.cache()),
        warnings,
      }
    }
  }

  /// The text the document's `text` elements draw in `host`; approximate, white space uncollapsed.
  pub(crate) fn text_runs(&self, host: &BoxStyle) -> Vec<(BoxStyle, &str)> {
    self
      .document
      .text_runs(self.host(host, host.resources.warnings()))
  }

  /// An inline `svg` element of an HTML document and its subtree, every attribute kept in the
  /// attribute maps, with `markup` its serialization for vector backends to embed.
  #[cfg(feature = "html-svg-nodes")]
  pub(crate) fn from_inline_element(
    root: &Node,
    markup: &str,
    warnings: &Warnings,
  ) -> Result<Self, ImageError> {
    let document = SvgDocument::from_element(root, warnings)?;

    Ok(Self {
      inline: true,
      ..Self::from_document(document, markup)
    })
  }

  /// Parses SVG markup, whose rasters a cache keeps under `key`.
  fn parse(src: &str, key: Option<u64>) -> Result<Self, ImageError> {
    let (document, warnings) = Warnings::collect(|warnings| SvgDocument::parse(src, warnings));
    Ok(Self {
      key,
      warnings,
      ..Self::from_document(document?, src)
    })
  }

  /// The source of `document`, parsed from `src`, as an image that no cache holds.
  fn from_document(document: SvgDocument, src: &str) -> Self {
    Self {
      document: Arc::new(document),
      warnings: Vec::new(),
      inline: false,
      source: Box::from(src),
      key: None,
    }
  }

  /// The pixels of `raster`, from the cache when an image drew them before, `rasterizer` drawing
  /// them otherwise.
  #[cfg(feature = "svg-raster")]
  pub fn rasterize_cached(
    &self,
    raster: SvgRaster,
    image_rendering: ImageScalingAlgorithm,
    host: &BoxStyle,
    rasterizer: &dyn SvgRasterizer,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    let sized = SizedKey::new(raster.hash(), raster.width, raster.height, image_rendering);
    let picture = self.picture(host, raster.viewport);

    host.resources.cache().sized(picture.key(), sized, || {
      picture.rasterize(raster, rasterizer)
    })
  }
}

/// The part of an SVG laid out at `viewport` that a `width` by `height` bitmap covers: `size` from
/// `origin`, both in device pixels.
#[cfg(feature = "svg-raster")]
#[derive(Debug, Clone, Copy)]
pub struct SvgRaster {
  viewport: Size<f32>,
  origin: Point<f32>,
  size: Size<f32>,
  width: u32,
  height: u32,
}

#[cfg(feature = "svg-raster")]
impl SvgRaster {
  /// The whole SVG laid out at `viewport`, Blink's container size, over a `width` by `height`
  /// bitmap.
  pub fn whole(viewport: Size<f32>, width: u32, height: u32) -> Self {
    Self {
      viewport,
      origin: Point::ZERO,
      size: viewport,
      width,
      height,
    }
  }

  /// The `size` from `origin` of the SVG laid out at `viewport`, over a `width` by `height` bitmap.
  pub fn cropped(
    viewport: Size<f32>,
    origin: Point<f32>,
    size: Size<f32>,
    width: u32,
    height: u32,
  ) -> Self {
    Self {
      viewport,
      origin,
      size,
      width,
      height,
    }
  }

  /// What sets it apart from another raster of the same bitmap size.
  fn hash(self) -> u64 {
    xxh3_64(
      &[
        self.viewport.width,
        self.viewport.height,
        self.origin.x,
        self.origin.y,
        self.size.width,
        self.size.height,
      ]
      .map(f32::to_bits)
      .map(u32::to_le_bytes)
      .concat(),
    )
  }
}

#[cfg(feature = "svg-sizing")]
impl From<SvgSource> for ImageSource {
  fn from(svg: SvgSource) -> Self {
    ImageSource::Svg(Arc::new(svg))
  }
}

/// An encoded bitmap that decodes at draw time, downscaled to its box and cached by content and size.
#[derive(Debug)]
pub struct EncodedBitmap {
  bytes: Box<[u8]>,
  format: DetectedImageFormat,
  orientation: Orientation,
  size: (u32, u32),
  /// The key the cache keeps its downscaled buffers under, none for a source no cache holds.
  key: Option<u64>,
}

impl EncodedBitmap {
  /// The bitmap dimensions in pixels, from the format header.
  pub fn dimensions(&self) -> (u32, u32) {
    self.size
  }

  /// The original encoded bytes.
  pub fn bytes(&self) -> &[u8] {
    &self.bytes
  }
}

/// Image data prepared for layout rendering.
#[derive(Debug, Clone)]
pub enum RenderedImage {
  /// A fully rasterized image, used for SVGs.
  Rasterized(Arc<ImageBuffer>),
  /// A shared bitmap that should be sampled directly.
  Sampled {
    /// The original bitmap source.
    source: Arc<ImageBuffer>,
    /// The logical width that will be rendered on the canvas.
    width: u32,
    /// The logical height that will be rendered on the canvas.
    height: u32,
    /// The sampling algorithm to use.
    algorithm: ImageScalingAlgorithm,
    /// The buffer size relative to the source's intrinsic dimensions;
    /// `(1.0, 1.0)` unless the buffer was decoded pre-scaled.
    source_scale: (f32, f32),
  },
}

impl From<ImageBuffer> for ImageSource {
  fn from(buffer: ImageBuffer) -> Self {
    ImageSource::Bitmap(Arc::new(buffer))
  }
}

#[cfg(feature = "svg-sizing")]
impl FromStr for SvgSource {
  type Err = ImageError;

  fn from_str(src: &str) -> Result<Self, Self::Err> {
    let svg = Self::parse(src, Some(xxh3_64(src.as_bytes())))?;
    #[cfg(feature = "svg")]
    Warnings::logged(|warnings| warnings.replay(&svg.warnings));
    Ok(svg)
  }
}

impl ImageSource {
  /// Approximate retained size in bytes, used for cache budgeting.
  pub(crate) fn estimated_bytes(&self) -> usize {
    match self {
      Self::Bitmap(buffer) => buffer.data().len(),
      #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
      Self::Animated(animated) => animated.decoded_bytes(),
      Self::Encoded(encoded) => encoded.bytes.len(),
      // Markup and the parsed document. Rasterized pixmaps are weighted
      // separately as their own sized entries.
      #[cfg(feature = "svg-sizing")]
      Self::Svg(svg) => size_of::<SvgSource>() + svg.source.len() + svg.document_bytes(),
    }
  }

  /// Loads an image from bytes, as an SVG document when they look like one.
  pub fn from_bytes(bytes: &[u8]) -> ImageResult {
    let source = Self::read(bytes, ImageLimits::default(), None, || Some(xxh3_64(bytes)))?;
    #[cfg(feature = "svg")]
    if let Self::Svg(svg) = &source {
      Warnings::logged(|warnings| warnings.replay(&svg.warnings));
    }
    Ok(source)
  }

  /// A bitmap with a cache key decodes at draw size, one without a key decodes immediately.
  #[cfg_attr(not(feature = "svg-sizing"), allow(unused_variables))]
  pub(crate) fn read(
    bytes: &[u8],
    limits: ImageLimits,
    key: Option<u64>,
    source_key: impl FnOnce() -> Option<u64>,
  ) -> ImageResult {
    #[cfg(feature = "svg-sizing")]
    if let Ok(text) = from_utf8(bytes)
      && is_svg_like(text)
    {
      return SvgSource::parse(text, source_key()).map(Self::from);
    }

    #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
    if let Some(format) = AnimatedFormat::detect(bytes) {
      return AnimatedSource::from_bytes(format, bytes, limits, source_key()).map(Self::Animated);
    }

    let format =
      detect_image_format(bytes).ok_or_else(|| ImageError::decode(DecodeError::Unsupported))?;
    #[cfg(feature = "webp")]
    let limits = if key.is_none() && matches!(format, DetectedImageFormat::WebP) {
      limits.webp()
    } else {
      limits
    };
    let stored = format
      .dimensions(bytes, limits)
      .map_err(ImageError::decode)?;
    let orientation = Orientation::read(bytes);
    if key.is_some() || !format.is_compiled_in() {
      return Ok(Self::Encoded(Arc::new(EncodedBitmap {
        bytes: bytes.into(),
        format,
        orientation,
        size: orientation.orient(stored),
        key,
      })));
    }
    format
      .decode(bytes, None)
      .and_then(|buffer| orientation.apply(buffer))
      .map(|buffer| Self::Bitmap(Arc::new(buffer)))
      .map_err(ImageError::decode)
  }

  /// Whether a backend can draw it at `width` by `height`: a nonzero size, within the raster budget
  /// for an SVG. An SVG passes without [`render_for_layout`](Self::render_for_layout) rendering it.
  pub fn is_drawable_at(&self, width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
      return false;
    }

    match self {
      #[cfg(feature = "svg-raster")]
      ImageSource::Svg(_) => within_raster_pixel_budget(width, height),
      _ => true,
    }
  }

  /// The image as a bitmap, or [`ImageError::SvgParseNotSupported`] for an SVG.
  #[cfg_attr(
    feature = "svg-raster",
    doc = "",
    doc = "[`SvgSource::rasterize_cached`] draws an SVG instead."
  )]
  pub fn render_for_layout(
    &self,
    width: u32,
    height: u32,
    image_rendering: ImageScalingAlgorithm,
    #[cfg_attr(
      not(any(feature = "png", feature = "gif", feature = "webp")),
      allow(unused_variables)
    )]
    time_ms: u64,
    host: &BoxStyle,
  ) -> Result<RenderedImage, ImageError> {
    self.render_at(width, height, image_rendering, Some(time_ms), host)
  }

  /// [`Self::render_for_layout`] at the host's image rendering and time, which holds the host's
  /// render until the frame changes.
  #[doc(hidden)]
  pub fn render_in_context(
    &self,
    width: u32,
    height: u32,
    host: &BoxStyle,
  ) -> Result<RenderedImage, ImageError> {
    let image_rendering = host.style.misc_inherited_data.image_rendering;

    self.render_at(width, height, image_rendering, None, host)
  }

  fn render_at(
    &self,
    width: u32,
    height: u32,
    image_rendering: ImageScalingAlgorithm,
    #[cfg_attr(
      not(any(feature = "png", feature = "gif", feature = "webp")),
      allow(unused_variables)
    )]
    time_ms: Option<u64>,
    host: &BoxStyle,
  ) -> Result<RenderedImage, ImageError> {
    let source = match self {
      Self::Bitmap(bitmap) => Arc::clone(bitmap),
      #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
      Self::Animated(animated) => {
        let sample = |time| {
          animated.sample(
            time,
            width,
            height,
            image_rendering,
            Some(host.resources.cache()),
            host.resources.warnings(),
          )
        };
        match time_ms {
          Some(time) => sample(time).0,
          None => host.resources.sample_time(sample),
        }
      }
      Self::Encoded(image) => {
        let target = DecodeTarget::covering(image.size, (width, height), image_rendering);
        target.cached(
          Some(host.resources.cache()),
          image.key,
          0,
          image.orientation,
          |stored| {
            image
              .format
              .decode(&image.bytes, Some(stored))
              .map_err(ImageError::decode)
          },
        )?
      }
      #[cfg(feature = "svg-sizing")]
      Self::Svg(_) => return Err(ImageError::SvgParseNotSupported),
    };
    let source_scale = if matches!(self, Self::Bitmap(_)) {
      (1.0, 1.0)
    } else {
      let (native_width, native_height) = self.dimensions();
      (
        source.width() as f32 / native_width,
        source.height() as f32 / native_height,
      )
    };
    Ok(RenderedImage::Sampled {
      source,
      width,
      height,
      algorithm: image_rendering,
      source_scale,
    })
  }

  /// The image's natural size, in the pixels of its own source.
  pub fn dimensions(&self) -> (f32, f32) {
    match self {
      #[cfg(feature = "svg-sizing")]
      ImageSource::Svg(svg) => svg.dimensions(),
      ImageSource::Bitmap(bitmap) => (bitmap.width() as f32, bitmap.height() as f32),
      #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
      ImageSource::Animated(animated) => {
        let (width, height) = animated.dimensions();
        (width as f32, height as f32)
      }
      ImageSource::Encoded(encoded) => {
        let (width, height) = encoded.dimensions();
        (width as f32, height as f32)
      }
    }
  }

  /// Get the image size in device pixels for the current sizing context.
  pub fn size(&self, sizing: &SizingContext) -> (f32, f32) {
    let (width, height) = self.dimensions();

    (sizing.to_device(width), sizing.to_device(height))
  }

  /// Intrinsic sizing for `background-size`/`mask-size` (§5.3). Bitmaps and GIFs
  /// have both dimensions; an SVG may have only a `viewBox` ratio.
  pub fn intrinsic_sizing(&self) -> IntrinsicSizing {
    match self {
      #[cfg(feature = "svg-sizing")]
      ImageSource::Svg(svg) => svg.intrinsic_sizing(),
      ImageSource::Bitmap(bitmap) => {
        IntrinsicSizing::from_dimensions(bitmap.width() as f32, bitmap.height() as f32)
      }
      #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
      ImageSource::Animated(animated) => {
        let (width, height) = animated.dimensions();
        IntrinsicSizing::from_dimensions(width as f32, height as f32)
      }
      ImageSource::Encoded(encoded) => {
        let (width, height) = encoded.dimensions();
        IntrinsicSizing::from_dimensions(width as f32, height as f32)
      }
    }
  }
}

/// Whether `src` is SVG markup rather than a URL.
pub(crate) fn is_svg_like(src: &str) -> bool {
  svg_root_name_end(src.as_bytes()).is_some()
}

/// Whether `bytes` hold SVG markup, which [`Cache::decode_image`] reads as an SVG.
pub fn is_svg_bytes(bytes: &[u8]) -> bool {
  svg_root_name_end(bytes).is_some() && from_utf8(bytes).is_ok()
}

/// Where the name of the root element ends when that is an `<svg>`, which a byte order mark, an XML
/// declaration, comments and a doctype may come before.
fn svg_root_name_end(markup: &[u8]) -> Option<usize> {
  let mut rest = markup.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(markup);

  loop {
    rest = rest.trim_ascii_start();

    rest = if let Some(comment) = rest.strip_prefix(b"<!--") {
      after(comment, b"-->")?
    } else if let Some(instruction) = rest.strip_prefix(b"<?") {
      after(instruction, b"?>")?
    } else if rest.starts_with(b"<!") {
      after_doctype(rest)?
    } else {
      break;
    };
  }

  let tag = rest.strip_prefix(b"<")?;
  let name = tag
    .split(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))
    .next()?;
  let is_svg = name == b"svg" || name.ends_with(b":svg");

  is_svg.then(|| markup.len() - tag.len() + name.len())
}

/// What follows the first `end` in `bytes`.
fn after<'b>(bytes: &'b [u8], end: &[u8]) -> Option<&'b [u8]> {
  bytes
    .windows(end.len())
    .position(|window| window == end)
    .map(|index| &bytes[index + end.len()..])
}

/// What follows the doctype `rest` starts with, past the declarations, quoted values, comments and
/// instructions of its internal subset.
fn after_doctype(mut rest: &[u8]) -> Option<&[u8]> {
  let mut in_subset = false;

  loop {
    if let Some(comment) = rest.strip_prefix(b"<!--") {
      rest = after(comment, b"-->")?;
      continue;
    }

    if let Some(instruction) = rest.strip_prefix(b"<?") {
      rest = after(instruction, b"?>")?;
      continue;
    }

    let (&byte, next) = rest.split_first()?;

    rest = match byte {
      b'"' | b'\'' => after(next, &[byte])?,
      b'>' if !in_subset => return Some(next),
      b'[' | b']' => {
        in_subset = byte == b'[';
        next
      }
      _ => next,
    };
  }
}

/// A decoded `data:` URI body with its `type/subtype` MIME string.
pub(crate) struct DecodedDataUri {
  #[cfg_attr(not(feature = "svg"), allow(dead_code))]
  pub mime: String,
  pub bytes: Vec<u8>,
}

pub(crate) enum DataUriError {
  /// The URI could not be processed.
  Malformed,
  /// The body could not be decoded.
  Undecodable,
}

/// Decodes a `data:` URI, escaping a raw `#` that would otherwise end it as a fragment.
pub(crate) fn decode_data_uri(src: &str) -> Result<DecodedDataUri, DataUriError> {
  let escaped = src.split_once(',').and_then(|(header, body)| {
    body
      .contains('#')
      .then(|| format!("{header},{}", body.replace('#', "%23")))
  });
  let url = data_url::DataUrl::process(escaped.as_deref().unwrap_or(src))
    .map_err(|_| DataUriError::Malformed)?;

  let mime = url.mime_type();
  let mime = format!("{}/{}", mime.type_, mime.subtype);
  let (bytes, _) = url.decode_to_vec().map_err(|_| DataUriError::Undecodable)?;

  Ok(DecodedDataUri { mime, bytes })
}

/// The SVG `<filter>` with `id="{filter_id}"` in `markup`, resolved for a `width` by `height`
/// layer, or `None` when no element has that id or the filter does not resolve at that size.
#[cfg(feature = "svg-raster")]
pub fn parse_svg_filter(
  markup: &str,
  filter_id: &str,
  width: u32,
  height: u32,
) -> Result<Option<Arc<SvgFilter>>, ImageError> {
  resolve_svg_filter(markup, filter_id, width, height, Some(&Cache::shared()))
}

#[cfg(feature = "svg-raster")]
pub(crate) fn resolve_svg_filter(
  markup: &str,
  filter_id: &str,
  width: u32,
  height: u32,
  cache: Option<&Cache>,
) -> Result<Option<Arc<SvgFilter>>, ImageError> {
  // The markup may come out of a document that declared `xlink` on an outer element.
  Warnings::logged(|warnings| {
    let document = SvgDocument::parse(
      &format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{markup}</svg>"#
      ),
      warnings,
    )?;

    Ok(document.filter(filter_id, width as f32, height as f32, warnings, cache))
  })
}

/// The MIME type encoded image `bytes` announce, `application/octet-stream` when none matches.
pub fn sniff_mime(bytes: &[u8]) -> &'static str {
  if let Some(format) = detect_image_format(bytes) {
    return format.mime();
  }

  if svg_root_name_end(bytes).is_some() {
    "image/svg+xml"
  } else {
    "application/octet-stream"
  }
}

/// Encodes bytes as a base64 `data:` URI.
pub fn to_data_url(mime: &str, bytes: &[u8]) -> String {
  const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let mut out =
    String::with_capacity("data:;base64,".len() + mime.len() + bytes.len().div_ceil(3) * 4);

  out.push_str("data:");
  out.push_str(mime);
  out.push_str(";base64,");
  for chunk in bytes.chunks(3) {
    let n = u32::from_be_bytes([
      0,
      chunk[0],
      *chunk.get(1).unwrap_or(&0),
      *chunk.get(2).unwrap_or(&0),
    ]);

    for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
      out.push(if index > chunk.len() {
        '='
      } else {
        char::from(ALPHABET[(n >> shift) as usize & 63])
      });
    }
  }
  out
}

/// An image, loaded or failed.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ImageError {
  /// An error occurred while decoding the image data
  #[error("An error occurred while decoding the image data: {0}")]
  DecodeError(#[source] Box<dyn std::error::Error + Send + Sync + 'static>),
  /// The image data URI is in an invalid format
  #[error("The image data URI is in an invalid format")]
  InvalidDataUriFormat,
  /// The image data URI is malformed and cannot be parsed
  #[error("The image data URI is malformed and cannot be parsed")]
  MalformedDataUri,
  #[cfg(feature = "svg-sizing")]
  /// An error occurred while parsing an SVG image
  #[error("An error occurred while parsing an SVG image: {0}")]
  SvgParseError(#[source] Box<dyn std::error::Error + Send + Sync + 'static>),
  /// The operation, or this build, does not render SVG images
  #[error("SVG rendering is not supported by this operation or build")]
  SvgParseNotSupported,
  /// The image source is unknown
  #[error("The image source is unknown")]
  Unknown,
  /// The pixmap size is invalid
  #[error("The pixmap size is invalid")]
  InvalidPixmapSize,
  /// The layers, patterns and filters of a picture draw more pixels than takumi allows
  #[error("The picture draws too many pixels")]
  TooManyPixels,
  /// The buffer size does not match the target image size
  #[error("The buffer size does not match the target image size")]
  MismatchedBufferSize,
  /// An animated image decoded to no frames at all.
  #[error("The animated image does not contain any decodable frames")]
  InvalidAnimation,
}

impl ImageError {
  /// Wraps a decoder error opaquely so takumi's public API stays independent of
  /// the `image` crate's version.
  pub(crate) fn decode(err: impl std::error::Error + Send + Sync + 'static) -> Self {
    Self::DecodeError(Box::new(err))
  }

  /// Why the image bytes failed to decode, when this is a decode error.
  pub fn decode_failure(&self) -> Option<DecodeFailure> {
    match self {
      Self::DecodeError(source) => source.downcast_ref::<DecodeError>()?.failure(),
      _ => None,
    }
  }

  /// Wraps an SVG parse error opaquely so takumi's public API stays independent
  /// of the XML parser.
  #[cfg(feature = "svg-sizing")]
  pub(crate) fn svg_parse(err: impl std::error::Error + Send + Sync + 'static) -> Self {
    Self::SvgParseError(Box::new(err))
  }
}

/// Whether a cache keeps data: a decoded image per [`Cache::decode_image`] call, or a kind of data
/// per [`CacheOptions`](crate::resources::cache::CacheOptions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ImageCacheMode {
  /// Keep it for reuse, until it is evicted.
  #[default]
  Auto,
  /// Keep none of it.
  None,
}

#[cfg(all(test, feature = "png"))]
mod encoded_tests {
  use std::sync::Arc;

  use super::{ImageCacheMode, ImageLimits, RenderedImage};
  use crate::resources::cache::CacheOptions;
  use crate::{
    context::BoxStyle,
    resources::{cache::Cache, image::ImageSource, image_buffer::ImageBuffer},
    style::{Color, ImageScalingAlgorithm},
  };

  #[test]
  fn decode_limits_are_inclusive_for_eager_and_cached_bitmaps() {
    let bytes = ImageBuffer::new(8193, 2).unwrap().encode_png().unwrap();
    let limits = ImageLimits::builder()
      .max_dimension(8193)
      .max_pixels(16386)
      .build();
    let raised = CacheOptions::builder().image_limits(limits).build();
    let lowered = CacheOptions::builder()
      .image_limits(ImageLimits {
        max_pixels: 16385,
        ..limits
      })
      .build();

    for mode in [ImageCacheMode::None, ImageCacheMode::Auto] {
      let source = raised.decode_image(&bytes, mode).unwrap();
      assert_eq!(source.dimensions(), (8193.0, 2.0));
      let (buffer, _) = rendered_buffer(&source, 8193, 2);
      assert_eq!(buffer.width(), 8193);
      assert!(lowered.decode_image(&bytes, mode).is_err());
      assert!(Cache::default().decode_image(&bytes, mode).is_err());
    }
  }

  /// PNG bytes that decode to a tiny bitmap (cacheable).
  fn png_bytes() -> Vec<u8> {
    ImageBuffer::new(2, 2).unwrap().encode_png().unwrap()
  }

  /// A PNG whose header parses but whose pixels do not fails at load. Only a
  /// format this build has no decoder for is allowed to stay encoded.
  #[test]
  fn a_corrupt_png_fails_to_load() {
    let mut bytes = png_bytes();
    let tail = bytes.len() - 16;

    bytes[tail..].fill(0);

    assert!(ImageSource::from_bytes(&bytes).is_err());
  }

  fn sized_png_bytes(width: u32, height: u32) -> Vec<u8> {
    ImageBuffer::new(width, height)
      .unwrap()
      .encode_png()
      .unwrap()
  }

  fn rendered_buffer(
    source: &ImageSource,
    width: u32,
    height: u32,
  ) -> (Arc<ImageBuffer>, (f32, f32)) {
    match source
      .render_for_layout(
        width,
        height,
        ImageScalingAlgorithm::Auto,
        0,
        &BoxStyle::with_current_color(Color::black().into()),
      )
      .unwrap()
    {
      RenderedImage::Sampled {
        source,
        source_scale,
        ..
      } => (source, source_scale),
      _ => panic!("expected sampled"),
    }
  }

  #[test]
  fn encoded_decodes_at_draw_size_and_reuses() {
    let cache = Cache::default();
    let bytes = sized_png_bytes(64, 64);
    let source = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

    let (first, scale) = rendered_buffer(&source, 16, 16);
    let (second, _) = rendered_buffer(&source, 16, 16);

    assert_eq!((first.width(), first.height()), (16, 16));
    assert_eq!(scale, (0.25, 0.25));
    assert!(Arc::ptr_eq(&first, &second));
  }

  #[test]
  fn encoded_covers_the_larger_axis() {
    let cache = Cache::default();
    let bytes = sized_png_bytes(64, 64);
    let source = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

    let (buffer, scale) = rendered_buffer(&source, 32, 16);

    assert_eq!((buffer.width(), buffer.height()), (32, 32));
    assert_eq!(scale, (0.5, 0.5));
  }

  #[test]
  fn encoded_never_upscales() {
    let cache = Cache::default();
    let bytes = sized_png_bytes(8, 8);
    let source = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

    let (buffer, scale) = rendered_buffer(&source, 32, 32);

    assert_eq!((buffer.width(), buffer.height()), (8, 8));
    assert_eq!(scale, (1.0, 1.0));
  }
}

#[cfg(test)]
mod tests {
  use std::assert_matches;

  #[cfg(feature = "png")]
  use crate::resources::animated::AnimatedFormat;
  #[cfg(any(feature = "png", feature = "gif"))]
  use crate::resources::cache::CacheOptions;
  #[cfg(any(feature = "png", feature = "webp"))]
  use crate::resources::image_decoder::DecodeTarget;
  #[cfg(feature = "gif")]
  use crate::resources::image_decoder::gif_frame_infos;
  use crate::style::Color;
  #[cfg(feature = "svg")]
  use crate::style::{ColorSpace, FontFamily, FromCssStr};
  #[cfg(any(feature = "svg", feature = "png"))]
  use crate::{Fonts, viewport::Viewport};

  use super::*;

  /// `SvgSize` reads the root element only; the canvas of the laid out document and the intrinsic
  /// rules the backends used before must agree with it on every SVG in the repo.
  #[cfg(feature = "svg")]
  #[test]
  fn svg_size_matches_the_canvas_across_the_corpus() {
    use std::{
      fs,
      path::{Path, PathBuf},
    };

    use crate::html::{
      dom::{NodeData, NodeRef},
      markup::parse_svg_image,
    };

    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
      for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
          walk(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "svg") {
          out.push(path);
        }
      }
    }

    fn previous_intrinsic(root: NodeRef<'_>, size: (f32, f32)) -> IntrinsicSizing {
      let is_absolute = |name| {
        root
          .attribute(name)
          .map(str::trim)
          .is_some_and(|value| !value.is_empty() && !value.ends_with('%'))
      };
      let width = is_absolute("width").then_some(size.0);
      let height = is_absolute("height").then_some(size.1);
      let aspect_ratio = match (width, height) {
        (Some(width), Some(height)) if width != 0.0 && height != 0.0 => {
          Some(Size { width, height })
        }
        _ => root.attribute("viewBox").and_then(|view_box| {
          let mut numbers = view_box
            .split([' ', ',', '\t', '\n', '\r'])
            .filter(|part| !part.is_empty());
          let width: f32 = numbers.nth(2)?.parse().ok()?;
          let height: f32 = numbers.next()?.parse().ok()?;
          (width > 0.0 && height > 0.0).then_some(Size { width, height })
        }),
      };
      IntrinsicSizing {
        width,
        height,
        aspect_ratio,
      }
    }

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    walk(&repo.join("assets"), &mut files);
    walk(&repo.join("takumi/tests"), &mut files);
    assert!(files.len() > 100, "corpus too small: {}", files.len());

    let mut compared = 0;
    for path in files {
      let Ok(markup) = fs::read_to_string(&path) else {
        continue;
      };
      let Ok(source) = markup.parse::<SvgSource>() else {
        continue;
      };
      let size =
        SvgSize::parse(&markup).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
      let document = parse_svg_image(&markup);
      let root = document
        .document()
        .children()
        .find(|node| matches!(node.data(), NodeData::Element { .. }))
        .unwrap();
      let canvas = source.dimensions();

      let percent = |name| {
        root
          .attribute(name)
          .is_some_and(|value| value.trim_end().ends_with('%'))
      };
      if root.attribute("viewBox").is_some() || !(percent("width") || percent("height")) {
        let close = |a: f32, b: f32| (a - b).abs() <= 1e-3 * b.abs().max(1.0);
        assert!(
          close(size.width, canvas.0) && close(size.height, canvas.1),
          "{}: {:?} vs canvas {:?}",
          path.display(),
          (size.width, size.height),
          canvas
        );
      }
      assert_eq!(
        size.intrinsic,
        previous_intrinsic(root, canvas),
        "{}",
        path.display()
      );
      compared += 1;
    }
    assert!(compared > 100, "compared only {compared}");
  }

  /// `width`/`height` attributes give intrinsic dimensions; a `viewBox` alone
  /// gives only an aspect ratio (per the SVG/CSS intrinsic sizing rules).
  #[cfg(feature = "svg")]
  #[test]
  fn svg_intrinsic_distinguishes_viewbox_from_dimensions() {
    fn intrinsic(svg: String) -> IntrinsicSizing {
      let Ok(source) = svg.parse::<SvgSource>() else {
        unreachable!("valid svg");
      };
      source.intrinsic_sizing()
    }
    let ns = r#"xmlns="http://www.w3.org/2000/svg""#;

    // viewBox only: aspect ratio, no intrinsic dimensions.
    let only = intrinsic(format!(r#"<svg {ns} viewBox="0 0 128 128"/>"#));
    assert_eq!(
      (only.width, only.height, only.ratio()),
      (None, None, Some(1.0))
    );

    // Absolute width/height: intrinsic dimensions.
    let sized = intrinsic(format!(r#"<svg {ns} width="102" height="38"/>"#));
    let ratio = Some(102.0 / 38.0);
    assert_eq!(
      (sized.width, sized.height, sized.ratio()),
      (Some(102.0), Some(38.0), ratio)
    );

    // Percentage width/height are not intrinsic; the ratio comes from the viewBox.
    let percentage = intrinsic(format!(
      r#"<svg {ns} width="100%" height="100%" viewBox="0 0 16 8"/>"#
    ));
    assert_eq!(
      (percentage.width, percentage.height, percentage.ratio()),
      (None, None, Some(2.0))
    );
  }

  #[cfg(feature = "png")]
  const HALF_TRANSPARENT_BLUE: [u8; 4] = [0, 0, 255, 128];
  #[cfg(any(feature = "png", feature = "gif", feature = "webp"))]
  const FRAME_COLORS: [[u8; 4]; 3] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];

  /// Encodes one 4x4 solid frame per `(color index, delay ms)` pair. Delays
  /// must be multiples of 10 (GIF stores centiseconds).
  #[cfg(feature = "gif")]
  fn encoded_gif(frames: &[(usize, u32)]) -> Vec<u8> {
    let mut bytes = b"GIF89a\x04\0\x04\0\0\0\0".to_vec();
    for &(color, delay_ms) in frames {
      bytes.extend([0x21, 0xf9, 4, 8]);
      bytes.extend(((delay_ms / 10) as u16).to_le_bytes());
      bytes.extend(b"\0\0\x2c\0\0\0\0\x04\0\x04\0\x80");
      bytes.extend(&FRAME_COLORS[color][..3]);
      bytes.extend(b"\0\0\0\x02\x04\x84\x8f\x09\x05\0");
    }
    bytes.push(0x3b);
    bytes
  }

  #[cfg(feature = "png")]
  /// One 4x4 solid frame per `(color index, delay ms)` pair, as an APNG.
  fn encoded_apng(frames: &[(usize, u32)]) -> Vec<u8> {
    use png::{BitDepth, ColorType, Encoder};

    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 4, 4);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(frames.len() as u32, 0).unwrap();

    let mut writer = encoder.write_header().unwrap();
    for &(color, delay_ms) in frames {
      writer
        .set_frame_delay(delay_ms.try_into().unwrap(), 1000)
        .unwrap();
      writer
        .write_image_data(&FRAME_COLORS[color].repeat(16))
        .unwrap();
    }
    writer.finish().unwrap();

    bytes
  }

  #[cfg(feature = "png")]
  fn apng_source(frames: &[(usize, u32)]) -> AnimatedSource {
    let Ok(ImageSource::Animated(animated)) = ImageSource::from_bytes(&encoded_apng(frames)) else {
      unreachable!("valid apng");
    };
    animated
  }

  #[cfg(feature = "png")]
  #[test]
  fn apng_walks_its_frame_timeline() {
    let apng = apng_source(&[(0, 100), (1, 100), (2, 100)]);

    assert_eq!(apng.dimensions(), (4, 4));
    assert_eq!(apng.frame_at_time(0).pixel(2, 2), FRAME_COLORS[0]);
    assert_eq!(apng.frame_at_time(150).pixel(2, 2), FRAME_COLORS[1]);
    assert_eq!(apng.frame_at_time(250).pixel(2, 2), FRAME_COLORS[2]);
    assert_eq!(apng.frame_at_time(350).pixel(2, 2), FRAME_COLORS[0]);
  }

  #[cfg(feature = "png")]
  #[test]
  fn an_animation_drawn_twice_decodes_its_frame_once() {
    let apng = ImageSource::from_bytes(&encoded_apng(&[(0, 100), (1, 100)])).unwrap();
    let host = BoxStyle::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::default())
          .build(),
      )
      .cache(Cache::default())
      .build();
    let draw = |size, time_ms| match apng
      .render_for_layout(size, size, ImageScalingAlgorithm::Auto, time_ms, &host)
      .unwrap()
    {
      RenderedImage::Sampled { source, .. } => source,
      RenderedImage::Rasterized(_) => unreachable!("an animation draws a sampled frame"),
    };

    assert!(Arc::ptr_eq(&draw(4, 150), &draw(4, 180)));
    assert!(!Arc::ptr_eq(&draw(4, 150), &draw(4, 50)));
    assert!(!Arc::ptr_eq(&draw(4, 150), &draw(2, 150)));
  }

  #[cfg(feature = "png")]
  #[test]
  fn apng_frames_cover_the_draw_box() {
    let apng = apng_source(&[(0, 100), (1, 100)]);
    let smaller = apng
      .sample(
        150,
        2,
        2,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;

    assert_eq!((smaller.width(), smaller.height()), (2, 2));
    assert_eq!(smaller.pixel(1, 1), FRAME_COLORS[1]);
  }

  #[cfg(feature = "png")]
  #[test]
  fn apng_composites_a_blended_subframe() {
    use png::{BitDepth, BlendOp, ColorType, DisposeOp, Encoder};

    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 4, 4);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(2, 0).unwrap();

    let mut writer = encoder.write_header().unwrap();
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_dispose_op(DisposeOp::None).unwrap();
    writer
      .write_image_data(&FRAME_COLORS[0].repeat(16))
      .unwrap();

    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(2, 2).unwrap();
    writer.set_frame_position(0, 0).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer
      .write_image_data(&HALF_TRANSPARENT_BLUE.repeat(4))
      .unwrap();
    writer.finish().unwrap();

    let Ok(ImageSource::Animated(apng)) = ImageSource::from_bytes(&bytes) else {
      unreachable!("valid apng");
    };

    assert_eq!(apng.frame_at_time(150).pixel(0, 0), [127, 0, 128, 255]);
    assert_eq!(apng.frame_at_time(150).pixel(3, 3), FRAME_COLORS[0]);
  }

  #[cfg(feature = "png")]
  #[test]
  fn apng_disposal_only_changes_later_frames() {
    use png::{BitDepth, ColorType, DisposeOp, Encoder};

    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 4, 4);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(4, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.set_frame_delay(100, 1000).unwrap();
    writer
      .write_image_data(&FRAME_COLORS[0].repeat(16))
      .unwrap();
    writer.set_frame_dimension(1, 1).unwrap();
    for (column, disposal) in [DisposeOp::Previous, DisposeOp::Background, DisposeOp::None]
      .into_iter()
      .enumerate()
    {
      writer.set_frame_position(column as u32, 0).unwrap();
      writer.set_dispose_op(disposal).unwrap();
      writer.write_image_data(&FRAME_COLORS[1]).unwrap();
    }
    writer.finish().unwrap();

    let ImageSource::Animated(source) = ImageSource::from_bytes(&bytes).unwrap() else {
      panic!("expected APNG");
    };
    assert_eq!(source.frame_at_time(150).pixel(0, 0), FRAME_COLORS[1]);
    assert_eq!(source.frame_at_time(250).pixel(1, 0), FRAME_COLORS[1]);
    let last = source.frame_at_time(350);
    assert_eq!(last.pixel(0, 0), FRAME_COLORS[0]);
    assert_eq!(last.pixel(1, 0), [0; 4]);
    assert_eq!(last.pixel(2, 0), FRAME_COLORS[1]);
    assert_eq!(last.pixel(3, 0), FRAME_COLORS[0]);
  }

  #[cfg(feature = "png")]
  #[test]
  fn apng_default_image_stays_off_the_timeline() {
    use png::{BitDepth, ColorType, Encoder};

    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 4, 4);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(2, 0).unwrap();
    encoder.set_sep_def_img(true).unwrap();

    let mut writer = encoder.write_header().unwrap();
    writer
      .write_image_data(&FRAME_COLORS[2].repeat(16))
      .unwrap();

    writer.set_frame_delay(100, 1000).unwrap();
    writer
      .write_image_data(&FRAME_COLORS[0].repeat(16))
      .unwrap();
    writer.set_frame_delay(100, 1000).unwrap();
    writer
      .write_image_data(&FRAME_COLORS[1].repeat(16))
      .unwrap();
    writer.finish().unwrap();

    let Ok(ImageSource::Animated(apng)) = ImageSource::from_bytes(&bytes) else {
      unreachable!("valid apng");
    };

    assert_eq!(apng.frame_at_time(0).pixel(2, 2), FRAME_COLORS[0]);
    assert_eq!(apng.frame_at_time(150).pixel(2, 2), FRAME_COLORS[1]);
    assert_eq!(apng.frame_at_time(250).pixel(2, 2), FRAME_COLORS[0]);
  }

  #[cfg(feature = "png")]
  #[test]
  fn animation_limits_cover_first_frame_timing_and_replay() {
    let frames = &[(0, 100), (1, 100), (2, 100)];
    for data in [
      encoded_apng(frames),
      #[cfg(feature = "gif")]
      encoded_gif(frames),
      #[cfg(feature = "webp")]
      encoded_animated_webp(frames),
    ] {
      for limits in [
        ImageLimits::builder().max_dimension(3).build(),
        ImageLimits::builder().max_pixels(15).build(),
        ImageLimits::builder().max_animation_pixels(15).build(),
        ImageLimits::builder().max_animation_frames(0).build(),
      ] {
        let cache = CacheOptions::builder().image_limits(limits).build();
        assert!(cache.decode_image(&data, ImageCacheMode::Auto).is_err());
        if let Some(size) = crate::resources::image_decoder::bitmap_dimensions(&data, limits) {
          assert!(size.is_err());
        }
      }
      for limits in [
        ImageLimits::builder().max_animation_pixels(32).build(),
        ImageLimits::builder().max_animation_frames(2).build(),
      ] {
        let cache = CacheOptions::builder().image_limits(limits).build();
        let ImageSource::Animated(source) =
          cache.decode_image(&data, ImageCacheMode::Auto).unwrap()
        else {
          panic!("expected animation")
        };
        assert_eq!(source.frame_at_time(100).data()[..4], FRAME_COLORS[1]);
        assert_eq!(source.frame_at_time(200).data()[..4], FRAME_COLORS[0]);
        let format = AnimatedFormat::detect(&data).unwrap();
        assert!(format.frame(&data, 2, None, limits).unwrap().is_none());
      }
    }
  }

  #[cfg(feature = "png")]
  #[test]
  fn seeking_a_frame_matches_replaying_to_it() {
    let sources: Vec<(&str, Vec<u8>)> = vec![
      #[cfg(feature = "gif")]
      ("gif", encoded_gif(&[(0, 100), (1, 100), (2, 100)])),
      ("apng", encoded_apng(&[(0, 100), (1, 100), (2, 100)])),
      #[cfg(feature = "webp")]
      (
        "webp",
        encoded_animated_webp(&[(0, 100), (1, 100), (2, 100)]),
      ),
    ];

    for (format, bytes) in sources {
      let Ok(ImageSource::Animated(_)) = ImageSource::from_bytes(&bytes) else {
        unreachable!("valid {format}");
      };
      let animated_format = AnimatedFormat::detect(&bytes).unwrap();

      for index in 1..3 {
        let seeked = animated_format
          .decode_frame_alone(
            &bytes,
            index,
            DecodeTarget {
              width: 4,
              height: 4,
              algorithm: ImageScalingAlgorithm::Auto,
            },
            ImageLimits::default(),
          )
          .unwrap_or_else(|| panic!("{format} frame {index} should seek"));

        let replayed = animated_format
          .frame(&bytes, index, None, ImageLimits::default())
          .expect("replay decodes")
          .expect("replayed frame");

        assert_eq!(
          seeked.data(),
          replayed.data(),
          "{format} frame {index} differs between seek and replay"
        );
      }
    }
  }

  #[cfg(feature = "webp")]
  #[test]
  fn an_oversized_webp_canvas_fails_the_pixel_budget() {
    let mut bytes = encoded_animated_webp(&[(0, 100)]);
    let canvas = bytes
      .windows(4)
      .position(|window| window == b"VP8X")
      .expect("a VP8X chunk")
      + 12;

    // A 16384x16384 canvas: each side minus one as a 24-bit value.
    bytes[canvas..canvas + 6].copy_from_slice(&[0xFF, 0x3F, 0, 0xFF, 0x3F, 0]);

    let error = AnimatedFormat::WebP
      .frame(&bytes, 0, None, ImageLimits::default())
      .unwrap_err();

    assert!(
      error.to_string().contains("exceed the decode budget"),
      "{error}"
    );
  }

  #[cfg(feature = "webp")]
  #[test]
  fn a_webp_frame_lying_about_its_size_declines_to_seek() {
    let mut bytes = encoded_animated_webp(&[(0, 100), (1, 100)]);

    // 2x2 bitstream under an ANMF header that still claims the 4x4 canvas.
    let small = {
      use image_webp::{ColorType, WebPEncoder};

      let mut encoded = Vec::new();
      WebPEncoder::new(&mut encoded)
        .encode(&FRAME_COLORS[1].repeat(4), 2, 2, ColorType::Rgba8)
        .unwrap();
      encoded[12..].to_vec()
    };

    let last_anmf = bytes
      .windows(4)
      .rposition(|window| window == b"ANMF")
      .expect("an ANMF chunk");
    let payload_start = last_anmf + 8;
    let header: Vec<u8> = bytes[payload_start..payload_start + 16].to_vec();

    bytes.truncate(payload_start);
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&small);
    let size = (16 + small.len()) as u32;
    bytes[last_anmf + 4..last_anmf + 8].copy_from_slice(&size.to_le_bytes());
    let riff_size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());

    assert!(
      AnimatedFormat::WebP
        .decode_frame_alone(
          &bytes,
          1,
          DecodeTarget {
            width: 4,
            height: 4,
            algorithm: ImageScalingAlgorithm::Auto
          },
          ImageLimits::default(),
        )
        .is_none()
    );
  }

  #[cfg(feature = "png")]
  #[test]
  fn a_dependent_frame_declines_to_seek() {
    use png::{BitDepth, BlendOp, ColorType, Encoder};

    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 4, 4);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_animated(2, 0).unwrap();

    let mut writer = encoder.write_header().unwrap();
    writer.set_frame_delay(100, 1000).unwrap();
    writer
      .write_image_data(&FRAME_COLORS[0].repeat(16))
      .unwrap();
    writer.set_frame_delay(100, 1000).unwrap();
    writer.set_frame_dimension(2, 2).unwrap();
    writer.set_frame_position(0, 0).unwrap();
    writer.set_blend_op(BlendOp::Over).unwrap();
    writer.write_image_data(&FRAME_COLORS[1].repeat(4)).unwrap();
    writer.finish().unwrap();

    let Ok(ImageSource::Animated(apng)) = ImageSource::from_bytes(&bytes) else {
      unreachable!("valid apng");
    };

    assert!(!apng.stands_alone(1));
  }

  /// A full-canvas first frame and subframes that clear to the background, as most transparent
  /// GIFs are.
  #[cfg(feature = "gif")]
  #[test]
  fn a_frame_after_a_background_dispose_stands_alone() {
    let bytes = encoded_gif(&[(0, 100), (1, 100), (2, 100)]);

    let Ok(ImageSource::Animated(gif)) = ImageSource::from_bytes(&bytes) else {
      unreachable!("valid gif");
    };

    assert!(gif.stands_alone(2));
    assert_eq!(gif.frame_at_time(250).pixel(2, 2), FRAME_COLORS[2]);
  }

  #[cfg(feature = "png")]
  #[test]
  fn still_png_stays_a_bitmap() {
    use png::{BitDepth, ColorType, Encoder};

    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 4, 4);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer
      .write_image_data(&FRAME_COLORS[0].repeat(16))
      .unwrap();
    writer.finish().unwrap();

    assert_matches!(ImageSource::from_bytes(&bytes), Ok(ImageSource::Bitmap(_)));
  }

  /// One 4x4 solid frame per `(color index, delay ms)` pair, as an animated WebP.
  #[cfg(feature = "webp")]
  fn encoded_animated_webp(frames: &[(usize, u32)]) -> Vec<u8> {
    fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
      let mut bytes = id.to_vec();
      bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
      bytes.extend_from_slice(payload);
      if payload.len() % 2 == 1 {
        bytes.push(0);
      }
      bytes
    }

    fn still_frame(color: [u8; 4]) -> Vec<u8> {
      use image_webp::{ColorType, WebPEncoder};

      let pixels: Vec<u8> = color.iter().copied().cycle().take(4 * 4 * 4).collect();
      let mut bytes = Vec::new();
      WebPEncoder::new(&mut bytes)
        .encode(&pixels, 4, 4, ColorType::Rgba8)
        .unwrap();

      // Keep only the bitstream chunk; the ANMF wraps it in its own container.
      bytes[12..].to_vec()
    }

    let mut body = chunk(b"VP8X", &[0b0000_0010, 0, 0, 0, 3, 0, 0, 3, 0, 0]);
    body.extend_from_slice(&chunk(b"ANIM", &[0, 0, 0, 0, 0, 0]));

    for &(color, duration_ms) in frames {
      let mut payload = vec![0, 0, 0, 0, 0, 0, 3, 0, 0, 3, 0, 0];
      // Bit 1 set: replace the canvas rect instead of alpha-blending onto it.
      payload.extend_from_slice(&duration_ms.to_le_bytes()[..3]);
      payload.push(0b0000_0010);
      payload.extend_from_slice(&still_frame(FRAME_COLORS[color]));
      body.extend_from_slice(&chunk(b"ANMF", &payload));
    }

    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WEBP");
    bytes.extend_from_slice(&body);

    bytes
  }

  #[cfg(feature = "webp")]
  fn animated_webp_source(frames: &[(usize, u32)]) -> AnimatedSource {
    let Ok(ImageSource::Animated(animated)) =
      ImageSource::from_bytes(&encoded_animated_webp(frames))
    else {
      unreachable!("valid animated webp");
    };
    animated
  }

  #[cfg(feature = "gif")]
  fn gif_source(frames: &[(usize, u32)]) -> AnimatedSource {
    let Ok(ImageSource::Animated(animated)) = ImageSource::from_bytes(&encoded_gif(frames)) else {
      unreachable!("valid gif");
    };
    animated
  }

  #[cfg(feature = "webp")]
  #[test]
  fn animated_webp_walks_its_frame_timeline() {
    let webp = animated_webp_source(&[(0, 100), (1, 100), (2, 100)]);

    assert_eq!(webp.dimensions(), (4, 4));
    assert_eq!(webp.frame_at_time(0).pixel(2, 2), FRAME_COLORS[0]);
    assert_eq!(webp.frame_at_time(150).pixel(2, 2), FRAME_COLORS[1]);
    assert_eq!(webp.frame_at_time(250).pixel(2, 2), FRAME_COLORS[2]);
    assert_eq!(webp.frame_at_time(350).pixel(2, 2), FRAME_COLORS[0]);
  }

  #[cfg(feature = "webp")]
  #[test]
  fn animated_webp_frames_cover_the_draw_box() {
    let webp = animated_webp_source(&[(0, 100), (1, 100)]);
    let smaller = webp
      .sample(
        150,
        2,
        2,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;

    assert_eq!((smaller.width(), smaller.height()), (2, 2));
    assert_eq!(smaller.pixel(1, 1), FRAME_COLORS[1]);
  }

  #[cfg(feature = "webp")]
  #[test]
  fn animated_webp_decodes_as_a_still_first_frame() {
    let bytes = encoded_animated_webp(&[(0, 100), (1, 100)]);
    let buffer = crate::resources::image_decoder::decode_image(&bytes).unwrap();

    assert_eq!((buffer.width(), buffer.height()), (4, 4));
    assert_eq!(buffer.pixel(2, 2), FRAME_COLORS[0]);
  }

  #[cfg(feature = "webp")]
  #[test]
  fn still_webp_stays_a_bitmap() {
    use image_webp::{ColorType, WebPEncoder};

    let mut bytes = Vec::new();
    WebPEncoder::new(&mut bytes)
      .encode(&[255, 0, 0, 255].repeat(16), 4, 4, ColorType::Rgba8)
      .unwrap();

    assert_matches!(ImageSource::from_bytes(&bytes), Ok(ImageSource::Bitmap(_)));
  }

  #[test]
  fn sniffs_common_formats() {
    assert_eq!(
      sniff_mime(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
      "image/png"
    );
    assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), "image/jpeg");
    assert_eq!(sniff_mime(b"GIF89a"), "image/gif");
    assert_eq!(sniff_mime(br#"<svg xmlns="...">"#), "image/svg+xml");
    assert_eq!(sniff_mime(b"\0\0"), "application/octet-stream");
    assert_eq!(
      sniff_mime(br#"<?xml version="1.0"?><rss/>"#),
      "application/octet-stream"
    );
  }

  #[test]
  fn svg_is_told_by_its_root_element() {
    let long_comment = format!("<!-- {} --><svg/>", "x".repeat(400));

    for markup in [
      "<svg/>",
      "\u{FEFF}\n <svg>",
      "<svg:svg xmlns:svg='http://www.w3.org/2000/svg'/>",
      "<?xml version='1.0'?><!DOCTYPE svg PUBLIC '-//W3C//DTD SVG 1.1//EN' 'svg11.dtd'><svg />",
      "<!DOCTYPE svg [ <!ENTITY a '[b]'> ]><svg/>",
      r#"<!DOCTYPE svg [<!ENTITY a "]>">]><svg/>"#,
      "<!DOCTYPE svg [<!-- it's ]> --><?p ]> ' ?>]><svg/>",
      long_comment.as_str(),
    ] {
      assert!(is_svg_bytes(markup.as_bytes()), "{markup}");
    }

    for other in [
      "https://example.com/icon?q=<svg",
      "<html><svg/></html>",
      "<svg-icon/>",
      "<!-- <svg/> -->",
      "",
    ] {
      assert!(!is_svg_bytes(other.as_bytes()), "{other}");
    }
  }

  #[test]
  fn the_root_is_not_looked_for_in_a_comment() {
    let markup = "<!-- <svg> --><svg width='4'/>";

    assert_eq!(
      svg_root_name_end(markup.as_bytes()).map(|end| &markup[end..]),
      Some(" width='4'/>")
    );
  }

  #[test]
  fn to_data_url_matches_rfc4648_vectors() {
    assert_eq!(to_data_url("x", b""), "data:x;base64,");
    assert_eq!(to_data_url("x", b"f"), "data:x;base64,Zg==");
    assert_eq!(to_data_url("x", b"fo"), "data:x;base64,Zm8=");
    assert_eq!(to_data_url("x", b"foo"), "data:x;base64,Zm9v");
    assert_eq!(to_data_url("x", b"foob"), "data:x;base64,Zm9vYg==");
    assert_eq!(to_data_url("x", b"fooba"), "data:x;base64,Zm9vYmE=");
    assert_eq!(to_data_url("x", b"foobar"), "data:x;base64,Zm9vYmFy");
  }

  /// The key of `svg`'s picture at 4 by 4 as the content of an `svg` element of `color`.
  #[cfg(feature = "svg")]
  fn picture_key(svg: &str, color: Color) -> Option<u64> {
    let source: SvgSource = svg.parse().ok()?;

    source
      .picture(
        &BoxStyle::with_current_color(color.into()).for_svg_element(),
        Size {
          width: 4.0,
          height: 4.0,
        },
      )
      .key()
  }

  // A picture is shared by hosts of other colors exactly when its layout reads no host color.
  #[cfg(feature = "svg")]
  #[test]
  fn a_picture_key_follows_the_host_color_its_layout_reads() {
    let nested = to_data_url(
      "image/svg+xml",
      br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="currentColor"/></svg>"#,
    );
    let reads_the_host = [
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="currentColor"/></svg>"#,
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4" color="currentColor"><rect width="4" height="4" fill="currentColor"/></svg>"#,
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><style>svg { color: inherit }</style><rect width="4" height="4" fill="currentColor"/></svg>"#,
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><style>svg { color: color-mix(in srgb, currentColor, white) }</style><rect width="4" height="4" fill="currentColor"/></svg>"#,
    ];
    // A nested image is a document of its own, isolated from the host as any image is.
    let reads_none = [
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4" color="#00ff00"><rect width="4" height="4" fill="currentColor"/></svg>"##.to_owned(),
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#00ff00"/></svg>"##.to_owned(),
      format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image width="4" height="4" href="{nested}"/></svg>"#
      ),
    ];
    let red = Color([255, 0, 0, 255]);
    let blue = Color([0, 0, 255, 255]);

    for svg in reads_the_host {
      assert_ne!(picture_key(svg, red), picture_key(svg, blue), "{svg}");
    }

    for svg in &reads_none {
      assert_eq!(picture_key(svg, red), picture_key(svg, blue), "{svg}");
    }
  }

  // Text falls back through the families a render names, and `ch` and `ex` read the face it
  // picks, so a picture that reads either is not shared by renders that name other families.
  #[cfg(feature = "svg")]
  #[test]
  fn a_picture_key_follows_the_fonts_its_layout_reads() -> Result<(), ImageError> {
    let fonts = Fonts::default();
    let key = |svg: &str, fallbacks: &str| -> Result<Option<u64>, ImageError> {
      let source: SvgSource = svg.parse()?;
      let fallbacks = FontFamily::from_css_str(fallbacks).ok();
      let host = BoxStyle::builder()
        .fonts(fonts.snapshot_with_fallbacks(fallbacks.as_ref()))
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::new((4, 4)))
            .build(),
        )
        .build();

      Ok(
        source
          .picture(
            &host,
            Size {
              width: 4.0,
              height: 4.0,
            },
          )
          .key(),
      )
    };
    let nested = to_data_url(
      "image/svg+xml",
      br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="1ch" height="4"/></svg>"#,
    );
    let reads_fonts = [
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><text y="4">a</text></svg>"#.to_owned(),
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="1ch" height="4"/></svg>"#.to_owned(),
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" style="stroke-width: 1ex" stroke="red"/></svg>"#.to_owned(),
      format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image width="4" height="4" href="{nested}"/></svg>"#
      ),
    ];
    let reads_none = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="1em" height="4"/></svg>"#;

    for svg in &reads_fonts {
      assert_eq!(key(svg, "A")?, key(svg, "A")?, "{svg}");
      assert_ne!(key(svg, "A")?, key(svg, "B")?, "{svg}");
    }

    assert_eq!(key(reads_none, "A")?, key(reads_none, "B")?);
    Ok(())
  }

  /// The bytes the picture of `svg`, a 4 by 4 document around `body`, retains.
  #[cfg(feature = "svg")]
  fn picture_bytes(body: &str) -> Result<usize, ImageError> {
    let source: SvgSource =
      format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">{body}</svg>"#)
        .parse()?;

    Ok(
      source
        .picture(
          &BoxStyle::with_current_color(Color([0, 0, 0, 255]).into()),
          Size {
            width: 4.0,
            height: 4.0,
          },
        )
        .estimated_bytes(),
    )
  }

  // A filter's kernel counts against the picture budget, as its picture keeps it.
  #[cfg(feature = "svg-raster")]
  #[test]
  fn a_picture_weighs_the_filters_it_keeps() -> Result<(), ImageError> {
    let bytes = |filter: &str| {
      picture_bytes(&format!(
        r#"{filter}<rect width="4" height="4" filter="url(#f)"/>"#
      ))
    };
    let small = bytes(r#"<filter id="f"><feConvolveMatrix order="1" kernelMatrix="1"/></filter>"#)?;
    let large = bytes(
      r#"<filter id="f"><feConvolveMatrix order="9" kernelMatrix="1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1"/></filter>"#,
    )?;

    assert!(
      large >= small + 80 * size_of::<f32>(),
      "{small} then {large}"
    );
    Ok(())
  }

  // A gradient's stops and a stroke's dashes count against the picture budget, as its picture keeps
  // them.
  #[cfg(feature = "svg")]
  #[test]
  fn a_picture_weighs_the_stops_and_dashes_it_keeps() -> Result<(), ImageError> {
    let gradient = |stops: usize| {
      let stops: String = (0..stops)
        .map(|stop| {
          let color = ["red", "blue"][stop % 2];

          format!(
            r#"<stop offset="{}" stop-color="{color}"/>"#,
            stop as f32 / stops as f32
          )
        })
        .collect();

      picture_bytes(&format!(
        r#"<linearGradient id="g">{stops}</linearGradient><rect width="4" height="4" fill="url(#g)"/>"#
      ))
    };
    let dashed = |dashes: usize| {
      let dashes = vec!["1"; dashes].join(" ");

      picture_bytes(&format!(
        r#"<line x2="4" stroke="red" stroke-dasharray="{dashes}"/>"#
      ))
    };

    assert!(gradient(64)? >= gradient(2)? + 60 * size_of::<SvgGradientStop>());
    assert!(dashed(64)? >= dashed(2)? + 60 * size_of::<f32>());
    Ok(())
  }

  // The markup a vector backend embeds for an `svg` element carries the host color as a root
  // presentation attribute, so a standalone viewer resolves it identically.
  #[cfg(feature = "svg")]
  #[test]
  fn svg_embedded_source_injects_the_host_color_it_reads() -> Result<(), ImageError> {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="currentColor"/></svg>"#;
    let source: SvgSource = svg.parse()?;
    let image = BoxStyle::with_current_color(Color([255, 0, 0, 255]).into());
    let red = image.for_svg_element();
    let small = Size::new(4.0, 4.0);

    let injected = source.embedded_source(&red, small);
    assert!(injected.starts_with(r#"<svg color="rgb(255, 0, 0)""#));
    // An image reads nothing of its host.
    assert!(matches!(
      source.embedded_source(&image, small),
      Cow::Borrowed(_)
    ));

    // A host color outside sRGB keeps its full value, which a `color-mix()` in the document reads.
    let wide_gamut = BoxStyle::with_current_color(AbsoluteColor::from_color_space(
      ColorSpace::Srgb,
      [Some(2.0), Some(0.0), Some(0.0)],
      Some(1.0),
    ))
    .for_svg_element();

    assert!(
      source
        .embedded_source(&wide_gamut, small)
        .starts_with(r#"<svg color="color(srgb 2 0 0)""#)
    );

    // A stylesheet that escapes the keyword still takes the host color.
    let escaped = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><style>rect { fill: currentcol\6f r }</style><rect width="4" height="4"/></svg>"#;
    let source: SvgSource = escaped.parse()?;

    assert!(
      source
        .embedded_source(&red, small)
        .starts_with(r#"<svg color="rgb(255, 0, 0)""#)
    );

    let own = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4" color="#00ff00"><rect width="4" height="4" fill="currentColor"/></svg>"##;
    let source: SvgSource = own.parse()?;

    assert!(matches!(
      source.embedded_source(&red, small),
      Cow::Borrowed(_)
    ));

    // A document that reads no color keeps its markup, so `svg[color]` still does not match.
    let selected = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><style>svg[color] rect { fill: blue }</style><rect width="4" height="4" fill="red"/></svg>"#;
    let source: SvgSource = selected.parse()?;

    assert!(matches!(
      source.embedded_source(&red, small),
      Cow::Borrowed(_)
    ));

    // A media query reads the viewport the image is drawn at, not its own canvas.
    let wide = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><style>rect { fill: red } @media (min-width: 8px) { rect { fill: currentColor } }</style><rect width="4" height="4"/></svg>"#;
    let source: SvgSource = wide.parse()?;

    assert!(matches!(
      source.embedded_source(&red, small),
      Cow::Borrowed(_)
    ));
    assert!(
      source
        .embedded_source(&red, Size::new(16.0, 16.0))
        .starts_with(r#"<svg color="rgb(255, 0, 0)""#)
    );
    Ok(())
  }

  /// `<text>` inside `clipPath` and `foreignObject` must not break parsing.
  #[cfg(feature = "svg")]
  #[test]
  fn svg_with_unsupported_nodes_still_parses() -> Result<(), ImageError> {
    let clip_path_text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><clipPath id="c"><text>x</text></clipPath><rect width="8" height="8" fill="#ff0000" clip-path="url(#c)"/></svg>"##;
    let foreign_object = r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><foreignObject width="8" height="8"><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject><rect width="8" height="8" fill="#ff0000"/></svg>"##;

    SvgSource::from_str(clip_path_text)?;
    SvgSource::from_str(foreign_object)?;
    Ok(())
  }

  #[test]
  fn bitmap_renders_sampled() -> Result<(), ImageError> {
    let bitmap = [[12, 34, 56, 200], [78, 90, 12, 255], [0; 4], [0; 4]].concat();
    let buffer = ImageBuffer::from_rgba_bytes(bitmap, 2, 2).unwrap();
    let image = ImageSource::from(buffer);

    let rendered = image.render_for_layout(
      2,
      2,
      ImageScalingAlgorithm::Auto,
      0,
      &BoxStyle::with_current_color(Color::black().into()),
    )?;

    assert!(matches!(rendered, RenderedImage::Sampled { .. }));
    Ok(())
  }

  #[test]
  fn bitmap_render_for_layout_keeps_sampling_parameters() -> Result<(), ImageError> {
    let bitmap = [
      [255, 0, 0, 255],
      [0, 255, 0, 255],
      [0, 0, 255, 255],
      [255, 255, 255, 255],
    ]
    .concat();
    let buffer = ImageBuffer::from_rgba_bytes(bitmap, 2, 2).unwrap();
    let image = ImageSource::from(buffer);

    let rendered = image.render_for_layout(
      4,
      4,
      ImageScalingAlgorithm::Pixelated,
      0,
      &BoxStyle::with_current_color(Color::black().into()),
    )?;
    let RenderedImage::Sampled {
      width,
      height,
      algorithm: algo,
      ..
    } = rendered
    else {
      return Ok(());
    };

    assert_eq!(width, 4);
    assert_eq!(height, 4);
    assert_matches!(algo, ImageScalingAlgorithm::Pixelated);
    Ok(())
  }

  #[cfg(feature = "svg")]
  #[test]
  fn svg_is_drawable_only_at_a_nonzero_size_within_budget() {
    let source: ImageSource = "<svg width=\"1\" height=\"1\"/>"
      .parse::<SvgSource>()
      .unwrap()
      .into();

    assert!(source.is_drawable_at(8192, 8192));
    assert!(!source.is_drawable_at(8193, 8192));
    assert!(!source.is_drawable_at(0, 8));
    assert!(!source.is_drawable_at(8, 0));
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_source_rejects_undecodable_stream() {
    let result = ImageSource::from_bytes(b"GIF89a\x01\x02\x03");
    assert_matches!(result, Err(_));
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_stills_ignore_animation_limits() {
    let gif = encoded_gif(&[(0, 100)]);
    for limits in [
      ImageLimits::builder().max_animation_frames(0).build(),
      ImageLimits::builder().max_animation_pixels(15).build(),
    ] {
      let cache = CacheOptions::builder().image_limits(limits).build();
      let source = cache.decode_image(&gif, ImageCacheMode::Auto).unwrap();
      assert_eq!(source.dimensions(), (4.0, 4.0));
      let ImageSource::Animated(source) = source else {
        panic!("expected a GIF source");
      };
      assert_eq!(source.frame_at_time(0).pixel(0, 0), FRAME_COLORS[0]);
      assert_eq!(gif_frame_infos(&gif, limits).unwrap().len(), 1);
      assert!(
        cache
          .decode_image(&encoded_gif(&[(0, 100), (1, 100)]), ImageCacheMode::Auto)
          .is_err()
      );
    }
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_empty_frames_keep_the_canvas() {
    for (width, height) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
      let mut gif = *b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b";
      gif[24] = width;
      gif[26] = height;
      for interlaced in [false, true] {
        gif[28] = if interlaced { 0x40 } else { 0 };
        let infos = gif_frame_infos(&gif, ImageLimits::default()).unwrap();
        assert_eq!(infos.len(), 1);
        let decodes = (width > 0 && height > 0) || (interlaced && height == 0);
        assert_eq!(ImageSource::from_bytes(&gif).is_ok(), decodes);
      }
    }
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_source_rejects_a_canvas_without_pixels() {
    for edge in [6..8, 8..10] {
      let mut gif = encoded_gif(&[(0, 10)]);

      gif[edge].fill(0);
      assert_matches!(ImageSource::from_bytes(&gif), Err(_));
    }
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_source_frame_selection_follows_frame_durations() {
    let gif = gif_source(&[(0, 10), (1, 20), (2, 30)]);
    let samples = [
      (0, 0),
      (9, 0),
      (10, 1),
      (29, 1),
      (30, 2),
      (59, 2),
      (60, 0),
      (75, 1),
    ];

    for (time_ms, frame) in samples {
      assert_eq!(gif.frame_at_time(time_ms).pixel(2, 2), FRAME_COLORS[frame]);
    }
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_source_zero_delay_clamps_to_one_ms() {
    let gif = gif_source(&[(0, 0), (1, 0)]);

    assert_eq!(gif.frame_at_time(0).pixel(2, 2), FRAME_COLORS[0]);
    assert_eq!(gif.frame_at_time(1).pixel(2, 2), FRAME_COLORS[1]);
    assert_eq!(gif.frame_at_time(2).pixel(2, 2), FRAME_COLORS[0]);
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_later_frame_decodes_at_draw_size() {
    let gif = gif_source(&[(0, 10), (1, 10), (2, 10)]);

    let scaled = gif
      .sample(
        15,
        2,
        2,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;
    assert_eq!((scaled.width(), scaled.height()), (2, 2));

    let smaller = gif
      .sample(
        15,
        1,
        1,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;
    assert_eq!((smaller.width(), smaller.height()), (1, 1));

    let larger = gif
      .sample(
        15,
        4,
        4,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;
    assert_eq!((larger.width(), larger.height()), (4, 4));
  }

  #[cfg(feature = "gif")]
  #[test]
  fn first_frame_covers_the_draw_box() {
    let gif = gif_source(&[(0, 10), (1, 10)]);

    let first = gif
      .sample(
        0,
        2,
        2,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;
    assert_eq!((first.width(), first.height()), (2, 2));
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_scaled_frame_matches_resized_native() {
    use crate::resources::image_resampler::resample_premultiplied;

    let source = gif_source(&[(0, 10), (1, 10)]);
    let (width, height) = source.dimensions();
    let native = source
      .sample(
        15,
        width,
        height,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;
    let scaled = gif_source(&[(0, 10), (1, 10)])
      .sample(
        15,
        2,
        2,
        ImageScalingAlgorithm::Auto,
        None,
        &crate::diagnostics::Warnings::empty(),
      )
      .0;

    let expected = resample_premultiplied(
      native.data(),
      (native.width(), native.height()),
      (2, 2),
      ImageScalingAlgorithm::Auto,
    )
    .unwrap();
    assert_eq!(scaled.data(), expected.data());
  }

  #[cfg(feature = "gif")]
  #[test]
  fn gif_dimensions_come_from_header() {
    let gif = gif_source(&[(0, 10), (1, 10)]);
    assert_eq!(gif.dimensions(), (4, 4));
  }
}

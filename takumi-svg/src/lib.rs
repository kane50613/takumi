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
//! Vector SVG output for takumi.
//!
//! [`render`] turns a node tree into SVG elements such as `<rect>`, `<path>`, `<linearGradient>`,
//! `<radialGradient>`, `<filter>`, `<clipPath>`, `<mask>`, glyph outline `<path>`s, and
//! embedded `<image>`s. It does not wrap a rasterized bitmap in a `data:` URL. The document is
//! written straight into one string, and every value the renderer does not generate itself, such
//! as an image `href`, is XML-escaped.
//!
//! In the `takumi` crate, enable the `svg-backend` feature and call `takumi::render_svg`.
//!
//! Coverage:
//!
//! - Backgrounds, borders, border-radius (backgrounds and clip).
//! - Linear and radial gradients; conic via a wedge-path approximation.
//! - Box-shadow.
//! - Text covers glyph outlines, decorations, text-shadow, and `-webkit-text-stroke`.
//! - Bitmap and emoji glyphs, images.
//! - Clip-path, `mask-image`, overflow, opacity, and blend modes.
//! - Filter and backdrop-filter (`<filter>` chains; the backdrop is what the
//!   scene drew before the element, written once and drawn again by `<use>`).
//! - Affine transforms.

mod document;
mod filter;
mod gradient;
mod image;
mod render;
mod scene_emit;
mod svg_image;
mod text;

use std::sync::Arc;

pub use render::{PageSvg, render};
pub use takumi_core::RenderOptions as SvgOptions;
use takumi_core::{
  content_key::ContentKey, context::LocalTimeKey, geometry::Rect, painter::BoxFrame,
  path_data::edges_path_data, style::LineJoin,
};

pub(crate) use document::SvgDocument;

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Straight-alpha RGBA color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Rgba(pub [u8; 4]);

impl Rgba {
  pub(crate) const TRANSPARENT: Self = Self([0, 0, 0, 0]);

  /// `#rgb` or `#rrggbb` hex; alpha goes in a separate `*-opacity`.
  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  pub(crate) fn write_hex(self, out: &mut String) {
    let channels = &self.0[..3];
    let collapsible = channels.iter().all(|c| c >> 4 == c & 0x0f);
    out.push('#');

    let mut push = |digit: u8| out.push(HEX_DIGITS[digit as usize] as char);

    for c in channels {
      if !collapsible {
        push(c >> 4);
      }
      push(c & 0x0f);
    }
  }

  /// Alpha as a 0.0–1.0 opacity value.
  pub(crate) fn opacity(self) -> f32 {
    self.0[3] as f32 / 255.0
  }
}

/// An axis-aligned `x`/`y`/`width`/`height` rectangle in absolute SVG user space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
  pub x: f32,
  pub y: f32,
  pub w: f32,
  pub h: f32,
}

impl Frame {
  pub(crate) fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
    Self { x, y, w, h }
  }

  /// `frame`'s border box.
  pub(crate) fn border_box(frame: BoxFrame) -> Self {
    Self::new(
      frame.origin.x,
      frame.origin.y,
      frame.layout.size.width,
      frame.layout.size.height,
    )
  }

  /// `frame`'s content box.
  pub(crate) fn content_box(frame: BoxFrame) -> Self {
    let BoxFrame { layout, origin } = frame;

    // Summed one side at a time, which rounds unlike `content_box_offset`.
    Self::new(
      origin.x + layout.border.left + layout.padding.left,
      origin.y + layout.border.top + layout.padding.top,
      layout.content_box_width(),
      layout.content_box_height(),
    )
  }

  /// Path `d` data tracing the rectangle.
  pub(crate) fn path_data(self) -> String {
    edges_path_data(Rect {
      left: self.x,
      top: self.y,
      right: self.x + self.w,
      bottom: self.y + self.h,
    })
  }
}

/// A stroke painted around glyph outlines: `-webkit-text-stroke` or faux bold.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GlyphStroke {
  pub color: Rgba,
  pub width: f32,
  pub join: LineJoin,
}

/// A single stop in a gradient.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GradientStop {
  /// Offset along the gradient, 0.0–1.0.
  pub offset: f32,
  /// Stop color.
  pub color: Rgba,
}

/// What an embedded image was made from, so a repeat reuses its encoding and its definition.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum ImageKey {
  /// The image `src` resolves to, with the host `color` an `svg` element's content takes and, for
  /// an SVG source, the bits of the viewport it is drawn at, which its media queries read.
  Src {
    src: Arc<str>,
    current_color: Option<[u8; 4]>,
    viewport: Option<[u32; 2]>,
    time_ms: LocalTimeKey,
  },
  /// A bitmap inside an SVG image, by the key of its bytes or pixels.
  SvgBitmap(ContentKey),
  /// A bitmap glyph of face `index` in the font `font` at a size.
  BitmapGlyph {
    font: ContentKey,
    index: u32,
    glyph: u32,
    size: u32,
  },
}

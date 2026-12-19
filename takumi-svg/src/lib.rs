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
//! - Filter and backdrop-filter (`<filter>` chains; the backdrop is the scene
//!   replayed up to the element).
//! - Affine transforms.

mod box_model;
mod gradient;
mod href;
mod image;
mod render;
mod scene_emit;
mod svg_image;
mod text;

use std::{borrow::Cow, io, mem, rc::Rc, str, sync::Arc};

use href::{Href, fill_holes};
#[cfg(feature = "zlib")]
pub use render::render;
pub use render::{SvgOptions, render_deflating};
use rustc_hash::FxHashMap;
use takumi_core::{
  context::RenderContext,
  filter::ColorMatrix,
  geometry::{PathCommand, Rect, Size},
  painter::{BoxFrame, FillShape, StrokeStyle},
  path_data::{Num, NumBuf, edges_path_data, path_data, quantize_path, write_path_data},
  resources::{deflate::Deflating, glyph::ResolvedOutlineGlyph},
  shadow::SizedShadow,
  style::{Affine, FillRule, Filter, FilterReference, LineJoin, ToCss},
};

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const INDENT_SPACES: &str = "                                                                ";

/// Straight-alpha RGBA color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Rgba(pub [u8; 4]);

impl Rgba {
  pub(crate) const TRANSPARENT: Self = Self([0, 0, 0, 0]);

  /// `#rgb` or `#rrggbb` hex written into a stack buffer; alpha goes in a separate `*-opacity`.
  fn hex_buf(self) -> ([u8; 7], usize) {
    let [r, g, b, _] = self.0;
    let collapsible = |c: u8| c >> 4 == c & 0x0f;
    if collapsible(r) && collapsible(g) && collapsible(b) {
      (
        [
          b'#',
          HEX_DIGITS[(r & 0x0f) as usize],
          HEX_DIGITS[(g & 0x0f) as usize],
          HEX_DIGITS[(b & 0x0f) as usize],
          0,
          0,
          0,
        ],
        4,
      )
    } else {
      (
        [
          b'#',
          HEX_DIGITS[(r >> 4) as usize],
          HEX_DIGITS[(r & 0x0f) as usize],
          HEX_DIGITS[(g >> 4) as usize],
          HEX_DIGITS[(g & 0x0f) as usize],
          HEX_DIGITS[(b >> 4) as usize],
          HEX_DIGITS[(b & 0x0f) as usize],
        ],
        7,
      )
    }
  }

  /// `#rgb` or `#rrggbb` hex; alpha goes in a separate `*-opacity`.
  fn hex(self) -> String {
    let (buf, len) = self.hex_buf();
    str::from_utf8(&buf[..len]).unwrap_or("#000").to_owned()
  }

  /// Alpha as a 0.0–1.0 opacity value.
  fn opacity(self) -> f32 {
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

/// An SVG document built incrementally: gradients and filters written where defined, glyph and
/// image definitions deferred to a trailing `<defs>`.
pub(crate) struct SvgDocument {
  out: String,
  depth: usize,
  should_line_break: bool,
  next_id: u32,
  /// Interned glyph outlines in glyph space, emitted as `<defs>` by [`Self::finish`].
  glyph_defs: Vec<Rc<str>>,
  glyph_ids: FxHashMap<Rc<str>, u32>,
  /// Interned ids by outline and the linear part of its placement, so a repeated glyph skips
  /// formatting its path. `None` for an outline that draws nothing.
  glyph_keys: FxHashMap<(u64, [u32; 4]), Option<u32>>,
  /// `data:` URLs by what they encode, `None` for an image that would not encode.
  image_hrefs: FxHashMap<ImageKey, Option<Href>>,
  /// The `data:` URLs whose PNG data still deflates, which [`Href::Deflating`] indexes.
  deflating: Vec<Deflating<String>>,
  /// Where in `out` each URL of `deflating` goes, by offset and index, the offsets in order.
  holes: Vec<(usize, usize)>,
  /// Images drawn at their own pixel size, emitted as `<defs>` by [`Self::finish`].
  image_defs: Vec<ImageDef>,
  image_ids: FxHashMap<ImageKey, u32>,
  /// Interned silhouette filters by flood color.
  silhouette_filters: FxHashMap<Rgba, String>,
  /// Each open transformed group's transform onto the root, innermost last.
  transforms: Vec<Affine>,
  /// The root viewport in root user space.
  viewport: Frame,
}

impl SvgDocument {
  /// Creates a document with the given pixel viewport and writes the root
  /// `<svg>` open tag.
  pub(crate) fn new(width: f32, height: f32) -> io::Result<Self> {
    let viewport = Frame::new(0.0, 0.0, width, height);
    let mut doc = Self {
      out: String::with_capacity(4096),
      depth: 0,
      should_line_break: false,
      next_id: 0,
      glyph_defs: Vec::new(),
      glyph_ids: FxHashMap::default(),
      glyph_keys: FxHashMap::default(),
      image_hrefs: FxHashMap::default(),
      deflating: Vec::new(),
      holes: Vec::new(),
      image_defs: Vec::new(),
      image_ids: FxHashMap::default(),
      silhouette_filters: FxHashMap::default(),
      transforms: Vec::new(),
      viewport,
    };

    doc.start_tag("svg");
    doc.attr_raw("xmlns", "http://www.w3.org/2000/svg");
    doc.attr_num("width", width);
    doc.attr_num("height", height);
    doc.out.push_str(" viewBox=\"0 0 ");
    doc.push_num(width);
    doc.out.push(' ');
    doc.push_num(height);
    doc.out.push('"');
    doc.finish_open_tag();
    Ok(doc)
  }

  /// Allocates a document-unique id and its `url(#id)` reference.
  fn alloc_id(&mut self, prefix: &str) -> (String, String) {
    let id = format!("{prefix}{}", self.next_id);
    let reference = format!("url(#{id})");

    self.next_id += 1;
    (id, reference)
  }

  fn push_indent(&mut self) {
    self.out.push('\n');
    let mut spaces = self.depth * 2;
    while spaces > 0 {
      let chunk = spaces.min(INDENT_SPACES.len());
      self.out.push_str(&INDENT_SPACES[..chunk]);
      spaces -= chunk;
    }
  }

  pub(crate) fn start_tag(&mut self, name: &str) {
    if self.should_line_break {
      self.push_indent();
    }
    self.out.push('<');
    self.out.push_str(name);
  }

  pub(crate) fn finish_open_tag(&mut self) {
    self.out.push('>');
    self.depth += 1;
    self.should_line_break = true;
  }

  pub(crate) fn finish_empty_tag(&mut self) {
    self.out.push_str("/>");
    self.should_line_break = true;
  }

  pub(crate) fn close_tag(&mut self, name: &str) {
    self.depth -= 1;
    if self.should_line_break {
      self.push_indent();
    }
    self.out.push_str("</");
    self.out.push_str(name);
    self.out.push('>');
    self.should_line_break = true;
  }

  fn push_num(&mut self, value: f32) {
    let mut buf = NumBuf::new();
    self.out.push_str(Num(value).format(&mut buf));
  }

  /// Writes `values` separated by spaces.
  fn push_num_list(&mut self, values: &[f32]) {
    for (i, &value) in values.iter().enumerate() {
      if i > 0 {
        self.out.push(' ');
      }
      self.push_num(value);
    }
  }

  fn push_u32(&mut self, value: u32) {
    self.out.push_str(itoa::Buffer::new().format(value));
  }

  /// Writes ` key="`, which the caller follows with the value and a closing `"`.
  fn open_attr(&mut self, key: &str) {
    self.out.push(' ');
    self.out.push_str(key);
    self.out.push_str("=\"");
  }

  pub(crate) fn attr_raw(&mut self, key: &str, value: &str) {
    self.open_attr(key);
    self.out.push_str(value);
    self.out.push('"');
  }

  pub(crate) fn attr_path_data(&mut self, key: &str, commands: &[PathCommand], transform: Affine) {
    self.open_attr(key);
    write_path_data(&mut self.out, commands, transform);
    self.out.push('"');
  }

  pub(crate) fn attr_escaped(&mut self, key: &str, value: &str) {
    self.open_attr(key);
    push_xml_escaped(&mut self.out, value);
    self.out.push('"');
  }

  pub(crate) fn attr_num(&mut self, key: &str, value: f32) {
    self.open_attr(key);
    self.push_num(value);
    self.out.push('"');
  }

  pub(crate) fn attr_num_list(&mut self, key: &str, values: &[f32]) {
    self.open_attr(key);
    self.push_num_list(values);
    self.out.push('"');
  }

  fn attr_hex(&mut self, key: &str, color: Rgba) {
    let (buf, len) = color.hex_buf();
    self.open_attr(key);
    if let Ok(s) = str::from_utf8(&buf[..len]) {
      self.out.push_str(s);
    }
    self.out.push('"');
  }

  /// Writes `color` as `key` and its alpha as `opacity_key`.
  fn attr_color(&mut self, key: &str, opacity_key: &str, color: Rgba) {
    self.attr_hex(key, color);
    self.attr_opacity(opacity_key, color.opacity());
  }

  pub(crate) fn attr_opacity(&mut self, key: &str, opacity: f32) {
    if opacity < 1.0 {
      self.attr_num(key, opacity);
    }
  }

  pub(crate) fn attr_frame(&mut self, rect: Frame) {
    self.attr_num("x", rect.x);
    self.attr_num("y", rect.y);
    self.attr_num("width", rect.w);
    self.attr_num("height", rect.h);
  }

  pub(crate) fn attr_matrix(&mut self, key: &str, transform: Affine) {
    self.open_attr(key);
    self.out.push_str("matrix(");
    self.push_num_list(&transform.to_cols_array());
    self.out.push_str(")\"");
  }

  fn attr_glyph_paint(&mut self, fill: Rgba, stroke: Option<GlyphStroke>) {
    self.attr_color("fill", "fill-opacity", fill);
    if let Some(stroke) = stroke {
      self.attr_color("stroke", "stroke-opacity", stroke.color);
      self.attr_num("stroke-width", stroke.width);
      if stroke.join != LineJoin::Miter {
        self.attr_raw("stroke-linejoin", &stroke.join.to_css_string());
      }
    }
  }

  /// Appends a solid-fill rectangle.
  pub(crate) fn rect(&mut self, rect: Frame, fill: Rgba) -> io::Result<()> {
    self.start_tag("rect");
    self.attr_frame(rect);
    self.attr_color("fill", "fill-opacity", fill);
    self.finish_empty_tag();
    Ok(())
  }

  /// Appends a rectangle filled with a paint reference (e.g. a gradient `url(#id)`).
  pub(crate) fn rect_paint(&mut self, rect: Frame, paint: &str) -> io::Result<()> {
    self.start_tag("rect");
    self.attr_frame(rect);
    self.attr_raw("fill", paint);
    self.finish_empty_tag();
    Ok(())
  }

  /// Appends a filled path.
  pub(crate) fn fill_path(&mut self, data: &str, fill: Rgba, rule: FillRule) -> io::Result<()> {
    self.start_tag("path");
    self.attr_raw("d", data);
    self.attr_color("fill", "fill-opacity", fill);
    if rule == FillRule::EvenOdd {
      self.attr_raw("fill-rule", "evenodd");
    }
    self.finish_empty_tag();
    Ok(())
  }

  /// Appends a filled path by streaming `commands` directly into the document buffer.
  pub(crate) fn fill_path_commands(
    &mut self,
    commands: &[PathCommand],
    transform: Affine,
    fill: Rgba,
    rule: FillRule,
  ) -> io::Result<()> {
    self.start_tag("path");
    self.attr_path_data("d", commands, transform);
    self.attr_color("fill", "fill-opacity", fill);
    if rule == FillRule::EvenOdd {
      self.attr_raw("fill-rule", "evenodd");
    }
    self.finish_empty_tag();
    Ok(())
  }

  /// Defines a linear gradient and returns its `url(#id)` reference.
  pub(crate) fn linear_gradient(
    &mut self,
    (x1, y1): (f32, f32),
    (x2, y2): (f32, f32),
    repeating: bool,
    stops: &[GradientStop],
  ) -> io::Result<String> {
    self.write_gradient("linearGradient", "lg", repeating, stops, |doc| {
      doc.attr_num("x1", x1);
      doc.attr_num("y1", y1);
      doc.attr_num("x2", x2);
      doc.attr_num("y2", y2);
    })
  }

  /// Defines a radial gradient, `scale` stretching it through `gradientTransform`.
  pub(crate) fn radial_gradient(
    &mut self,
    (cx, cy): (f32, f32),
    r: f32,
    scale: (f32, f32),
    repeating: bool,
    stops: &[GradientStop],
  ) -> io::Result<String> {
    let (sx, sy) = scale;
    self.write_gradient("radialGradient", "rg", repeating, stops, |doc| {
      doc.attr_num("cx", cx);
      doc.attr_num("cy", cy);
      doc.attr_num("r", r);
      if (sx - 1.0).abs() > f32::EPSILON || (sy - 1.0).abs() > f32::EPSILON {
        doc.attr_matrix(
          "gradientTransform",
          Affine {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            x: cx - sx * cx,
            y: cy - sy * cy,
          },
        );
      }
    })
  }

  /// Defines a gradient element; `repeating` tiles the stops beyond their range.
  pub(crate) fn write_gradient(
    &mut self,
    name: &str,
    id_prefix: &str,
    repeating: bool,
    stops: &[GradientStop],
    geometry: impl FnOnce(&mut Self),
  ) -> io::Result<String> {
    let (id, reference) = self.alloc_id(id_prefix);
    self.start_tag(name);
    self.attr_raw("id", &id);
    self.attr_raw("gradientUnits", "userSpaceOnUse");
    if repeating {
      self.attr_raw("spreadMethod", "repeat");
    }
    geometry(self);
    self.finish_open_tag();
    self.write_stops(stops);
    self.close_tag(name);
    Ok(reference)
  }

  fn write_stops(&mut self, stops: &[GradientStop]) {
    for stop in stops {
      self.start_tag("stop");
      self.attr_num("offset", stop.offset);
      self.attr_color("stop-color", "stop-opacity", stop.color);
      self.finish_empty_tag();
    }
  }

  /// Defines a clip path from SVG path data and returns its `url(#id)`.
  pub(crate) fn clip_path(
    &mut self,
    data: &str,
    rule: FillRule,
    transform: Option<&str>,
  ) -> io::Result<String> {
    self.clip_path_with(data, rule, transform, false)
  }

  /// Defines a `<clipPath>` from SVG path data whose edges keep only the pixels their centres
  /// cover, and returns its `url(#id)`.
  pub(crate) fn aliased_clip_path(&mut self, data: &str, rule: FillRule) -> io::Result<String> {
    self.clip_path_with(data, rule, None, true)
  }

  fn clip_path_with(
    &mut self,
    data: &str,
    rule: FillRule,
    transform: Option<&str>,
    crisp: bool,
  ) -> io::Result<String> {
    let (id, reference) = self.alloc_id("cp");
    self.start_tag("clipPath");
    self.attr_raw("id", &id);
    self.finish_open_tag();
    self.start_tag("path");
    if crisp {
      self.attr_raw("shape-rendering", "crispEdges");
    }
    if let Some(transform) = transform {
      self.attr_raw("transform", transform);
    }
    self.attr_raw("d", data);
    if rule == FillRule::EvenOdd {
      self.attr_raw("clip-rule", "evenodd");
    }
    self.finish_empty_tag();
    self.close_tag("clipPath");
    Ok(reference)
  }

  /// Defines a `<clipPath>` for `shape` under `transform` and returns its `url(#id)`. An ellipse
  /// under a translation keeps its exact curve.
  pub(crate) fn clip_shape(&mut self, shape: &FillShape, transform: Affine) -> io::Result<String> {
    match shape {
      FillShape::Ellipse { center, radius } if transform.only_translation() => self.clip_ellipse(
        center.x + transform.x,
        center.y + transform.y,
        radius.x,
        radius.y,
      ),
      _ => self.clip_path(
        &path_data(&shape.to_commands(), transform),
        shape.rule(),
        None,
      ),
    }
  }

  /// Defines an elliptical `<clipPath>` and returns its `url(#id)`.
  fn clip_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) -> io::Result<String> {
    let (id, reference) = self.alloc_id("cp");
    self.start_tag("clipPath");
    self.attr_raw("id", &id);
    self.finish_open_tag();
    self.start_tag("ellipse");
    self.attr_num("cx", cx);
    self.attr_num("cy", cy);
    self.attr_num("rx", rx);
    self.attr_num("ry", ry);
    self.finish_empty_tag();
    self.close_tag("clipPath");
    Ok(reference)
  }

  /// Opens a `<g>` clipped to the path data.
  pub(crate) fn begin_clipped_group(&mut self, data: &str) -> io::Result<GroupToken> {
    let clip = self.clip_path(data, FillRule::NonZero, None)?;

    self.begin_group(Affine::IDENTITY, 1.0, Some(&clip), None)
  }

  /// Opens a `<mask>` over the viewport in user space, by luminance or else alpha, and returns the
  /// open token plus its `url(#id)`; CSS `mask-image` defaults to alpha masking.
  pub(crate) fn begin_mask(&mut self, luminance: bool) -> io::Result<(GroupToken, String)> {
    let (id, reference) = self.alloc_id("mk");
    let mask_type = if luminance {
      "mask-type:luminance"
    } else {
      "mask-type:alpha"
    };
    let region = self.blur_region(0.0);
    self.start_tag("mask");
    self.attr_raw("id", &id);
    self.attr_raw("maskUnits", "userSpaceOnUse");
    self.attr_raw("style", mask_type);
    self.attr_frame(region);
    self.finish_open_tag();
    Ok((GroupToken::default(), reference))
  }

  /// Closes the most recently opened mask.
  pub(crate) fn end_mask(&mut self, _token: GroupToken) -> io::Result<()> {
    self.close_tag("mask");
    Ok(())
  }

  /// Opens a `<g mask="url(#id)">` and returns its token.
  pub(crate) fn begin_masked_group(&mut self, mask: &str) -> io::Result<GroupToken> {
    self.start_tag("g");
    self.attr_raw("mask", mask);
    self.finish_open_tag();
    Ok(GroupToken::default())
  }

  /// Opens a user-space `<pattern>` tile and returns the open token plus its
  /// `url(#id)`.
  pub(crate) fn begin_pattern(&mut self, tile: Frame) -> io::Result<(GroupToken, String)> {
    let (id, reference) = self.alloc_id("pat");
    self.start_tag("pattern");
    self.attr_raw("id", &id);
    self.attr_raw("patternUnits", "userSpaceOnUse");
    self.attr_frame(tile);
    self.finish_open_tag();
    Ok((GroupToken::default(), reference))
  }

  /// Closes the most recently opened pattern.
  pub(crate) fn end_pattern(&mut self, _token: GroupToken) -> io::Result<()> {
    self.close_tag("pattern");
    Ok(())
  }

  /// Appends a raster image referenced by a `data:` URL href.
  pub(crate) fn image(
    &mut self,
    rect: Frame,
    href: &Href,
    preserve_aspect_ratio: Option<&str>,
  ) -> io::Result<()> {
    self.start_tag("image");
    self.attr_frame(rect);
    self.attr_href(href);
    if let Some(par) = preserve_aspect_ratio {
      self.attr_escaped("preserveAspectRatio", par);
    }
    self.finish_empty_tag();
    Ok(())
  }

  /// The `data:` URL of the image `key` names, which `encode` makes the first time it is asked.
  pub(crate) fn image_href(
    &mut self,
    key: &ImageKey,
    encode: impl FnOnce() -> Option<Deflating<String>>,
  ) -> Option<Href> {
    if let Some(href) = self.image_hrefs.get(key) {
      return href.clone();
    }

    let href = encode().map(|url| self.href(url));

    self.image_hrefs.insert(key.clone(), href.clone());
    href
  }

  /// Draws the image `key` names, `href` at `natural` pixels, stretched over `rect` by a `<use>` of
  /// its one definition.
  pub(crate) fn image_use(
    &mut self,
    key: &ImageKey,
    href: &Href,
    natural: (f32, f32),
    rect: Frame,
  ) -> io::Result<()> {
    let id = match self.image_ids.get(key) {
      Some(&id) => id,
      None => {
        let id = self.image_defs.len() as u32;

        self.image_defs.push(ImageDef {
          href: href.clone(),
          width: natural.0,
          height: natural.1,
        });
        self.image_ids.insert(key.clone(), id);
        id
      }
    };
    let definition = &self.image_defs[id as usize];
    let transform = Affine {
      a: rect.w / definition.width,
      b: 0.0,
      c: 0.0,
      d: rect.h / definition.height,
      x: rect.x,
      y: rect.y,
    };
    self.start_tag("use");
    self.out.push_str(" href=\"#i");
    self.push_u32(id);
    self.out.push('"');
    if !transform.is_identity() {
      self.attr_matrix("transform", transform);
    }
    self.finish_empty_tag();
    Ok(())
  }

  /// Opens a `<g>` with a transform and optional opacity, clip, and filter.
  pub(crate) fn begin_group(
    &mut self,
    transform: Affine,
    opacity: f32,
    clip: Option<&str>,
    filter: Option<&str>,
  ) -> io::Result<GroupToken> {
    self.start_tag("g");
    if !transform.is_identity() {
      self.attr_matrix("transform", transform);
    }
    if opacity < 1.0 {
      self.attr_num("opacity", opacity);
    }
    if let Some(clip) = clip {
      self.attr_raw("clip-path", clip);
    }
    if let Some(filter) = filter {
      self.attr_raw("filter", filter);
    }
    self.finish_open_tag();

    if transform.is_identity() {
      return Ok(GroupToken::default());
    }
    self.transforms.push(self.transform() * transform);
    Ok(GroupToken { transformed: true })
  }

  /// Closes the most recently opened group.
  pub(crate) fn end_group(&mut self, token: GroupToken) -> io::Result<()> {
    if token.transformed {
      self.transforms.pop();
    }
    self.close_tag("g");
    Ok(())
  }

  /// Maps what is drawn now onto the root.
  pub(crate) fn transform(&self) -> Affine {
    self.transforms.last().copied().unwrap_or(Affine::IDENTITY)
  }

  /// Opens a `<g>` carrying a `mix-blend-mode` so the wrapped subtree composites
  /// against its backdrop. Returns a token for [`SvgDocument::end_group`].
  pub(crate) fn begin_blend_group(&mut self, mix_blend_mode: &str) -> io::Result<GroupToken> {
    self.start_tag("g");
    self.out.push_str(" style=\"mix-blend-mode:");
    self.out.push_str(mix_blend_mode);
    self.out.push('"');
    self.finish_open_tag();
    Ok(GroupToken::default())
  }

  /// Opens an isolated group for [`SvgDocument::end_group`] to close.
  pub(crate) fn begin_isolate_group(&mut self) -> io::Result<GroupToken> {
    self.start_tag("g");
    self.attr_raw("style", "isolation:isolate");
    self.finish_open_tag();
    Ok(GroupToken::default())
  }

  /// Appends a glyph path with an optional stroke.
  pub(crate) fn glyph_path(
    &mut self,
    data: &str,
    fill: Rgba,
    stroke: Option<GlyphStroke>,
  ) -> io::Result<()> {
    self.start_tag("path");
    self.attr_raw("d", data);
    self.attr_glyph_paint(fill, stroke);
    self.finish_empty_tag();
    Ok(())
  }

  /// The interned id of `outline` placed by `placed`'s linear part, or `None` when it draws nothing.
  pub(crate) fn outline_ref(
    &mut self,
    outline: &ResolvedOutlineGlyph,
    placed: Affine,
  ) -> Option<u32> {
    let key = (
      outline.cache_signature(),
      [placed.a, placed.b, placed.c, placed.d].map(f32::to_bits),
    );

    if let Some(&id) = self.glyph_keys.get(&key) {
      return id;
    }

    let data = path_data(
      outline.paths(),
      Affine {
        x: 0.0,
        y: 0.0,
        ..placed
      },
    );
    let id = (!data.is_empty()).then(|| self.glyph_ref(data));

    self.glyph_keys.insert(key, id);
    id
  }

  fn glyph_ref(&mut self, data: String) -> u32 {
    if let Some(&id) = self.glyph_ids.get(data.as_str()) {
      return id;
    }
    let id = self.glyph_defs.len() as u32;
    let shared: Rc<str> = Rc::from(data);

    self.glyph_ids.insert(Rc::clone(&shared), id);
    self.glyph_defs.push(shared);
    id
  }

  fn push_glyph_use_attrs(&mut self, id: u32, x: f32, y: f32) {
    self.out.push_str(" href=\"#g");
    self.push_u32(id);
    self.out.push('"');
    self.attr_num("x", quantize_path(x));
    self.attr_num("y", quantize_path(y));
  }

  /// Emits and clears a run of interned glyphs as `<use>` references. Fill and
  /// stroke go on a shared `<g>`, or directly on a lone `<use>`.
  pub(crate) fn flush_glyph_uses(
    &mut self,
    uses: &mut Vec<(u32, f32, f32)>,
    fill: Rgba,
    stroke: Option<GlyphStroke>,
  ) -> io::Result<()> {
    if uses.is_empty() {
      return Ok(());
    }

    if let &[(id, x, y)] = uses.as_slice() {
      self.start_tag("use");
      self.push_glyph_use_attrs(id, x, y);
      self.attr_glyph_paint(fill, stroke);
      self.finish_empty_tag();
    } else {
      self.start_tag("g");
      self.attr_glyph_paint(fill, stroke);
      self.finish_open_tag();
      for &(id, x, y) in uses.iter() {
        self.start_tag("use");
        self.push_glyph_use_attrs(id, x, y);
        self.finish_empty_tag();
      }
      self.close_tag("g");
    }

    uses.clear();
    Ok(())
  }

  /// Runs `emit` inside a Gaussian-blur group when `blur_radius` is positive (the
  /// CSS shadow blur is `2σ`), or directly otherwise.
  pub(crate) fn with_blur(
    &mut self,
    blur_radius: f32,
    emit: impl FnOnce(&mut Self) -> io::Result<()>,
  ) -> io::Result<()> {
    if blur_radius > 0.0 {
      let filter = self.blur_filter(blur_radius / 2.0)?;
      let group = self.begin_group(Affine::IDENTITY, 1.0, None, Some(&filter))?;

      emit(self)?;
      self.end_group(group)
    } else {
      emit(self)
    }
  }

  /// Defines a filter that fills what it draws with `color`, keeping only the alpha, and returns
  /// its `url(#id)`.
  pub(crate) fn silhouette_filter(&mut self, color: Rgba) -> io::Result<String> {
    if let Some(reference) = self.silhouette_filters.get(&color) {
      return Ok(reference.clone());
    }

    let (id, reference) = self.alloc_id("si");

    self.start_tag("filter");
    self.attr_raw("id", &id);
    self.finish_open_tag();
    self.start_tag("feFlood");
    self.attr_hex("flood-color", color);
    self.attr_num("flood-opacity", color.opacity());
    self.finish_empty_tag();
    self.start_tag("feComposite");
    self.attr_raw("in2", "SourceAlpha");
    self.attr_raw("operator", "in");
    self.finish_empty_tag();
    self.close_tag("filter");
    self.silhouette_filters.insert(color, reference.clone());
    Ok(reference)
  }

  /// Defines a gaussian-blur filter for a shadow and returns its `url(#id)`.
  pub(crate) fn blur_filter(&mut self, std_deviation: f32) -> io::Result<String> {
    let (id, reference) = self.alloc_id("bl");
    let region = self.blur_region(std_deviation);
    self.start_tag("filter");
    self.attr_raw("id", &id);
    self.attr_raw("filterUnits", "userSpaceOnUse");
    self.attr_frame(region);
    self.finish_open_tag();
    self.start_tag("feGaussianBlur");
    self.attr_num("stdDeviation", std_deviation);
    self.finish_empty_tag();
    self.close_tag("filter");
    Ok(reference)
  }

  /// The viewport grown by a blur's reach, as Chromium's `ShadowData::RectOutsets` bounds it.
  fn blur_region(&self, std_deviation: f32) -> Frame {
    let outset = (3.0 * std_deviation).ceil();
    let Frame { x, y, w, h } = self.viewport;
    // A singular transform draws nothing, so any region serves it.
    let to_user = self.transform().invert().unwrap_or(Affine::IDENTITY);
    let corners =
      [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|(x, y)| to_user.transform_point(x, y));
    let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);

    for (x, y) in corners {
      left = left.min(x);
      top = top.min(y);
      right = right.max(x);
      bottom = bottom.max(y);
    }

    Frame::new(
      left - outset,
      top - outset,
      right - left + 2.0 * outset,
      bottom - top + 2.0 * outset,
    )
  }

  /// Defines a `filter` list as `<filter>` elements, innermost first. `restore_opaque_alpha`
  /// undoes a backdrop blur's feathered edge.
  pub(crate) fn filter(
    &mut self,
    filters: &[Filter],
    context: &RenderContext,
    size: Size<f32>,
    restore_opaque_alpha: bool,
  ) -> io::Result<Vec<String>> {
    let mut references = Vec::new();
    let mut pending: Vec<&Filter> = Vec::new();

    for filter in filters {
      match filter {
        Filter::Reference(reference) => {
          if !pending.is_empty() {
            references.push(self.function_chain_filter(&pending, context, size, false)?);
            pending.clear();
          }
          references.push(self.reference_filter(reference)?);
        }
        Filter::Url(_) => {}
        other => pending.push(other),
      }
    }

    if !pending.is_empty() {
      references.push(self.function_chain_filter(&pending, context, size, restore_opaque_alpha)?);
    } else if restore_opaque_alpha && !references.is_empty() {
      references.push(self.function_chain_filter(&[], context, size, true)?);
    }

    Ok(references)
  }

  /// Opens a group per filter reference after the first, outermost last: later
  /// filters in the list apply after earlier ones, so they wrap outside.
  pub(crate) fn begin_filter_wrappers(
    &mut self,
    references: &[String],
  ) -> io::Result<Vec<GroupToken>> {
    references
      .iter()
      .skip(1)
      .rev()
      .map(|reference| self.begin_group(Affine::IDENTITY, 1.0, None, Some(reference)))
      .collect()
  }

  /// Closes the groups [`Self::begin_filter_wrappers`] opened, innermost first.
  pub(crate) fn end_filter_wrappers(&mut self, tokens: Vec<GroupToken>) -> io::Result<()> {
    for token in tokens.into_iter().rev() {
      self.end_group(token)?;
    }
    Ok(())
  }

  /// Emits a referenced `<filter>` verbatim under a fresh document-unique id.
  fn reference_filter(&mut self, reference: &FilterReference) -> io::Result<String> {
    let (id, filter_reference) = self.alloc_id("fr");
    // The parser strips any author id and injects the canonical one, so this
    // textual rewrite always hits.
    let needle = format!(r#"id="{}""#, FilterReference::ID);
    if let Some(pos) = reference.markup.find(&needle) {
      self.out.push_str(&reference.markup[..pos]);
      self.out.push_str("id=\"");
      self.out.push_str(&id);
      self.out.push('"');
      self.out.push_str(&reference.markup[pos + needle.len()..]);
    } else {
      self.out.push_str(&reference.markup);
    }
    self.should_line_break = false;
    Ok(filter_reference)
  }

  /// Defines a run of filter functions as one chained `<filter>`, `size` resolving its lengths.
  fn function_chain_filter(
    &mut self,
    filters: &[&Filter],
    context: &RenderContext,
    size: Size<f32>,
    restore_opaque_alpha: bool,
  ) -> io::Result<String> {
    let (id, reference) = self.alloc_id("ft");
    self.start_tag("filter");
    self.attr_raw("id", &id);
    self.attr_raw("x", "-50%");
    self.attr_raw("y", "-50%");
    self.attr_raw("width", "200%");
    self.attr_raw("height", "200%");
    self.attr_raw("color-interpolation-filters", "sRGB");
    self.finish_open_tag();

    let mut prev: Cow<'_, str> = "SourceGraphic".into();
    for (index, filter) in filters.iter().copied().enumerate() {
      let result = format!("f{index}");
      self.filter_primitive(filter, &prev, &result, context, size);
      prev = result.into();
    }
    if restore_opaque_alpha {
      self.start_tag("feComponentTransfer");
      self.attr_raw("in", &prev);
      self.finish_open_tag();
      self.start_tag("feFuncA");
      self.attr_raw("type", "discrete");
      self.attr_raw("tableValues", "1");
      self.finish_empty_tag();
      self.close_tag("feComponentTransfer");
    }
    self.close_tag("filter");
    Ok(reference)
  }

  fn filter_primitive(
    &mut self,
    filter: &Filter,
    input: &str,
    result: &str,
    context: &RenderContext,
    size: Size<f32>,
  ) {
    let sizing = &context.sizing;

    match filter {
      Filter::Blur(length) => {
        self.start_tag("feGaussianBlur");
        self.attr_raw("in", input);
        self.attr_num("stdDeviation", length.to_px(sizing, 1.0));
        self.attr_raw("result", result);
        self.finish_empty_tag();
      }
      Filter::Brightness(v) => self.component_transfer_rgb(input, result, |doc| {
        doc.attr_raw("type", "linear");
        doc.attr_num("slope", v.0);
      }),
      Filter::Contrast(v) => self.component_transfer_rgb(input, result, |doc| {
        doc.attr_raw("type", "linear");
        doc.attr_num("slope", v.0);
        doc.attr_num("intercept", 0.5 * (1.0 - v.0));
      }),
      Filter::Saturate(v) => {
        self.start_tag("feColorMatrix");
        self.attr_raw("in", input);
        self.attr_raw("type", "saturate");
        self.attr_num("values", v.0);
        self.attr_raw("result", result);
        self.finish_empty_tag();
      }
      Filter::HueRotate(angle) => {
        self.start_tag("feColorMatrix");
        self.attr_raw("in", input);
        self.attr_raw("type", "hueRotate");
        self.attr_num("values", **angle);
        self.attr_raw("result", result);
        self.finish_empty_tag();
      }
      Filter::Invert(amount) => {
        let a = amount.0.clamp(0.0, 1.0);
        let table = [a, 1.0 - a];
        self.component_transfer_rgb(input, result, |doc| {
          doc.attr_raw("type", "table");
          doc.attr_num_list("tableValues", &table);
        });
      }
      Filter::Grayscale(_) | Filter::Sepia(_) => {
        if let Some(matrix) = ColorMatrix::from_filter(filter) {
          self.color_matrix(input, result, &matrix.fe_color_matrix_values());
        }
      }
      Filter::Opacity(v) => {
        self.start_tag("feComponentTransfer");
        self.attr_raw("in", input);
        self.attr_raw("result", result);
        self.finish_open_tag();
        self.start_tag("feFuncA");
        self.attr_raw("type", "linear");
        self.attr_num("slope", v.0);
        self.finish_empty_tag();
        self.close_tag("feComponentTransfer");
      }
      Filter::DropShadow(shadow) => {
        let resolved = SizedShadow::from_text_shadow(shadow, sizing, context.current_color, size);
        let color = Rgba(resolved.color.0);
        self.start_tag("feGaussianBlur");
        self.attr_raw("in", "SourceAlpha");
        self.attr_num("stdDeviation", resolved.blur_radius);
        self.attr_raw("result", "dsb");
        self.finish_empty_tag();

        self.start_tag("feOffset");
        self.attr_raw("in", "dsb");
        self.attr_num("dx", resolved.offset_x.floor());
        self.attr_num("dy", resolved.offset_y.floor());
        self.attr_raw("result", "dso");
        self.finish_empty_tag();

        self.start_tag("feFlood");
        self.attr_hex("flood-color", color);
        self.attr_num("flood-opacity", color.opacity());
        self.attr_raw("result", "dsc");
        self.finish_empty_tag();

        self.start_tag("feComposite");
        self.attr_raw("in", "dsc");
        self.attr_raw("in2", "dso");
        self.attr_raw("operator", "in");
        self.attr_raw("result", "dss");
        self.finish_empty_tag();

        self.start_tag("feMerge");
        self.attr_raw("result", result);
        self.finish_open_tag();
        self.start_tag("feMergeNode");
        self.attr_raw("in", "dss");
        self.finish_empty_tag();
        self.start_tag("feMergeNode");
        self.attr_raw("in", input);
        self.finish_empty_tag();
        self.close_tag("feMerge");
      }
      _ => {}
    }
  }

  fn component_transfer_rgb(
    &mut self,
    input: &str,
    result: &str,
    mut func_attrs: impl FnMut(&mut Self),
  ) {
    self.start_tag("feComponentTransfer");
    self.attr_raw("in", input);
    self.attr_raw("result", result);
    self.finish_open_tag();
    for func in ["feFuncR", "feFuncG", "feFuncB"] {
      self.start_tag(func);
      func_attrs(self);
      self.finish_empty_tag();
    }
    self.close_tag("feComponentTransfer");
  }

  fn color_matrix(&mut self, input: &str, result: &str, matrix: &[f32; 20]) {
    self.start_tag("feColorMatrix");
    self.attr_raw("in", input);
    self.attr_raw("type", "matrix");
    self.attr_num_list("values", matrix);
    self.attr_raw("result", result);
    self.finish_empty_tag();
  }

  /// Strokes a path by streaming `commands` directly into the document buffer.
  pub(crate) fn stroke_path_commands(
    &mut self,
    commands: &[PathCommand],
    transform: Affine,
    stroke: &StrokeStyle,
  ) -> io::Result<()> {
    let color = Rgba(stroke.color.0);
    self.start_tag("path");
    self.attr_path_data("d", commands, transform);
    self.attr_raw("fill", "none");
    self.attr_color("stroke", "stroke-opacity", color);
    self.attr_num("stroke-width", stroke.width);
    if let Some(dash) = stroke.dash {
      self.attr_num_list("stroke-dasharray", &dash);
    }
    if stroke.round_cap {
      self.attr_raw("stroke-linecap", "round");
    }
    self.finish_empty_tag();
    Ok(())
  }

  /// Closes the root `<svg>` and serializes the document, glyph outlines in a trailing `<defs>`,
  /// once the PNG data of its images deflates.
  pub(crate) fn finish(mut self) -> io::Result<Deflating<String>> {
    if !self.glyph_defs.is_empty() || !self.image_defs.is_empty() {
      let glyph_defs = mem::take(&mut self.glyph_defs);
      let image_defs = mem::take(&mut self.image_defs);
      let defs_bytes: usize = glyph_defs.iter().map(|d| d.len() + 32).sum::<usize>()
        + image_defs
          .iter()
          .map(|i| i.href.known_len() + 96)
          .sum::<usize>()
        + 32;
      self.out.reserve(defs_bytes);

      self.start_tag("defs");
      self.finish_open_tag();
      for (id, data) in glyph_defs.iter().enumerate() {
        self.start_tag("path");
        self.out.push_str(" id=\"g");
        self.push_u32(id as u32);
        self.out.push('"');
        self.attr_raw("d", data);
        self.finish_empty_tag();
      }
      for (id, image) in image_defs.iter().enumerate() {
        self.start_tag("image");
        self.out.push_str(" id=\"i");
        self.push_u32(id as u32);
        self.out.push('"');
        self.attr_num("width", image.width);
        self.attr_num("height", image.height);
        self.attr_raw("preserveAspectRatio", "none");
        self.attr_href(&image.href);
        self.finish_empty_tag();
      }
      self.close_tag("defs");
    }
    self.close_tag("svg");

    let Self {
      out,
      deflating,
      holes,
      ..
    } = self;

    Ok(Deflating::all(deflating).map(move |urls| fill_holes(&out, &holes, &urls)))
  }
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
  },
  /// A bitmap inside an SVG image, by a digest of its bytes or pixels.
  SvgBitmap(u64),
  /// A bitmap glyph of face `index` in the font `font` at a size.
  BitmapGlyph {
    font: u64,
    index: u32,
    glyph: u32,
    size: u32,
  },
}

/// An image written once into `<defs>` at its own pixel size.
struct ImageDef {
  href: Href,
  width: f32,
  height: f32,
}

/// Opaque proof that an element a `begin_*` method opened is still open;
/// consumed by the matching `end_*`.
#[must_use]
#[derive(Default)]
pub(crate) struct GroupToken {
  transformed: bool,
}

#[cfg(test)]
mod tests {
  use super::*;

  const RED: Rgba = Rgba([255, 0, 0, 255]);
  const HALF_BLUE: Rgba = Rgba([0, 0, 255, 128]);

  #[test]
  fn solid_rect_is_native_svg() {
    let mut doc = SvgDocument::new(100.0, 50.0).unwrap();
    doc.rect(Frame::new(0.0, 0.0, 100.0, 50.0), RED).unwrap();
    let svg = doc.finish().unwrap().into_ready();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(svg.contains(r##"<rect x="0" y="0" width="100" height="50" fill="#f00""##));
    assert!(!svg.contains("fill-opacity"));
    assert!(!svg.contains("base64"));
  }

  #[test]
  fn alpha_becomes_fill_opacity() {
    let mut doc = SvgDocument::new(1.0, 1.0).unwrap();
    doc.rect(Frame::new(0.0, 0.0, 1.0, 1.0), HALF_BLUE).unwrap();
    assert!(
      doc
        .finish()
        .unwrap()
        .into_ready()
        .contains(r##"fill="#00f" fill-opacity=".502""##)
    );
  }

  #[test]
  fn linear_gradient_defines_and_references() {
    let mut doc = SvgDocument::new(10.0, 10.0).unwrap();
    let fill = doc
      .linear_gradient(
        (0.0, 0.0),
        (10.0, 0.0),
        false,
        &[
          GradientStop {
            offset: 0.0,
            color: RED,
          },
          GradientStop {
            offset: 1.0,
            color: HALF_BLUE,
          },
        ],
      )
      .unwrap();
    assert_eq!(fill, "url(#lg0)");
    doc
      .fill_path("M0 0 H10 V10 H0 Z", RED, FillRule::NonZero)
      .unwrap();
    let svg = doc.finish().unwrap().into_ready();
    assert!(svg.contains(r#"<linearGradient id="lg0""#));
    assert!(svg.contains(r#"<stop offset="0""#));
  }

  #[test]
  fn clip_path_and_group_nest() {
    let mut doc = SvgDocument::new(10.0, 10.0).unwrap();
    let clip = doc
      .clip_path("M0 0 H5 V5 H0 Z", FillRule::NonZero, None)
      .unwrap();
    let token = doc
      .begin_group(Affine::translation(3.0, 4.0), 0.5, Some(&clip), None)
      .unwrap();
    doc.rect(Frame::new(0.0, 0.0, 10.0, 10.0), RED).unwrap();
    doc.end_group(token).unwrap();
    let svg = doc.finish().unwrap().into_ready();
    assert!(svg.contains("<clipPath id=\"cp0\">"));
    assert!(
      svg.contains(r#"<g transform="matrix(1 0 0 1 3 4)" opacity=".5" clip-path="url(#cp0)">"#)
    );
    assert!(svg.contains("</g>"));
  }

  #[test]
  fn blur_region_covers_viewport_in_group_space() {
    let mut doc = SvgDocument::new(100.0, 50.0).unwrap();
    let token = doc
      .begin_group(
        Affine::scale(2.0, 2.0) * Affine::translation(10.0, 0.0),
        1.0,
        None,
        None,
      )
      .unwrap();
    doc.blur_filter(4.5).unwrap();
    doc.end_group(token).unwrap();

    assert!(doc.finish().unwrap().into_ready().contains(
      r#"<filter id="bl0" filterUnits="userSpaceOnUse" x="-24" y="-14" width="78" height="53">"#
    ));
  }

  #[test]
  fn identity_transform_is_omitted() {
    let mut doc = SvgDocument::new(10.0, 10.0).unwrap();
    let token = doc.begin_group(Affine::IDENTITY, 0.5, None, None).unwrap();
    doc.end_group(token).unwrap();
    assert!(
      doc
        .finish()
        .unwrap()
        .into_ready()
        .contains("<g opacity=\".5\">")
    );
  }

  #[test]
  fn image_href_is_escaped_not_faked() {
    let mut doc = SvgDocument::new(10.0, 10.0).unwrap();
    doc
      .image(
        Frame::new(0.0, 0.0, 10.0, 10.0),
        &Href::Ready("data:image/png;base64,AAAA".into()),
        None,
      )
      .unwrap();
    let svg = doc.finish().unwrap().into_ready();
    assert!(
      svg
        .contains(r#"<image x="0" y="0" width="10" height="10" href="data:image/png;base64,AAAA""#)
    );
  }

  #[test]
  fn attribute_injection_is_escaped() {
    let mut doc = SvgDocument::new(10.0, 10.0).unwrap();
    doc
      .image(
        Frame::new(0.0, 0.0, 10.0, 10.0),
        &Href::Ready(r#"x"/><script>alert(1)</script>"#.into()),
        None,
      )
      .unwrap();
    let svg = doc.finish().unwrap().into_ready();
    assert!(!svg.contains("<script>"));
    assert!(svg.contains("&quot;"));
  }

  #[test]
  fn text_emits_glyph_path() {
    let mut doc = SvgDocument::new(10.0, 10.0).unwrap();
    doc
      .fill_path(
        "M1 9 L2 1 L3 9 M1.5 5 H2.5",
        Rgba([0, 0, 0, 255]),
        FillRule::NonZero,
      )
      .unwrap();
    assert!(
      doc
        .finish()
        .unwrap()
        .into_ready()
        .contains("<path d=\"M1 9 L2 1 L3 9 M1.5 5 H2.5\"")
    );
  }
}

/// Appends `value` to `out` with the five characters XML reserves written as entities.
fn push_xml_escaped(out: &mut String, value: &str) {
  let mut start = 0;

  for (index, byte) in value.bytes().enumerate() {
    let entity = match byte {
      b'&' => "&amp;",
      b'<' => "&lt;",
      b'>' => "&gt;",
      b'"' => "&quot;",
      b'\'' => "&apos;",
      _ => continue,
    };

    out.push_str(&value[start..index]);
    out.push_str(entity);
    start = index + 1;
  }
  out.push_str(&value[start..]);
}

#[cfg(test)]
mod escape_tests {
  use super::push_xml_escaped;

  /// An escaped value reads back as itself from an attribute, whatever markup it carries.
  #[test]
  fn an_escaped_value_round_trips_through_an_attribute() {
    for value in [
      "",
      "plain",
      "\"'<&>",
      "]]><![CDATA[x]]>",
      "&amp;&#38;&lt;",
      "a\u{10FFFF}b\u{FFFD}é漢",
      "\"><script>alert(1)</script>",
    ] {
      let mut markup = String::from("<a v=\"");

      push_xml_escaped(&mut markup, value);
      markup.push_str("\"/>");

      let mut reader = quick_xml::Reader::from_str(&markup);
      let quick_xml::events::Event::Empty(element) = reader.read_event().expect("parses") else {
        panic!("not one empty element: {markup}");
      };
      let attribute = element
        .try_get_attribute("v")
        .expect("well-formed")
        .expect("has v");

      assert_eq!(
        attribute
          .normalized_value(quick_xml::XmlVersion::Implicit1_0)
          .expect("unescapes"),
        value,
        "{markup}"
      );
    }
  }
}

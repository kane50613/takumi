//! The SVG text, written element by element.

use std::{fmt::NumBuffer, mem, ops::Range, rc::Rc};

use rustc_hash::FxHashMap;
use takumi_core::{
  content_key::ContentKey,
  geometry::{PathCommand, Size},
  painter::{FillShape, StrokeStyle},
  path_data::{Num, NumBuf, path_data, quantize_path, write_path_data},
  resources::glyph::{ColorBudget, ResolvedOutlineGlyph},
  style::{Affine, FillRule, LineJoin, ToCss},
};

use crate::{Frame, GlyphStroke, GradientStop, ImageKey, Rgba};

/// What the ids of drawings that are used again start with.
const DRAWING: &str = "bd";

/// An attribute's value.
#[derive(Clone, Copy)]
pub(crate) enum Value<'a> {
  /// Text the renderer made itself, written as it is.
  Raw(&'a str),
  /// Text from the input, escaped.
  Escaped(&'a str),
  Num(f32),
  /// Numbers separated by spaces.
  Nums(&'a [f32]),
  /// A color without its alpha.
  Hex(Rgba),
  Matrix(Affine),
  Path(&'a [PathCommand], Affine),
  /// A prefix and the number after it, which name a definition.
  Id(&'a str, u32),
}

/// An element still open.
struct OpenElement {
  name: &'static str,
  /// What it maps its content onto the root by.
  transform: Affine,
  /// Its start tag in the text, valid until the next write, since what is written can still move.
  tag: Range<usize>,
}

/// An SVG document built incrementally: gradients and filters written where defined, glyph and
/// image definitions deferred to a trailing `<defs>`.
pub(crate) struct SvgDocument {
  pub(crate) out: String,
  /// The elements around what is written next, innermost last.
  open: Vec<OpenElement>,
  /// The element whose start tag is being written, and where that starts.
  name: &'static str,
  tag_start: usize,
  pub(crate) should_line_break: bool,
  next_id: u32,
  /// Interned glyph outlines in glyph space, emitted as `<defs>` by [`Self::finish`].
  glyph_defs: Vec<Rc<str>>,
  glyph_ids: FxHashMap<Rc<str>, u32>,
  /// Interned ids by outline and the linear part of its placement, so a repeated glyph skips
  /// formatting its path. `None` for an outline that draws nothing.
  glyph_keys: FxHashMap<(ContentKey, [u32; 4]), Option<u32>>,
  /// `data:` URLs and `<defs>` ids by what they encode; `None` href for an image that would not
  /// encode.
  images: FxHashMap<ImageKey, (Option<Rc<str>>, Option<u32>)>,
  /// Images drawn at their own pixel size, emitted as `<defs>` by [`Self::finish`].
  image_defs: Vec<ImageDef>,
  /// Interned silhouette filters by flood color.
  pub(crate) silhouette_filters: FxHashMap<Rgba, String>,
  pub(crate) color_budget: ColorBudget,
  /// The root viewport in root user space.
  viewport: Frame,
}

impl SvgDocument {
  /// Creates a document with the given pixel viewport and writes the root
  /// `<svg>` open tag.
  pub(crate) fn new(width: f32, height: f32) -> Self {
    let mut doc = Self {
      out: String::with_capacity(4096),
      open: Vec::new(),
      name: "svg",
      tag_start: 0,
      should_line_break: false,
      next_id: 0,
      glyph_defs: Vec::new(),
      glyph_ids: FxHashMap::default(),
      glyph_keys: FxHashMap::default(),
      images: FxHashMap::default(),
      image_defs: Vec::new(),
      silhouette_filters: FxHashMap::default(),
      color_budget: ColorBudget::default(),
      viewport: Frame::new(0.0, 0.0, width, height),
    };

    doc.open(
      "svg",
      &[
        ("xmlns", Value::Raw("http://www.w3.org/2000/svg")),
        ("width", Value::Num(width)),
        ("height", Value::Num(height)),
        ("viewBox", Value::Nums(&[0.0, 0.0, width, height])),
      ],
    );
    doc
  }

  /// Allocates a document-unique id and its `url(#id)` reference.
  pub(crate) fn alloc_id(&mut self, prefix: &str) -> (String, String) {
    let id = format!("{prefix}{}", self.next_id);
    let reference = format!("url(#{id})");

    self.next_id += 1;
    (id, reference)
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn line_break(&mut self) {
    if self.should_line_break {
      self.out.push('\n');
      for _ in &self.open {
        self.out.push_str("  ");
      }
    }
  }

  /// Starts a `name` element, whose attributes follow until [`Self::finish_open_tag`] or
  /// [`Self::finish_empty_tag`].
  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  pub(crate) fn start_tag(&mut self, name: &'static str) {
    self.line_break();
    self.name = name;
    self.tag_start = self.out.len();
    self.out.push('<');
    self.out.push_str(name);
  }

  pub(crate) fn finish_open_tag(&mut self) {
    self.finish_transformed_tag(Affine::IDENTITY);
  }

  fn finish_transformed_tag(&mut self, transform: Affine) {
    let transform = self.transform() * transform;

    self.out.push('>');
    self.open.push(OpenElement {
      name: self.name,
      transform,
      tag: self.tag_start..self.out.len(),
    });
    self.should_line_break = true;
  }

  pub(crate) fn finish_empty_tag(&mut self) {
    self.out.push_str("/>");
    self.should_line_break = true;
  }

  /// The start tags of the elements opened since the document was `depth` deep.
  pub(crate) fn start_tags(&self, depth: usize) -> impl Iterator<Item = &str> {
    self.open[depth..]
      .iter()
      .map(|element| &self.out[element.tag.clone()])
  }

  /// Where the content of the innermost element starts, or what is written next when nothing was
  /// opened since the document was `depth` deep.
  pub(crate) fn content_start(&self, depth: usize) -> usize {
    self.open[depth..]
      .last()
      .map_or(self.out.len(), |element| element.tag.end)
  }

  /// Opens a `<g>` with the start tag `tag` of one written before.
  pub(crate) fn open_again(&mut self, tag: &str) {
    self.start_tag("g");
    self.out.truncate(self.tag_start);
    self.out.push_str(tag.strip_suffix('>').unwrap_or(tag));
    self.finish_open_tag();
  }

  /// Writes what `draw` draws as a `<g>` that only [`Self::use_drawing`] shows, and returns its id.
  pub(crate) fn define_drawing(&mut self, draw: impl FnOnce(&mut Self)) -> u32 {
    let id = self.next_drawing_id();

    self.open("defs", &[]);
    self.open("g", &[("id", Value::Id(DRAWING, id))]);
    draw(self);
    self.close();
    self.close();
    id
  }

  /// Gives what `drawn` in the text holds an id, writing it to `text` in a `<g>` of its own.
  pub(crate) fn name_drawing(&mut self, drawn: Range<usize>, text: &mut String) -> u32 {
    let id = self.next_drawing_id();

    text.push_str("\n<g id=\"");
    text.push_str(DRAWING);
    text.push_str(id.format_into(&mut NumBuffer::new()));
    text.push_str("\">");
    text.push_str(&self.out[drawn]);
    text.push_str("\n</g>");
    id
  }

  fn next_drawing_id(&mut self) -> u32 {
    let id = self.next_id;

    self.next_id += 1;
    id
  }

  /// Draws the drawing `id` names once more.
  pub(crate) fn use_drawing(&mut self, id: u32) {
    self.empty("use", &[("href", Value::Id("#bd", id))]);
  }

  /// Opens a `name` element with `attributes`.
  pub(crate) fn open(&mut self, name: &'static str, attributes: &[(&str, Value<'_>)]) {
    self.start_tag(name);
    self.attrs(attributes);
    self.finish_open_tag();
  }

  /// Writes a `name` element with `attributes` and nothing inside.
  pub(crate) fn empty(&mut self, name: &'static str, attributes: &[(&str, Value<'_>)]) {
    self.start_tag(name);
    self.attrs(attributes);
    self.finish_empty_tag();
  }

  /// Closes the innermost open element.
  pub(crate) fn close(&mut self) {
    if let Some(element) = self.open.pop() {
      self.line_break();
      self.out.push_str("</");
      self.out.push_str(element.name);
      self.out.push('>');
      self.should_line_break = true;
    }
  }

  /// How many elements are open.
  pub(crate) fn depth(&self) -> usize {
    self.open.len()
  }

  /// Closes every element opened since the document was `depth` deep.
  pub(crate) fn close_to(&mut self, depth: usize) {
    while self.depth() > depth {
      self.close();
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn push_num(&mut self, value: f32) {
    let mut buf = NumBuf::new();
    self.out.push_str(Num(value).format(&mut buf));
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  fn push_nums(&mut self, values: &[f32]) {
    for (i, &value) in values.iter().enumerate() {
      if i > 0 {
        self.out.push(' ');
      }
      self.push_num(value);
    }
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  pub(crate) fn attr(&mut self, key: &str, value: Value<'_>) {
    self.out.push(' ');
    self.out.push_str(key);
    self.out.push_str("=\"");
    match value {
      Value::Raw(text) => self.out.push_str(text),
      Value::Escaped(text) => push_xml_escaped(&mut self.out, text),
      Value::Num(value) => self.push_num(value),
      Value::Nums(values) => self.push_nums(values),
      Value::Hex(color) => color.write_hex(&mut self.out),
      Value::Matrix(transform) => {
        self.out.push_str("matrix(");
        self.push_nums(&transform.to_cols_array());
        self.out.push(')');
      }
      Value::Path(commands, transform) => write_path_data(&mut self.out, commands, transform),
      Value::Id(prefix, id) => {
        self.out.push_str(prefix);
        self.out.push_str(id.format_into(&mut NumBuffer::new()));
      }
    }
    self.out.push('"');
  }

  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  pub(crate) fn attrs(&mut self, attributes: &[(&str, Value<'_>)]) {
    for &(key, value) in attributes {
      self.attr(key, value);
    }
  }

  /// Writes `color` as `key` and its alpha as `opacity_key`.
  pub(crate) fn attr_color(&mut self, key: &str, opacity_key: &str, color: Rgba) {
    self.attr(key, Value::Hex(color));
    self.attr_opacity(opacity_key, color.opacity());
  }

  pub(crate) fn attr_opacity(&mut self, key: &str, opacity: f32) {
    if opacity < 1.0 {
      self.attr(key, Value::Num(opacity));
    }
  }

  /// Writes `key="evenodd"` for that rule, the other being the initial value.
  pub(crate) fn attr_fill_rule(&mut self, key: &str, rule: FillRule) {
    if rule == FillRule::EvenOdd {
      self.attr(key, Value::Raw("evenodd"));
    }
  }

  pub(crate) fn attr_transform(&mut self, key: &str, transform: Affine) {
    if !transform.is_identity() {
      self.attr(key, Value::Matrix(transform));
    }
  }

  pub(crate) fn attr_frame(&mut self, rect: Frame) {
    self.attrs(&[
      ("x", Value::Num(rect.x)),
      ("y", Value::Num(rect.y)),
      ("width", Value::Num(rect.w)),
      ("height", Value::Num(rect.h)),
    ]);
  }

  fn attr_glyph_paint(&mut self, fill: Rgba, stroke: Option<GlyphStroke>) {
    self.attr_color("fill", "fill-opacity", fill);
    if let Some(stroke) = stroke {
      self.attr_color("stroke", "stroke-opacity", stroke.color);
      self.attr("stroke-width", Value::Num(stroke.width));
      if stroke.join != LineJoin::Miter {
        self.attr("stroke-linejoin", Value::Raw(&stroke.join.to_css_string()));
      }
    }
  }

  /// Appends a solid-fill rectangle.
  pub(crate) fn rect(&mut self, rect: Frame, fill: Rgba) {
    self.start_tag("rect");
    self.attr_frame(rect);
    self.attr_color("fill", "fill-opacity", fill);
    self.finish_empty_tag();
  }

  /// Appends a rectangle filled with a paint reference (e.g. a gradient `url(#id)`).
  pub(crate) fn rect_paint(&mut self, rect: Frame, paint: &str) {
    self.start_tag("rect");
    self.attr_frame(rect);
    self.attr("fill", Value::Raw(paint));
    self.finish_empty_tag();
  }

  /// Appends the path `data` filled.
  pub(crate) fn fill_path(&mut self, data: Value<'_>, fill: Rgba, rule: FillRule) {
    self.start_tag("path");
    self.attr("d", data);
    self.attr_color("fill", "fill-opacity", fill);
    self.attr_fill_rule("fill-rule", rule);
    self.finish_empty_tag();
  }

  /// Strokes the path of `commands`.
  pub(crate) fn stroke_path(
    &mut self,
    commands: &[PathCommand],
    transform: Affine,
    stroke: &StrokeStyle,
  ) {
    self.start_tag("path");
    self.attr("d", Value::Path(commands, transform));
    self.attr("fill", Value::Raw("none"));
    self.attr_color("stroke", "stroke-opacity", Rgba(stroke.color.0));
    self.attr("stroke-width", Value::Num(stroke.width));
    if let Some(dash) = stroke.dash {
      self.attr("stroke-dasharray", Value::Nums(&dash));
    }
    if stroke.round_cap {
      self.attr("stroke-linecap", Value::Raw("round"));
    }
    self.finish_empty_tag();
  }

  /// Defines a linear gradient and returns its `url(#id)` reference.
  pub(crate) fn linear_gradient(
    &mut self,
    (x1, y1): (f32, f32),
    (x2, y2): (f32, f32),
    repeating: bool,
    stops: &[GradientStop],
  ) -> String {
    self.write_gradient("linearGradient", "lg", repeating, stops, |doc| {
      doc.attrs(&[
        ("x1", Value::Num(x1)),
        ("y1", Value::Num(y1)),
        ("x2", Value::Num(x2)),
        ("y2", Value::Num(y2)),
      ]);
    })
  }

  /// Defines a radial gradient, `scale` stretching it through `gradientTransform`.
  pub(crate) fn radial_gradient(
    &mut self,
    (cx, cy): (f32, f32),
    r: f32,
    (sx, sy): (f32, f32),
    repeating: bool,
    stops: &[GradientStop],
  ) -> String {
    self.write_gradient("radialGradient", "rg", repeating, stops, |doc| {
      doc.attrs(&[
        ("cx", Value::Num(cx)),
        ("cy", Value::Num(cy)),
        ("r", Value::Num(r)),
      ]);
      if (sx - 1.0).abs() > f32::EPSILON || (sy - 1.0).abs() > f32::EPSILON {
        let transform = Affine {
          a: sx,
          b: 0.0,
          c: 0.0,
          d: sy,
          x: cx - sx * cx,
          y: cy - sy * cy,
        };

        doc.attr("gradientTransform", Value::Matrix(transform));
      }
    })
  }

  /// Defines a gradient element; `repeating` tiles the stops beyond their range.
  pub(crate) fn write_gradient(
    &mut self,
    name: &'static str,
    id_prefix: &str,
    repeating: bool,
    stops: &[GradientStop],
    geometry: impl FnOnce(&mut Self),
  ) -> String {
    let (id, reference) = self.alloc_id(id_prefix);

    self.start_tag(name);
    self.attr("id", Value::Raw(&id));
    self.attr("gradientUnits", Value::Raw("userSpaceOnUse"));
    if repeating {
      self.attr("spreadMethod", Value::Raw("repeat"));
    }
    geometry(self);
    self.finish_open_tag();
    for stop in stops {
      self.start_tag("stop");
      self.attr("offset", Value::Num(stop.offset));
      self.attr_color("stop-color", "stop-opacity", stop.color);
      self.finish_empty_tag();
    }
    self.close();
    reference
  }

  /// Defines a clip path from SVG path data and returns its `url(#id)`. An `aliased` one keeps only
  /// the pixels whose centres it covers.
  pub(crate) fn clip_path(&mut self, data: &str, rule: FillRule, aliased: bool) -> String {
    let (id, reference) = self.alloc_id("cp");

    self.open("clipPath", &[("id", Value::Raw(&id))]);
    self.start_tag("path");
    if aliased {
      self.attr("shape-rendering", Value::Raw("crispEdges"));
    }
    self.attr("d", Value::Raw(data));
    self.attr_fill_rule("clip-rule", rule);
    self.finish_empty_tag();
    self.close();
    reference
  }

  /// Defines a `<clipPath>` for `shape` under `transform` and returns its `url(#id)`. An ellipse
  /// under a translation keeps its exact curve.
  pub(crate) fn clip_shape(&mut self, shape: &FillShape, transform: Affine) -> String {
    if let FillShape::Ellipse { center, radius } = shape
      && transform.only_translation()
    {
      let (id, reference) = self.alloc_id("cp");

      self.open("clipPath", &[("id", Value::Raw(&id))]);
      self.empty(
        "ellipse",
        &[
          ("cx", Value::Num(center.x + transform.x)),
          ("cy", Value::Num(center.y + transform.y)),
          ("rx", Value::Num(radius.x)),
          ("ry", Value::Num(radius.y)),
        ],
      );
      self.close();
      return reference;
    }

    self.clip_path(
      &path_data(&shape.to_commands(), transform),
      shape.rule(),
      false,
    )
  }

  /// Opens a `<g>` clipped to what `clip`, a `url(#id)`, names.
  pub(crate) fn open_clipped(&mut self, clip: &str) {
    self.open("g", &[("clip-path", Value::Raw(clip))]);
  }

  /// Opens a `<g>` clipped to the path data.
  pub(crate) fn open_clipped_to(&mut self, data: &str) {
    let clip = self.clip_path(data, FillRule::NonZero, false);

    self.open_clipped(&clip);
  }

  /// Opens a `<mask>` over the viewport in user space, by luminance or else alpha, and returns its
  /// `url(#id)`; CSS `mask-image` defaults to alpha masking.
  pub(crate) fn open_mask(&mut self, luminance: bool) -> String {
    let (id, reference) = self.alloc_id("mk");
    let mask_type = if luminance {
      "mask-type:luminance"
    } else {
      "mask-type:alpha"
    };
    let region = self.blur_region(0.0);

    self.start_tag("mask");
    self.attrs(&[
      ("id", Value::Raw(&id)),
      ("maskUnits", Value::Raw("userSpaceOnUse")),
      ("style", Value::Raw(mask_type)),
    ]);
    self.attr_frame(region);
    self.finish_open_tag();
    reference
  }

  /// Opens a `<g mask="url(#id)">`.
  pub(crate) fn open_masked(&mut self, mask: &str) {
    self.open("g", &[("mask", Value::Raw(mask))]);
  }

  /// Opens a user-space `<pattern>` tile and returns its `url(#id)`.
  pub(crate) fn open_pattern(&mut self, tile: Frame) -> String {
    let (id, reference) = self.alloc_id("pat");

    self.start_tag("pattern");
    self.attr("id", Value::Raw(&id));
    self.attr("patternUnits", Value::Raw("userSpaceOnUse"));
    self.attr_frame(tile);
    self.finish_open_tag();
    reference
  }

  /// Appends a raster image referenced by a `data:` URL href.
  pub(crate) fn image(&mut self, rect: Frame, href: &str, preserve_aspect_ratio: &str) {
    self.start_tag("image");
    self.attr_frame(rect);
    self.attr("href", Value::Escaped(href));
    self.attr("preserveAspectRatio", Value::Raw(preserve_aspect_ratio));
    self.finish_empty_tag();
  }

  /// The `data:` URL of the image `key` names, which `encode` makes the first time it is asked.
  pub(crate) fn image_href(
    &mut self,
    key: &ImageKey,
    encode: impl FnOnce() -> Option<String>,
  ) -> Option<Rc<str>> {
    if let Some((href, _)) = self.images.get(key) {
      return href.clone();
    }

    let href = encode().map(Rc::from);

    self.images.insert(key.clone(), (href.clone(), None));
    href
  }

  /// Draws the image `key` names, `href` at `natural` pixels, stretched over `rect` by a `<use>` of
  /// its one definition.
  pub(crate) fn image_use(
    &mut self,
    key: &ImageKey,
    href: &Rc<str>,
    (width, height): (f32, f32),
    rect: Frame,
  ) {
    let id = *self
      .images
      .entry(key.clone())
      .or_insert_with(|| (Some(Rc::clone(href)), None))
      .1
      .get_or_insert_with(|| {
        self.image_defs.push(ImageDef {
          href: Rc::clone(href),
          width,
          height,
        });
        self.image_defs.len() as u32 - 1
      });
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
    self.attr("href", Value::Id("#i", id));
    self.attr_transform("transform", transform);
    self.finish_empty_tag();
  }

  /// Opens a `<g>` with a transform and optional opacity, clip, and filter.
  pub(crate) fn open_group(
    &mut self,
    transform: Affine,
    opacity: f32,
    clip: Option<&str>,
    filter: Option<&str>,
  ) {
    self.start_tag("g");
    self.attr_transform("transform", transform);
    self.attr_opacity("opacity", opacity);
    if let Some(clip) = clip {
      self.attr("clip-path", Value::Raw(clip));
    }
    if let Some(filter) = filter {
      self.attr("filter", Value::Raw(filter));
    }
    self.finish_transformed_tag(transform);
  }

  /// Opens a `<g>` for `transform`, none for the identity.
  pub(crate) fn open_transformed(&mut self, transform: Affine) {
    if !transform.is_identity() {
      self.open_group(transform, 1.0, None, None);
    }
  }

  /// Maps what is drawn now onto the root.
  pub(crate) fn transform(&self) -> Affine {
    self
      .open
      .last()
      .map_or(Affine::IDENTITY, |element| element.transform)
  }

  /// Opens a `<g>` carrying a `mix-blend-mode` so the wrapped subtree composites
  /// against its backdrop.
  pub(crate) fn open_blended(&mut self, mix_blend_mode: &str) {
    let style = format!("mix-blend-mode:{mix_blend_mode}");

    self.open("g", &[("style", Value::Raw(&style))]);
  }

  /// Opens an isolated group.
  pub(crate) fn open_isolated(&mut self) {
    self.open("g", &[("style", Value::Raw("isolation:isolate"))]);
  }

  /// Appends a glyph path with an optional stroke.
  pub(crate) fn glyph_path(&mut self, data: &str, fill: Rgba, stroke: Option<GlyphStroke>) {
    self.start_tag("path");
    self.attr("d", Value::Raw(data));
    self.attr_glyph_paint(fill, stroke);
    self.finish_empty_tag();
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

  /// Emits and clears a run of interned glyphs as `<use>` references. Fill and
  /// stroke go on a shared `<g>`, or directly on a lone `<use>`.
  #[cfg_attr(target_arch = "wasm32", optimize(speed))]
  pub(crate) fn flush_glyph_uses(
    &mut self,
    uses: &mut Vec<(u32, f32, f32)>,
    fill: Rgba,
    stroke: Option<GlyphStroke>,
  ) {
    if uses.is_empty() {
      return;
    }

    let is_lone = uses.len() == 1;

    if !is_lone {
      self.start_tag("g");
      self.attr_glyph_paint(fill, stroke);
      self.finish_open_tag();
    }
    for (id, x, y) in uses.drain(..) {
      self.start_tag("use");
      self.attrs(&[
        ("href", Value::Id("#g", id)),
        ("x", Value::Num(quantize_path(x))),
        ("y", Value::Num(quantize_path(y))),
      ]);
      if is_lone {
        self.attr_glyph_paint(fill, stroke);
      }
      self.finish_empty_tag();
    }
    if !is_lone {
      self.close();
    }
  }

  /// The size of the root viewport.
  pub(crate) fn page(&self) -> Size<f32> {
    Size::new(self.viewport.w, self.viewport.h)
  }

  /// The viewport grown by a blur's reach, as Chromium's `ShadowData::RectOutsets` bounds it.
  pub(crate) fn blur_region(&self, std_deviation: f32) -> Frame {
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

  /// Closes the root `<svg>` and gives the document, glyph outlines in a trailing `<defs>`.
  pub(crate) fn finish(mut self) -> String {
    let glyph_defs = mem::take(&mut self.glyph_defs);
    let image_defs = mem::take(&mut self.image_defs);

    if !glyph_defs.is_empty() || !image_defs.is_empty() {
      self.out.reserve(
        glyph_defs.iter().map(|d| d.len() + 32).sum::<usize>()
          + image_defs.iter().map(|i| i.href.len() + 96).sum::<usize>()
          + 32,
      );
      self.open("defs", &[]);
      for (id, data) in glyph_defs.iter().enumerate() {
        self.empty(
          "path",
          &[("id", Value::Id("g", id as u32)), ("d", Value::Raw(data))],
        );
      }
      for (id, image) in image_defs.iter().enumerate() {
        self.empty(
          "image",
          &[
            ("id", Value::Id("i", id as u32)),
            ("width", Value::Num(image.width)),
            ("height", Value::Num(image.height)),
            ("preserveAspectRatio", Value::Raw("none")),
            ("href", Value::Escaped(&image.href)),
          ],
        );
      }
      self.close();
    }
    self.close();
    self.out
  }
}

/// An image written once into `<defs>` at its own pixel size.
struct ImageDef {
  href: Rc<str>,
  width: f32,
  height: f32,
}

/// Appends `value` to `out` with the five characters XML reserves written as entities.
#[cfg_attr(target_arch = "wasm32", optimize(speed))]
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
mod tests {
  use super::*;

  const RED: Rgba = Rgba([255, 0, 0, 255]);
  const HALF_BLUE: Rgba = Rgba([0, 0, 255, 128]);

  #[test]
  fn solid_rect_is_native_svg() {
    let mut doc = SvgDocument::new(100.0, 50.0);
    doc.rect(Frame::new(0.0, 0.0, 100.0, 50.0), RED);
    let svg = doc.finish();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(svg.contains(r##"<rect x="0" y="0" width="100" height="50" fill="#f00""##));
    assert!(!svg.contains("fill-opacity"));
    assert!(!svg.contains("base64"));
  }

  #[test]
  fn alpha_becomes_fill_opacity() {
    let mut doc = SvgDocument::new(1.0, 1.0);
    doc.rect(Frame::new(0.0, 0.0, 1.0, 1.0), HALF_BLUE);
    assert!(
      doc
        .finish()
        .contains(r##"fill="#00f" fill-opacity=".502""##)
    );
  }

  #[test]
  fn linear_gradient_defines_and_references() {
    let mut doc = SvgDocument::new(10.0, 10.0);
    let fill = doc.linear_gradient(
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
    );
    assert_eq!(fill, "url(#lg0)");
    doc.fill_path(Value::Raw("M0 0 H10 V10 H0 Z"), RED, FillRule::NonZero);
    let svg = doc.finish();
    assert!(svg.contains(r#"<linearGradient id="lg0""#));
    assert!(svg.contains(r#"<stop offset="0""#));
  }

  #[test]
  fn clip_path_and_group_nest() {
    let mut doc = SvgDocument::new(10.0, 10.0);
    let clip = doc.clip_path("M0 0 H5 V5 H0 Z", FillRule::NonZero, false);
    doc.open_group(Affine::translation(3.0, 4.0), 0.5, Some(&clip), None);
    doc.rect(Frame::new(0.0, 0.0, 10.0, 10.0), RED);
    doc.close();
    let svg = doc.finish();
    assert!(svg.contains("<clipPath id=\"cp0\">"));
    assert!(
      svg.contains(r#"<g transform="matrix(1 0 0 1 3 4)" opacity=".5" clip-path="url(#cp0)">"#)
    );
    assert!(svg.contains("</g>"));
  }

  #[test]
  fn blur_region_covers_viewport_in_group_space() {
    let mut doc = SvgDocument::new(100.0, 50.0);
    doc.open_group(
      Affine::scale(2.0, 2.0) * Affine::translation(10.0, 0.0),
      1.0,
      None,
      None,
    );
    doc.blur_filter(4.5);
    doc.close();

    assert!(doc.finish().contains(
      r#"<filter id="bl0" filterUnits="userSpaceOnUse" x="-24" y="-14" width="78" height="53">"#
    ));
  }

  #[test]
  fn identity_transform_is_omitted() {
    let mut doc = SvgDocument::new(10.0, 10.0);
    doc.open_group(Affine::IDENTITY, 0.5, None, None);
    doc.close();
    assert!(doc.finish().contains("<g opacity=\".5\">"));
  }

  #[test]
  fn image_href_is_escaped_not_faked() {
    let mut doc = SvgDocument::new(10.0, 10.0);
    doc.image(
      Frame::new(0.0, 0.0, 10.0, 10.0),
      "data:image/png;base64,AAAA",
      "none",
    );
    let svg = doc.finish();
    assert!(
      svg
        .contains(r#"<image x="0" y="0" width="10" height="10" href="data:image/png;base64,AAAA""#)
    );
  }

  #[test]
  fn attribute_injection_is_escaped() {
    let mut doc = SvgDocument::new(10.0, 10.0);
    doc.image(
      Frame::new(0.0, 0.0, 10.0, 10.0),
      r#"x"/><script>alert(1)</script>"#,
      "none",
    );
    let svg = doc.finish();
    assert!(!svg.contains("<script>"));
    assert!(svg.contains("&quot;"));
  }

  #[test]
  fn text_emits_glyph_path() {
    let mut doc = SvgDocument::new(10.0, 10.0);
    doc.fill_path(
      Value::Raw("M1 9 L2 1 L3 9 M1.5 5 H2.5"),
      Rgba([0, 0, 0, 255]),
      FillRule::NonZero,
    );
    assert!(
      doc
        .finish()
        .contains("<path d=\"M1 9 L2 1 L3 9 M1.5 5 H2.5\"")
    );
  }

  #[test]
  fn markup_in_a_value_is_escaped() {
    let mut out = String::new();

    push_xml_escaped(&mut out, "a\"b'c<d&e>f&amp;é漢");
    assert_eq!(out, "a&quot;b&apos;c&lt;d&amp;e&gt;f&amp;amp;é漢");
  }
}

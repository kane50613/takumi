mod container;
mod directionality;
mod element_hints;
mod html_color;
mod html_dimension;
pub(crate) mod html_integer;
mod image;
mod input;
mod responsive_image;
mod table_presentation;
mod tag;

pub(crate) use directionality::DirectionStyle;
pub(crate) use responsive_image::{Selection, select_image_sources};
pub(crate) use tag::{HtmlTag, Tag};

use std::{cell::RefCell, collections::BTreeMap, mem::take, sync::Arc};

use serde::Deserialize;
use thin_vec::ThinVec;

pub(crate) use self::image::is_image_reference;
pub use self::image::resolve_image;
#[cfg(feature = "html")]
pub(crate) use self::image::size_attribute;
use cssparser::match_ignore_ascii_case;

use crate::{
  Xxh3HashSet,
  context::BoxStyle,
  form_control::Control,
  layout::{inline::InlineContentKind, length_utils::NaturalSize},
  resources::{
    image::{ImageCacheMode, ImageError, ImageResult, ImageSource},
    image_buffer::ImageBuffer,
  },
  style::{
    Direction, IgnoredDeclaration, Lang, LangAttribute, LonghandId, Style, StyleDeclaration,
    TailwindValues, TextAlign, ToCss, TwRule, tw::TailwindCache,
  },
  viewport::Viewport,
};

/// The most levels a node tree nests when it arrives as data: layout and paint
/// recurse once per level. Blink's `HTMLConstructionSite::kMaximumHTMLParserDOMTreeDepth`.
pub const MAXIMUM_DOM_TREE_DEPTH: usize = 512;

/// The stack a thread needs to render a tree [`MAXIMUM_DOM_TREE_DEPTH`] levels deep, which takes
/// about 5 MiB natively. The 2 MiB a spawned Rust thread gets by default holds about 200 levels.
pub const RENDER_STACK_SIZE: usize = 8 * 1024 * 1024;

/// An element or attribute name, which the elements of a parsed document carrying it share.
pub(crate) type Name = Arc<str>;

/// An element's attributes as name and value pairs, in name order: a slice, since a `BTreeMap`
/// leaf takes 368 bytes for even one attribute.
pub(crate) type Attributes = Box<[(Name, Box<str>)]>;

/// The names a document's elements carry so far, each stored once.
#[derive(Default)]
pub(crate) struct Names(RefCell<Xxh3HashSet<Name>>);

impl Names {
  /// `name`, shared with each element before it that carried the same name.
  pub(crate) fn get(&self, name: &str) -> Name {
    if let Some(shared) = self.0.borrow().get(name) {
      return shared.clone();
    }

    let shared = Name::from(name);

    self.0.borrow_mut().insert(shared.clone());
    shared
  }
}

/// `attributes` sorted by name, keeping the last value written for a name, as inserting each into
/// a map would.
pub(crate) fn sorted_attributes(mut attributes: Vec<(Name, Box<str>)>) -> Box<[(Name, Box<str>)]> {
  attributes.reverse();
  attributes.sort_by(|(a, _), (b, _)| a.cmp(b));
  attributes.dedup_by(|(later, _), (kept, _)| later == kept);
  attributes.into_boxed_slice()
}

/// Attributes held in node fields rather than `attributes`.
/// Approximate: `style` keeps no attribute text, so `[style]` does not match.
const LIFTED_ATTRIBUTES: [&str; 6] = ["id", "class", "tw", "lang", "dir", "src"];

/// Shared metadata stored by every renderable node.
#[derive(Debug, Clone, Default)]
pub(crate) struct NodeMetadata {
  /// The element's tag name.
  pub tag: Option<Tag>,
  /// The element's class name.
  pub class_name: Option<Box<str>>,
  /// The element's id.
  pub id: Option<Box<str>>,
  /// Additional element attributes for selector matching and serialization.
  pub attributes: Option<Attributes>,
  /// Default style presets from HTML element type (lowest priority).
  pub preset: Option<Arc<Style>>,
  /// Presentation attributes as declarations, which the cascade places between the preset and
  /// author rules, as Blink's presentational hints.
  pub presentation: Option<Box<Style>>,
  /// The control the element is, which [`render_widgets`](crate::layout::widget) reads off it.
  pub control: Option<Control>,
  /// The styling properties for this node.
  pub style: Option<Box<Style>>,
  /// The declarations parsing dropped from `style`, kept after the cascade takes it.
  pub ignored: ThinVec<IgnoredDeclaration>,
  /// The tailwind properties for this node.
  pub tw: Option<TailwindValues>,
  /// The text direction for this node.
  pub dir: Option<Direction>,
  /// The BCP-47 language tag for this node, equivalent to the `lang` attribute.
  pub lang: Option<Lang>,
  /// The owner a `<style>` child of the element names, which an `@scope` without a start roots at.
  pub style_owner: Option<u32>,
  /// What source selection changed on an `<img>`.
  pub selection: Option<Box<Selection>>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
/// Variant-specific text node data.
pub struct TextData {
  /// The text content.
  pub text: String,
}

#[derive(Debug, Clone)]
/// An image source as received from input: URL, raw bytes, raw pixels, or
/// already loaded.
#[non_exhaustive]
pub enum ImageSourceInput {
  /// Source URL or path.
  Url(Arc<str>),
  /// Raw image bytes.
  Buffer(Vec<u8>),
  /// Raw RGBA pixels with explicit dimensions, used without decoding.
  Rgba(RgbaImage),
  /// Pre-resolved image source.
  Loaded(ImageSource),
}

/// Raw row-major RGBA pixels, converted to a premultiplied bitmap once at
/// construction; resolving is a reference-count bump.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RgbaImageData")]
pub struct RgbaImage {
  source: ImageSource,
}

impl RgbaImage {
  /// Wraps raw RGBA pixels, premultiplying in place unless `premultiplied`
  /// says the bytes already are. Errors if `data.len() != width * height * 4`.
  pub fn new(
    data: Vec<u8>,
    width: u32,
    height: u32,
    premultiplied: bool,
  ) -> Result<Self, ImageError> {
    let buffer = if premultiplied {
      ImageBuffer::from_premultiplied_rgba(data, width, height)
    } else {
      ImageBuffer::from_rgba_bytes(data, width, height)
    };

    buffer
      .map(|buffer| Self {
        source: ImageSource::from(buffer),
      })
      .ok_or(ImageError::MismatchedBufferSize)
  }
}

/// The wire shape of [`RgbaImage`], straight alpha unless `premultiplied`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RgbaImageData {
  width: u32,
  height: u32,
  #[serde(with = "serde_bytes")]
  data: Vec<u8>,
  #[serde(default)]
  premultiplied: Option<bool>,
}

impl TryFrom<RgbaImageData> for RgbaImage {
  type Error = ImageError;

  fn try_from(raw: RgbaImageData) -> Result<Self, Self::Error> {
    Self::new(
      raw.data,
      raw.width,
      raw.height,
      raw.premultiplied.unwrap_or_default(),
    )
  }
}

impl ImageSourceInput {
  /// The source a `src` attribute names, without the ASCII whitespace around it, which is no part
  /// of a URL.
  pub(crate) fn from_src(src: Arc<str>) -> Self {
    let url = src.trim_ascii();

    Self::Url(if url.len() == src.len() {
      src
    } else {
      url.into()
    })
  }

  /// Resolve this input to image bytes using the render context.
  pub fn resolve(&self, context: &BoxStyle) -> ImageResult {
    match self {
      Self::Url(src) => resolve_image(src, &context.resources),
      Self::Buffer(data) => context.resources.cache().decode_image_with_warnings(
        data,
        ImageCacheMode::Auto,
        None,
        context.resources.warnings(),
      ),
      Self::Rgba(raw) => Ok(raw.source.clone()),
      Self::Loaded(source) => Ok(source.clone()),
    }
  }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
/// Variant-specific image node data.
pub struct ImageData {
  /// The image source.
  pub src: ImageSourceInput,
  /// Override width in pixels.
  pub width: Option<f32>,
  /// Override height in pixels.
  pub height: Option<f32>,
}

impl From<&str> for ImageData {
  fn from(src: &str) -> Self {
    Self::from((src, None, None))
  }
}

impl From<String> for ImageData {
  fn from(src: String) -> Self {
    Self::from((src, None, None))
  }
}

impl From<Arc<str>> for ImageData {
  fn from(src: Arc<str>) -> Self {
    Self::from((src, None, None))
  }
}

impl From<Vec<u8>> for ImageData {
  fn from(data: Vec<u8>) -> Self {
    Self {
      src: ImageSourceInput::Buffer(data),
      width: None,
      height: None,
    }
  }
}

impl From<&[u8]> for ImageData {
  fn from(data: &[u8]) -> Self {
    Self::from(data.to_vec())
  }
}

impl From<ImageSource> for ImageData {
  fn from(source: ImageSource) -> Self {
    Self {
      src: ImageSourceInput::Loaded(source),
      width: None,
      height: None,
    }
  }
}

impl From<ImageBuffer> for ImageData {
  fn from(buffer: ImageBuffer) -> Self {
    Self::from(ImageSource::from(buffer))
  }
}

impl From<(&str, u32, u32)> for ImageData {
  fn from((src, width, height): (&str, u32, u32)) -> Self {
    Self::from((src, width as f32, height as f32))
  }
}

impl From<(String, u32, u32)> for ImageData {
  fn from((src, width, height): (String, u32, u32)) -> Self {
    Self::from((src, width as f32, height as f32))
  }
}

impl From<(Arc<str>, u32, u32)> for ImageData {
  fn from((src, width, height): (Arc<str>, u32, u32)) -> Self {
    Self::from((src, width as f32, height as f32))
  }
}

impl From<(&str, f32, f32)> for ImageData {
  fn from((src, width, height): (&str, f32, f32)) -> Self {
    Self::from((src, Some(width), Some(height)))
  }
}

impl From<(String, f32, f32)> for ImageData {
  fn from((src, width, height): (String, f32, f32)) -> Self {
    Self::from((src, Some(width), Some(height)))
  }
}

impl From<(Arc<str>, f32, f32)> for ImageData {
  fn from((src, width, height): (Arc<str>, f32, f32)) -> Self {
    Self::from((src, Some(width), Some(height)))
  }
}

impl From<(&str, Option<f32>, Option<f32>)> for ImageData {
  fn from((src, width, height): (&str, Option<f32>, Option<f32>)) -> Self {
    Self::from((Arc::from(src), width, height))
  }
}

impl From<(String, Option<f32>, Option<f32>)> for ImageData {
  fn from((src, width, height): (String, Option<f32>, Option<f32>)) -> Self {
    Self::from((Arc::from(src), width, height))
  }
}

impl From<(Arc<str>, Option<f32>, Option<f32>)> for ImageData {
  fn from((src, width, height): (Arc<str>, Option<f32>, Option<f32>)) -> Self {
    Self {
      src: ImageSourceInput::from_src(src),
      width,
      height,
    }
  }
}

#[derive(Debug, Clone)]
/// A renderable node with shared metadata and variant-specific content.
pub struct Node {
  pub(crate) metadata: NodeMetadata,
  /// The variant-specific content of this node.
  pub kind: NodeKind,
}

/// Represents the nodes enum.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum NodeKind {
  /// A node that contains other nodes.
  Container {
    /// The container child nodes.
    children: Vec<Node>,
  },
  /// A node that displays an image.
  Image(ImageData),
  /// A node that displays text.
  Text(TextData),
}

impl Default for Node {
  fn default() -> Self {
    Self::container([])
  }
}

impl Drop for Node {
  fn drop(&mut self) {
    self.drop_children();
  }
}

impl Node {
  /// Creates a container node with the provided child nodes.
  pub fn container(children: impl Into<Vec<Node>>) -> Self {
    Self {
      metadata: NodeMetadata::default(),
      kind: NodeKind::Container {
        children: children.into(),
      },
    }
  }

  /// Creates an image node from any supported image input shape.
  pub fn image(data: impl Into<ImageData>) -> Self {
    Self {
      metadata: NodeMetadata::default(),
      kind: NodeKind::Image(data.into()),
    }
  }

  /// Creates a text node from the provided text.
  pub fn text(text: impl Into<String>) -> Self {
    Self {
      metadata: NodeMetadata::default(),
      kind: NodeKind::Text(TextData { text: text.into() }),
    }
  }

  /// A copy with what styles the node and none of its children or selector attributes.
  #[cfg(feature = "svg")]
  pub(crate) fn styling_clone(&self) -> Self {
    Self {
      metadata: NodeMetadata {
        tag: self.metadata.tag.clone(),
        preset: self.metadata.preset.clone(),
        presentation: self.metadata.presentation.clone(),
        style: self.metadata.style.clone(),
        dir: self.metadata.dir,
        lang: self.metadata.lang,
        ..NodeMetadata::default()
      },
      kind: NodeKind::Container {
        children: Vec::new(),
      },
    }
  }

  /// Takes the node's own text, leaving an empty container behind.
  pub(crate) fn take_text(&mut self) -> Option<String> {
    let NodeKind::Text(data) = &mut self.kind else {
      return None;
    };

    if data.text.is_empty() {
      return None;
    }

    let text = take(&mut data.text);
    self.kind = NodeKind::Container {
      children: Vec::new(),
    };

    Some(text)
  }

  /// Blink's `IsBR`: a `<br>`, which takumi carries as a text node holding its line feed.
  pub(crate) fn is_br(&self) -> bool {
    matches!(self.kind, NodeKind::Text(_)) && self.is_element(HtmlTag::Br)
  }

  /// Whether `display: contents` leaves the node out and renders its children, where the
  /// [elements CSS Display §2.5 lists](https://drafts.csswg.org/css-display-3/#unbox-html) render
  /// nothing. Blink's `AdjustStyleForHTMLElement`.
  pub(crate) fn unboxes(&self) -> bool {
    !matches!(self.kind, NodeKind::Image(_))
      && !matches!(
        self.html_tag(),
        Some(
          HtmlTag::Audio
            | HtmlTag::Br
            | HtmlTag::Canvas
            | HtmlTag::Embed
            | HtmlTag::Iframe
            | HtmlTag::Img
            | HtmlTag::Input
            | HtmlTag::Meter
            | HtmlTag::Object
            | HtmlTag::Progress
            | HtmlTag::Select
            | HtmlTag::Svg
            | HtmlTag::Textarea
            | HtmlTag::Video
            | HtmlTag::Wbr
        )
      )
  }

  /// Whether the node is text alone, as a DOM text node is, and no element holding text.
  pub(crate) fn is_text_run(&self) -> bool {
    let NodeMetadata {
      tag,
      class_name,
      id,
      attributes,
      preset,
      presentation,
      control: _,
      style,
      ignored: _,
      tw,
      dir: _,
      lang: _,
      style_owner: _,
      selection: _,
    } = &self.metadata;

    matches!(self.kind, NodeKind::Text(_))
      && tag.is_none()
      && class_name.is_none()
      && id.is_none()
      && attributes.is_none()
      && preset.is_none()
      && presentation.is_none()
      && style.is_none()
      && tw.is_none()
  }

  pub(crate) fn is_whitespace_only_text(&self) -> bool {
    let NodeKind::Text(data) = &self.kind else {
      return false;
    };

    if self.is_br() {
      return false;
    }
    data
      .text
      .chars()
      .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}'))
  }

  /// Sets the tag name and returns the updated node.
  pub fn with_tag_name(mut self, tag_name: impl Into<Arc<str>>) -> Self {
    self.metadata.tag = Some(Tag::new(tag_name.into()));
    self
  }

  /// Sets the class name and returns the updated node.
  pub fn with_class_name(mut self, class_name: impl Into<Box<str>>) -> Self {
    self.metadata.class_name = Some(class_name.into());
    self
  }

  /// Sets the element id and returns the updated node.
  pub fn with_id(mut self, id: impl Into<Box<str>>) -> Self {
    self.metadata.id = Some(id.into());
    self
  }

  /// Sets the element attributes and returns the updated node.
  pub fn with_attributes(mut self, attributes: BTreeMap<Box<str>, Box<str>>) -> Self {
    self.metadata.attributes = Some(
      attributes
        .into_iter()
        .map(|(name, value)| (Name::from(name), value))
        .collect(),
    );
    self
  }

  /// Sets the element attributes under names the document's elements share.
  #[cfg(any(feature = "html", feature = "svg"))]
  pub(crate) fn with_named_attributes(mut self, attributes: Vec<(Name, Box<str>)>) -> Self {
    self.metadata.attributes = Some(sorted_attributes(attributes));
    self
  }

  /// Sets the direction and returns the updated node.
  pub fn with_dir(mut self, dir: Direction) -> Self {
    self.metadata.dir = Some(dir);
    self
  }

  /// Sets the BCP-47 language tag and returns the updated node.
  pub fn with_lang(mut self, lang: Lang) -> Self {
    self.metadata.lang = Some(lang);
    self
  }

  /// Sets the preset style and returns the updated node.
  pub fn with_preset(mut self, preset: impl Into<Arc<Style>>) -> Self {
    self.metadata.preset = Some(preset.into());
    self
  }

  /// Sets the inline style and returns the updated node.
  pub fn with_style(mut self, style: Style) -> Self {
    self.metadata.style = Some(Box::new(style));
    self
  }

  /// Sets the Tailwind-derived style input and returns the updated node.
  pub fn with_tw(mut self, tw: TailwindValues) -> Self {
    self.metadata.tw = Some(tw);
    self
  }

  // Internal, do not use in production.
  #[doc(hidden)]
  pub fn to_html(&self) -> String {
    let tag = self.tag_name().unwrap_or(match &self.kind {
      NodeKind::Text(_) => "span",
      NodeKind::Image(_) => "img",
      NodeKind::Container { .. } => "div",
    });

    let escape_attr = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;");

    let mut attrs = Vec::new();
    if let Some(id) = &self.metadata.id {
      attrs.push(format!("id=\"{}\"", escape_attr(id)));
    }
    if let Some(class_name) = &self.metadata.class_name {
      attrs.push(format!("class=\"{}\"", escape_attr(class_name)));
    }
    if let Some(dir) = self.metadata.dir {
      attrs.push(format!("dir=\"{}\"", dir.as_str()));
    }
    if let Some(lang) = &self.metadata.lang
      && !self
        .metadata
        .attributes
        .iter()
        .flatten()
        .any(|(name, _)| name.as_ref() == "lang")
    {
      attrs.push(format!("lang=\"{}\"", escape_attr(lang.as_str())));
    }
    let image = match &self.kind {
      NodeKind::Image(image) => Some(image),
      _ => None,
    };

    if let Some(attributes) = &self.metadata.attributes {
      for (k, v) in attributes.iter() {
        // An image's own width and height win over an attribute of the same name.
        let is_image_size = image.is_some_and(|image| match k.as_ref() {
          "width" => image.width.is_some(),
          "height" => image.height.is_some(),
          _ => false,
        });

        if !is_image_size {
          attrs.push(format!("{}=\"{}\"", k, escape_attr(v)));
        }
      }
    }

    if let Some(image) = image {
      if let ImageSourceInput::Url(url) = &image.src {
        attrs.push(format!("src=\"{}\"", escape_attr(url)));
      }
      // Adding zero writes a negative zero as `0`.
      if let Some(width) = image.width {
        attrs.push(format!("width=\"{}\"", width + 0.0));
      }
      if let Some(height) = image.height {
        attrs.push(format!("height=\"{}\"", height + 0.0));
      }
    }

    // Each entry is (prefix_len, css_string) where css_string[..prefix_len] is the property name.
    // Inline overwrites preset for the same property — no extra key allocation needed.
    let mut inline_styles: Vec<(usize, String)> = Vec::new();
    let mut push_decl = |decl: &StyleDeclaration| {
      let mut buf = String::new();
      if decl.to_css(&mut buf).is_ok() && !buf.is_empty() {
        let prop_len = buf.find(':').unwrap_or(buf.len());
        if let Some(pos) = inline_styles
          .iter()
          .position(|(len, s)| s.get(..*len) == buf.get(..prop_len))
        {
          inline_styles[pos].1 = buf;
        } else {
          inline_styles.push((prop_len, buf));
        }
      }
    };
    if let Some(preset) = &self.metadata.preset {
      for decl in preset.declarations.iter() {
        push_decl(decl);
      }
    }
    if let Some(style) = &self.metadata.style {
      for decl in style.declarations.iter() {
        push_decl(decl);
      }
    }

    if !inline_styles.is_empty() {
      let joined = inline_styles
        .iter()
        .map(|(_, css)| css.as_str())
        .collect::<Vec<_>>()
        .join(" ");
      attrs.push(format!("style=\"{}\"", escape_attr(&joined)));
    }

    let attrs_str = if attrs.is_empty() {
      "".to_string()
    } else {
      format!(" {}", attrs.join(" "))
    };

    match &self.kind {
      NodeKind::Text(text) => {
        let escaped = text
          .text
          .replace('&', "&amp;")
          .replace('<', "&lt;")
          .replace('>', "&gt;")
          .replace('"', "&quot;")
          .replace('\'', "&#x27;");
        format!("<{}{}>{}</{}>", tag, attrs_str, escaped, tag)
      }
      NodeKind::Image(_) => {
        format!("<{}{} />", tag, attrs_str)
      }
      NodeKind::Container { children } => {
        let mut children_html = String::new();
        for child in children {
          children_html.push_str(&child.to_html());
        }
        format!("<{}{}>{}</{}>", tag, attrs_str, children_html, tag)
      }
    }
  }

  /// A `th` preset's `text-align: center` as Blink's `-internal-center`, which gives way to a
  /// parent's non-initial alignment. The JS presets are typed as React's `CSSProperties`, which
  /// cannot write `-internal-center`.
  // TODO(v3): drop once element presets live in core and `th`'s names `-internal-center` itself.
  fn center_table_header_preset(&self, preset: &mut Option<Arc<Style>>) {
    let is_table_header = self.is_element(HtmlTag::Th);
    let centered = |declaration: &StyleDeclaration| {
      matches!(declaration, StyleDeclaration::TextAlign(TextAlign::Center))
    };
    let Some(preset) = preset
      .as_mut()
      .filter(|preset| is_table_header && preset.declarations.declarations.iter().any(centered))
    else {
      return;
    };

    for declaration in &mut Arc::make_mut(preset).declarations.declarations {
      if let StyleDeclaration::TextAlign(align @ TextAlign::Center) = declaration {
        *align = TextAlign::InternalCenter;
      }
    }
  }

  /// Whether the element is an `<hr>` with its preset.
  pub(crate) fn is_rule(&self) -> bool {
    self.metadata.preset.is_some() && self.is_element(HtmlTag::Hr)
  }

  pub(crate) fn take_style_layers(&mut self) -> NodeStyleLayers {
    let mut preset = self.metadata.preset.take();

    self.push_image_size_preset(&mut preset);
    self.center_table_header_preset(&mut preset);
    self.push_closed_dialog_preset(&mut preset);

    let mut presentation = self.metadata.presentation.take();

    self.push_element_presentation(&mut presentation);
    self.push_table_presentation(&mut presentation);

    let mut inline = self.metadata.style.take();

    if let Some(inline) = &mut inline {
      self.metadata.ignored = take(&mut inline.declarations.ignored);
    }

    NodeStyleLayers {
      preset,
      presentation,
      inline,
      direction: self.direction_style(),
      lang: self
        .attribute("lang")
        .map(|text| LangAttribute::new(self.metadata.lang, text)),
    }
  }

  pub(crate) fn inline_content(&self) -> Option<InlineContentKind<'_>> {
    match &self.kind {
      NodeKind::Container { .. } => None,
      NodeKind::Image(_) => Some(InlineContentKind::Box),
      NodeKind::Text(text) => Some(InlineContentKind::Text(text.text.as_str().into())),
    }
  }

  /// The natural size of the replaced content it lays out, none for other content.
  pub(crate) fn natural_size(&self, context: &BoxStyle) -> NaturalSize {
    match &self.kind {
      NodeKind::Image(image) => image.natural_size(context),
      NodeKind::Container { .. } | NodeKind::Text(_) => NaturalSize::default(),
    }
  }

  /// Collects resource URLs referenced by this node tree.
  fn metadata_image_urls<'a>(&'a self, urls: &mut Xxh3HashSet<&'a str>) {
    if self.is_element(HtmlTag::Img) || self.is_element(HtmlTag::Source) {
      urls.extend(self.srcset_urls());
    }

    match &self.kind {
      NodeKind::Container { children } => {
        for child in children {
          child.metadata_image_urls(urls);
        }
      }
      NodeKind::Image(image) => {
        if let Some(url) = image.url() {
          urls.insert(url);
        }
      }
      NodeKind::Text(_) => {}
    }
  }

  /// Collects resource URLs referenced by this node tree's styles.
  fn style_image_urls<'a>(&'a self, urls: &mut Xxh3HashSet<&'a str>) {
    if let Some(preset) = self.metadata.preset.as_ref() {
      urls.extend(preset.image_urls());
    }

    if let Some(author_tw) = self.metadata.tw.as_ref() {
      urls.extend(author_tw.image_urls(Viewport::default(), &Default::default()));
    }

    if let Some(inline) = self.metadata.style.as_ref() {
      urls.extend(inline.image_urls());
    }

    let Some(children) = self.children() else {
      return;
    };

    for child in children {
      child.style_image_urls(urls);
    }
  }

  /// Every image URL this node tree and its styles name, with each `srcset` candidate.
  /// [`RenderNeeds::images`](crate::layout::needs::RenderNeeds::images) lists those one render draws.
  pub fn image_urls(&self) -> impl Iterator<Item = &str> {
    let mut urls = Xxh3HashSet::default();
    self.metadata_image_urls(&mut urls);
    self.style_image_urls(&mut urls);

    urls.into_iter()
  }

  pub(crate) fn is_replaced_element(&self) -> bool {
    matches!(self.kind, NodeKind::Image(_))
  }

  /// The element's `href` attribute without the ASCII whitespace around it, when present and
  /// non-empty.
  pub fn href(&self) -> Option<&str> {
    self
      .attribute("href")
      .map(str::trim_ascii)
      .filter(|href| !href.is_empty())
  }

  /// The element's `alt` attribute, when present. An explicitly empty value
  /// marks a decorative image, distinct from a missing attribute.
  pub fn alt(&self) -> Option<&str> {
    self.attribute("alt")
  }

  /// The element's `scope` attribute, when present.
  pub fn scope(&self) -> Option<&str> {
    self.attribute("scope")
  }

  /// The value of attribute `name`, as written when `attributes` keeps it, else from the field that
  /// holds it.
  pub(crate) fn attribute(&self, name: &str) -> Option<&str> {
    self
      .metadata
      .attributes
      .iter()
      .flat_map(|attributes| attributes.iter())
      .find(|(attr_name, _)| attr_name.eq_ignore_ascii_case(name))
      .map(|(_, value)| value.as_ref())
      .or_else(|| self.lifted_attribute(name).flatten())
  }

  /// The value of `name` from the field that holds it, `None` when no field holds `name`.
  fn lifted_attribute(&self, name: &str) -> Option<Option<&str>> {
    let value = match_ignore_ascii_case! { name,
      "id" => self.metadata.id.as_deref(),
      "class" => self.metadata.class_name.as_deref(),
      "tw" => self.metadata.tw.as_ref().map(|tw| tw.source().as_ref()),
      "lang" => self.metadata.lang.as_ref().map(Lang::as_str),
      "dir" => self.metadata.dir.map(Direction::as_str),
      "src" => self.img_src(),
      _ => return None,
    };

    Some(value)
  }
}

/// Style layers contributed by a node before cascade/inheritance assembly.
#[derive(Debug, Default, Clone)]
pub(crate) struct NodeStyleLayers {
  /// UA/default style preset for the element.
  pub(crate) preset: Option<Arc<Style>>,
  /// Presentation attributes, which author rules outrank.
  pub(crate) presentation: Option<Box<Style>>,
  /// Inline style attached directly to the element.
  pub(crate) inline: Option<Box<Style>>,
  pub(crate) direction: DirectionStyle,
  /// The element's `lang` attribute.
  pub(crate) lang: Option<LangAttribute>,
}

impl NodeStyleLayers {
  /// Whether nothing but the preset and its tag's bidi isolation style the element beyond its
  /// matched rules.
  pub(crate) fn is_preset_only(&self) -> bool {
    self.presentation.is_none()
      && self.inline.is_none()
      // A valid `dir` also sets `direction`, so `isolate` alone comes from the tag, which
      // `MatchedStyleKey` holds.
      && DirectionStyle {
        isolate: false,
        ..self.direction
      }
      .is_empty()
      && self.lang.is_none()
  }
}

/// Selector-matching queries read by [`crate::matching`].
impl Node {
  /// The element's tag name.
  pub fn tag_name(&self) -> Option<&str> {
    self.metadata.tag.as_ref().map(Tag::name)
  }

  /// The HTML element the node is, when takumi gives that element behavior.
  pub(crate) fn html_tag(&self) -> Option<HtmlTag> {
    self.metadata.tag.as_ref().and_then(Tag::html)
  }

  /// Whether the node is the HTML element `tag`.
  pub(crate) fn is_element(&self, tag: HtmlTag) -> bool {
    self.html_tag() == Some(tag)
  }

  /// The element's `id` attribute, when present.
  pub fn id(&self) -> Option<&str> {
    self.metadata.id.as_deref()
  }

  /// The element's `class` attribute, space-separated.
  pub fn class_name(&self) -> Option<&str> {
    self.metadata.class_name.as_deref()
  }

  /// The element's classes, split on ASCII whitespace as the HTML `class` attribute is.
  pub fn classes(&self) -> impl Iterator<Item = &str> {
    self
      .class_name()
      .into_iter()
      .flat_map(str::split_ascii_whitespace)
  }

  /// The names in the element's attribute map.
  pub(crate) fn attribute_names(&self) -> impl Iterator<Item = &str> {
    let in_field = |name: &str| matches!(self.lifted_attribute(name), Some(Some(_)));

    LIFTED_ATTRIBUTES
      .into_iter()
      .filter(move |name| in_field(name))
      .chain(
        self
          .metadata
          .attributes
          .iter()
          .flat_map(|attributes| attributes.iter().map(|(name, _)| name.as_ref()))
          .filter(move |name| !in_field(name)),
      )
  }

  /// The URL an `<img>` loads, which its `src` attribute reads.
  fn img_src(&self) -> Option<&str> {
    let NodeKind::Image(image) = &self.kind else {
      return None;
    };
    let authored = self
      .metadata
      .selection
      .as_ref()
      .and_then(|selection| selection.authored_src.as_ref())
      .unwrap_or(&image.src);
    let ImageSourceInput::Url(src) = authored else {
      return None;
    };

    self.is_element(HtmlTag::Img).then_some(src)
  }

  /// The rules the element's `tw` utilities compile to through `cache`, in the order they were
  /// written.
  pub(crate) fn tw_rules<'n>(
    &'n self,
    cache: &TailwindCache,
  ) -> impl Iterator<Item = &'n Arc<TwRule>> {
    self
      .metadata
      .tw
      .iter()
      .flat_map(move |tw| tw.rules(Some(cache)).iter())
  }

  /// Whether a `tw` utility in the subtree asks a container query.
  pub(crate) fn has_tw_container_queries(&self, cache: &TailwindCache) -> bool {
    self.tw_rules(cache).any(|rule| !rule.container.is_empty())
      || self.children().is_some_and(|children| {
        children
          .iter()
          .any(|child| child.has_tw_container_queries(cache))
      })
  }

  /// Whether a style or `tw` utility in the subtree asks a container query or may make a query
  /// container.
  pub(crate) fn may_query_containers(&self, cache: &TailwindCache) -> bool {
    [
      self.metadata.preset.as_deref(),
      self.metadata.presentation.as_deref(),
      self.metadata.style.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|style| style.declarations.sets(LonghandId::ContainerType))
      || self
        .tw_rules(cache)
        .any(|rule| !rule.container.is_empty() || rule.declarations.sets(LonghandId::ContainerType))
      || self.children().is_some_and(|children| {
        children
          .iter()
          .any(|child| child.may_query_containers(cache))
      })
  }
}

#[cfg(test)]
mod tests {
  use std::str::FromStr;

  use super::*;
  use crate::style::{BackgroundImage, Style, StyleDeclaration, TailwindValues};

  #[test]
  fn sorted_attributes_keep_the_last_value_of_a_name() {
    let names = Names::default();
    let attributes = sorted_attributes(vec![
      (names.get("b"), "1".into()),
      (names.get("a"), "2".into()),
      (names.get("b"), "3".into()),
    ]);

    assert_eq!(
      attributes
        .iter()
        .map(|(name, value)| (&**name, &**value))
        .collect::<Vec<_>>(),
      [("a", "2"), ("b", "3")]
    );
  }

  #[test]
  fn an_image_writes_its_own_size_once_and_zero_without_a_sign() {
    let node = Node::image(("a.png", Some(-0.0), Some(20.0)))
      .with_attributes(BTreeMap::from([("height".into(), "5".into())]));
    let html = node.to_html();

    assert!(html.contains(r#"width="0""#), "{html}");
    assert_eq!(html.matches("height=").count(), 1, "{html}");
    assert!(html.contains(r#"height="20""#), "{html}");
  }

  #[test]
  fn alt_distinguishes_missing_from_empty() {
    let node = Node::container(Vec::new());

    assert_eq!(node.alt(), None);

    let node = node.with_attributes(BTreeMap::from([("alt".into(), "".into())]));

    assert_eq!(node.alt(), Some(""));
  }

  #[test]
  fn image_source_input_deserializes_raw_rgba() {
    let input: ImageSourceInput = serde_json::from_value(serde_json::json!({
      "width": 2,
      "height": 1,
      "data": [255, 0, 0, 128, 0, 255, 0, 255],
    }))
    .unwrap();

    let ImageSourceInput::Rgba(raw) = input else {
      panic!("expected Rgba, got {input:?}");
    };
    let ImageSource::Bitmap(buffer) = &raw.source else {
      panic!("expected bitmap source");
    };

    assert_eq!((buffer.width(), buffer.height()), (2, 1));
    assert_eq!(buffer.data(), [128, 0, 0, 128, 0, 255, 0, 255]);
  }

  #[test]
  fn image_source_input_raw_rgba_premultiplied_skips_premultiply() {
    let input: ImageSourceInput = serde_json::from_value(serde_json::json!({
      "width": 1,
      "height": 1,
      "data": [100, 50, 0, 128],
      "premultiplied": true,
    }))
    .unwrap();

    let ImageSourceInput::Rgba(raw) = input else {
      panic!("expected Rgba, got {input:?}");
    };
    let ImageSource::Bitmap(buffer) = &raw.source else {
      panic!("expected bitmap source");
    };

    assert_eq!(buffer.data(), [100, 50, 0, 128]);
  }

  #[test]
  fn image_source_input_reads_a_url_or_bytes() {
    let url: ImageSourceInput = serde_json::from_value(serde_json::json!("a.png")).unwrap();
    let bytes: ImageSourceInput = serde_json::from_value(serde_json::json!([1, 2, 3])).unwrap();

    assert!(matches!(url, ImageSourceInput::Url(url) if &*url == "a.png"));
    assert!(matches!(bytes, ImageSourceInput::Buffer(bytes) if bytes == [1, 2, 3]));
    assert!(serde_json::from_value::<ImageSourceInput>(serde_json::json!(true)).is_err());
  }

  #[test]
  fn image_source_input_rejects_mismatched_raw_rgba() {
    let result: Result<ImageSourceInput, _> = serde_json::from_value(serde_json::json!({
      "width": 4,
      "height": 4,
      "data": [0, 0, 0, 0],
    }));

    assert!(result.is_err());
  }

  #[test]
  fn collect_style_fetch_tasks_collects_nested_background_image_urls() {
    let background_url = "https://placehold.co/80x80/22c55e/white";
    let node = Node::container([Node::container([]).with_style(Style::default().with(
      StyleDeclaration::background_image(Some(
        [BackgroundImage::Url(background_url.into())].into(),
      )),
    ))]);

    let mut urls = Xxh3HashSet::default();
    node.style_image_urls(&mut urls);

    assert_eq!(urls.into_iter().collect::<Vec<_>>(), vec![background_url]);
  }

  #[test]
  fn collect_style_fetch_tasks_collects_preset_and_tailwind_image_urls() {
    let preset_url = "https://placehold.co/64x64/f97316/white";
    let tailwind_url = "/bg.png";
    let Ok(tw) = TailwindValues::from_str("bg-[url(/bg.png)]") else {
      return;
    };
    let node = Node::container([])
      .with_preset(
        Style::default().with(StyleDeclaration::background_image(Some(
          [BackgroundImage::Url(preset_url.into())].into(),
        ))),
      )
      .with_tw(tw);

    let mut urls = Xxh3HashSet::default();
    node.style_image_urls(&mut urls);

    let tasks = urls.into_iter().collect::<Vec<_>>();

    assert_eq!(tasks, vec![tailwind_url, preset_url]);
  }

  #[test]
  fn collect_style_fetch_tasks_collects_tailwind_mask_image_url() {
    let mask_url = "/logo.svg";
    let Ok(tw) = TailwindValues::from_str("mask-[url(/logo.svg)]") else {
      return;
    };
    let node = Node::container([]).with_tw(tw);

    let mut urls = Xxh3HashSet::default();
    node.style_image_urls(&mut urls);

    assert_eq!(urls.into_iter().collect::<Vec<_>>(), vec![mask_url]);
  }

  #[test]
  fn collect_style_fetch_tasks_collects_tailwind_list_and_content_image_urls() {
    let Ok(tw) =
      TailwindValues::from_str("list-image-[url(/marker.svg)] before:content-[url(/icon.png)]")
    else {
      return;
    };
    let node = Node::container([]).with_tw(tw);

    let mut urls = Xxh3HashSet::default();
    node.style_image_urls(&mut urls);

    let mut urls = urls.into_iter().collect::<Vec<_>>();

    urls.sort_unstable();
    assert_eq!(urls, vec!["/icon.png", "/marker.svg"]);
  }
}

#[cfg(test)]
mod matching_tests {
  use std::collections::BTreeMap;

  use crate::{
    Cache,
    layout::node::Node,
    matching::{MatchedDeclarationsView, match_stylesheets_view},
    style::{ComputedStyle, Length, Style, StyleSheet},
    viewport::Viewport,
  };

  fn container_with_class(class_name: &str) -> Node {
    Node::container([]).with_class_name(class_name)
  }

  fn computed_style_from_matches(matches: &MatchedDeclarationsView<'_>) -> ComputedStyle {
    let mut style = Style::default();
    for declarations in matches.normal() {
      for declaration in declarations.iter() {
        style.push(declaration.clone(), false);
      }
    }
    for declarations in matches.important() {
      for declaration in declarations.iter() {
        style.push(declaration.clone(), false);
      }
    }
    style.inherit(&ComputedStyle::default())
  }

  fn parse_stylesheet(css: &str) -> StyleSheet {
    let result = StyleSheet::parse(css);
    assert!(result.is_ok(), "expected stylesheet to parse: {result:?}");
    result.unwrap_or_default()
  }

  fn parse_stylesheet_list<I, S>(stylesheets: I) -> StyleSheet
  where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
  {
    let result = StyleSheet::parse_list(stylesheets);
    assert!(
      result.is_ok(),
      "expected stylesheet list to parse: {result:?}"
    );
    result.unwrap_or_default()
  }

  #[test]
  fn layered_rules_outrank_source_order() {
    let root = container_with_class("card");
    let stylesheet = parse_stylesheet(
      r#"
        @layer theme, base;
        @layer base {
          .card { width: 10px; }
        }
        @layer theme {
          .card { width: 20px; }
        }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(
      computed_style_from_matches(matched[0].element())
        .box_data
        .width,
      Length::Px(10.0).into()
    );
  }

  #[test]
  fn one_stylesheet_matches_media_queries_per_viewport() {
    let root = container_with_class("card");
    let stylesheet = parse_stylesheet(
      r#"
        .card { width: 10px; }
        @media (min-width: 600px) {
          .card { width: 20px; }
        }
      "#,
    );

    for (viewport, width) in [((400, 300), 10.0), ((800, 600), 20.0), ((400, 300), 10.0)] {
      let matched = match_stylesheets_view(
        &root,
        &[&stylesheet],
        Viewport::new(viewport),
        Cache::default().tailwind(),
      );
      assert_eq!(
        computed_style_from_matches(matched[0].element())
          .box_data
          .width,
        Length::Px(width).into()
      );
    }
  }

  #[test]
  fn nested_selector_uses_parent_list_specificity() {
    let root = Node::container([container_with_class("title")]).with_class_name("card notice");

    let stylesheet = parse_stylesheet(
      r#"
        .card, #panel {
          .title { width: 10px; }
        }

        .notice .title { width: 20px; }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 2);
    assert_eq!(
      computed_style_from_matches(matched[1].element())
        .box_data
        .width,
      Length::Px(10.0).into()
    );
  }

  #[test]
  fn important_layered_rules_outrank_unlayered_important() {
    let root = container_with_class("card");
    let stylesheet = parse_stylesheet(
      r#"
        @layer theme, base;
        .card { width: 5px !important; }
        @layer base {
          .card { width: 10px !important; }
        }
        @layer theme {
          .card { width: 20px !important; }
        }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(
      computed_style_from_matches(matched[0].element())
        .box_data
        .width,
      Length::Px(20.0).into()
    );
  }

  #[test]
  fn later_stylesheet_rules_outrank_earlier_stylesheets_on_ties() {
    let root = container_with_class("card");
    let stylesheet = parse_stylesheet(".card { width: 10px; } .card { width: 20px; }");

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(
      computed_style_from_matches(matched[0].element())
        .box_data
        .width,
      Length::Px(20.0).into()
    );
  }

  #[test]
  fn parse_list_preserves_cross_stylesheet_layer_order() {
    let root = container_with_class("card");
    let stylesheet = parse_stylesheet_list([
      r#"
        @layer theme, base;
        @layer base {
          .card { width: 10px; }
        }
      "#,
      r#"
        @layer theme {
          .card { width: 20px; }
        }
      "#,
    ]);

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(
      computed_style_from_matches(matched[0].element())
        .box_data
        .width,
      Length::Px(10.0).into()
    );
  }

  #[test]
  fn root_selector_list_with_host_keeps_matching_root() {
    let root = Node::default();
    let stylesheet = parse_stylesheet(
      r#"
        :root, :host {
          width: 10px;
        }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert_eq!(
      computed_style_from_matches(matched[0].element())
        .box_data
        .width,
      Length::Px(10.0).into()
    );
  }

  #[test]
  fn sibling_combinators_only_match_the_correct_siblings() {
    let root = Node::container([
      container_with_class("lead"),
      container_with_class("title"),
      container_with_class("spacer"),
      container_with_class("title"),
    ])
    .with_class_name("container");
    let stylesheet = parse_stylesheet(
      r#"
        .container .title { width: 20px; }
        .lead + .title { width: 10px; }
        .lead ~ .title { height: 30px; }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 5);
    assert_eq!(
      computed_style_from_matches(matched[2].element())
        .box_data
        .width,
      Length::Px(10.0).into()
    );
    assert_eq!(
      computed_style_from_matches(matched[2].element())
        .box_data
        .height,
      Length::Px(30.0).into()
    );
    assert_eq!(
      computed_style_from_matches(matched[4].element())
        .box_data
        .width,
      Length::Px(20.0).into()
    );
    assert_eq!(
      computed_style_from_matches(matched[4].element())
        .box_data
        .height,
      Length::Px(30.0).into()
    );
  }

  #[test]
  fn attribute_selectors_match_node_metadata_and_attributes() {
    let root = Node::container([Node::container([])
      .with_id("hero")
      .with_class_name("card featured")
      .with_attributes(BTreeMap::from([
        (Box::<str>::from("data-kind"), Box::<str>::from("promo")),
        (
          Box::<str>::from("data-state"),
          Box::<str>::from("ready now"),
        ),
      ]))]);
    let stylesheet = parse_stylesheet(
      r#"
        [id="hero"] { width: 10px; }
        [class~="featured"] { height: 20px; }
        [data-kind="promo"] { width: 30px; }
        [data-state~="ready"] { height: 40px; }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 2);
    assert_eq!(
      computed_style_from_matches(matched[1].element())
        .box_data
        .width,
      Length::Px(30.0).into()
    );
    assert_eq!(
      computed_style_from_matches(matched[1].element())
        .box_data
        .height,
      Length::Px(40.0).into()
    );
  }

  #[test]
  fn test_repro_mixed_importance_bug() {
    let stylesheet = parse_stylesheet(".test { width: 10px; height: 20px !important; }");
    let root = Node::container([]).with_class_name("test");
    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );

    assert_eq!(matched[0].element().normal()[0].len(), 1);
    assert!(!matched[0].element().normal()[0].has_important());

    assert_eq!(matched[0].element().important()[0].len(), 1);
    assert!(matched[0].element().important()[0].has_important());
  }

  #[test]
  fn empty_ignores_text_without_characters() {
    let stylesheet = parse_stylesheet(".box:empty { width: 10px; }");
    let root = Node::container([
      Node::container([Node::text("")]).with_class_name("box"),
      Node::container([Node::text("x")]).with_class_name("box"),
      Node::container([Node::container([])]).with_class_name("box"),
    ]);
    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    let matches_empty = |index: usize| !matched[index].element().normal().is_empty();

    assert!(matches_empty(1));
    assert!(!matches_empty(3));
    assert!(!matches_empty(5));
  }

  #[test]
  fn pseudo_element_rules_land_in_before_after_buckets() {
    let root = Node::container([]).with_class_name("card");
    let stylesheet = parse_stylesheet(
      r#"
        .card::before { content: "x"; }
        .card::after  { content: "y"; }
        .card         { width: 10px; }
      "#,
    );

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);

    assert!(!matched[0].element().normal().is_empty());
    assert!(matched[0].before().is_some());
    assert!(matched[0].after().is_some());
  }

  #[test]
  fn pseudo_element_rules_are_skipped_on_replaced_elements() {
    let root = Node::image("data:image/png;base64,iVBOR").with_class_name("logo");
    let stylesheet = parse_stylesheet(r#".logo::before { content: "x"; }"#);

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert!(matched[0].before().is_none());
    assert!(matched[0].after().is_none());
  }

  #[test]
  fn unsupported_pseudo_element_does_not_create_bucket() {
    let root = Node::container([]).with_class_name("card");
    let stylesheet = parse_stylesheet(r#".card::placeholder { color: red; }"#);

    let matched = match_stylesheets_view(
      &root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    );
    assert_eq!(matched.len(), 1);
    assert!(matched[0].before().is_none());
    assert!(matched[0].after().is_none());
  }

  #[test]
  fn link_and_image_urls_lose_surrounding_ascii_whitespace() {
    use crate::layout::node::{ImageSourceInput, NodeKind};

    let link = Node::container([]).with_attributes(BTreeMap::from([(
      "href".into(),
      " \t\nhttps://example.com\r\n\x0C".into(),
    )]));

    assert_eq!(link.href(), Some("https://example.com"));

    let blank =
      Node::container([]).with_attributes(BTreeMap::from([("href".into(), " \n".into())]));

    assert_eq!(blank.href(), None);

    let typed: ImageSourceInput =
      serde_json::from_value(serde_json::json!(" https://example.com/a.png\n")).unwrap();
    let node = Node::image(" https://example.com/a.png\n");
    let NodeKind::Image(built) = &node.kind else {
      panic!("an image node");
    };

    for src in [&typed, &built.src] {
      assert!(matches!(src, ImageSourceInput::Url(url) if &**url == "https://example.com/a.png"));
    }
  }
}

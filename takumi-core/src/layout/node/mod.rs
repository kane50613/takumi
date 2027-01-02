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

use std::{cmp::Ordering, collections::BTreeMap, mem::take, sync::Arc};

use serde::Deserialize;

pub(crate) use self::image::is_image_reference;
pub use self::image::resolve_image;
#[cfg(feature = "html")]
pub(crate) use self::image::size_attribute;
use cssparser::match_ignore_ascii_case;

use crate::{
  Xxh3HashSet,
  context::BoxStyle,
  deserialize_bytes,
  form_control::Control,
  layout::{inline::InlineContentKind, length_utils::NaturalSize},
  resources::{
    image::{ImageCacheMode, ImageError, ImageResult, ImageSource},
    image_buffer::ImageBuffer,
  },
  style::{
    Direction, Lang, LangAttribute, LonghandId, Style, StyleDeclaration, TailwindValues, TextAlign,
    ToCss, TwRule, tw::TailwindCache,
  },
  timeline::TimedFlag,
  viewport::Viewport,
};

/// The most levels a node tree nests when it arrives as data: layout and paint
/// recurse once per level. Blink's `HTMLConstructionSite::kMaximumHTMLParserDOMTreeDepth`, but fewer
/// in Wasm, where recursion also uses the engine stack, which the module cannot enlarge.
pub const MAXIMUM_DOM_TREE_DEPTH: usize = if cfg!(target_family = "wasm") {
  192
} else {
  512
};

/// Render workers reserve 16 MiB. At [`MAXIMUM_DOM_TREE_DEPTH`], nested inline tables
/// use about 7 MiB on native x86-64 release builds.
pub const RENDER_STACK_SIZE: usize = 16 * 1024 * 1024;

/// An element or attribute name, which the elements of a parsed document carrying it share.
pub(crate) type Name = Arc<str>;

/// An element's attributes as name and value pairs, in [`attribute_name_order`]: a slice, since a `BTreeMap`
/// leaf takes 368 bytes for even one attribute.
pub(crate) type Attributes = Box<[(Name, Box<str>)]>;

/// The names a document's elements carry so far, each stored once.
#[derive(Default)]
pub(crate) struct Names(Xxh3HashSet<Name>);

impl Names {
  /// `name`, shared with each element before it that carried the same name.
  pub(crate) fn get(&mut self, name: &str) -> Name {
    if let Some(shared) = self.0.get(name) {
      return shared.clone();
    }

    let shared = Name::from(name);

    self.0.insert(shared.clone());
    shared
  }
}

/// `attributes` sorted by name, keeping the last value written for a name, as inserting each into
/// a map would.
pub(crate) fn sorted_attributes(mut attributes: Vec<(Name, Box<str>)>) -> Box<[(Name, Box<str>)]> {
  attributes.reverse();
  attributes.sort_by(|(a, _), (b, _)| attribute_name_order(a, b).then_with(|| a.cmp(b)));
  attributes.dedup_by(|(later, _), (kept, _)| later == kept);
  attributes.into_boxed_slice()
}

/// The order attributes are kept in: shorter names first, and names of one length without their
/// ASCII case, as looking one up compares them. Most steps of a search compare two lengths.
fn attribute_name_order(left: &str, right: &str) -> Ordering {
  let by_length = left.len().cmp(&right.len());

  if by_length.is_ne() {
    return by_length;
  }

  const CHUNK: usize = 32;
  let (left, right) = (left.as_bytes(), right.as_bytes());
  // Names may share a long prefix, which is compared a chunk at a time.
  let shared = left
    .as_chunks::<CHUNK>()
    .0
    .iter()
    .zip(right.as_chunks::<CHUNK>().0)
    .take_while(|(left, right)| left.eq_ignore_ascii_case(*right))
    .count()
    * CHUNK;

  left[shared..]
    .iter()
    .map(u8::to_ascii_lowercase)
    .cmp(right[shared..].iter().map(u8::to_ascii_lowercase))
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
  /// The styling properties for this node, shared with each node read with the same ones.
  pub style: Option<Arc<Style>>,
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
  /// Whether this node carries a `data-start` or `data-duration` attribute.
  pub has_timed: TimedFlag,
}

impl NodeMetadata {
  pub(crate) fn set_attributes(&mut self, attributes: Attributes) {
    self.has_timed = TimedFlag::from_attributes(&attributes);
    self.attributes = Some(attributes);
  }

  pub(crate) fn set_attributes_opt(&mut self, attributes: Option<Attributes>) {
    self.has_timed = attributes
      .as_deref()
      .map_or_else(TimedFlag::default, TimedFlag::from_attributes);
    self.attributes = attributes;
  }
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
  #[serde(deserialize_with = "deserialize_bytes")]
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

macro_rules! impl_image_data_from {
  ($($ty:ty => |$v:ident| $body:expr),+ $(,)?) => {
    $(impl From<$ty> for ImageData {
      fn from($v: $ty) -> Self { $body }
    })+
  };
}

impl_image_data_from! {
  ImageSourceInput => |src| Self { src, width: None, height: None },
  &str => |src| Self::from(Arc::<str>::from(src)),
  String => |src| Self::from(Arc::<str>::from(src)),
  Arc<str> => |src| ImageSourceInput::from_src(src).into(),
  Vec<u8> => |data| ImageSourceInput::Buffer(data).into(),
  &[u8] => |data| Self::from(data.to_vec()),
  ImageSource => |source| ImageSourceInput::Loaded(source).into(),
  ImageBuffer => |buffer| Self::from(ImageSource::from(buffer)),
}

impl<S: Into<Arc<str>>> From<(S, u32, u32)> for ImageData {
  fn from((src, w, h): (S, u32, u32)) -> Self {
    Self::from((src, w as f32, h as f32))
  }
}
impl<S: Into<Arc<str>>> From<(S, f32, f32)> for ImageData {
  fn from((src, w, h): (S, f32, f32)) -> Self {
    Self::from((src, Some(w), Some(h)))
  }
}
impl<S: Into<Arc<str>>> From<(S, Option<f32>, Option<f32>)> for ImageData {
  fn from((src, width, height): (S, Option<f32>, Option<f32>)) -> Self {
    Self {
      width,
      height,
      ..Self::from(src.into())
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
    matches!(
      (&self.kind, &self.metadata),
      (
        NodeKind::Text(_),
        NodeMetadata {
          tag: None,
          class_name: None,
          id: None,
          attributes: None,
          preset: None,
          presentation: None,
          style: None,
          tw: None,
          ..
        }
      )
    )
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
    self.metadata.set_attributes(sorted_attributes(
      attributes
        .into_iter()
        .map(|(name, value)| (Name::from(name), value))
        .collect(),
    ));
    self
  }

  /// Sets the element attributes under names the document's elements share.
  #[cfg(any(feature = "html", feature = "svg"))]
  pub(crate) fn with_named_attributes(mut self, attributes: Vec<(Name, Box<str>)>) -> Self {
    self.metadata.set_attributes(sorted_attributes(attributes));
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
    self.metadata.style = Some(Arc::new(style));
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

    let escape = |text: &str| text.replace('&', "&amp;").replace('"', "&quot;");
    let metadata = &self.metadata;
    let mut html = format!("<{tag}");
    let mut attribute = |name: &str, value: &str| {
      html.extend([" ", name, "=\"", &escape(value), "\""]);
    };
    let has_lang = metadata
      .attributes
      .iter()
      .flatten()
      .any(|(name, _)| &**name == "lang");
    let lang = metadata.lang.as_ref().filter(|_| !has_lang);

    for (name, value) in [
      ("id", metadata.id.as_deref()),
      ("class", metadata.class_name.as_deref()),
      ("dir", metadata.dir.map(Direction::as_str)),
      ("lang", lang.map(Lang::as_str)),
    ] {
      if let Some(value) = value {
        attribute(name, value);
      }
    }

    let (src, width, height) = match &self.kind {
      NodeKind::Image(image) => (Some(&image.src), image.width, image.height),
      _ => (None, None, None),
    };

    let mut attributes: Vec<_> = metadata.attributes.iter().flatten().collect();
    attributes.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));

    for (name, value) in attributes {
      // An image's own width and height win over an attribute of the same name.
      let is_image_size = match &**name {
        "width" => width.is_some(),
        "height" => height.is_some(),
        _ => false,
      };

      if !is_image_size {
        attribute(name, value);
      }
    }
    if let Some(ImageSourceInput::Url(url)) = src {
      attribute("src", url);
    }
    for (name, size) in [("width", width), ("height", height)] {
      if let Some(size) = size {
        // Adding zero writes a negative zero as `0`.
        attribute(name, &(size + 0.0).to_string());
      }
    }

    // Each property once, where the inline style overwrites the preset.
    let mut declarations: Vec<String> = Vec::new();
    for declaration in [&metadata.preset, &metadata.style]
      .into_iter()
      .flatten()
      .flat_map(|style| style.declarations.iter())
    {
      let mut css = String::new();

      if declaration.to_css(&mut css).is_err() || css.is_empty() {
        continue;
      }

      let property = |css: &str| css.split(':').next().map(str::to_owned);

      match declarations
        .iter_mut()
        .find(|kept| property(kept) == property(&css))
      {
        Some(kept) => *kept = css,
        None => declarations.push(css),
      }
    }
    if !declarations.is_empty() {
      attribute("style", &declarations.join(" "));
    }

    match &self.kind {
      NodeKind::Image(_) => return html + " />",
      NodeKind::Text(text) => {
        html.push('>');
        html.push_str(
          &escape(&text.text)
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "&#x27;"),
        );
      }
      NodeKind::Container { children } => {
        html.push('>');
        html.extend(children.iter().map(Node::to_html));
      }
    }
    html.extend(["</", tag, ">"]);
    html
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

    NodeStyleLayers {
      preset,
      presentation,
      is_inline_unique: self
        .metadata
        .style
        .as_ref()
        .is_some_and(|style| Arc::strong_count(style) == 1),
      inline: self.metadata.style.clone(),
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
      _ => NaturalSize::default(),
    }
  }

  /// Every image URL this node tree and its styles name, with each `srcset` candidate.
  /// [`RenderNeeds::images`](crate::layout::needs::RenderNeeds::images) lists those one render draws.
  pub fn image_urls(&self) -> impl Iterator<Item = &str> {
    let mut urls = Xxh3HashSet::default();

    for node in self.subtree() {
      let metadata = &node.metadata;

      if matches!(node.html_tag(), Some(HtmlTag::Img | HtmlTag::Source)) {
        urls.extend(node.srcset_urls());
      }
      if let NodeKind::Image(image) = &node.kind {
        urls.extend(image.url());
      }
      for style in [&metadata.preset, &metadata.style].into_iter().flatten() {
        urls.extend(style.image_urls());
      }
      if let Some(tw) = &metadata.tw {
        urls.extend(tw.image_urls(Viewport::default(), &Default::default()));
      }
    }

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
    if let Some(attributes) = self.metadata.attributes.as_deref() {
      let first = attributes
        .partition_point(|(other, _)| attribute_name_order(other, name) == Ordering::Less);

      if let Some((_, value)) = attributes
        .get(first)
        .filter(|(other, _)| other.eq_ignore_ascii_case(name))
      {
        return Some(value.as_ref());
      }
    }

    self.lifted_attribute(name).flatten()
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
  pub(crate) inline: Option<Arc<Style>>,
  /// Whether no other node holds `inline`, so that no other box can resolve to the same style.
  pub(crate) is_inline_unique: bool,
  pub(crate) direction: DirectionStyle,
  /// The element's `lang` attribute.
  pub(crate) lang: Option<LangAttribute>,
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
  use super::*;
  use crate::style::{BackgroundImage, Style, StyleDeclaration};

  #[test]
  fn an_attribute_is_found_by_its_name_in_any_case() {
    let node = Node::container([]).with_attributes(
      ["viewBox", "data-b", "Data-a", "data-c", "_x", "Z"]
        .map(|name| (name.into(), name.into()))
        .into(),
    );

    for name in ["viewbox", "DATA-B", "data-a", "data-c", "_X", "z"] {
      assert!(
        node
          .attribute(name)
          .is_some_and(|value| value.eq_ignore_ascii_case(name)),
        "{name}"
      );
    }
    assert_eq!(node.attribute("data"), None);
  }

  // Comparing each lookup with every name is far too slow.
  #[test]
  fn each_of_many_attributes_is_found() {
    let prefix = "a".repeat(100);
    let node = Node::container([]).with_attributes(
      (0..50_000)
        .map(|index| (format!("{prefix}{index:05}").into(), "".into()))
        .collect(),
    );
    let missing = format!("{prefix}x");

    assert!((0..20_000).all(|_| node.attribute(&missing).is_none()));
  }

  #[test]
  fn sorted_attributes_keep_the_last_value_of_a_name() {
    let mut names = Names::default();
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
  fn image_source_input_premultiplies_raw_rgba_once() {
    for (premultiplied, stored) in [(false, [50, 25, 0, 128]), (true, [100, 50, 0, 128])] {
      let input: ImageSourceInput = serde_json::from_value(serde_json::json!({
        "width": 2,
        "height": 1,
        "data": [100, 50, 0, 128, 0, 255, 0, 255],
        "premultiplied": premultiplied,
      }))
      .unwrap();
      let ImageSourceInput::Rgba(raw) = input else {
        panic!("expected Rgba, got {input:?}");
      };
      let ImageSource::Bitmap(buffer) = &raw.source else {
        panic!("expected bitmap source");
      };

      assert_eq!((buffer.width(), buffer.height()), (2, 1));
      assert_eq!(buffer.data()[..4], stored);
      assert_eq!(buffer.data()[4..], [0, 255, 0, 255]);
    }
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
  fn image_urls_read_every_style_of_the_subtree() {
    let background = |url: &str| {
      Style::default().with(StyleDeclaration::background_image(Some(
        [BackgroundImage::Url(url.into())].into(),
      )))
    };
    let tw = |utilities: &str| Node::container([]).with_tw(utilities.parse().unwrap());

    for (node, expected) in [
      (
        Node::container([Node::container([]).with_style(background("https://a.test/style"))]),
        &["https://a.test/style"][..],
      ),
      (
        tw("bg-[url(/bg.png)]").with_preset(background("https://a.test/preset")),
        &["/bg.png", "https://a.test/preset"],
      ),
      (tw("mask-[url(/logo.svg)]"), &["/logo.svg"]),
      (
        tw("list-image-[url(/marker.svg)] before:content-[url(/icon.png)]"),
        &["/icon.png", "/marker.svg"],
      ),
    ] {
      let mut urls: Vec<_> = node.image_urls().collect();

      urls.sort_unstable();
      assert_eq!(urls, expected);
    }
  }
}

#[cfg(test)]
mod matching_tests {
  use std::collections::BTreeMap;

  use super::{ImageSourceInput, NodeKind};
  use crate::{
    Cache,
    layout::node::Node,
    matching::{MatchedDeclarations, MatchedDeclarationsView, match_stylesheets_view},
    style::{ComputedStyle, Length, Style, StyleSheet},
    viewport::Viewport,
  };

  fn element(class_name: &str) -> Node {
    Node::container([]).with_class_name(class_name)
  }

  /// The rules of `css` that match each element of `root`, in document order, for `read`.
  fn matching<R>(root: &Node, css: &str, read: impl FnOnce(&MatchedDeclarations<'_>) -> R) -> R {
    let stylesheet = StyleSheet::parse(css).expect("stylesheet parses");

    read(&match_stylesheets_view(
      root,
      &[&stylesheet],
      Viewport::default(),
      Cache::default().tailwind(),
    ))
  }

  /// The width and height in px `matches` declares, zero for `auto`.
  fn declared_size(matches: MatchedDeclarationsView<'_>) -> [f32; 2] {
    let mut style = Style::default();

    for matched in matches.blocks(false).chain(matches.blocks(true)) {
      for declaration in matched.block.iter() {
        style.push(declaration.clone(), false);
      }
    }

    let data = style.inherit(&ComputedStyle::default()).box_data;

    [&data.width, &data.height].map(|length| match length.as_length() {
      Some(Length::Px(px)) => *px,
      _ => 0.0,
    })
  }

  /// The [`declared_size`] of each element of `root`, in document order.
  fn sizes(root: &Node, stylesheet: &StyleSheet, viewport: Viewport) -> Vec<[f32; 2]> {
    match_stylesheets_view(root, &[stylesheet], viewport, Cache::default().tailwind())
      .iter()
      .map(|matched| declared_size(matched.element()))
      .collect()
  }

  /// An element tree, its stylesheets, and the [`sizes`] they declare.
  type Case<'a> = (Node, &'a [&'a str], &'a [[f32; 2]]);

  #[test]
  fn the_cascade_orders_layers_importance_specificity_and_source() {
    let card = || element("card");
    let nested = || Node::container([element("title")]).with_class_name("card notice");
    let siblings = || {
      Node::container([
        element("lead"),
        element("title"),
        element("spacer"),
        element("title"),
      ])
      .with_class_name("container")
    };
    let attributes = || {
      Node::container([element("card featured")
        .with_id("hero")
        .with_attributes(BTreeMap::from([
          ("data-kind".into(), "promo".into()),
          ("data-state".into(), "ready now".into()),
        ]))])
    };
    let cases: &[Case] = &[
      (
        card(),
        &[
          "@layer theme, base; @layer base { .card { width: 10px } } @layer theme { .card { width: 20px } }",
        ],
        &[[10.0, 0.0]],
      ),
      (
        card(),
        &["@layer theme, base; .card { width: 5px !important } \
           @layer base { .card { width: 10px !important } } \
           @layer theme { .card { width: 20px !important } }"],
        &[[20.0, 0.0]],
      ),
      (
        card(),
        &[".card { width: 10px } .card { width: 20px }"],
        &[[20.0, 0.0]],
      ),
      // Layers keep their order across stylesheets.
      (
        card(),
        &[
          "@layer theme, base; @layer base { .card { width: 10px } }",
          "@layer theme { .card { width: 20px } }",
        ],
        &[[10.0, 0.0]],
      ),
      // A nested selector has the specificity of its parent's whole list.
      (
        nested(),
        &[".card, #panel { .title { width: 10px } } .notice .title { width: 20px }"],
        &[[0.0, 0.0], [10.0, 0.0]],
      ),
      (
        Node::default(),
        &[":root, :host { width: 10px }"],
        &[[10.0, 0.0]],
      ),
      (
        siblings(),
        &[
          ".container .title { width: 20px } .lead + .title { width: 10px } .lead ~ .title { height: 30px }",
        ],
        &[
          [0.0, 0.0],
          [0.0, 0.0],
          [10.0, 30.0],
          [0.0, 0.0],
          [20.0, 30.0],
        ],
      ),
      (
        attributes(),
        &[
          "[id='hero'] { width: 10px } [class~='featured'] { height: 20px } \
           [data-kind='promo'] { width: 30px } [data-state~='ready'] { height: 40px }",
        ],
        &[[0.0, 0.0], [30.0, 40.0]],
      ),
    ];

    for (root, css, expected) in cases {
      let stylesheet = StyleSheet::parse_list(*css).expect("stylesheets parse");

      assert_eq!(
        sizes(root, &stylesheet, Viewport::default()),
        *expected,
        "{css:?}"
      );
    }
  }

  #[test]
  fn one_stylesheet_matches_media_queries_per_viewport() {
    let stylesheet = StyleSheet::parse(
      ".card { width: 10px } @media (min-width: 600px) { .card { width: 20px } }",
    )
    .expect("stylesheet parses");

    for (viewport, width) in [((400, 300), 10.0), ((800, 600), 20.0), ((400, 300), 10.0)] {
      assert_eq!(
        sizes(&element("card"), &stylesheet, Viewport::new(viewport)),
        [[width, 0.0]]
      );
    }
  }

  #[test]
  fn a_rule_of_mixed_importance_splits_its_declarations() {
    matching(
      &element("test"),
      ".test { width: 10px; height: 20px !important }",
      |matched| {
        let element = matched.get(0).unwrap().element();

        let blocks = [false, true].map(|important| {
          let block = element.blocks(important).next().unwrap().block;

          (block.len(), block.has_important())
        });

        assert_eq!(blocks, [(1, false), (1, true)]);
      },
    );
  }

  #[test]
  fn empty_ignores_text_without_characters() {
    let boxed = |child: Node| Node::container([child]).with_class_name("box");
    let root = Node::container([
      boxed(Node::text("")),
      boxed(Node::text("x")),
      boxed(Node::container([])),
    ]);

    matching(&root, ".box:empty { width: 10px }", |matched| {
      let matches_empty = |index: usize| {
        matched
          .get(index)
          .unwrap()
          .element()
          .blocks(false)
          .next()
          .is_some()
      };

      assert!(matches_empty(1));
      assert!(!matches_empty(3));
      assert!(!matches_empty(5));
    });
  }

  /// A replaced element and a pseudo-element nothing supports get no box beside the element's.
  #[test]
  fn pseudo_element_rules_land_in_before_after_buckets() {
    for (root, css, buckets) in [
      (
        element("card"),
        ".card::before { content: 'x' } .card::after { content: 'y' } .card { width: 10px }",
        [true, true, true],
      ),
      (
        Node::image("data:image/png;base64,iVBOR").with_class_name("card"),
        ".card::before { content: 'x' }",
        [false, false, false],
      ),
      (
        element("card"),
        ".card::placeholder { color: red }",
        [false, false, false],
      ),
    ] {
      matching(&root, css, |matched| {
        assert_eq!(matched.iter().count(), 1);
        assert_eq!(
          [
            matched
              .get(0)
              .unwrap()
              .element()
              .blocks(false)
              .next()
              .is_some(),
            matched.get(0).unwrap().before().is_some(),
            matched.get(0).unwrap().after().is_some(),
          ],
          buckets,
          "{css}"
        );
      });
    }
  }

  #[test]
  fn link_and_image_urls_lose_surrounding_ascii_whitespace() {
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

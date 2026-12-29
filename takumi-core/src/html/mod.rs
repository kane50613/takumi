//! Parse HTML markup into a takumi [`Node`] tree.
//!
//! The `style`, `tw` (Tailwind classes), `class`, `id`, `dir`, and `lang` attributes carry
//! over. Elements get Chromium's default styles unless [`FromHtmlOptions`] sets other presets.
//! `<style>` and `<script>` elements are dropped, so pass CSS to the renderer as a stylesheet.
//! [`parse_html`] returns that CSS, along with each `<link rel="stylesheet">` for the host to
//! fetch and the `<base>` URL to resolve it against.
//!
//! In the `takumi` crate, enable the `from-html` feature and call `takumi::from_html`.
//!
//! ```rust
//! use takumi_core::html::{FromHtml, FromHtmlOptions};
//! use takumi_core::layout::node::Node;
//!
//! # fn main() -> Result<(), takumi_core::html::HtmlError> {
//! let node = Node::from_html("<div style=\"color:red\">Hi</div>", FromHtmlOptions::default())?;
//! # Ok(())
//! # }
//! ```
#![deny(clippy::indexing_slicing, clippy::string_slice)]
#![cfg_attr(test, allow(clippy::indexing_slicing, clippy::string_slice))]
pub(crate) mod dom;
mod entities;
pub(crate) mod markup;
mod named_references;

use std::{
  borrow::Cow,
  cell::{Cell, RefCell},
  collections::HashMap,
  ops::Range,
  str::FromStr,
  sync::{Arc, LazyLock, OnceLock},
};

#[cfg(feature = "html-svg-nodes")]
use crate::resources::image::SvgSource;
use crate::{
  diagnostics::Warnings,
  form_control::InputType,
  layout::node::{
    ImageData, ImageSourceInput, MAXIMUM_DOM_TREE_DEPTH, Names, Node, NodeKind, size_attribute,
  },
  resources::{image::ImageSource, image_buffer::ImageBuffer},
  style::{
    Direction, FromCssStr, Lang, Length, Style, StyleDeclarationBlock, TailwindValues,
    rules::stylesheet::STYLE_OWNER_RULE,
  },
};
use typed_builder::TypedBuilder;

#[cfg(feature = "html-svg-nodes")]
use self::dom::{Attribute, AttributeNamespace};
use self::dom::{Namespace, NodeData, NodeRef};

/// Tags whose subtree never reaches the tree, unlike the `display: none` presets.
const UNRENDERED_TAGS: [&str; 5] = ["head", "meta", "link", "style", "script"];

const DEFAULT_PRESETS: &[(&str, &str)] = &[
  ("html", "display:block"),
  ("head", "display:none"),
  ("meta", "display:none"),
  ("title", "display:none"),
  ("link", "display:none"),
  ("style", "display:none"),
  ("script", "display:none"),
  ("noscript", "display:none"),
  ("datalist", "display:none"),
  ("template", "display:none"),
  ("source", "display:none"),
  ("body", "margin:8px;display:block"),
  ("p", "margin-top:1em;margin-bottom:1em;display:block"),
  (
    "blockquote",
    "margin-top:1em;margin-bottom:1em;margin-left:40px;margin-right:40px;display:block",
  ),
  (
    "figure",
    "margin-top:1em;margin-bottom:1em;margin-left:40px;margin-right:40px;display:block",
  ),
  ("figcaption", "display:block"),
  ("address", "font-style:italic;display:block"),
  ("article", "display:block"),
  ("aside", "display:block"),
  ("footer", "display:block"),
  ("header", "display:block"),
  ("hgroup", "display:block"),
  ("main", "display:block"),
  ("nav", "display:block"),
  ("section", "display:block"),
  ("center", "text-align:center;display:block"),
  (
    "hr",
    "margin-top:0.5em;margin-bottom:0.5em;margin-left:auto;margin-right:auto;border:1px inset;color:gray;overflow:hidden;display:block",
  ),
  (
    "ul",
    "margin-top:1em;margin-bottom:1em;padding-inline-start:40px;display:block;list-style-type:disc",
  ),
  (
    "ol",
    "margin-top:1em;margin-bottom:1em;padding-inline-start:40px;display:block;list-style-type:decimal",
  ),
  (
    "menu",
    "margin-top:1em;margin-bottom:1em;padding-inline-start:40px;display:block;list-style-type:disc",
  ),
  (
    "dir",
    "margin-block:1em;padding-inline-start:40px;display:block;list-style-type:disc",
  ),
  (":nested-list", "margin-block:0"),
  (":nested-circle", "list-style-type:circle"),
  (":nested-square", "list-style-type:square"),
  ("li", "display:list-item"),
  ("dl", "margin-top:1em;margin-bottom:1em;display:block"),
  ("dt", "display:block"),
  ("dd", "margin-left:40px;display:block"),
  ("form", "display:block"),
  (
    "fieldset",
    "margin-left:2px;margin-right:2px;padding-top:0.35em;padding-right:0.75em;padding-bottom:0.625em;padding-left:0.75em;border-width:2px;min-inline-size:min-content;display:block",
  ),
  ("legend", "padding-left:2px;padding-right:2px;display:block"),
  ("details", "display:block"),
  ("summary", "display:block"),
  (
    "dialog",
    "position:absolute;inset-inline-start:0;inset-inline-end:0;width:fit-content;height:fit-content;margin:auto;border:solid;padding:1em;background-color:canvas;color:canvastext;display:block",
  ),
  ("search", "display:block"),
  (
    "h1",
    "font-size:2em;margin-top:0.67em;margin-bottom:0.67em;margin-left:0;margin-right:0;font-weight:bold;display:block",
  ),
  (
    "h2",
    "font-size:1.5em;margin-top:0.83em;margin-bottom:0.83em;margin-left:0;margin-right:0;font-weight:bold;display:block",
  ),
  (
    "h3",
    "font-size:1.17em;margin-top:1em;margin-bottom:1em;margin-left:0;margin-right:0;font-weight:bold;display:block",
  ),
  (
    "h4",
    "margin-top:1.33em;margin-bottom:1.33em;margin-left:0;margin-right:0;font-weight:bold;display:block",
  ),
  (
    "h5",
    "font-size:0.83em;margin-top:1.67em;margin-bottom:1.67em;margin-left:0;margin-right:0;font-weight:bold;display:block",
  ),
  (
    "h6",
    "font-size:0.67em;margin-top:2.33em;margin-bottom:2.33em;margin-left:0;margin-right:0;font-weight:bold;display:block",
  ),
  ("bdo", "unicode-bidi:isolate-override"),
  ("u", "text-decoration:underline"),
  ("ins", "text-decoration:underline"),
  ("strong", "font-weight:bolder"),
  ("b", "font-weight:bolder"),
  ("i", "font-style:italic"),
  ("em", "font-style:italic"),
  ("cite", "font-style:italic"),
  ("dfn", "font-style:italic"),
  ("var", "font-style:italic"),
  ("code", "font-family:monospace"),
  ("kbd", "font-family:monospace"),
  ("samp", "font-family:monospace"),
  ("tt", "font-family:monospace"),
  (
    "pre",
    "font-family:monospace;white-space:pre;margin:1em 0;display:block",
  ),
  ("mark", "background-color:yellow;color:black"),
  ("big", "font-size:larger"),
  ("small", "font-size:smaller"),
  ("s", "text-decoration:line-through"),
  ("strike", "text-decoration:line-through"),
  ("del", "text-decoration:line-through"),
  ("nobr", "white-space:nowrap"),
  ("sub", "font-size:smaller;vertical-align:sub"),
  ("sup", "font-size:smaller;vertical-align:super"),
  ("div", "display:block"),
  (
    "table",
    "display:table;box-sizing:border-box;border-spacing:2px",
  ),
  (
    "thead",
    "display:table-header-group;vertical-align:middle;break-inside:avoid",
  ),
  ("tbody", "display:table-row-group;vertical-align:middle"),
  (
    "tfoot",
    "display:table-footer-group;vertical-align:middle;break-inside:avoid",
  ),
  ("tr", "display:table-row;vertical-align:inherit"),
  (
    "td",
    "display:table-cell;padding:1px;vertical-align:inherit",
  ),
  (
    "th",
    "display:table-cell;padding:1px;vertical-align:inherit;font-weight:bold;text-align:-internal-center",
  ),
  ("caption", "display:table-caption;text-align:center"),
  ("colgroup", "display:table-column-group"),
  ("col", "display:table-column"),
  // `html.css` for a text field, which `input_preset` picks by the element's `type`.
  // Approximate: Blink's `-webkit-small-control` resolves to Arial, which a document rarely loads,
  // so this names `system-ui`, and a document that loads Arial still draws its fields without it.
  (
    "input",
    "margin:0;font-style:normal;font-variant:normal;font-weight:normal;font-stretch:normal;font-size:13.333333px;font-family:system-ui;color:#000;letter-spacing:0;word-spacing:0;line-height:normal;text-transform:none;text-indent:0;text-shadow:none;display:inline-block;text-align:start;box-sizing:content-box;padding:1px 2px;border:2px inset #767676;background-color:#fff",
  ),
  ("input[type=search]", "box-sizing:border-box"),
  // `html.css` for `<button>`, with Chromium's light `ButtonFace`, `ButtonBorder`, and `ButtonText`.
  (
    "button",
    "margin:0;font-style:normal;font-variant:normal;font-weight:normal;font-stretch:normal;font-size:13.333333px;font-family:system-ui;color:#000;letter-spacing:0;word-spacing:0;line-height:normal;text-transform:none;text-indent:0;text-shadow:none;display:inline-block;text-align:center;box-sizing:border-box;padding:1px 6px;border:2px outset #767676;background-color:#efefef",
  ),
  (
    "button:disabled",
    "color:rgba(16,16,16,0.3);background-color:rgba(239,239,239,0.3);border-color:rgba(118,118,118,0.3)",
  ),
  ("input[type=tel]", "direction:ltr"),
  (
    "input:disabled",
    "background-color:rgba(239,239,239,0.3);color:#545454;border-color:rgba(118,118,118,0.3)",
  ),
  // HTML's rendering section hides a hidden input, which Blink gives no box.
  ("input[type=hidden]", "display:none"),
  (
    "textarea",
    "margin:0;font-style:normal;font-variant:normal;font-weight:normal;font-stretch:normal;font-size:13.333333px;font-family:monospace;color:#000;letter-spacing:0;word-spacing:0;line-height:normal;text-transform:none;text-indent:0;text-shadow:none;display:inline-block;text-align:start;box-sizing:content-box;white-space:pre-wrap;overflow-wrap:break-word;border:1px solid #767676;background-color:#fff;padding:2px",
  ),
  (
    "textarea:disabled",
    "background-color:rgba(239,239,239,0.3);color:#545454;border-color:rgba(118,118,118,0.3)",
  ),
  // Blink's `HTMLTextAreaElement::CollectStyleForPresentationAttribute` for `wrap="off"`.
  ("textarea[wrap=off]", "white-space:pre;overflow-wrap:normal"),
];

static DEFAULT_STYLE_PRESETS: LazyLock<HashMap<Box<str>, Preset>> = LazyLock::new(|| {
  DEFAULT_PRESETS
    .iter()
    .map(|&(tag, css)| {
      (
        tag.into(),
        Preset {
          css,
          style: OnceLock::new(),
        },
      )
    })
    .collect()
});

/// The style of a tag, read from its CSS when an element first takes it.
#[derive(Debug, Clone)]
struct Preset {
  css: &'static str,
  style: OnceLock<Arc<Style>>,
}

impl Preset {
  fn style(&self) -> &Arc<Style> {
    self
      .style
      .get_or_init(|| Arc::new(Style::from(StyleDeclarationBlock::parse_loosy(self.css))))
  }
}

impl From<Style> for Preset {
  fn from(style: Style) -> Self {
    Self {
      css: "",
      style: Arc::new(style).into(),
    }
  }
}

/// Errors raised while parsing HTML into a node tree.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HtmlError {
  /// Element nesting exceeded [`FromHtmlOptions::max_depth`].
  #[error("element nesting exceeded the maximum depth of {0}")]
  MaxDepthExceeded(usize),
}

/// Per-tag default styles applied at the lowest cascade layer.
///
/// [`StylePresets::chromium`] is the built-in table, borrowed from a shared
/// static at no allocation cost. Supply your own with [`From`]; disable presets
/// with [`StylePresets::empty`].
#[derive(Debug, Clone)]
pub struct StylePresets(Cow<'static, HashMap<Box<str>, Preset>>);

impl StylePresets {
  /// Built-in Chromium element presets.
  pub fn chromium() -> Self {
    Self(Cow::Borrowed(&DEFAULT_STYLE_PRESETS))
  }

  /// Empty presets — every element keeps its bare style.
  pub fn empty() -> Self {
    Self(Cow::Owned(HashMap::new()))
  }

  /// The preset of `tag`, shared until an element changes its copy.
  fn get(&self, tag: &str) -> Option<&Arc<Style>> {
    self.0.get(tag).map(Preset::style)
  }

  fn combine<'a>(&self, keys: impl IntoIterator<Item = &'a str>) -> Option<Arc<Style>> {
    let mut presets = keys.into_iter().filter_map(|key| self.get(key));
    let mut preset = presets.next()?.clone();

    for extra in presets {
      Arc::make_mut(&mut preset).merge_matched_block(&extra.declarations);
    }

    Some(preset)
  }
}

impl Default for StylePresets {
  fn default() -> Self {
    Self::chromium()
  }
}

impl From<HashMap<Box<str>, Style>> for StylePresets {
  fn from(presets: HashMap<Box<str>, Style>) -> Self {
    Self(Cow::Owned(
      presets
        .into_iter()
        .map(|(tag, style)| (tag, style.into()))
        .collect(),
    ))
  }
}

/// Options for [`from_html`]. Construct via [`FromHtmlOptions::builder`], or
/// [`default`](Self::default) for the defaults.
#[derive(Debug, Clone, TypedBuilder)]
#[non_exhaustive]
pub struct FromHtmlOptions {
  /// Default element styles. Use [`StylePresets::empty`] to disable.
  #[builder(default)]
  pub(crate) presets: StylePresets,
  /// Attribute name carrying Tailwind classes. `None` means `tw`.
  #[builder(default, setter(into, strip_option))]
  pub(crate) tailwind_property: Option<Box<str>>,
  /// Maximum element nesting depth before [`HtmlError::MaxDepthExceeded`].
  /// Defaults to [`MAXIMUM_DOM_TREE_DEPTH`].
  #[builder(default = MAXIMUM_DOM_TREE_DEPTH)]
  pub(crate) max_depth: usize,
  /// Parses any source as a whole document, as a browser opens an HTML file. Off by default.
  #[builder(default)]
  pub(crate) document: bool,
  /// Parses the source as a fragment even when it opens with a doctype or `<html>`, dropping the
  /// `html`, `head`, and `body` tags as Chromium does when it inserts a header template into an
  /// element. Ignored when `document` is set.
  #[builder(default)]
  pub(crate) fragment: bool,
}

impl Default for FromHtmlOptions {
  fn default() -> Self {
    Self::builder().build()
  }
}

/// Parse HTML markup into a node tree.
///
/// `tw`, `style`, `class`, `id`, `dir`, and `lang` attributes become the
/// corresponding node styling and metadata; `<style>` blocks and other
/// unrendered elements are dropped, and [`parse_html`] returns the CSS they hold. A single root element is returned as-is; multiple
/// roots are wrapped in a full-size container.
///
/// A source that starts with a doctype or an `<html>` element is parsed as a
/// document, so the tree has an `<html>` root along with `<head>` and `<body>`,
/// as a browser builds them. Anything else is parsed as a fragment and gains no
/// wrappers of its own.
///
/// The parser covers the tokenizer but only part of the tree builder's error recovery: it
/// closes `p`, `li`, `dt`, `dd`, `option`, and table rows and cells implicitly, but does not
/// reconstruct misnested formatting elements or foster-parent table content.
pub fn from_html(source: &str, options: FromHtmlOptions) -> Result<Node, HtmlError> {
  Warnings::logged(|warnings| parse_html(source, options, warnings)).map(|parsed| parsed.node)
}

/// A node tree, the CSS of its `<style>` elements, and the style sheets it links.
#[derive(Debug, Clone)]
pub struct ParsedHtml {
  /// The node tree, as [`from_html`] returns it.
  pub node: Node,
  /// The [CSS](StyleElement::css) of each entry in [`styles`](Self::styles).
  pub css: Vec<String>,
  /// Each non-empty `<style>` element the preferred style sheet set keeps, in document order.
  pub styles: Vec<StyleElement>,
  /// Each `<link rel="stylesheet">` the preferred style sheet set keeps, in document order.
  pub links: Vec<StyleSheetLink>,
  /// The `href` of the first `<base>` element that has one, which relative URLs resolve against.
  pub base_href: Option<String>,
  /// The text of the first `<title>` element, its white space collapsed.
  pub title: Option<String>,
  /// The `lang` attribute of the `<html>` element.
  pub lang: Option<String>,
  /// The `name` and `content` of each `<meta>` element that has both, in document order.
  pub meta: Vec<(String, String)>,
}

impl ParsedHtml {
  /// Each [`css`](Self::css) entry and the text `fetch` loads for each link, in document order.
  pub fn css_with_links(
    &self,
    mut fetch: impl FnMut(&StyleSheetLink) -> Option<String>,
  ) -> Vec<String> {
    let mut links = self.links.iter().peekable();
    let mut css = Vec::with_capacity(self.css.len() + self.links.len());

    for index in 0..=self.css.len() {
      while let Some(link) = links.next_if(|link| link.css_index == index) {
        if let Some(text) = fetch(link) {
          css.push(sheet_css(link.owner, link.media.as_deref(), &text));
        }
      }

      if let Some(text) = self.css.get(index) {
        css.push(text.clone());
      }
    }

    css
  }
}

/// A CSS `<style>` element outside `<svg>` and `<math>`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StyleElement {
  /// The element's text.
  pub text: String,
  /// The `media` attribute, none when it is absent or empty.
  pub media: Option<String>,
  /// The owner its parent element names, which an `@scope` without a start roots at.
  owner: Option<u32>,
}

impl StyleElement {
  /// The text, inside an `@media` rule when the element has a `media` attribute, between the
  /// owner it names and the end of that owner when it may hold an `@scope` rule.
  pub fn css(&self) -> String {
    sheet_css(self.owner, self.media.as_deref(), &self.text)
  }
}

/// `text` inside an `@media` rule for `media`, owned by `owner` when it may hold an `@scope` rule.
fn sheet_css(owner: Option<u32>, media: Option<&str>, text: &str) -> String {
  let css = in_media(media, text.to_owned());

  match owner {
    // An at-keyword starts with a literal `@`, however its name is escaped.
    Some(owner) if text.contains('@') => {
      format!("@{STYLE_OWNER_RULE} {owner};{css}\n@{STYLE_OWNER_RULE} none;")
    }
    _ => css,
  }
}

/// The owner of a `<style>` or `<link>` element, its parent's `NodeRef` id.
/// Approximate: an owner is unique only within one parse, so trees and CSS composed from separate
/// parses can share an owner.
fn style_owner(parent: NodeRef<'_>) -> Option<u32> {
  u32::try_from(parent.id()).ok()
}

/// A `<link rel="stylesheet">`, which the document loads from `href`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StyleSheetLink {
  /// The `href` as written, to resolve against [`ParsedHtml::base_href`] and the document's URL.
  pub href: String,
  /// The `media` attribute, none when it is absent or empty.
  pub media: Option<String>,
  /// How many [`ParsedHtml::css`] entries come before the link in document order.
  pub css_index: usize,
  /// The owner its parent element names, which an `@scope` without a start roots at.
  owner: Option<u32>,
}

/// Parse HTML markup into a node tree, its `<style>` elements, and the style sheets it links.
pub fn parse_html(
  source: &str,
  options: FromHtmlOptions,
  warnings: &Warnings,
) -> Result<ParsedHtml, HtmlError> {
  // Decoding drops a leading byte order mark: https://encoding.spec.whatwg.org/#decode
  let source = source.strip_prefix('\u{feff}').unwrap_or(source);
  let builder = NodeBuilder {
    warnings,
    presets: &options.presets,
    tw_property: options.tailwind_property.as_deref().unwrap_or("tw"),
    max_depth: options.max_depth,
    styles: RefCell::default(),
    names: Names::default(),
    disabling_fieldsets: Cell::new(0),
    list_depth: Cell::new(None),
  };
  let dom = markup::parse(
    source,
    options.document || (!options.fragment && is_document(source)),
  );
  let mut nodes = Vec::new();

  builder.build_nodes(dom.document(), 0, &mut nodes)?;

  let mut parsed = ParsedHtml {
    node: collapse(nodes),
    css: Vec::new(),
    styles: Vec::new(),
    links: Vec::new(),
    base_href: None,
    title: None,
    lang: None,
    meta: Vec::new(),
  };

  parsed.read_document(dom.document());

  Ok(parsed)
}

impl ParsedHtml {
  /// Reads what `document` says beside its tree: its `<style>`, `<link rel="stylesheet">`,
  /// `<base>`, `<title>`, and `<meta>` elements and its language. It keeps the style sheets
  /// Blink's `CSSStyleSheet::CanBeActivated` would.
  fn read_document(&mut self, document: NodeRef<'_>) {
    let mut sheets = Vec::new();
    let mut preferred_set: Option<&str> = None;
    let mut pending: Vec<_> = document
      .children()
      .rev()
      .map(|child| (child, None))
      .collect();

    while let Some((node, parent)) = pending.pop() {
      let NodeData::Element { name, .. } = node.data() else {
        continue;
      };

      if name.ns != Namespace::Html {
        pending.extend(node.children().rev().map(|child| (child, Some(node))));
        continue;
      }

      let sheet = match &*name.local {
        "style" => style_element(node, parent).map(DocumentStyleSheet::Inline),
        "link" => stylesheet_href(node).map(|href| {
          DocumentStyleSheet::Link(StyleSheetLink {
            href: href.to_owned(),
            media: media_attribute(node).map(str::to_owned),
            css_index: 0,
            owner: parent.and_then(style_owner),
          })
        }),
        "base" => {
          if self.base_href.is_none() {
            self.base_href = node.attribute("href").map(str::to_owned);
          }
          None
        }
        "title" => {
          if self.title.is_none() {
            let text = element_text(node);
            let words: Vec<&str> = text.split_ascii_whitespace().collect();

            self.title = Some(words.join(" "));
          }
          None
        }
        "meta" => {
          if let Some((name, content)) = node.attribute("name").zip(node.attribute("content")) {
            self.meta.push((name.to_owned(), content.to_owned()));
          }
          if node
            .attribute("http-equiv")
            .is_some_and(|equiv| equiv.eq_ignore_ascii_case("default-style"))
          {
            preferred_set =
              preferred_set.or(node.attribute("content").filter(|name| !name.is_empty()));
          }
          None
        }
        local => {
          if local == "html" {
            self.lang = node.attribute("lang").map(str::to_owned);
          }
          pending.extend(node.children().rev().map(|child| (child, Some(node))));
          None
        }
      };

      if let Some(sheet) = sheet {
        let title = node.attribute("title").filter(|title| !title.is_empty());
        let is_alternate = &*name.local == "link" && has_rel(node, "alternate");

        if !is_alternate {
          preferred_set = preferred_set.or(title);
        }
        sheets.push((sheet, title, is_alternate));
      }
    }

    for (sheet, title, is_alternate) in sheets {
      let can_be_activated = match title {
        Some(title) => preferred_set == Some(title),
        None => !is_alternate,
      };

      if !can_be_activated {
        continue;
      }

      match sheet {
        DocumentStyleSheet::Inline(style) if style.text.is_empty() => {}
        DocumentStyleSheet::Inline(style) => {
          self.css.push(style.css());
          self.styles.push(style);
        }
        DocumentStyleSheet::Link(link) => self.links.push(StyleSheetLink {
          css_index: self.css.len(),
          ..link
        }),
      }
    }
  }
}

/// A style sheet an element holds or links, before the document picks the ones it applies.
enum DocumentStyleSheet {
  Inline(StyleElement),
  Link(StyleSheetLink),
}

/// A `<style>` element with no type or `text/css`. An empty one still takes part in picking the
/// preferred style sheet set, as in Blink.
fn style_element(style: NodeRef<'_>, parent: Option<NodeRef<'_>>) -> Option<StyleElement> {
  if !is_css_type(style.attribute("type")) {
    return None;
  }

  Some(StyleElement {
    text: element_text(style),
    media: media_attribute(style).map(str::to_owned),
    owner: parent.and_then(style_owner),
  })
}

/// The text `element` holds itself.
fn element_text(element: NodeRef<'_>) -> String {
  element
    .children()
    .filter_map(|child| match child.data() {
      NodeData::Text(text) => Some(&**text),
      _ => None,
    })
    .collect()
}

/// The `href` a `<link>` loads a style sheet from, as Blink's
/// `LinkStyle::LoadStylesheetIfNeeded` gates it: a `stylesheet` relation, not `disabled`, and of
/// no type or `text/css` apart from its parameters.
fn stylesheet_href(link: NodeRef<'_>) -> Option<&str> {
  let essence = link
    .attribute("type")
    .map(|kind| kind.split(';').next().unwrap_or_default().trim());

  if !has_rel(link, "stylesheet") || link.attribute("disabled").is_some() || !is_css_type(essence) {
    return None;
  }

  link
    .attribute("href")
    .filter(|href| !href.trim().is_empty())
}

/// Whether the element's `rel` attribute holds `token`, in any case.
fn has_rel(element: NodeRef<'_>, token: &str) -> bool {
  element.attribute("rel").is_some_and(|rel| {
    rel
      .split_ascii_whitespace()
      .any(|word| word.eq_ignore_ascii_case(token))
  })
}

/// Whether a `type` attribute names CSS: absent, empty, or `text/css` in any case.
fn is_css_type(kind: Option<&str>) -> bool {
  kind.is_none_or(|kind| kind.is_empty() || kind.eq_ignore_ascii_case("text/css"))
}

/// The trimmed `media` attribute, none when it is absent or empty.
fn media_attribute(element: NodeRef<'_>) -> Option<&str> {
  element
    .attribute("media")
    .map(str::trim)
    .filter(|media| !media.is_empty())
}

/// `css` inside an `@media` rule for `media`, or as it is without one.
fn in_media(media: Option<&str>, css: String) -> String {
  match media {
    Some(media) => format!("@media {media} {{{css}}}"),
    None => css,
  }
}

/// Whether the source opens with a doctype or an `<html>` tag, after white space and comments.
fn is_document(source: &str) -> bool {
  let mut rest = source.trim_start();

  loop {
    if rest
      .get(..9)
      .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<!doctype"))
    {
      return true;
    }

    if rest.starts_with("<!--") {
      let Some((_, after)) = rest.split_once("-->") else {
        return false;
      };
      rest = after.trim_start();
      continue;
    }

    return rest
      .split_at_checked("<html".len())
      .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("<html"))
      .is_some_and(|(_, after)| {
        after.starts_with(['>', '/']) || after.starts_with(char::is_whitespace)
      });
  }
}

/// Adds [`Node::from_html`](FromHtml::from_html) when this crate is in scope.
pub trait FromHtml: Sized {
  /// Parse HTML markup into a node tree. See [`from_html`].
  fn from_html(source: &str, options: FromHtmlOptions) -> Result<Self, HtmlError>;
}

impl FromHtml for Node {
  fn from_html(source: &str, options: FromHtmlOptions) -> Result<Self, HtmlError> {
    from_html(source, options)
  }
}

fn is_whitespace_only_text(node: &Node) -> bool {
  matches!(&node.kind, NodeKind::Text(data) if data.text.trim().is_empty())
}

/// Apply the root-collapse rule shared with the JS `fromHtml`.
fn collapse(mut nodes: Vec<Node>) -> Node {
  // Trim whitespace-only roots so a newline-wrapped single element stays one root.
  while nodes.first().is_some_and(is_whitespace_only_text) {
    nodes.remove(0);
  }
  while nodes.last().is_some_and(is_whitespace_only_text) {
    nodes.pop();
  }

  match nodes.len() {
    0 => Node::container([]),
    1 => nodes.pop().unwrap_or_default(),
    _ => Node::container(nodes).with_style(Style::from(StyleDeclarationBlock::parse_loosy(
      "display:block;width:100%;height:100%",
    ))),
  }
}

struct CachedStyle {
  style: Style,
  warnings: Range<usize>,
}

/// Turns parsed DOM handles into nodes under one set of options.
struct NodeBuilder<'a> {
  warnings: &'a Warnings,
  presets: &'a StylePresets,
  tw_property: &'a str,
  max_depth: usize,
  /// Parsed `style` attributes, by source text.
  styles: RefCell<HashMap<Box<str>, CachedStyle>>,
  /// The element and attribute names built so far.
  names: Names,
  /// How many `<fieldset disabled>` hold the element being built outside their first `<legend>`.
  disabling_fieldsets: Cell<usize>,
  /// The number of enclosing marker lists, or None outside all lists. A dl only resets margins.
  list_depth: Cell<Option<usize>>,
}

impl NodeBuilder<'_> {
  fn build_nodes(
    &self,
    handle: NodeRef<'_>,
    depth: usize,
    out: &mut Vec<Node>,
  ) -> Result<(), HtmlError> {
    match handle.data() {
      NodeData::Comment | NodeData::Doctype => {}
      NodeData::Document => {
        for child in handle.children() {
          self.build_nodes(child, depth, out)?;
        }
      }
      NodeData::Text(contents) => {
        if !contents.is_empty() {
          out.push(Node::text(contents.clone()));
        }
      }
      NodeData::Element { name, .. } => {
        if let Some(node) = self.build_element(handle, &name.local, depth)? {
          out.push(node);
        }
      }
    }

    Ok(())
  }

  fn build_element(
    &self,
    handle: NodeRef<'_>,
    tag: &str,
    depth: usize,
  ) -> Result<Option<Node>, HtmlError> {
    if depth >= self.max_depth {
      return Err(HtmlError::MaxDepthExceeded(self.max_depth));
    }

    let node = match tag {
      "br" => Node::text("\n"),
      "img" => match handle.attribute("src") {
        Some(src) => Node::image(ImageData {
          src: ImageSourceInput::from_src(src.into()),
          width: pixels(handle, tag, "width"),
          height: pixels(handle, tag, "height"),
        }),
        // An `<img>` that represents nothing is a replaced element with natural dimensions of 0:
        // https://html.spec.whatwg.org/multipage/rendering.html#images-3
        None => Node::image(ImageData {
          src: ImageSourceInput::Loaded(ImageSource::from(ImageBuffer::empty())),
          width: pixels(handle, tag, "width"),
          height: pixels(handle, tag, "height"),
        }),
      },
      _ if UNRENDERED_TAGS.contains(&tag) => return Ok(None),
      "svg" => Node::image(ImageData {
        src: self.inline_svg(handle, depth)?,
        width: pixels(handle, tag, "width"),
        height: pixels(handle, tag, "height"),
      }),
      _ => match text_only_contents(handle) {
        Some(text) => Node::text(text),
        None => Node::container(self.build_children(handle, tag, depth)?),
      },
    };

    Ok(Some(self.apply_metadata(node, handle, tag)))
  }

  fn build_children(
    &self,
    handle: NodeRef<'_>,
    tag: &str,
    depth: usize,
  ) -> Result<Vec<Node>, HtmlError> {
    let outer = self.list_depth.get();
    match tag {
      "ol" | "ul" | "menu" | "dir" => self.list_depth.set(Some(outer.unwrap_or_default() + 1)),
      "dl" => self.list_depth.set(Some(outer.unwrap_or_default())),
      _ => {}
    }

    let disables = tag == "fieldset" && handle.attribute("disabled").is_some();
    let first_legend = handle.children().position(
      |child| matches!(child.data(), NodeData::Element { name, .. } if &*name.local == "legend"),
    );
    let mut children = Vec::new();

    if disables {
      self.disabling_fieldsets.update(|count| count + 1);
    }

    for (index, child) in handle.children().enumerate() {
      // HTML exempts the first `<legend>` of a disabled fieldset.
      let exempts = disables && Some(index) == first_legend;

      if exempts {
        self.disabling_fieldsets.update(|count| count - 1);
      }

      let built = self.build_nodes(child, depth + 1, &mut children);

      if exempts {
        self.disabling_fieldsets.update(|count| count + 1);
      }

      built?;
    }

    if disables {
      self.disabling_fieldsets.update(|count| count - 1);
    }

    self.list_depth.set(outer);
    Ok(children)
  }

  /// The presets of an `<input>`, `<textarea>`, or `<button>`, which `html.css` picks by its `type`
  /// and whether it is disabled: those of a text field, a hidden input, a textarea, or a button.
  /// Other input types take none yet.
  fn form_control_preset(&self, handle: NodeRef<'_>, tag: &str) -> Option<Arc<Style>> {
    let (keys, disabled_key): (&[&str], _) = if tag == "button" {
      (&["button"], Some("button:disabled"))
    } else if tag == "textarea" {
      let wraps = !handle
        .attribute("wrap")
        .is_some_and(|wrap| wrap.eq_ignore_ascii_case("off"));

      if wraps {
        (&["textarea"], Some("textarea:disabled"))
      } else {
        (
          &["textarea", "textarea[wrap=off]"],
          Some("textarea:disabled"),
        )
      }
    } else {
      let input_type = InputType::parse(handle.attribute("type"));
      let keys: &[&str] = match input_type {
        InputType::Hidden => &["input[type=hidden]"],
        InputType::Search => &["input", "input[type=search]"],
        InputType::Tel => &["input", "input[type=tel]"],
        _ if input_type.is_text_field() => &["input"],
        _ => &[],
      };

      (keys, input_type.is_text_field().then_some("input:disabled"))
    };
    let is_disabled = self.disabling_fieldsets.get() > 0 || handle.attribute("disabled").is_some();
    self.presets.combine(
      keys
        .iter()
        .copied()
        .chain(disabled_key.filter(|_| is_disabled)),
    )
  }

  fn apply_metadata(&self, mut node: Node, handle: NodeRef<'_>, tag: &str) -> Node {
    node = node.with_tag_name(self.names.get(tag));

    let preset = if matches!(tag, "input" | "textarea" | "button") {
      self.form_control_preset(handle, tag)
    } else if let Some(depth) = self.list_depth.get()
      && matches!(tag, "dir" | "dl" | "menu" | "ol" | "ul")
    {
      // https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/html/resources/html.css
      let marker = match tag {
        "dir" | "menu" | "ul" if depth >= 2 => Some(":nested-square"),
        "dir" | "menu" | "ul" if depth == 1 => Some(":nested-circle"),
        _ => None,
      };
      self
        .presets
        .combine([tag, ":nested-list"].into_iter().chain(marker))
    } else {
      self.presets.get(tag).cloned()
    };

    if let Some(preset) = preset {
      node = node.with_preset(preset);
    }

    let NodeData::Element { attrs, .. } = handle.data() else {
      return node;
    };

    if handle.children().any(|child| {
      matches!(child.data(), NodeData::Element { name, .. }
        if name.ns == Namespace::Html
          && (&*name.local == "style"
            || (&*name.local == "link" && stylesheet_href(child).is_some())))
    }) {
      node.metadata.style_owner = style_owner(handle);
    }

    let mut attributes = Vec::new();

    for attr in attrs {
      let name = &*attr.local;
      let value = &*attr.value;

      // Read Tailwind independently of reserved names so it can alias `class`
      // without dropping the class name.
      if name == self.tw_property
        && let Ok(tw) = TailwindValues::from_str(value)
      {
        node = node.with_tw(tw);
      }

      match name {
        "class" => node = node.with_class_name(value),
        "id" => node = node.with_id(value),
        "lang" => {
          let (lang, keeps_text) = Lang::from_attribute(value);

          if let Some(lang) = lang {
            node = node.with_lang(lang);
          }
          if keeps_text {
            attributes.push((self.names.get(name), value.into()));
          }
        }
        // Only the lowercase spellings move into the field, so `attr(dir)` reads any other back.
        "dir"
          if matches!(value, "ltr" | "rtl")
            && let Ok(dir) = Direction::from_css_str(value) =>
        {
          node = node.with_dir(dir);
        }
        "style" => node = node.with_style(self.style(value)),
        // Consumed into `ImageData`; re-emitted by serialization, so keep it out
        // of the passthrough attributes to avoid duplicating on round-trip.
        "src" if tag == "img" => {}
        // Consumed above; keep out of the passthrough attributes.
        _ if name == self.tw_property => {}
        _ => {
          attributes.push((self.names.get(name), value.into()));
        }
      }
    }

    if !attributes.is_empty() {
      node = node.with_named_attributes(attributes);
    }

    node
  }

  /// The source of an inline `<svg>`: its subtree as nodes, which the page's stylesheet reaches,
  /// or its markup when the nodes do not form a document.
  #[cfg(feature = "html-svg-nodes")]
  fn inline_svg(&self, handle: NodeRef<'_>, depth: usize) -> Result<ImageSourceInput, HtmlError> {
    let markup = handle.outer_xml();
    let root = self.svg_node(handle, depth)?;
    let source = str::from_utf8(&markup)
      .ok()
      .zip(root)
      .and_then(|(markup, root)| SvgSource::from_inline_element(&root, markup, self.warnings).ok());

    Ok(match source {
      Some(source) => ImageSourceInput::Loaded(ImageSource::from(source)),
      None => ImageSourceInput::Buffer(markup),
    })
  }

  #[cfg(not(feature = "html-svg-nodes"))]
  fn inline_svg(&self, handle: NodeRef<'_>, _depth: usize) -> Result<ImageSourceInput, HtmlError> {
    Ok(ImageSourceInput::Buffer(handle.outer_xml()))
  }

  /// An inline `<svg>` element with its attributes under their qualified names, or a text.
  #[cfg(feature = "html-svg-nodes")]
  fn svg_node(&self, handle: NodeRef<'_>, depth: usize) -> Result<Option<Node>, HtmlError> {
    if depth >= self.max_depth {
      return Err(HtmlError::MaxDepthExceeded(self.max_depth));
    }

    Ok(match handle.data() {
      NodeData::Text(contents) => Some(Node::text(contents.clone())),
      NodeData::Element { name, attrs, .. } => {
        let attributes = attrs
          .iter()
          .map(|attr| (self.names.get(&qualified_name(attr)), attr.value.clone()))
          .collect();
        let mut children = Vec::new();

        for child in handle.children() {
          children.extend(self.svg_node(child, depth + 1)?);
        }

        Some(
          Node::container(children)
            .with_tag_name(self.names.get(&name.local))
            .with_named_attributes(attributes),
        )
      }
      _ => None,
    })
  }

  /// The style a `style` attribute of `css` sets.
  fn style(&self, css: &str) -> Style {
    if let Some(cached) = self.styles.borrow().get(css) {
      self.warnings.repeat(cached.warnings.clone());
      return cached.style.clone();
    }

    let (style, positions) = self
      .warnings
      .record(|| Style::from(StyleDeclarationBlock::parse_attribute(css, self.warnings)));

    self.styles.borrow_mut().insert(
      css.into(),
      CachedStyle {
        style: style.clone(),
        warnings: positions,
      },
    );
    style
  }
}

/// Concatenated text if every child is a text node and not all of it is white space, else `None`.
/// Comments are ignored, mirroring the JS markup walker.
fn text_only_contents(handle: NodeRef<'_>) -> Option<String> {
  let mut text = String::new();

  for child in handle.children() {
    match child.data() {
      NodeData::Comment => continue,
      NodeData::Text(contents) => text.push_str(contents),
      _ => return None,
    }
  }

  text
    .chars()
    .any(|ch| !ch.is_ascii_whitespace())
    .then_some(text)
}

/// The [`size_attribute`] when it is a number of pixels, which `ImageData` holds.
fn pixels(handle: NodeRef<'_>, tag: &str, name: &str) -> Option<f32> {
  match size_attribute(tag, handle.attribute(name)?)? {
    Length::Px(pixels) => Some(pixels),
    _ => None,
  }
}

/// An attribute's name as SVG markup writes it, its namespace prefix included, as fragment
/// serialization names it. <https://html.spec.whatwg.org/multipage/parsing.html#attribute's-serialized-name>
#[cfg(feature = "html-svg-nodes")]
fn qualified_name(attr: &Attribute) -> Cow<'_, str> {
  let local = &*attr.local;

  match attr.ns {
    AttributeNamespace::Xlink => format!("xlink:{local}").into(),
    AttributeNamespace::Xml => format!("xml:{local}").into(),
    AttributeNamespace::Xmlns if local != "xmlns" => format!("xmlns:{local}").into(),
    AttributeNamespace::None | AttributeNamespace::Xmlns => local.into(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::style::StyleDeclaration;

  fn parse(source: &str) -> Node {
    from_html(source, FromHtmlOptions::default()).unwrap()
  }

  /// An `<img>` takes a percentage `width` the way HTML parses a dimension, and an `<svg>` any
  /// CSS length, as Chrome maps them to style; a number of pixels stays in `ImageData`.
  #[test]
  fn image_size_attributes_in_other_units_style_the_image() {
    let image = parse(r#"<img src="a.png" width="50%" height="20..5">"#);
    let fraction_only = parse(r#"<img src="a.png" width=".5">"#);
    let svg = parse(r#"<svg width="100%" height="2em" viewBox="0 0 1 1"></svg>"#);

    assert!(matches!(
      image.kind,
      NodeKind::Image(ImageData {
        width: None,
        height: Some(20.0),
        ..
      })
    ));
    assert!(matches!(
      fraction_only.kind,
      NodeKind::Image(ImageData { width: None, .. })
    ));
    assert!(image.to_html().contains(r#"width="50%""#));
    assert_eq!(
      size_preset(image),
      [
        StyleDeclaration::width(Length::Percentage(50.0)),
        StyleDeclaration::height(Length::Px(20.0)),
      ]
    );
    assert_eq!(
      size_preset(svg),
      [
        StyleDeclaration::width(Length::Percentage(100.0)),
        StyleDeclaration::height(Length::Em(2.0)),
      ]
    );
  }

  fn size_preset(mut node: Node) -> Vec<StyleDeclaration> {
    node
      .take_style_layers()
      .preset
      .map(|preset| preset.declarations.iter().cloned().collect())
      .unwrap_or_default()
  }

  #[cfg(feature = "html-svg-nodes")]
  #[test]
  fn an_svg_attribute_keeps_its_namespace_prefix() {
    let attribute = |ns, local: &str| Attribute {
      ns,
      local: local.into(),
      value: "".into(),
    };

    assert_eq!(
      &*qualified_name(&attribute(AttributeNamespace::Xmlns, "xlink")),
      "xmlns:xlink"
    );
    assert_eq!(
      &*qualified_name(&attribute(AttributeNamespace::Xmlns, "xmlns")),
      "xmlns"
    );
    assert_eq!(
      &*qualified_name(&attribute(AttributeNamespace::Xlink, "href")),
      "xlink:href"
    );
    assert_eq!(
      &*qualified_name(&attribute(AttributeNamespace::None, "fill")),
      "fill"
    );
  }

  /// A subtree of an inline `<svg>` past the depth limit fails as the rest of the document does,
  /// rather than drawing without its deepest elements.
  #[cfg(feature = "html-svg-nodes")]
  #[test]
  fn an_inline_svg_past_the_depth_limit_fails() {
    let options = FromHtmlOptions::builder().max_depth(2).build();
    let result = from_html(r#"<svg><g><rect width="1" height="1"/></g></svg>"#, options);

    assert!(matches!(result, Err(HtmlError::MaxDepthExceeded(2))));
  }

  /// A `style` attribute is a declaration list, and CSS drops only the declaration it
  /// cannot read.
  #[test]
  fn an_unreadable_declaration_leaves_its_neighbours_alone() {
    let block = StyleDeclarationBlock::parse_loosy("font-size:64px;width:wider;color:red");

    assert_eq!(block.len(), 2);
  }

  #[test]
  fn builtin_presets_parse() {
    let presets = StylePresets::default();
    for (tag, _) in DEFAULT_PRESETS {
      let style = presets.get(tag).expect("preset present");
      assert!(
        !style.declarations.is_empty(),
        "preset `{tag}` produced no declarations",
      );
    }
  }

  /// A list needs the counter style on the list and `display: list-item` on the
  /// item for the renderer to draw a marker.
  #[test]
  fn list_presets_carry_the_marker_styles() {
    for (tag, expected) in [
      ("ol", "list-style-type:decimal"),
      ("ul", "list-style-type:disc"),
      ("li", "display:list-item"),
    ] {
      let (_, css) = DEFAULT_PRESETS
        .iter()
        .find(|(name, _)| *name == tag)
        .expect("preset present");

      assert!(
        css.contains(expected),
        "preset `{tag}` is missing `{expected}`"
      );
    }
  }

  #[test]
  fn a_document_keeps_its_html_root() {
    let node = parse(
      r#"<!doctype html><html style="font-size:62.5%"><head><title>t</title></head><body><div>hi</div></body></html>"#,
    );

    assert_eq!(node.tag_name(), Some("html"));
    assert!(node.to_html().contains("font-size: 62.5%"));

    assert!(node.to_html().contains("<body"));
  }

  /// A doctype makes a document even without an `<html>` tag, so the body and its margin are
  /// there as in a browser.
  #[test]
  fn a_doctype_makes_a_document() {
    let node = parse("<!DOCTYPE html><title>t</title><div>hi</div>");

    assert_eq!(node.tag_name(), Some("html"));
    assert!(node.to_html().contains("<body"));
  }

  #[test]
  fn a_leading_byte_order_mark_is_dropped() {
    assert_eq!(
      parse("\u{feff}<!doctype html><div>hi</div>").tag_name(),
      Some("html")
    );
    assert_eq!(parse("\u{feff}<div>hi</div>").tag_name(), Some("div"));
  }

  #[test]
  fn a_fragment_gains_no_wrappers() {
    assert_eq!(parse("<div>hi</div>").tag_name(), Some("div"));
    assert_eq!(parse("<body><div>hi</div></body>").tag_name(), Some("div"));
    assert_eq!(parse("text <html> in content").tag_name(), None);
  }

  #[test]
  fn the_document_option_wraps_a_fragment_in_html_and_body() {
    let options = FromHtmlOptions::builder().document(true).build();
    let node = parse_html("<style>p{}</style><p>hi</p>", options, &Warnings::empty())
      .unwrap()
      .node;

    assert_eq!(node.tag_name(), Some("html"));
    let html = node.to_html();

    assert!(
      html.contains("<body ") && html.contains(">hi</p></body>"),
      "{html}"
    );
  }

  #[test]
  fn the_fragment_option_drops_a_documents_html_and_body() {
    let options = FromHtmlOptions::builder().fragment(true).build();
    let node = parse_html(
      "<!doctype html><html><body><p>hi</p></body></html>",
      options,
      &Warnings::empty(),
    )
    .unwrap()
    .node;

    assert_eq!(node.tag_name(), Some("p"));
  }

  /// Tag names are ASCII case-insensitive, so a document is a document however
  /// its author spelled the root.
  #[test]
  fn a_document_root_is_matched_case_insensitively() {
    assert_eq!(
      parse("<Html><body>hi</body></Html>").tag_name(),
      Some("html")
    );
    assert_eq!(
      parse("<HTML><body>hi</body></HTML>").tag_name(),
      Some("html")
    );
  }

  #[test]
  fn whitespace_around_single_root_is_trimmed() {
    let node = parse("\n  <div>x</div>\n");
    assert!(matches!(node.kind, NodeKind::Text(_)));
    assert!(node.to_html().starts_with("<div"));
  }

  #[test]
  fn tailwind_property_can_alias_reserved_name() {
    let node = from_html(
      r#"<div class="flex">x</div>"#,
      FromHtmlOptions::builder()
        .presets(StylePresets::empty())
        .tailwind_property("class")
        .build(),
    )
    .unwrap();
    assert!(node.to_html().contains(r#"class="flex""#));
  }

  #[test]
  fn tailwind_consumed_not_passthrough() {
    let node = parse(r#"<div tw="flex">x</div>"#);
    assert!(!node.to_html().contains("tw="));
  }

  #[test]
  fn dir_keeps_its_text_as_written() {
    let node = parse(r#"<div dir="RTL">x</div>"#);
    assert!(node.to_html().contains(r#"dir="RTL""#));
  }

  #[test]
  fn an_empty_src_stays_a_url() {
    let node = parse(r#"<img src=" ">"#);
    let NodeKind::Image(data) = &node.kind else {
      panic!("expected image");
    };

    assert!(matches!(&data.src, ImageSourceInput::Url(url) if url.is_empty()));
    assert!(node.to_html().contains(r#"src="""#));
  }

  #[test]
  fn an_img_without_a_source_is_a_replaced_element_with_no_pixels() {
    let node = parse(r#"<img width="10" height="20">"#);
    let NodeKind::Image(data) = &node.kind else {
      panic!("expected image");
    };

    assert!(matches!(data.src, ImageSourceInput::Loaded(_)));
    assert_eq!((data.width, data.height), (Some(10.0), Some(20.0)));
    assert!(node.to_html().contains(r#"width="10" height="20""#));

    let reparsed = parse(&node.to_html());
    let NodeKind::Image(data) = &reparsed.kind else {
      panic!("expected image after a round trip");
    };

    assert!(matches!(data.src, ImageSourceInput::Loaded(_)));
    assert_eq!((data.width, data.height), (Some(10.0), Some(20.0)));
  }

  #[test]
  fn img_dimensions_parsed() {
    let node = parse(r#"<img src="a.png" width="10" height="20">"#);
    let NodeKind::Image(data) = &node.kind else {
      panic!("expected image");
    };
    assert_eq!(data.width, Some(10.0));
    assert_eq!(data.height, Some(20.0));
  }

  #[test]
  fn text_only_element_becomes_text() {
    let node = parse("<p>hello</p>");
    let NodeKind::Text(data) = &node.kind else {
      panic!("expected text node");
    };
    assert_eq!(data.text, "hello");
    assert!(node.to_html().starts_with("<p"));
  }

  #[test]
  fn multiple_roots_wrapped() {
    let node = parse("<div>a</div><div>b</div>");
    let NodeKind::Container { children } = &node.kind else {
      panic!("expected container");
    };
    assert_eq!(children.len(), 2);
    assert!(node.to_html().contains("100%"));
  }

  #[test]
  fn a_shared_style_warns_for_each_element_and_prints_once() {
    let (html, warnings) = Warnings::collect(|w| {
      parse_html(
        r#"<p style="colr:1">a</p><p style="colr:1">b</p>"#,
        FromHtmlOptions::default(),
        w,
      )
    });
    html.unwrap();
    let (_, replayed) = Warnings::collect(|w| {
      w.replay(&warnings);
      w.replay(&warnings);
    });
    assert_eq!(replayed.len(), 2);
    assert!(replayed[0].claim_print());
    assert!(!replayed[1].claim_print());
  }

  #[test]
  fn a_repeated_inline_style_parses_like_the_first() {
    let node =
      parse(r#"<p style="color:red">a</p><p style="color:red">b</p><p style="color:blue">c</p>"#);
    let NodeKind::Container { children } = &node.kind else {
      panic!("expected container");
    };
    let alone = |source: &str| format!("{:?}", parse(source));

    assert_eq!(
      format!("{:?}", children[1]),
      alone(r#"<p style="color:red">b</p>"#)
    );
    assert_eq!(
      format!("{:?}", children[2]),
      alone(r#"<p style="color:blue">c</p>"#)
    );
  }

  #[test]
  fn inline_style_and_attributes() {
    let node = parse(r#"<div style="color:red" data-x="1">x</div>"#);
    let html = node.to_html();
    assert!(html.contains(r#"data-x="1""#));
    assert!(html.contains("color"));
  }

  /// `html.css` styles a text field and a textarea, hides a hidden input, and greys a disabled
  /// one, including one inside a disabled fieldset outside its first legend.
  #[test]
  fn inputs_take_the_presets_of_their_type_and_state() {
    let node = parse(concat!(
      "<div>",
      r#"<input id="text">"#,
      r#"<input id="checkbox" type="checkbox">"#,
      r#"<input id="hidden" type="HIDDEN">"#,
      r#"<input id="disabled" disabled>"#,
      "<fieldset disabled>",
      r#"<legend><input id="in-legend"></legend>"#,
      r#"<legend><input id="in-second-legend"></legend>"#,
      r#"<input id="in-fieldset">"#,
      r#"<textarea id="textarea-in-fieldset"></textarea>"#,
      "</fieldset>",
      r#"<textarea id="textarea">x</textarea>"#,
      "</div>",
    ));
    let html = node.to_html();
    let style_of = |id: &str| {
      let id_at = html.find(&format!(r#"id="{id}""#)).unwrap();
      let start = html[..id_at].rfind('<').unwrap();
      let end = id_at + html[id_at..].find('>').unwrap();

      html[start..end].to_owned()
    };
    let disabled_color = "color: rgb(84, 84, 84)";

    assert!(style_of("text").contains("display: inline-block"));
    assert!(!style_of("text").contains(disabled_color));
    assert!(!style_of("checkbox").contains("style="));
    assert!(style_of("hidden").contains("display: none"));
    assert!(style_of("disabled").contains(disabled_color));
    assert!(!style_of("in-legend").contains(disabled_color));
    assert!(style_of("in-second-legend").contains(disabled_color));
    assert!(style_of("in-fieldset").contains(disabled_color));
    assert!(style_of("textarea").contains("white-space-collapse: preserve"));
    assert!(!style_of("textarea").contains(disabled_color));
    assert!(style_of("textarea-in-fieldset").contains(disabled_color));
  }

  #[test]
  fn presets_disabled() {
    let node = from_html(
      "<p>x</p>",
      FromHtmlOptions::builder()
        .presets(StylePresets::empty())
        .build(),
    )
    .unwrap();
    assert!(!node.to_html().contains("style="));
  }

  #[test]
  fn nesting_past_max_depth_is_rejected() {
    let src = format!("{}{}", "<div>".repeat(4), "</div>".repeat(4));
    let opts = FromHtmlOptions::builder().max_depth(2).build();
    assert!(matches!(
      from_html(&src, opts),
      Err(HtmlError::MaxDepthExceeded(2)),
    ));
  }

  #[test]
  fn style_elements_become_css_in_document_order() {
    let parsed = parse_html(
      "<!doctype html><head><style>a{}</style></head><body><style></style><div><style>b{}</style></div><svg><style>c{}</style></svg></body>",
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(parsed.css, ["a{}", "b{}"]);
  }

  #[test]
  fn a_style_media_attribute_becomes_a_media_rule() {
    let parsed = parse_html(
      r#"<style media=" print ">a{}</style><style media="">b{}</style>"#,
      FromHtmlOptions::default(),
      &Warnings::empty(),
    )
    .unwrap();

    assert_eq!(parsed.css, ["@media print {a{}}", "b{}"]);
    assert_eq!(
      parsed
        .styles
        .iter()
        .map(|style| (&*style.text, style.media.as_deref()))
        .collect::<Vec<_>>(),
      [("a{}", Some("print")), ("b{}", None)]
    );
  }

  #[test]
  fn a_style_inside_an_svg_integration_point_becomes_css() {
    let parsed = parse_html(
      "<svg><style>a{}</style><foreignObject><div><style>b{}</style></div></foreignObject><desc><style>c{}</style></desc></svg>",
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(parsed.css, ["b{}", "c{}"]);
  }

  #[test]
  fn a_style_of_another_type_holds_no_css() {
    let parsed = parse_html(
      r#"<style type="text/plain">a{}</style><style type="TEXT/CSS">b{}</style><style type="">c{}</style>"#,
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(parsed.css, ["b{}", "c{}"]);
  }

  #[test]
  fn stylesheet_links_keep_their_place_among_the_style_elements() {
    let parsed = parse_html(
      r#"<!doctype html><head><link rel="stylesheet" href="a.css"><style>b{}</style><link rel="Preload StyleSheet" href="c.css" media=" print "></head><body><style>d{}</style><link rel=stylesheet href="e.css"></body>"#,
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();
    let css =
      parsed.css_with_links(|link| (link.href != "c.css").then(|| format!("{}{{}}", link.href)));

    assert_eq!(
      parsed
        .links
        .iter()
        .map(|link| (&*link.href, link.media.as_deref(), link.css_index))
        .collect::<Vec<_>>(),
      [
        ("a.css", None, 0),
        ("c.css", Some("print"), 1),
        ("e.css", None, 2)
      ]
    );
    assert_eq!(css, ["a.css{}", "b{}", "d{}", "e.css{}"]);
    assert_eq!(
      parsed.css_with_links(|link| Some(link.href.clone()))[2],
      "@media print {c.css}"
    );
  }

  #[test]
  fn a_link_that_loads_no_style_sheet_is_left_out() {
    let parsed = parse_html(
      r#"<link rel="icon" href="a.css"><link rel="alternate stylesheet" href="b.css"><link rel="stylesheet" href="c.css" disabled><link rel="stylesheet" href="d.css" type="text/less"><link rel="stylesheet" href=" "><link rel="stylesheet"><link rel="stylesheet" href="e.css" type=" TEXT/CSS; charset=utf-8">"#,
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(
      parsed
        .links
        .iter()
        .map(|link| &*link.href)
        .collect::<Vec<_>>(),
      ["e.css"]
    );
  }

  #[test]
  fn only_the_preferred_style_sheet_set_applies() {
    let parsed = parse_html(
      r#"<style>a{}</style><style title="dark">b{}</style><style title="light">c{}</style><link rel="alternate stylesheet" title="dark" href="d.css"><link rel="alternate stylesheet" title="light" href="e.css"><link rel="stylesheet" title="light" href="f.css">"#,
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(parsed.css, ["a{}", "b{}"]);
    assert_eq!(
      parsed
        .links
        .iter()
        .map(|link| &*link.href)
        .collect::<Vec<_>>(),
      ["d.css"]
    );
  }

  #[test]
  fn an_empty_titled_style_still_picks_the_style_sheet_set() {
    let parsed = parse_html(
      r#"<style title="dark"></style><style title="light">a{}</style><style>b{}</style>"#,
      FromHtmlOptions::default(),
      &Warnings::empty(),
    )
    .unwrap();

    assert_eq!(parsed.css, ["b{}"]);
  }

  #[test]
  fn a_default_style_meta_picks_the_style_sheet_set() {
    let parsed = parse_html(
      r#"<meta http-equiv="Default-Style" content="light"><style title="dark">a{}</style><style title="light">b{}</style>"#,
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(parsed.css, ["b{}"]);
  }

  #[test]
  fn the_first_base_with_an_href_sets_the_base() {
    let parsed = parse_html(
      r#"<!doctype html><head><base target="_top"><base href="https://example.com/a/"><base href="/b/"></head>"#,
      FromHtmlOptions::default(), &Warnings::empty())
    .unwrap();

    assert_eq!(parsed.base_href.as_deref(), Some("https://example.com/a/"));
  }

  #[test]
  fn void_elements_dropped() {
    let node = parse("<style>.a{color:red}</style><div>x</div>");
    assert!(node.to_html().starts_with("<div"));
  }

  #[test]
  fn an_image_src_loses_surrounding_ascii_whitespace() {
    let image = parse("<img src=\" \ta.png\n \">");

    assert!(matches!(
      &image.kind,
      NodeKind::Image(ImageData { src: ImageSourceInput::Url(src), .. }) if &**src == "a.png"
    ));
  }
}

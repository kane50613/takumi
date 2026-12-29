//! Public option, metadata and error types for the render and measure entry
//! points, plus the page geometry constants.

use std::{
  collections::HashMap,
  error::Error,
  fmt::{self, Display, Formatter},
  io,
  sync::Arc,
};

use pdf_writer::types::AssociationKind;
use serde::{Deserialize, Deserializer, de};
use takumi_core::{
  Fonts,
  error::Error as TakumiError,
  geometry::{Rect, Size},
  layout::{inline::GraphemeImages, node::Node},
  resources::{cache::Cache, font::FontError, image::ImageSource},
  style::{
    Color, FontFamily, Lang, Length, SizingContext, StyleSheet,
    page_rule::{PageContext, PageSize},
  },
  units::{ONE_IN_PX, ONE_MM_IN_PX, ONE_PT_IN_PX},
  viewport::Viewport,
};
use typed_builder::TypedBuilder;

use crate::{
  page_kinds::PerPage,
  writer::{
    configure::{Accessibility, Archival},
    embed::{EmbeddedFile, MimeType},
    error::WriterError,
    metadata::{DateTime, Metadata},
  },
};

/// Errors from [`crate::render`] and [`crate::render_to`].
#[derive(Debug)]
pub enum PdfError {
  /// Layout or resource resolution failed in takumi-core.
  Render(TakumiError),
  /// Font data could not be interpreted.
  Font(FontError),
  /// PDF serialization failed.
  Writer(WriterError),
  /// The output writer failed.
  Io(io::Error),
  /// The computed page size is empty or non-finite.
  InvalidPageSize,
  /// Single-page output ([`PdfOptions::page`] unset) needs a viewport.
  MissingViewport,
  /// The requested archival standard could not be configured.
  InvalidStandard,
  /// An attachment's mime type is not a valid `type/subtype` pair.
  InvalidMimeType(String),
  /// Two attachments share the same file name.
  DuplicateAttachment(String),
  /// An XMP schema carries a prefix, property name or namespace URI that
  /// cannot be written into XML.
  InvalidXmpSchema(String),
  /// The content would lay out on more pages than one render may produce.
  TooManyPages(usize),
  /// A `filter` a PDF cannot express, such as an SVG filter in a `url()`, named as a stylesheet
  /// writes it. The render stops.
  UnsupportedFilter(String),
  /// An image arrived as bytes this build cannot turn into pixels. It would
  /// leave a hole where the page expects a picture, so the render stops.
  UndrawableImage(String),
  /// No font the `font-family` stack and `unicodeRange` allow has a glyph for these characters.
  /// They would draw nothing and leave no trace in the text layer, so the render stops instead.
  UncoveredCharacters(String),
  /// [`UncoveredText::Placeholder`] met a standard that forbids the glyph it draws.
  PlaceholderForbidden {
    /// The uncovered characters, named with their codepoints.
    characters: String,
    /// The forbidding standard, e.g. `PDF/A-2b`.
    standard: &'static str,
  },
  /// A page range names page zero or runs backwards.
  InvalidPageRange(String),
  /// The page ranges select none of the document's pages.
  PageRangesOutOfBounds(usize),
}

impl Display for PdfError {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    match self {
      Self::Render(error) => write!(f, "{error}"),
      Self::Font(error) => write!(f, "Font error: {error}"),
      Self::Io(error) => write!(f, "Writing the PDF failed: {error}"),
      Self::Writer(error) => write!(f, "Writing the PDF failed: {error}"),
      Self::InvalidPageSize => f.write_str("Page size must be finite and larger than zero"),
      Self::MissingViewport => {
        f.write_str("Single-page output needs a viewport. Pass `viewport` or `size`.")
      }
      Self::InvalidStandard => f.write_str(
        "These standards cannot be combined. PDF/UA-1 goes with PDF/A-2 and PDF/A-3, and PDF/UA-2 with PDF/A-4.",
      ),
      Self::InvalidMimeType(mime) => {
        write!(f, "Attachment mime type is not a type/subtype pair: {mime}")
      }
      Self::DuplicateAttachment(name) => write!(f, "Two attachments are named {name}"),
      Self::InvalidXmpSchema(schema) => write!(f, "XMP schema cannot be written as XML: {schema}"),
      Self::TooManyPages(pages) => write!(
        f,
        "The content spans more than {pages} pages. Give it a height that resolves."
      ),
      Self::UnsupportedFilter(filter) => {
        write!(f, "A PDF cannot draw filter: {filter}")
      }
      Self::UndrawableImage(reason) => write!(f, "Image could not be decoded: {reason}"),
      Self::UncoveredCharacters(characters) => write!(
        f,
        "No font the text can use draws {characters}. Check each font's unicodeRange and the \
         font-family stack, or register a font that draws them."
      ),
      Self::PlaceholderForbidden {
        characters,
        standard,
      } => write!(
        f,
        "No font the text can use draws {characters}, and {standard} forbids the placeholder glyph. \
         Register a font that draws them, or set uncoveredText to \"blank\"."
      ),
      Self::InvalidPageRange(range) => {
        write!(
          f,
          "Page range is invalid: {range}. Pages are numbered from 1."
        )
      }
      Self::PageRangesOutOfBounds(pages) => write!(
        f,
        "The page ranges select none of the document's {pages} pages"
      ),
    }
  }
}

impl Error for PdfError {
  fn source(&self) -> Option<&(dyn Error + 'static)> {
    match self {
      Self::Render(error) => Some(error),
      Self::Font(error) => Some(error),
      Self::Writer(error) => Some(error),
      Self::Io(error) => Some(error),
      _ => None,
    }
  }
}

impl From<TakumiError> for PdfError {
  fn from(error: TakumiError) -> Self {
    match error {
      TakumiError::TooManyPages(pages) => Self::TooManyPages(pages),
      error => Self::Render(error),
    }
  }
}

/// The archival standard, without PDF/A-1, which prohibits transparency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PdfStandard {
  /// Plain PDF 1.7, no validation.
  #[default]
  None,
  /// PDF/A-2b: archival, basic conformance.
  A2b,
  /// PDF/A-2u: archival with guaranteed Unicode mapping.
  A2u,
  /// PDF/A-3b: PDF/A-2b plus arbitrary file attachments.
  A3b,
  /// PDF/A-3u: PDF/A-2u plus arbitrary file attachments.
  A3u,
  /// PDF/A-4: archival, PDF 2.0.
  A4,
  /// PDF/A-4f: PDF/A-4 plus arbitrary file attachments.
  A4f,
  /// PDF/A-2a: PDF/A-2 with accessibility (tagged) conformance.
  A2a,
  /// PDF/A-3a: PDF/A-3 with accessibility (tagged) conformance.
  A3a,
}

impl PdfStandard {
  pub(crate) fn archival(self) -> Option<Archival> {
    match self {
      PdfStandard::None => None,
      PdfStandard::A2b => Some(Archival::A2_B),
      PdfStandard::A2u => Some(Archival::A2_U),
      PdfStandard::A3b => Some(Archival::A3_B),
      PdfStandard::A3u => Some(Archival::A3_U),
      PdfStandard::A4 => Some(Archival::A4),
      PdfStandard::A4f => Some(Archival::A4F),
      PdfStandard::A2a => Some(Archival::A2_A),
      PdfStandard::A3a => Some(Archival::A3_A),
    }
  }

  pub(crate) fn requires_tagging(self) -> bool {
    matches!(self, PdfStandard::A2a | PdfStandard::A3a)
  }

  /// Every PDF/A level offered here forbids glyph 0. PDF/A-1b would allow it,
  /// and is not offered.
  pub(crate) fn forbids_placeholder(self) -> Option<&'static str> {
    self.archival().map(Archival::as_str)
  }
}

/// Whether the output carries a tagged structure tree, and to which standard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tagging {
  /// No structure tree.
  Off,
  /// Structure tree from the HTML semantics, unvalidated.
  #[default]
  On,
  /// Structure tree validated against PDF/UA-1. Requires a PDF 1.7 level in
  /// [`PdfOptions::standard`] (PDF/A-4 is PDF 2.0; the ranges do not
  /// overlap).
  Ua1,
  /// Structure tree validated against PDF/UA-2. PDF 2.0 only, so it pairs with
  /// [`PdfStandard::A4`] and its variants and with nothing below them.
  Ua2,
}

impl Tagging {
  pub(crate) fn accessibility(self) -> Option<Accessibility> {
    match self {
      Self::Off | Self::On => None,
      Self::Ua1 => Some(Accessibility::UA1),
      Self::Ua2 => Some(Accessibility::UA2),
    }
  }

  /// PDF/UA requires a document outline whenever the document has headings.
  pub(crate) fn requires_outline(self) -> bool {
    self.accessibility().is_some()
  }

  /// Whether destinations name structure elements, as PDF/UA-2 requires.
  pub(crate) fn names_structure_destinations(self) -> bool {
    self == Self::Ua2
  }

  pub(crate) fn forbids_placeholder(self) -> Option<&'static str> {
    self.accessibility().map(Accessibility::as_str)
  }
}

/// A 1-based inclusive span of pages to keep, like Chromium's print `pageRanges`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRange {
  /// First page of the span, 1-based. `None` starts at the first page.
  pub from: Option<usize>,
  /// Last page of the span, inclusive. `None` runs to the last page.
  pub to: Option<usize>,
}

impl PageRange {
  /// The range keeping only `page`.
  pub fn single(page: usize) -> Self {
    Self {
      from: Some(page),
      to: Some(page),
    }
  }

  fn validate(&self) -> Result<(), PdfError> {
    let backwards = self.from.zip(self.to).is_some_and(|(from, to)| from > to);

    if self.from == Some(0) || self.to == Some(0) || backwards {
      return Err(PdfError::InvalidPageRange(format!("{self}")));
    }
    Ok(())
  }

  fn contains(&self, page: usize) -> bool {
    self.from.unwrap_or(1) <= page && page <= self.to.unwrap_or(usize::MAX)
  }
}

impl Display for PageRange {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    match (self.from, self.to) {
      (Some(from), Some(to)) if from == to => write!(f, "{from}"),
      (from, to) => write!(
        f,
        "{}-{}",
        from.map(|page| page.to_string()).unwrap_or_default(),
        to.map(|page| page.to_string()).unwrap_or_default()
      ),
    }
  }
}

/// Which of the document's pages the render keeps, each mapped to its index in
/// the output.
pub(crate) struct PageSelection {
  ranges: Option<Vec<PageRange>>,
  emitted: Vec<Option<usize>>,
  kept: usize,
}

impl PageSelection {
  /// A selection of no pages yet, which [`Self::push_page`] adds the document's pages to.
  pub(crate) fn new(ranges: Option<&[PageRange]>) -> Result<Self, PdfError> {
    for range in ranges.unwrap_or_default() {
      range.validate()?;
    }
    Ok(Self {
      ranges: ranges.map(<[PageRange]>::to_vec),
      emitted: Vec::new(),
      kept: 0,
    })
  }

  /// Resolves the ranges against the page count. Ranges that keep no page are an
  /// error, like Chromium's "Page range exceeds page count".
  pub(crate) fn resolve(ranges: Option<&[PageRange]>, pages: usize) -> Result<Self, PdfError> {
    Self::new(ranges)?.with_pages(pages)
  }

  /// Adds `pages` pages to the selection and checks the ranges keep one.
  pub(crate) fn with_pages(mut self, pages: usize) -> Result<Self, PdfError> {
    for _ in 0..pages {
      self.push_page();
    }
    self.finish()?;
    Ok(self)
  }

  /// Adds the next page of the document, and returns its index in the output when it is kept.
  pub(crate) fn push_page(&mut self) -> Option<usize> {
    let page = self.emitted.len() + 1;
    let keeps = self
      .ranges
      .as_ref()
      .is_none_or(|ranges| ranges.iter().any(|range| range.contains(page)));
    let emitted = keeps.then_some(self.kept);

    self.kept += usize::from(keeps);
    self.emitted.push(emitted);
    emitted
  }

  /// Checks the ranges keep a page once every page is added.
  pub(crate) fn finish(&self) -> Result<(), PdfError> {
    if self.ranges.is_some() && self.kept == 0 {
      return Err(PdfError::PageRangesOutOfBounds(self.emitted.len()));
    }
    Ok(())
  }

  pub(crate) fn keeps(&self, index: usize) -> bool {
    self.emitted(index).is_some()
  }

  /// The output index of source page `index`, or `None` when it is dropped.
  pub(crate) fn emitted(&self, index: usize) -> Option<usize> {
    self.emitted.get(index).copied().flatten()
  }
}

/// Inputs for [`crate::render`], built with [`PdfOptions::builder`].
#[derive(TypedBuilder)]
pub struct PdfOptions<'g> {
  /// The viewport to render in. Required for single-page output; ignored when
  /// [`Self::page`] is set (the page geometry defines the layout width).
  #[builder(default, setter(strip_option))]
  pub viewport: Option<Viewport>,
  /// The font context.
  pub fonts: &'g Fonts,
  /// The root node to render.
  pub node: Node,
  /// CSS stylesheets to apply before layout.
  #[builder(default)]
  pub stylesheet: Arc<StyleSheet>,
  /// Resources fetched externally, keyed by URL.
  #[builder(default)]
  pub images: HashMap<Arc<str>, ImageSource>,
  /// The image `src` each grapheme cluster draws as.
  #[builder(default)]
  pub grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(
    via_mutators(init = Cache::shared()),
    mutators(
      /// Keeps what the render reuses in `cache` instead of [`Cache::shared`].
      pub fn cache(&mut self, cache: Cache) {
        self.cache = cache;
      }
    )
  )]
  pub cache: Cache,
  /// Paged output; `None` renders a single page at the viewport size.
  #[builder(default, setter(strip_option))]
  pub page: Option<PageOptions>,
  /// The pages the output keeps, 1-based like a print dialog. Layout and page
  /// counters still run over the whole document, so a kept page shows the
  /// numbers it would in full output. `None` keeps every page.
  #[builder(default, setter(strip_option))]
  pub page_ranges: Option<Vec<PageRange>>,
  /// Fills the page box, margins included, before the page draws anything
  /// else. Unset leaves the page empty, like Chromium's print path, so a
  /// viewer shows its own white and the file carries no extra rectangle.
  #[builder(default, setter(strip_option))]
  pub background_color: Option<Color>,
  /// Band repeated at the top of every page. Nodes classed `pageNumber` /
  /// `totalPages` receive the counters, optionally formatted by a
  /// supported `@counter-style` name in the same class list (e.g. `cjk-decimal`). The
  /// band lays out at full page width and draws in the top margin area, like
  /// Chromium's print templates; it does not shrink the content window.
  #[builder(default, setter(strip_option))]
  pub header: Option<Node>,
  /// Band repeated at the bottom of every page; same class hooks as `header`.
  #[builder(default, setter(strip_option))]
  pub footer: Option<Node>,
  /// What some pages draw differently from the rest.
  #[builder(default)]
  pub pages: PageRules,
  /// Per-render font fallback chain (family names in order).
  #[builder(default)]
  pub font_families: Option<FontFamily>,
  /// Default BCP-47 language tag applied to the root.
  #[builder(default)]
  pub lang: Option<Lang>,
  /// Document metadata written to the PDF's info dictionary.
  #[builder(default, setter(strip_option))]
  pub metadata: Option<PdfMetadata>,
  /// Overrides the `/Producer` every document carries.
  #[builder(default, setter(strip_option))]
  pub producer: Option<String>,
  /// Generates a PDF outline (bookmarks) from `h1`–`h6` headings.
  #[builder(default)]
  pub outline: bool,
  /// Archival standard the output conforms to. Validation failures fail the
  /// render.
  #[builder(default)]
  pub standard: PdfStandard,
  /// Structure-tree emission: on by default like Chromium's print-to-PDF,
  /// optionally validated against PDF/UA-1 or PDF/UA-2. The tagged standards
  /// (`A2a`, `A3a`) force it on.
  #[builder(default)]
  pub tagged: Tagging,
  /// Files attached to the document, shown in the viewer's attachment panel.
  /// The PDF/A-3 levels require each to carry a mime type, a description, and
  /// a modification date ([`PdfMetadata::creation_date`] is the fallback).
  #[builder(default)]
  pub attachments: Vec<Attachment>,
  /// What a character no registered font covers turns into on the page.
  #[builder(default)]
  pub uncovered_text: UncoveredText,
}

impl PdfOptions<'_> {
  /// Whether the document carries a structure tree: asked for, or required by
  /// the standard.
  pub(crate) fn writes_structure(&self) -> bool {
    self.tagged != Tagging::Off || self.standard.requires_tagging()
  }
}

/// What a character no registered font covers turns into on the page.
///
/// Neither [`Self::Placeholder`] nor [`Self::Blank`] reflows the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UncoveredText {
  /// The render fails, naming the characters.
  #[default]
  Error,
  /// The font's glyph 0, which the font may leave empty. Every PDF/A level and
  /// both PDF/UA levels forbid it.
  Placeholder,
  /// Nothing. The character's space stays empty.
  Blank,
}

/// What a page draws in a band: a tree, or nothing.
#[derive(Clone)]
pub enum Band {
  /// The band is left empty on that page.
  Off,
  /// The tree the band draws.
  Node(Box<Node>),
}

impl From<Node> for Band {
  fn from(node: Node) -> Self {
    Self::Node(Box::new(node))
  }
}

impl Band {
  /// The tree the band draws, or `None` when it draws nothing.
  pub fn node(self) -> Option<Node> {
    match self {
      Self::Off => None,
      Self::Node(node) => Some(*node),
    }
  }
}

/// What some pages draw instead of the document's own bands. A field left
/// unset falls through.
#[derive(Clone, Default)]
pub struct PageOverride {
  /// The header band.
  pub header: Option<Band>,
  /// The footer band.
  pub footer: Option<Band>,
}

/// Overrides keyed by the pages they cover. `first` and `last` win over
/// `odd` and `even`.
#[derive(Clone, Default)]
pub struct PageRules {
  /// The first page.
  pub first: PageOverride,
  /// The last page.
  pub last: PageOverride,
  /// Odd pages.
  pub odd: PageOverride,
  /// Even pages.
  pub even: PageOverride,
}

impl PageRules {
  /// The header band a document with `header` draws per page, or `None` when
  /// no page draws one.
  pub fn header_band(&self, header: Option<&Node>) -> Option<PageBand> {
    PageBand::new(header, self, |rule| rule.header.as_ref())
  }

  /// The footer band a document with `footer` draws per page.
  pub fn footer_band(&self, footer: Option<&Node>) -> Option<PageBand> {
    PageBand::new(footer, self, |rule| rule.footer.as_ref())
  }
}

/// A band resolved per page: the document's tree and the rules that
/// replace it.
#[derive(Clone)]
pub struct PageBand {
  default: Option<Node>,
  rules: [Option<Band>; 4],
}

impl PageBand {
  fn new(
    default: Option<&Node>,
    rules: &PageRules,
    field: impl Fn(&PageOverride) -> Option<&Band>,
  ) -> Option<Self> {
    let rules =
      [&rules.first, &rules.last, &rules.odd, &rules.even].map(|rule| field(rule).cloned());
    let band = Self {
      default: default.cloned(),
      rules,
    };
    let draws = band.nodes().next().is_some();

    draws.then_some(band)
  }

  /// The tree page `page` of `pages` draws, 1-based, or `None` for nothing.
  pub fn for_page(&self, page: usize, pages: usize) -> Option<&Node> {
    let [first, last, odd, even] = &self.rules;
    let parity = if page % 2 == 1 { odd } else { even };
    let rule = (page == 1)
      .then_some(first.as_ref())
      .flatten()
      .or((page == pages).then_some(last.as_ref()).flatten())
      .or(parity.as_ref());

    match rule {
      Some(Band::Node(node)) => Some(node.as_ref()),
      Some(Band::Off) => None,
      None => self.default.as_ref(),
    }
  }

  /// Every tree some page may draw.
  pub(crate) fn nodes(&self) -> impl Iterator<Item = &Node> {
    let rules = self.rules.iter().filter_map(|rule| match rule {
      Some(Band::Node(node)) => Some(node.as_ref()),
      _ => None,
    });

    rules.chain(self.default.as_ref())
  }

  /// Whether one page can draw something another does not.
  pub(crate) fn varies(&self) -> bool {
    self.rules.iter().any(Option::is_some)
  }
}

/// A file attached to the document.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
  /// The file name in the PDF, e.g. `factur-x.xml`.
  pub name: String,
  /// The file's bytes.
  #[serde(deserialize_with = "attachment_bytes")]
  pub data: Vec<u8>,
  /// IANA media type, e.g. `application/xml`.
  pub mime_type: Option<String>,
  /// Human-readable description.
  pub description: Option<String>,
  /// How the file relates to the document (the PDF/A-3 AFRelationship).
  #[serde(default, deserialize_with = "null_default")]
  pub relationship: AttachmentRelationship,
  /// Modification date; falls back to [`PdfMetadata::creation_date`].
  #[serde(default, deserialize_with = "modification_date")]
  pub modification_date: Option<PdfDate>,
}

impl Attachment {
  /// The file as the writer embeds it, dated `fallback_date` when it carries no
  /// date of its own.
  pub(crate) fn embedded_file(
    self,
    fallback_date: Option<PdfDate>,
  ) -> Result<EmbeddedFile, PdfError> {
    let mime_type = match self.mime_type {
      Some(mime) => Some(MimeType::new(&mime).ok_or(PdfError::InvalidMimeType(mime))?),
      None => None,
    };

    Ok(EmbeddedFile {
      path: self.name,
      mime_type,
      description: self.description,
      association_kind: self.relationship.association_kind(),
      data: self.data.into(),
      modification_date: self
        .modification_date
        .or(fallback_date)
        .map(PdfDate::date_time),
      compress: None,
      location: None,
    })
  }
}

/// How an attached file relates to the document it is embedded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentRelationship {
  /// The document was created from this file.
  Source,
  /// The file was used to derive a visual presentation in the document.
  Data,
  /// An alternative representation of the document.
  Alternative,
  /// Additional resources for the document.
  Supplement,
  /// No clear relationship, or it is not known.
  #[default]
  Unspecified,
}

impl AttachmentRelationship {
  pub(crate) fn association_kind(self) -> AssociationKind {
    match self {
      Self::Source => AssociationKind::Source,
      Self::Data => AssociationKind::Data,
      Self::Alternative => AssociationKind::Alternative,
      Self::Supplement => AssociationKind::Supplement,
      Self::Unspecified => AssociationKind::Unspecified,
    }
  }
}

/// Document metadata for the PDF's info dictionary. [`PdfOptions::lang`]
/// doubles as the metadata language.
#[derive(Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfMetadata {
  /// The document title.
  pub title: Option<String>,
  /// The document description (the info dictionary's subject).
  pub description: Option<String>,
  /// The document authors.
  #[serde(default, deserialize_with = "null_default")]
  pub authors: Vec<String>,
  /// The document keywords.
  #[serde(default, deserialize_with = "null_default")]
  pub keywords: Vec<String>,
  /// The tool that created the source document.
  pub creator: Option<String>,
  /// The document creation date. PDF/A output requires one when metadata is set,
  /// or a language on tagged output. Supplying it keeps output deterministic.
  #[serde(default, deserialize_with = "creation_date")]
  pub creation_date: Option<PdfDate>,
  /// Custom XMP schemas written into the packet, for metadata the renderer
  /// knows nothing about, e.g. the `fx:` properties a Factur-X invoice needs.
  #[serde(default, deserialize_with = "null_default")]
  pub xmp: Vec<XmpSchema>,
}

/// A namespace written into the XMP packet, with the schema description PDF/A
/// requires for it.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct XmpSchema {
  /// Human-readable name, e.g. `Factur-X PDF/A Extension`.
  pub name: String,
  /// Namespace prefix the properties are written under, e.g. `fx`.
  pub prefix: String,
  /// Namespace URI.
  pub namespace: String,
  /// Properties written under the namespace. Each is written as a value and
  /// described in the schema, so the two cannot drift apart.
  pub properties: Vec<XmpProperty>,
}

/// A property of an [`XmpSchema`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct XmpProperty {
  /// Property name, e.g. `DocumentFileName`.
  pub name: String,
  /// Property value.
  pub value: String,
  /// What the property means. PDF/A requires one.
  pub description: String,
}

impl XmpSchema {
  /// Rejects a schema whose names the XMP writer would write into broken XML.
  fn validate(&self) -> Result<(), PdfError> {
    if !is_xml_name(&self.prefix) {
      return Err(PdfError::InvalidXmpSchema(self.prefix.clone()));
    }
    if self.namespace.is_empty()
      || self
        .namespace
        .contains(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '&'))
    {
      return Err(PdfError::InvalidXmpSchema(self.namespace.clone()));
    }
    for property in &self.properties {
      if !is_xml_name(&property.name) {
        return Err(PdfError::InvalidXmpSchema(property.name.clone()));
      }
    }
    Ok(())
  }
}

fn is_xml_name(name: &str) -> bool {
  let mut chars = name.chars();

  chars
    .next()
    .is_some_and(|first| first.is_alphabetic() || first == '_')
    && chars.all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A timestamp for [`PdfMetadata::creation_date`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfDate {
  /// Full year, e.g. 2026.
  pub year: u16,
  /// Month `1..=12`.
  pub month: u8,
  /// Day of month `1..=31`.
  pub day: u8,
  /// Hour `0..=23`.
  pub hour: u8,
  /// Minute `0..=59`.
  pub minute: u8,
  /// Second `0..=59`.
  pub second: u8,
  /// What the fields above are ahead of UTC, in minutes: `0` for UTC, `-1439..=1439`. A PDF date
  /// signs the offset on its hour, so `-59..=-1` cannot be written.
  pub utc_offset_minutes: i16,
}

impl PdfMetadata {
  /// The metadata the writer writes, in document language `lang`, after checking
  /// the custom schemas can be written.
  pub(crate) fn metadata(&self, lang: Option<Lang>) -> Result<Metadata, PdfError> {
    let mut result = Metadata::new();

    for schema in &self.xmp {
      schema.validate()?;
    }
    if let Some(title) = &self.title {
      result = result.title(title.clone());
    }
    if let Some(description) = &self.description {
      result = result.description(description.clone());
    }
    if !self.authors.is_empty() {
      result = result.authors(self.authors.clone());
    }
    if !self.keywords.is_empty() {
      result = result.keywords(self.keywords.clone());
    }
    if let Some(creator) = &self.creator {
      result = result.creator(creator.clone());
    }
    if let Some(lang) = lang {
      result = result.language(lang.as_str().to_string());
    }
    if let Some(date) = self.creation_date {
      result = result.creation_date(date.date_time());
    }
    if !self.xmp.is_empty() {
      result = result.custom_schemas(self.xmp.clone());
    }
    Ok(result)
  }
}

fn attachment_bytes<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<u8>, D::Error> {
  #[derive(Deserialize)]
  #[serde(untagged)]
  enum Data {
    Bytes(serde_bytes::ByteBuf),
    Text(String),
  }
  Ok(match Data::deserialize(input)? {
    Data::Bytes(bytes) => bytes.into_vec(),
    Data::Text(text) => text.into_bytes(),
  })
}

fn null_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
  input: D,
) -> Result<T, D::Error> {
  Ok(Option::<T>::deserialize(input)?.unwrap_or_default())
}

fn creation_date<'de, D: Deserializer<'de>>(input: D) -> Result<Option<PdfDate>, D::Error> {
  date(input, "creationDate")
}

fn modification_date<'de, D: Deserializer<'de>>(input: D) -> Result<Option<PdfDate>, D::Error> {
  date(input, "modificationDate")
}

fn date<'de, D: Deserializer<'de>>(input: D, name: &str) -> Result<Option<PdfDate>, D::Error> {
  Option::<String>::deserialize(input)?
    .map(|value| {
      PdfDate::parse(&value).ok_or_else(|| {
        de::Error::custom(format!(
          "invalid {name}: expected YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS[.sss][Z|±HH:MM]"
        ))
      })
    })
    .transpose()
}

impl PdfDate {
  pub(crate) fn date_time(self) -> DateTime {
    DateTime::new(self.year)
      .month(self.month)
      .day(self.day)
      .hour(self.hour)
      .minute(self.minute)
      .second(self.second)
      .utc_offset_hour((self.utc_offset_minutes / 60) as i8)
      .utc_offset_minute((self.utc_offset_minutes % 60).unsigned_abs() as u8)
  }
}

/// A page margin.
#[derive(Clone, Copy, Default)]
pub enum PageMargin {
  /// A length in px.
  Px(f32),
  /// The space a side's band takes, at least [`PageOptions::DEFAULT_MARGIN`] on an axis longer
  /// than an inch and zero otherwise.
  #[default]
  Auto,
}

impl PageMargin {
  /// `axis` is the paper's length along the side's own axis: a page narrower
  /// or shorter than an inch keeps nothing back for a margin there.
  fn resolve(self, axis: f32, band_height: Option<f32>) -> f32 {
    match self {
      Self::Px(value) => value,
      Self::Auto if axis <= ONE_IN_PX => 0.0,
      Self::Auto => band_height.map_or(PageOptions::DEFAULT_MARGIN, |height| {
        (height + BAND_EDGE_PADDING).max(PageOptions::DEFAULT_MARGIN)
      }),
    }
  }
}

/// Per-side page margins. The header band draws in the top margin and the
/// footer band in the bottom.
#[derive(Clone, Copy, Default)]
pub struct PageMargins {
  /// Top margin, where the header band draws.
  pub top: PageMargin,
  /// Right margin.
  pub right: PageMargin,
  /// Bottom margin, where the footer band draws.
  pub bottom: PageMargin,
  /// Left margin.
  pub left: PageMargin,
}

impl PageMargins {
  /// [`Default`] in a const context.
  pub const AUTO: Self = Self {
    top: PageMargin::Auto,
    right: PageMargin::Auto,
    bottom: PageMargin::Auto,
    left: PageMargin::Auto,
  };

  /// The same margin on all four sides.
  pub const fn uniform(value: f32) -> Self {
    Self {
      top: PageMargin::Px(value),
      right: PageMargin::Px(value),
      bottom: PageMargin::Px(value),
      left: PageMargin::Px(value),
    }
  }

  /// Whether a band's height can move a margin, which is when an `auto` margin sits under one.
  pub(crate) fn follow_bands(self) -> bool {
    matches!(self.top, PageMargin::Auto) || matches!(self.bottom, PageMargin::Auto)
  }

  /// These margins with each side an `@page` rule sets replaced, its lengths resolving against
  /// `sizing`. A percentage takes `page`'s size on its own axis, as Blink's
  /// `SetUpSpaceBuilderForPageBox` resolves a page box's margins, and `auto` is zero, as Blink's
  /// `ResolveAutoMargins` gives a page box without a `width` or `height`.
  fn overlaid(
    self,
    sides: Rect<Option<Length>>,
    page: &PageOptions,
    sizing: &SizingContext,
  ) -> Self {
    let side = |current: PageMargin, length: Option<Length>, basis: f32| match length {
      None => current,
      Some(Length::Auto) => PageMargin::Px(0.0),
      Some(length) => PageMargin::Px(length.to_px(sizing, basis)),
    };

    Self {
      top: side(self.top, sides.top, page.height),
      right: side(self.right, sides.right, page.width),
      bottom: side(self.bottom, sides.bottom, page.height),
      left: side(self.left, sides.left, page.width),
    }
  }

  /// Margins with every [`PageMargin::Auto`] replaced by the band it sits under.
  pub(crate) fn resolve(
    self,
    size: Size<f32>,
    header: Option<f32>,
    footer: Option<f32>,
  ) -> Rect<f32> {
    Rect {
      top: self.top.resolve(size.height, header),
      right: self.right.resolve(size.width, None),
      bottom: self.bottom.resolve(size.height, footer),
      left: self.left.resolve(size.width, None),
    }
  }
}

/// Paged output geometry: fixed page size with margins. Content lays out at
/// the width inside the margins and flows across as many pages as it needs.
#[derive(Clone, Copy)]
pub struct PageOptions {
  /// Page width in px (A4 at 96 dpi ≈ 794).
  pub width: f32,
  /// Page height in px (A4 at 96 dpi ≈ 1123).
  pub height: f32,
  /// Page margins in px.
  pub margin: PageMargins,
}

/// CSS px (96 dpi) to PDF pt (72 dpi).
pub(crate) const PT_PER_PX: f32 = 1.0 / ONE_PT_IN_PX;

/// The 15pt band inset of Chromium's `print_header_footer_template_page.html`.
pub(crate) const BAND_EDGE_PADDING: f32 = 15.0 * ONE_PT_IN_PX;

/// Presets are portrait with the default margin; chain
/// [`landscape`](Self::landscape) and [`with_margin`](Self::with_margin) to
/// adjust, or fill the fields directly for any other size.
/// The sizes are the page keywords CSS Paged Media defines, portrait as that
/// module writes them.
impl PageOptions {
  /// The margin a page starts with, the centimeter Chromium prints at
  /// (`printing/print_settings.cc`, `MarginType::kDefaultMargins`).
  pub const DEFAULT_MARGIN: f32 = 10.0 * ONE_MM_IN_PX;

  /// ISO A3: 297 × 420 mm.
  pub const A3: Self = Self::preset(297.0 * ONE_MM_IN_PX, 420.0 * ONE_MM_IN_PX);

  /// ISO A4: 210 × 297 mm.
  pub const A4: Self = Self::preset(210.0 * ONE_MM_IN_PX, 297.0 * ONE_MM_IN_PX);

  /// ISO A5: 148 × 210 mm.
  pub const A5: Self = Self::preset(148.0 * ONE_MM_IN_PX, 210.0 * ONE_MM_IN_PX);

  /// ISO B4: 250 × 353 mm.
  pub const B4: Self = Self::preset(250.0 * ONE_MM_IN_PX, 353.0 * ONE_MM_IN_PX);

  /// ISO B5: 176 × 250 mm.
  pub const B5: Self = Self::preset(176.0 * ONE_MM_IN_PX, 250.0 * ONE_MM_IN_PX);

  /// JIS B4: 257 × 364 mm.
  pub const JIS_B4: Self = Self::preset(257.0 * ONE_MM_IN_PX, 364.0 * ONE_MM_IN_PX);

  /// JIS B5: 182 × 257 mm.
  pub const JIS_B5: Self = Self::preset(182.0 * ONE_MM_IN_PX, 257.0 * ONE_MM_IN_PX);

  /// US Ledger: 11 × 17 in.
  pub const LEDGER: Self = Self::preset(11.0 * ONE_IN_PX, 17.0 * ONE_IN_PX);

  /// US Legal: 8.5 × 14 in.
  pub const LEGAL: Self = Self::preset(8.5 * ONE_IN_PX, 14.0 * ONE_IN_PX);

  /// US Letter: 8.5 × 11 in.
  pub const LETTER: Self = Self::preset(8.5 * ONE_IN_PX, 11.0 * ONE_IN_PX);

  const fn preset(width: f32, height: f32) -> Self {
    Self {
      width,
      height,
      margin: PageMargins::AUTO,
    }
  }

  /// Swaps width and height.
  pub const fn landscape(self) -> Self {
    Self {
      width: self.height,
      height: self.width,
      ..self
    }
  }

  /// Replaces the margins with a uniform value.
  pub const fn with_margin(self, margin: f32) -> Self {
    Self {
      margin: PageMargins::uniform(margin),
      ..self
    }
  }

  /// The page size.
  pub(crate) const fn size(&self) -> Size<f32> {
    Size {
      width: self.width,
      height: self.height,
    }
  }

  pub(crate) fn content_size(&self, margin: Rect<f32>) -> Size<f32> {
    Size {
      width: self.width - margin.horizontal(),
      height: self.height - margin.vertical(),
    }
  }

  /// Each kind of page of each name with the `@page` rules of `stylesheet` that match it in
  /// `context` laid over it, as Blink's `StyleForPage` styles a page, CSS winning as Chromium's
  /// `preferCSSPageSize` lets it. Lengths resolve with this page as the viewport, as Blink's
  /// `ViewportSizeChangeScopeForPrinting` sizes it to the default page box.
  pub(crate) fn with_page_rules(
    self,
    stylesheet: &StyleSheet,
    context: &PageContext,
  ) -> PerPage<Self> {
    let viewport = self.viewport();
    let sizing = context.sizing(viewport);

    PerPage::of_names(
      stylesheet.page_names(),
      context.direction(),
      |kind, name| {
        let descriptors = stylesheet.page_descriptors(viewport, kind, name, context);
        let sized = descriptors
          .size
          .map_or(self, |size| self.sized(size, &sizing));
        let page = Self {
          margin: sized.margin.overlaid(descriptors.margin, &sized, &sizing),
          ..sized
        };

        // Blink's `LayoutPageContainer` ignores the author's page style when it leaves no page area.
        if page.has_area() { page } else { self }
      },
    )
  }

  /// Whether the margins leave at least a pixel of page area on each axis, before any band.
  fn has_area(&self) -> bool {
    let area = self.content_size(self.margin.resolve(self.size(), None, None));

    area.width >= 1.0 && area.height >= 1.0
  }

  /// The page at a `size` value, its lengths resolving against `sizing`.
  fn sized(self, size: PageSize, sizing: &SizingContext) -> Self {
    let Size { width, height } = size.resolve(self.size(), sizing);

    Self {
      width,
      height,
      ..self
    }
  }

  /// The page as the viewport an `@page` rule's `@media` and lengths resolve against.
  pub(crate) fn viewport(&self) -> Viewport {
    Viewport::print_page(self.size())
  }
}

/// Inputs for [`crate::measure`], built with [`MeasureOptions::builder`].
#[derive(TypedBuilder)]
pub struct MeasureOptions<'g> {
  /// The viewport to lay out in. Required unless [`Self::page`] is set.
  #[builder(default, setter(strip_option))]
  pub viewport: Option<Viewport>,
  /// The font context.
  pub fonts: &'g Fonts,
  /// The node tree to measure.
  pub node: Node,
  /// CSS stylesheets to apply before layout.
  #[builder(default)]
  pub stylesheet: Arc<StyleSheet>,
  /// Resources fetched externally, keyed by URL.
  #[builder(default)]
  pub images: HashMap<Arc<str>, ImageSource>,
  /// The image `src` each grapheme cluster draws as.
  #[builder(default)]
  pub grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(
    via_mutators(init = Cache::shared()),
    mutators(
      /// Keeps what the render reuses in `cache` instead of [`Cache::shared`].
      pub fn cache(&mut self, cache: Cache) {
        self.cache = cache;
      }
    )
  )]
  pub cache: Cache,
  /// Lays out at the full page width with unbounded height, exactly how
  /// [`crate::render`] measures a header/footer band. Margins do not affect the
  /// result.
  #[builder(default, setter(strip_option))]
  pub page: Option<PageOptions>,
  /// Per-render font fallback chain (family names in order).
  #[builder(default)]
  pub font_families: Option<FontFamily>,
  /// Default BCP-47 language tag applied to the root.
  #[builder(default)]
  pub lang: Option<Lang>,
}

/// A node tree's laid-out size in px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasuredSize {
  /// The layout width.
  pub width: f32,
  /// The laid-out content height.
  pub height: f32,
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use takumi_core::{
    Fonts,
    context::BoxStyle,
    geometry::Rect,
    layout::node::Node,
    style::{PageName, SizingContext, StyleSheet, page_rule::PageContext},
  };

  use super::{PageMargin, PageOptions, PdfError, TakumiError};

  /// The left and right margins of the first three pages `css` gives an A4 page whose root has
  /// the class `root`.
  fn side_margins(css: &str) -> Vec<(f32, f32)> {
    let stylesheet = Arc::new(StyleSheet::parse(css).expect("parses"));
    let page = PageOptions::A4;
    let context = BoxStyle::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(SizingContext::builder().viewport(page.viewport()).build())
      .stylesheet(Arc::clone(&stylesheet))
      .build();
    let roots = Node::container([Node::container([]).with_class_name("root")]);
    let root = PageContext::from_initial_containing_block(&context, &roots);
    let pages = page.with_page_rules(&stylesheet, &root);

    (0..3)
      .map(|index| {
        let page = pages.get(index, &PageName::default());
        let margin = page.margin.resolve(page.size(), None, None);

        (margin.left, margin.right)
      })
      .collect()
  }

  #[test]
  fn a_margin_percentage_takes_the_page_size_on_its_own_axis() {
    let stylesheet =
      StyleSheet::parse("@page { size: 600px 300px; margin: 10% 5% }").expect("parses");
    let page = *PageOptions::A4
      .with_page_rules(&stylesheet, &PageContext::default())
      .first();

    assert_eq!(
      page.margin.resolve(page.size(), None, None),
      Rect {
        top: 30.0,
        right: 30.0,
        bottom: 30.0,
        left: 30.0,
      }
    );
  }

  #[test]
  fn an_rtl_root_makes_the_first_page_a_left_page() {
    const CSS: &str =
      "@page { margin: 0 } @page :left { margin-left: 30px } @page :right { margin-right: 20px }";

    assert_eq!(side_margins(CSS), [(0.0, 20.0), (30.0, 0.0), (0.0, 20.0)]);
    assert_eq!(
      side_margins(&format!("{CSS} .root {{ direction: rtl }}")),
      [(30.0, 0.0), (0.0, 20.0), (30.0, 0.0)]
    );
  }

  #[test]
  fn em_and_var_read_the_root_and_vw_the_page_before_size() {
    let (left, right) = side_margins(
      ".root { font-size: 20px; --right: 2em } @page { size: 400px 300px; margin: 0 var(--right) 0 10vw }",
    )[0];

    assert!((left - PageOptions::A4.width / 10.0).abs() < 0.1, "{left}");
    assert_eq!(right, 40.0);
  }

  #[test]
  fn an_auto_margin_in_an_at_page_rule_is_zero() {
    let stylesheet = StyleSheet::parse("@page { margin: auto }").expect("parses");
    let page = *PageOptions::A4
      .with_page_rules(&stylesheet, &PageContext::default())
      .first();

    assert!(matches!(PageOptions::A4.margin.top, PageMargin::Auto));
    assert_eq!(
      page.margin.resolve(page.size(), Some(50.0), Some(50.0)),
      Rect::default()
    );
  }

  #[test]
  fn a_page_limit_from_layout_reads_as_too_many_pages() {
    assert!(matches!(
      PdfError::from(TakumiError::TooManyPages(20_000)),
      PdfError::TooManyPages(20_000)
    ));
  }

  #[test]
  fn error_messages_read_as_sentences() {
    assert_eq!(
      PdfError::UncoveredCharacters("क (U+0915)".into()).to_string(),
      "No font the text can use draws क (U+0915). Check each font's unicodeRange and the \
       font-family stack, or register a font that draws them."
    );
    assert_eq!(
      PdfError::UnsupportedFilter("blur(2px)".into()).to_string(),
      "A PDF cannot draw filter: blur(2px)"
    );
    assert_eq!(
      PdfError::TooManyPages(20_000).to_string(),
      "The content spans more than 20000 pages. Give it a height that resolves."
    );
  }
}

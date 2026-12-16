//! The PDF bindings' options and the document they read, shared so the napi and wasm bindings
//! render the same bytes from the same input.

mod date;
mod metadata;
pub mod options;

use std::{
  collections::HashMap,
  fmt::{self, Display, Formatter},
  iter::once,
  sync::Arc,
};

use takumi_core::{
  Fonts,
  layout::{inline::GraphemeImages, needs::RenderNeeds, node::Node},
  resources::{cache::Cache, image::ImageSource},
  style::{FontFamily, Lang, StyleSheet},
  viewport::Viewport,
};
use takumi_pdf::{
  Attachment, Band, MeasureOptions, PageOptions, PageRange, PageRules, PdfMetadata, PdfOptions,
  PdfStandard, Tagging, UncoveredText,
};

use crate::{
  FontStore, append_css,
  input::{ListedFonts, decode_images, retain_svg},
  parse_lang,
  source_cache::ParsedSource,
  stylesheet,
};
pub use takumi_pdf::MeasuredSize;

use options::{BandInput, PdfRenderOptions, page_background, resolve_geometry};

/// Why a PDF binding call failed, as the message the binding throws.
#[derive(Debug)]
pub struct Error(String);

impl Error {
  /// An error carrying `message`.
  pub fn new(message: impl Into<String>) -> Self {
    Self(message.into())
  }

  fn from_display(error: impl Display) -> Self {
    Self(error.to_string())
  }
}

impl Display for Error {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl std::error::Error for Error {}

/// A document and its options, its HTML bands parsed and their `<style>` CSS appended.
pub struct Document {
  node: Node,
  options: PdfRenderOptions,
}

/// The layout inputs a render and a measure share.
struct Layout {
  viewport: Option<Viewport>,
  page: Option<PageOptions>,
  images: HashMap<Arc<str>, ImageSource>,
  grapheme_images: GraphemeImages,
  lang: Option<Lang>,
}

/// What every tree of a document lays out with as [`Document::measure`] lays it out.
struct MeasureInputs {
  layout: Layout,
  fonts: Arc<Fonts>,
  stylesheet: Arc<StyleSheet>,
  cache: Cache,
  font_families: Option<FontFamily>,
}

impl MeasureInputs {
  /// The options measuring `node` takes.
  fn options(&self, node: Node) -> MeasureOptions<'_> {
    MeasureOptions {
      viewport: self.layout.viewport,
      fonts: &self.fonts,
      node,
      stylesheet: self.stylesheet.clone(),
      images: self.layout.images.clone(),
      grapheme_images: self.layout.grapheme_images.clone(),
      cache: self.cache.clone(),
      page: self.layout.page,
      font_families: self.font_families.clone(),
      lang: self.layout.lang,
    }
  }
}

impl Document {
  /// The document `main` parsed to, under `options`, with each HTML band parsed by `parse`.
  pub fn read<E>(
    (node, mut document_css): ParsedSource,
    mut options: PdfRenderOptions,
    mut parse: impl FnMut(&str) -> Result<ParsedSource, E>,
  ) -> Result<Self, E> {
    for band in options.bands_mut() {
      if let BandInput::Html(html) = band {
        let (parsed, css) = parse(html)?;

        document_css.extend(css);
        *band = BandInput::Node(Box::new(parsed));
      }
    }

    options.css = append_css(options.css.take(), document_css);

    Ok(Self { node, options })
  }

  /// The document as PDF bytes, drawn with `fonts`.
  pub fn render(self, fonts: &Fonts, cache: &Cache) -> Result<Vec<u8>, Error> {
    let Self { node, options } = self;
    let Layout {
      viewport,
      page,
      images,
      grapheme_images,
      lang,
    } = layout(&options, cache)?;

    takumi_pdf::render(PdfOptions {
      viewport,
      fonts,
      node,
      stylesheet: stylesheet(cache, options.css, Vec::new()).map_err(Error::from_display)?,
      images,
      grapheme_images,
      cache: cache.clone(),
      page,
      page_ranges: options
        .page_ranges
        .map(|ranges| ranges.into_iter().map(PageRange::from).collect()),
      background_color: page_background(options.background_color.as_deref())?,
      header: options.header.map(Band::from).and_then(Band::node),
      footer: options.footer.map(Band::from).and_then(Band::node),
      pages: options.pages.map(PageRules::from).unwrap_or_default(),
      font_families: options.font_families.map(FontFamily::from_names),
      lang,
      metadata: options.metadata.map(PdfMetadata::try_from).transpose()?,
      producer: None,
      outline: options.outline.unwrap_or(false),
      standard: options.pdfa.map(PdfStandard::from).unwrap_or_default(),
      tagged: options.tagged.map(Tagging::from).unwrap_or_default(),
      attachments: options
        .attachments
        .unwrap_or_default()
        .into_iter()
        .map(Attachment::try_from)
        .collect::<Result<_, _>>()?,
      uncovered_text: options
        .uncovered_text
        .map(UncoveredText::from)
        .unwrap_or_default(),
    })
    .map_err(Error::from_display)
  }

  /// The main tree's laid-out size in CSS px.
  pub fn measure(mut self, fonts: &FontStore, cache: &Cache) -> Result<MeasuredSize, Error> {
    let inputs = measure_inputs(&mut self.options, fonts, cache, None)?;

    takumi_pdf::measure(inputs.options(self.node)).map_err(Error::from_display)
  }

  /// The images the document and its bands look up and the pending fonts their text loads.
  pub fn needs(
    mut self,
    fonts: &FontStore,
    cache: &Cache,
    listed: Option<&ListedFonts>,
  ) -> Result<RenderNeeds, Error> {
    retain_svg(&mut self.options.images);

    let inputs = measure_inputs(&mut self.options, fonts, cache, listed)?;
    let bands = self
      .options
      .bands_mut()
      .filter_map(|band| band.node().cloned())
      .collect::<Vec<_>>();

    once(self.node)
      .chain(bands)
      .map(|tree| takumi_pdf::needs(inputs.options(tree)))
      .collect::<Result<RenderNeeds, _>>()
      .map_err(Error::from_display)
  }
}

fn layout(options: &PdfRenderOptions, cache: &Cache) -> Result<Layout, Error> {
  let images = decode_images(cache, options.images.as_deref().unwrap_or_default());
  let (viewport, page) = resolve_geometry(options)?;
  let lang = parse_lang(options.lang.as_deref()).map_err(Error::from_display)?;

  Ok(Layout {
    viewport,
    page,
    images,
    grapheme_images: options.grapheme_images.clone().unwrap_or_default(),
    lang,
  })
}

/// What the document's trees lay out with as `measure` lays them out.
fn measure_inputs(
  options: &mut PdfRenderOptions,
  fonts: &FontStore,
  cache: &Cache,
  listed: Option<&ListedFonts>,
) -> Result<MeasureInputs, Error> {
  Ok(MeasureInputs {
    layout: layout(options, cache)?,
    fonts: fonts.for_needs(&mut options.font_families, listed, &options.font_scope),
    stylesheet: stylesheet(cache, options.css.take(), Vec::new()).map_err(Error::from_display)?,
    cache: cache.clone(),
    font_families: options.font_families.take().map(FontFamily::from_names),
  })
}

//! The PDF bindings' options and the document a job renders to PDF bytes or measures, shared so the
//! napi and wasm bindings render the same bytes from the same input.

mod date;
#[cfg(feature = "wasm")]
mod js;
mod metadata;
mod options;

use std::{
  collections::HashMap,
  fmt::{self, Display, Formatter},
  iter::once,
  sync::Arc,
};

use takumi_core::{
  Fonts,
  diagnostics::{self, Warning},
  layout::{inline::GraphemeImages, needs::RenderNeeds, node::Node},
  resources::{cache::Cache, image::ImageSource as DecodedImage},
  style::{FontFamily, Lang, StyleSheet},
  viewport::Viewport,
};
use takumi_pdf::{
  Attachment, Band, DeflatingPdf, MeasureOptions, MeasuredSize, PageOptions, PageRange, PageRules,
  PdfMetadata, PdfOptions, PdfStandard, Tagging, UncoveredText, Written,
};

use crate::{
  append_css,
  document::{Context, Document, Rendering, nothing_held},
  error_code::{Coded, ErrorCode},
  input::{ImageSource, decode_images},
  job::Inputs,
  parse_lang,
  source_cache::ParsedSource,
  stylesheet,
};

use options::{BandInput, page_background, resolve_geometry};

pub use options::PdfRenderOptions;

/// An option the PDF bindings cannot read, thrown as invalid input.
#[derive(Debug)]
pub(crate) struct InvalidOption(String);

impl Display for InvalidOption {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl Coded for InvalidOption {
  fn code(&self) -> ErrorCode {
    ErrorCode::InvalidInput
  }
}

/// A binding that renders PDFs: a [`Context`] that also parses the HTML of a band.
pub trait PdfContext: Context {
  /// The tree `html` describes and the CSS of its `<style>` elements, cached apart from the main
  /// source so each stays parsed.
  fn parse_band(&self, html: &str) -> Result<ParsedSource, Self::Error>;
}

/// What a PDF document outputs.
#[derive(Clone, Copy)]
pub enum PdfOutput {
  Pdf,
  /// The main tree's laid-out size in CSS px.
  Measure,
}

impl PdfOutput {
  /// The output a binding names `name`.
  pub fn from_name(name: &str) -> Option<Self> {
    match name {
      "pdf" => Some(Self::Pdf),
      "measure" => Some(Self::Measure),
      _ => None,
    }
  }
}

/// What a PDF document rendered.
pub enum PdfRendered {
  Pdf(Vec<u8>),
  Measured(MeasuredSize),
}

/// The layout inputs a render and a measure share.
struct Layout {
  viewport: Option<Viewport>,
  page: Option<PageOptions>,
  images: HashMap<Arc<str>, DecodedImage>,
  grapheme_images: GraphemeImages,
  lang: Option<Lang>,
}

impl Layout {
  fn new(
    options: &PdfRenderOptions,
    images: HashMap<Arc<str>, DecodedImage>,
    grapheme_images: GraphemeImages,
  ) -> Result<Self, Failure> {
    let (viewport, page) = resolve_geometry(options)?;
    let lang = parse_lang(options.lang.as_deref())?;

    Ok(Self {
      viewport,
      page,
      images,
      grapheme_images,
      lang,
    })
  }
}

/// What every tree of a document lays out with as a measure lays it out.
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

/// A document a job renders to PDF bytes or measures.
pub struct PdfDocument<S> {
  source: Option<S>,
  /// The warnings reading the options gave, given again as the document parses.
  warnings: Vec<Warning>,
  /// The tree, with the bands of the options parsed and their CSS appended, and the stylesheet.
  parsed: Option<(Node, Arc<StyleSheet>)>,
  options: PdfRenderOptions,
  output: PdfOutput,
  /// The PDF the last render waits on the host to deflate the streams of.
  held: Option<DeflatingPdf>,
}

impl<S> PdfDocument<S> {
  /// `source` rendered as `output` under `options`, whose reading gave `warnings`.
  pub fn new(
    source: S,
    options: PdfRenderOptions,
    warnings: Vec<Warning>,
    output: PdfOutput,
  ) -> Self {
    Self {
      source: Some(source),
      warnings,
      parsed: None,
      options,
      output,
      held: None,
    }
  }

  /// The images the render provides, taken from its options.
  pub fn take_images(&mut self) -> Vec<ImageSource> {
    self.options.images.take().unwrap_or_default()
  }

  /// The tree and stylesheet, parsed the first time.
  fn parsed<C: PdfContext<Source = S>>(
    &mut self,
    context: &C,
  ) -> Result<(Node, Arc<StyleSheet>), C::Error> {
    if let Some(source) = self.source.take() {
      self.warnings.drain(..).for_each(diagnostics::warn);

      let (node, mut document_css) = context.parse(source)?;

      for band in self.options.bands_mut() {
        if let BandInput::Html(html) = band {
          *band = BandInput::Parsed(Box::new(context.parse_band(html)?));
        }

        if let BandInput::Parsed(parsed) = band {
          document_css.append(&mut parsed.1);
        }
      }

      let css = append_css(self.options.css.take(), document_css);
      let sheet = stylesheet(context.cache(), css).map_err(C::fail)?;

      self.parsed = Some((node, sheet));
    }

    let Some((node, sheet)) = &self.parsed else {
      return Err(C::error(
        ErrorCode::Internal,
        "this job already used its source".to_owned(),
      ));
    };

    Ok((node.clone(), Arc::clone(sheet)))
  }

  /// What every tree of the document lays out with under `inputs`.
  fn measure_inputs(
    &self,
    cache: &Cache,
    stylesheet: Arc<StyleSheet>,
    inputs: &Inputs<'_>,
    images: HashMap<Arc<str>, DecodedImage>,
  ) -> Result<MeasureInputs, Failure> {
    Ok(MeasureInputs {
      layout: Layout::new(&self.options, images, inputs.grapheme_images.clone())?,
      fonts: Arc::clone(&inputs.fonts),
      stylesheet,
      cache: cache.clone(),
      font_families: inputs.font_families.clone().map(FontFamily::from_names),
    })
  }

  /// The document as PDF bytes, drawn under `inputs` with `stylesheet`, once the host deflates
  /// what it waits on.
  fn render_pdf(
    &mut self,
    cache: &Cache,
    node: Node,
    stylesheet: Arc<StyleSheet>,
    inputs: Inputs<'_>,
    images: HashMap<Arc<str>, DecodedImage>,
  ) -> Result<Written, Failure> {
    let Layout {
      viewport,
      page,
      images,
      grapheme_images,
      lang,
    } = Layout::new(&self.options, images, inputs.grapheme_images)?;
    let options = &mut self.options;

    Ok(takumi_pdf::render_deflating(PdfOptions {
      viewport,
      fonts: &inputs.fonts,
      node,
      stylesheet,
      images,
      grapheme_images,
      cache: cache.clone(),
      page,
      page_ranges: options
        .page_ranges
        .take()
        .map(|ranges| ranges.into_iter().map(PageRange::from).collect()),
      background_color: page_background(options.background_color.as_deref())?,
      header: options.header.take().map(Band::from).and_then(Band::node),
      footer: options.footer.take().map(Band::from).and_then(Band::node),
      pages: options
        .pages
        .take()
        .map(PageRules::from)
        .unwrap_or_default(),
      font_families: inputs.font_families.map(FontFamily::from_names),
      lang,
      metadata: options
        .metadata
        .take()
        .map(PdfMetadata::try_from)
        .transpose()?,
      producer: None,
      outline: options.outline.unwrap_or(false),
      standard: options
        .pdfa
        .take()
        .map(PdfStandard::from)
        .unwrap_or_default(),
      tagged: options.tagged.take().map(Tagging::from).unwrap_or_default(),
      attachments: options
        .attachments
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(Attachment::try_from)
        .collect::<Result<_, _>>()?,
      uncovered_text: options
        .uncovered_text
        .take()
        .map(UncoveredText::from)
        .unwrap_or_default(),
    })?)
  }
}

impl<S> PdfDocument<S> {
  /// The PDF `written` holds, or the data it waits on the host to deflate, holding the rest.
  fn rendering(&mut self, written: Written) -> Rendering<PdfRendered> {
    match written {
      Written::Pdf(pdf) => Rendering::Output(PdfRendered::Pdf(pdf)),
      Written::Deflating(mut pdf) => {
        let data = pdf.take_needs();

        self.held = Some(pdf);
        Rendering::Deflate(data)
      }
    }
  }
}

/// Why a read or render failed, with the code its binding throws it with.
struct Failure(ErrorCode, String);

impl<E: Coded + Display> From<E> for Failure {
  fn from(error: E) -> Self {
    Self(error.code(), error.to_string())
  }
}

impl Failure {
  /// The failure as the binding of `C` throws it.
  fn thrown<C: Context>(self) -> C::Error {
    C::error(self.0, self.1)
  }
}

impl<C: PdfContext> Document<C> for PdfDocument<C::Source> {
  type Output = PdfRendered;

  fn read(&mut self, context: &C, inputs: Inputs<'_>) -> Result<RenderNeeds, C::Error> {
    let (node, sheet) = self.parsed(context)?;
    let images = decode_images(
      context.cache(),
      inputs.images.iter().filter(|image| image.is_svg()),
    );
    let measured = self
      .measure_inputs(context.cache(), sheet, &inputs, images)
      .map_err(Failure::thrown::<C>)?;
    let bands = self
      .options
      .bands_mut()
      .filter_map(|band| band.node().cloned())
      .collect::<Vec<_>>();

    once(node)
      .chain(bands)
      .map(|tree| takumi_pdf::needs(measured.options(tree)))
      .collect::<Result<RenderNeeds, _>>()
      .map_err(C::fail)
  }

  fn render(
    &mut self,
    context: &C,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<PdfRendered>, C::Error> {
    let (node, sheet) = self.parsed(context)?;
    let images = decode_images(context.cache(), inputs.images);

    match self.output {
      PdfOutput::Measure => {
        let measured = self
          .measure_inputs(context.cache(), sheet, &inputs, images)
          .map_err(Failure::thrown::<C>)?;

        takumi_pdf::measure(measured.options(node))
          .map(|measured| Rendering::Output(PdfRendered::Measured(measured)))
          .map_err(C::fail)
      }
      PdfOutput::Pdf => self
        .render_pdf(context.cache(), node, sheet, inputs, images)
        .map(|written| self.rendering(written))
        .map_err(Failure::thrown::<C>),
    }
  }

  fn finish(&mut self, streams: Vec<Vec<u8>>) -> Result<Rendering<PdfRendered>, C::Error> {
    let held = self.held.take().ok_or_else(nothing_held::<C>)?;

    Ok(self.rendering(held.finish(streams).map_err(C::fail)?))
  }
}

//! The options and documents of the bindings that render PDFs.

mod metadata;
mod options;

use std::iter::once;

pub use options::PdfRenderOptions;
use options::{PageOverrideInput, page_background};
use takumi_core::{
  Fonts,
  diagnostics::Warnings,
  layout::{needs::RenderNeeds, node::Node},
  resources::cache::Cache,
  style::FontFamily,
};
use takumi_pdf::{
  Attachment, MeasureOptions, PageOverride, PageRange, PageRules, PdfMetadata, PdfOptions,
  PdfStandard, Tagging, UncoveredText,
};
pub use takumi_pdf::{Band, MeasuredSize, RenderedPdf};

use crate::{
  append_css,
  input::{decode_images, retain_svg},
  parse_lang,
  source_cache::ParsedSource,
  stylesheet,
};

/// A document with its bands read and the CSS of every HTML source appended to its options.
pub struct Document<B> {
  node: Node,
  header: Option<Node>,
  footer: Option<Node>,
  pages: PageRules,
  options: PdfRenderOptions<B>,
}

impl<B> Document<B> {
  /// `source` under `options`, with each band as `read` reads it and the CSS it brings.
  pub fn read<E>(
    (node, mut document_css): ParsedSource,
    mut options: PdfRenderOptions<B>,
    mut read: impl FnMut(&B) -> Result<(Band, Vec<String>), E>,
  ) -> Result<Self, E> {
    let mut band = |input: &Option<B>| -> Result<Option<Band>, E> {
      let Some(input) = input else {
        return Ok(None);
      };
      let (band, css) = read(input)?;

      document_css.extend(css);

      Ok(Some(band))
    };
    let header = band(&options.header)?.and_then(Band::node);
    let footer = band(&options.footer)?.and_then(Band::node);
    let mut pages = PageRules::default();

    if let Some(rules) = &options.pages {
      let mut rule = |rule: &Option<PageOverrideInput<B>>| -> Result<PageOverride, E> {
        let Some(rule) = rule else {
          return Ok(PageOverride::default());
        };

        Ok(PageOverride {
          header: band(&rule.header)?,
          footer: band(&rule.footer)?,
        })
      };

      pages = PageRules {
        first: rule(&rules.first)?,
        last: rule(&rules.last)?,
        odd: rule(&rules.odd)?,
        even: rule(&rules.even)?,
      };
    }

    options.css = append_css(options.css.take(), document_css);

    Ok(Self {
      node,
      header,
      footer,
      pages,
      options,
    })
  }

  /// The document ready for the PDF writer.
  fn into_options<'f>(
    self,
    fonts: &'f Fonts,
    cache: &Cache,
    warnings: &Warnings,
  ) -> Result<PdfOptions<'f>, String> {
    let options = self.options;
    let (viewport, page) = options.geometry()?;

    Ok(PdfOptions {
      viewport,
      fonts,
      node: self.node,
      stylesheet: stylesheet(warnings, cache, options.css, Vec::new())
        .map_err(|error| error.to_string())?,
      images: decode_images(warnings, cache, &options.images.unwrap_or_default()),
      grapheme_images: options.grapheme_images.unwrap_or_default(),
      cache: cache.clone(),
      page,
      page_ranges: options
        .page_ranges
        .map(|ranges| ranges.into_iter().map(PageRange::from).collect()),
      background_color: page_background(options.background_color.as_deref())?,
      header: self.header,
      footer: self.footer,
      pages: self.pages,
      font_families: options.font_families.map(FontFamily::from_names),
      lang: parse_lang(options.lang.as_deref()).map_err(|error| error.to_string())?,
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
  }

  /// The document as PDF bytes, drawn with `fonts`.
  pub fn render(
    self,
    fonts: &Fonts,
    cache: &Cache,
    warnings: &Warnings,
  ) -> Result<Vec<u8>, String> {
    takumi_pdf::render(self.into_options(fonts, cache, warnings)?, warnings)
      .map_err(|error| error.to_string())
  }

  /// The PDF and its layout from the same render.
  pub fn render_document(
    self,
    fonts: &Fonts,
    cache: &Cache,
    warnings: &Warnings,
  ) -> Result<RenderedPdf, String> {
    takumi_pdf::render_document(self.into_options(fonts, cache, warnings)?, warnings)
      .map_err(|error| error.to_string())
  }

  /// The main tree's laid-out size in CSS px.
  pub fn measure(
    self,
    fonts: &Fonts,
    cache: &Cache,
    warnings: &Warnings,
  ) -> Result<MeasuredSize, String> {
    let options = measure_options(self.node, self.options, fonts, cache, warnings)?;

    takumi_pdf::measure(options, warnings).map_err(|error| error.to_string())
  }

  /// The images the document and its bands look up, and the pending fonts their text loads.
  pub fn needs(
    mut self,
    fonts: &Fonts,
    cache: &Cache,
    warnings: &Warnings,
  ) -> Result<RenderNeeds, String> {
    retain_svg(&mut self.options.images);

    let PageRules {
      first,
      last,
      odd,
      even,
    } = self.pages;
    let bands = [first, last, odd, even]
      .into_iter()
      .flat_map(|rule| [rule.header, rule.footer])
      .flatten()
      .filter_map(Band::node);
    let trees = self.header.into_iter().chain(self.footer).chain(bands);
    let main = measure_options(self.node, self.options, fonts, cache, warnings)?;
    let bands = trees
      .map(|node| MeasureOptions {
        node,
        viewport: main.viewport,
        fonts: main.fonts,
        stylesheet: main.stylesheet.clone(),
        images: main.images.clone(),
        grapheme_images: main.grapheme_images.clone(),
        cache: main.cache.clone(),
        page: main.page,
        font_families: main.font_families.clone(),
        lang: main.lang,
      })
      .collect::<Vec<_>>();

    once(main)
      .chain(bands)
      .map(|options| takumi_pdf::needs(options, warnings))
      .collect::<Result<RenderNeeds, _>>()
      .map_err(|error| error.to_string())
  }
}

/// What `node` lays out with when it is measured alone.
fn measure_options<'g, B>(
  node: Node,
  options: PdfRenderOptions<B>,
  fonts: &'g Fonts,
  cache: &Cache,
  warnings: &Warnings,
) -> Result<MeasureOptions<'g>, String> {
  let (viewport, page) = options.geometry()?;

  Ok(MeasureOptions {
    viewport,
    fonts,
    node,
    stylesheet: stylesheet(warnings, cache, options.css, Vec::new())
      .map_err(|error| error.to_string())?,
    images: decode_images(warnings, cache, &options.images.unwrap_or_default()),
    grapheme_images: options.grapheme_images.unwrap_or_default(),
    cache: cache.clone(),
    page,
    font_families: options.font_families.map(FontFamily::from_names),
    lang: parse_lang(options.lang.as_deref()).map_err(|error| error.to_string())?,
  })
}

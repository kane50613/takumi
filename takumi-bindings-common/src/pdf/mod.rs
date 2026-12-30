//! The options and documents of the bindings that render PDFs.

mod metadata;
mod options;
#[cfg(feature = "wasm")]
pub mod wasm;

use std::iter::once;

pub use options::PdfRenderOptions;
use options::{PageOverrideInput, page_background};
use takumi_core::{
  Fonts, RenderOptions,
  diagnostics::Warnings,
  layout::{needs::RenderNeeds, node::Node},
  resources::cache::Cache,
  style::FontFamily,
};
pub use takumi_pdf::{Band, MeasuredSize, RenderedPdf};
use takumi_pdf::{
  PageOptions, PageOverride, PageRange, PageRules, PdfOptions, PdfStandard, Tagging, UncoveredText,
};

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
    let mut options = self.options;
    let (document, page) = page_document(self.node, &mut options, fonts, cache, warnings)?;

    Ok(PdfOptions {
      document,
      page,
      page_ranges: options
        .page_ranges
        .map(|ranges| ranges.into_iter().map(PageRange::from).collect()),
      background_color: page_background(options.background_color.as_deref())?,
      header: self.header,
      footer: self.footer,
      pages: self.pages,
      metadata: options.metadata,
      producer: None,
      outline: options.outline.unwrap_or(false),
      standard: options.pdfa.map(PdfStandard::from).unwrap_or_default(),
      tagged: options.tagged.map(Tagging::from).unwrap_or_default(),
      attachments: options.attachments.unwrap_or_default(),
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
    mut self,
    fonts: &Fonts,
    cache: &Cache,
    warnings: &Warnings,
  ) -> Result<MeasuredSize, String> {
    let (document, page) = page_document(self.node, &mut self.options, fonts, cache, warnings)?;

    takumi_pdf::measure(document, page, warnings).map_err(|error| error.to_string())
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
    let trees = once(self.node)
      .chain(self.header)
      .chain(self.footer)
      .chain(bands);
    let (document, page) =
      page_document(Node::default(), &mut self.options, fonts, cache, warnings)?;

    Ok(
      trees
        .map(|node| {
          let mut tree = document.clone();

          tree.node = node;
          takumi_pdf::needs(tree, page, warnings)
        })
        .collect(),
    )
  }
}

/// `node` under `options`, and the pages it goes on unless it renders at its viewport.
fn page_document<'g, B>(
  node: Node,
  options: &mut PdfRenderOptions<B>,
  fonts: &'g Fonts,
  cache: &Cache,
  warnings: &Warnings,
) -> Result<(RenderOptions<'g>, Option<PageOptions>), String> {
  let (viewport, page) = options.geometry()?;
  let stylesheet = stylesheet(warnings, cache, options.css.take(), Vec::new())
    .map_err(|error| error.to_string())?;
  let document = RenderOptions::builder()
    .viewport(viewport)
    .fonts(fonts)
    .node(node)
    .stylesheet(stylesheet)
    .images(decode_images(
      warnings,
      cache,
      &options.images.take().unwrap_or_default(),
    ))
    .grapheme_images(options.grapheme_images.take().unwrap_or_default())
    .cache(cache.clone())
    .font_families(options.font_families.take().map(FontFamily::from_names))
    .lang(parse_lang(options.lang.as_deref()).map_err(|error| error.to_string())?)
    .build();

  Ok((document, page))
}

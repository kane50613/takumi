//! A command reads its files and resolves resources for the target medium before rendering.
use std::{collections::HashMap, error::Error, path::PathBuf, sync::Arc};

use takumi::prelude::{Fonts, ImageSource, RenderNeeds, Viewport};
use takumi_core::paint_tree::paint_tree_needs;
use takumi_pdf::{MeasureOptions, PageOptions, needs as pdf_needs};

use crate::{
  document::{Bands, Document, ImageCache},
  input::{InputArgs, OutputArgs},
  logger::{Logger, report},
  stylesheet::StyleSheetLoader,
};

pub(crate) type Images = HashMap<Arc<str>, ImageSource>;

#[derive(clap::Args)]
pub(crate) struct Files {
  #[command(flatten)]
  input: InputArgs,
  #[command(flatten)]
  pub(crate) output: OutputArgs,
}

pub(crate) enum Media {
  Screen(Viewport),
  Print {
    css: Option<String>,
    bands: Bands<PathBuf>,
  },
}

impl Media {
  pub(crate) fn needs(
    &self,
    document: &Document,
    fonts: &Fonts,
  ) -> Result<RenderNeeds, Box<dyn Error>> {
    report(|warnings| {
      Ok(match self {
        Self::Screen(viewport) => paint_tree_needs(
          document.paint_options(*viewport, fonts, Images::new()),
          warnings,
        ),
        Self::Print { .. } => pdf_needs(
          MeasureOptions::builder()
            .fonts(fonts)
            .node(document.node.clone())
            .stylesheet(Arc::clone(&document.stylesheet))
            .page(PageOptions::A4)
            .lang(document.lang)
            .build(),
          warnings,
        )?,
      })
    })
  }
}

pub(crate) struct Loaded {
  pub(crate) document: Document,
  pub(crate) bands: Bands<Document>,
  pub(crate) fonts: Fonts,
  pub(crate) images: Images,
}

impl Files {
  pub(crate) fn run(
    &self,
    mut media: Media,
    deny_warnings: bool,
    is_text: bool,
    render: impl FnOnce(Loaded) -> Result<Vec<u8>, Box<dyn Error>>,
  ) -> Result<(), Box<dyn Error>> {
    let Self { input, output } = self;
    let mut loaded = input.read()?;

    if input.is_stdin() {
      log::info!(target: "takumi::input", "read standard input, {} bytes", loaded.html.len());
    } else {
      log::info!(
        target: "takumi::input",
        "read {}, {} bytes",
        loaded.location,
        loaded.html.len()
      );
    }

    let sandbox = &mut loaded.sandbox;
    let listing = output.list_resources;
    let mut loader = if listing {
      StyleSheetLoader::lenient(sandbox)
    } else {
      StyleSheetLoader::new(sandbox)
    };
    let (css, paths) = match &mut media {
      Media::Screen(_) => (None, [None, None]),
      Media::Print { css, bands } => (css.take(), std::mem::take(bands)),
    };
    let (document, bands) = Document::load(&loaded.html, loaded.location, css, paths, &mut loader)?;
    let report = loader.into_report();

    for url in &report.loaded {
      log::debug!(target: "takumi::stylesheet", "loaded {url}");
    }
    log::info!(target: "takumi::stylesheet", "style sheets loaded: {}", report.loaded.len());

    let mut fonts = input.fonts()?;

    if listing {
      let mut lines: Vec<String> = report
        .loaded
        .iter()
        .map(|url| format!("stylesheet\tallowed\t{url}"))
        .collect();

      // A stylesheet that would not load is a listing line like any other resource.
      for error in report.skipped {
        lines.push(format!(
          "stylesheet\t{}\t{}\t{error}",
          error.listing_status(),
          error.url
        ));
      }
      Logger::listing();

      for each in std::iter::once(&document).chain(bands.iter().flatten()) {
        each.list_resources(&media, &fonts, sandbox, &mut lines)?;
      }

      // `--deny-warnings` writes nothing on a warning, the listing included.
      Logger::deny_warnings(deny_warnings)?;

      for line in lines {
        println!("{line}");
      }

      return Ok(());
    }

    let mut warnings: Vec<_> = report
      .skipped
      .into_iter()
      .map(|error| error.to_string())
      .collect();
    let mut images = ImageCache::default();

    for each in std::iter::once(&document).chain(bands.iter().flatten()) {
      each.load_resources(&media, &mut fonts, &mut images, sandbox, &mut warnings)?;
    }

    for error in warnings {
      log::warn!(target: "takumi::resource", "{error}");
    }

    let images = images.into_images();

    log::info!(target: "takumi::resource", "images loaded: {}", images.len());

    let rendered = render(Loaded {
      document,
      bands,
      fonts,
      images,
    })?;
    log::info!(target: "takumi::render", "rendered {} bytes", rendered.len());
    Logger::deny_warnings(deny_warnings)?;
    output.write(&rendered, is_text)
  }
}

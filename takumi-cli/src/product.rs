//! A command reads its files and resolves resources for the target medium before rendering.
use std::{collections::HashMap, error::Error, path::PathBuf, sync::Arc};

use takumi::prelude::{Fonts, ImageSource, RenderNeeds, Viewport};
use takumi_core::{layout::tree::Boxes, paint_tree::paint_tree_needs};
use takumi_pdf::{PageOptions, PrintPrep, needs as pdf_needs};

use crate::{
  document::{Bands, BuiltTree, Document, ImageCache},
  input::{Input, InputArgs, OutputArgs},
  logger::{Logger, report},
  stylesheet::StyleSheetLoader,
};

pub(crate) type Images = HashMap<Arc<str>, ImageSource>;

#[derive(clap::Args)]
pub(crate) struct Files {
  #[command(flatten)]
  pub(crate) input: InputArgs,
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
  pub(crate) fn needs(&self, document: &Document, fonts: &Fonts) -> RenderNeeds {
    match self {
      Self::Screen(viewport) => report(
        document.render_options(*viewport, fonts, Images::new()),
        paint_tree_needs,
      ),
      Self::Print { .. } => {
        let mut options = document.render_options(Viewport::default(), fonts, Images::new());

        options.lang = document.lang;
        report(options, |options| pdf_needs(options, Some(PageOptions::A4)))
      }
    }
  }
}

pub(crate) struct Loaded {
  pub(crate) document: Document,
  pub(crate) bands: Bands<Document>,
  pub(crate) fonts: Fonts,
  pub(crate) images: Images,
  pub(crate) screen: Option<BuiltTree<Boxes>>,
  pub(crate) print: Option<BuiltTree<PrintPrep>>,
}

/// The rendered bytes of a command and the optional summary detail (dimensions or page count).
pub(crate) struct Rendered {
  pub(crate) bytes: Vec<u8>,
  pub(crate) detail: Option<String>,
}

/// Prints the one-line completion summary to standard error for any output format, unless `-q` is set.
pub(crate) fn report_written(target: &str, detail: Option<&str>, bytes: Option<usize>) {
  if Logger::is_quiet() {
    return;
  }

  let mut parts = Vec::with_capacity(3);
  if let Some(detail) = detail.filter(|detail| !detail.is_empty()) {
    parts.push(detail.to_owned());
  }
  if let Some(bytes) = bytes {
    parts.push(format_bytes(bytes));
  }
  let warnings = Logger::warnings();
  if warnings > 0 {
    parts.push(format!(
      "{warnings} {}",
      if warnings == 1 { "warning" } else { "warnings" }
    ));
  }

  if parts.is_empty() {
    eprintln!("wrote {target}");
  } else {
    eprintln!("wrote {target} ({})", parts.join(", "));
  }
}

fn format_bytes(bytes: usize) -> String {
  const KB: f64 = 1024.0;
  const MB: f64 = 1024.0 * 1024.0;
  let value = bytes as f64;
  if value < KB {
    format!("{bytes} B")
  } else if value < MB {
    format!("{:.1} KB", value / KB)
  } else {
    format!("{:.2} MB", value / MB)
  }
}

impl Files {
  fn load_for(
    &self,
    make_media: impl FnOnce(&Input) -> Media,
    deny_warnings: bool,
  ) -> Result<Option<(Loaded, Media)>, Box<dyn Error>> {
    let Self { input, output } = self;
    let loaded = input.read()?;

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

    let mut media = make_media(&loaded);
    let sandbox = &loaded.sandbox;
    let listing = output.list_resources;
    let mut loader = if listing {
      StyleSheetLoader::lenient(sandbox)
    } else {
      StyleSheetLoader::new(sandbox)
    };
    let is_remote = matches!(loaded.location.scheme(), "http" | "https");
    let (css, paths) = match &mut media {
      Media::Screen(_) => (None, [None, None]),
      Media::Print { css, bands } => (css.take(), std::mem::take(bands)),
    };
    let (document, bands) = Document::load(
      &loaded.html,
      loaded.location,
      css,
      paths,
      &loaded.extra_css,
      &mut loader,
    )?;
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

      Logger::deny_warnings(deny_warnings)?;

      for line in lines {
        println!("{line}");
      }

      return Ok(None);
    }

    let mut warnings: Vec<_> = report
      .skipped
      .into_iter()
      .map(|error| error.to_string())
      .collect();
    if is_remote && document.is_script_only() {
      warnings.push(
        "this page builds its content with JavaScript, which takumi does not run, so the picture is empty"
          .to_owned(),
      );
    }
    let mut images = ImageCache::default();

    let (screen, print) = match &media {
      Media::Screen(viewport) => (
        Some(document.load_screen_resources(
          *viewport,
          &mut fonts,
          &mut images,
          sandbox,
          &mut warnings,
        )?),
        None,
      ),
      Media::Print { .. } => {
        let mut print =
          Some(document.load_print_resources(&mut fonts, &mut images, sandbox, &mut warnings)?);
        for band in bands.iter().flatten() {
          let images_before = images.len();
          let loaded_fonts =
            band.load_resources(&media, &mut fonts, &mut images, sandbox, &mut warnings)?;
          if loaded_fonts || images.len() != images_before {
            print = None;
          }
        }
        (None, print)
      }
    };

    for error in warnings {
      log::warn!(target: "takumi::resource", "{error}");
    }

    let images = images.into_images();

    log::info!(target: "takumi::resource", "images loaded: {}", images.len());

    Ok(Some((
      Loaded {
        document,
        bands,
        fonts,
        images,
        screen,
        print,
      },
      media,
    )))
  }

  pub(crate) fn run(
    &self,
    make_media: impl FnOnce(&Input) -> Media,
    deny_warnings: bool,
    is_text: bool,
    default_stdout: bool,
    render: impl FnOnce(Loaded, &Media) -> Result<Rendered, Box<dyn Error>>,
  ) -> Result<(), Box<dyn Error>> {
    let Some((loaded, media)) = self.load_for(make_media, deny_warnings)? else {
      return Ok(());
    };
    let rendered = render(loaded, &media)?;
    log::info!(target: "takumi::render", "rendered {} bytes", rendered.bytes.len());
    Logger::deny_warnings(deny_warnings)?;
    self
      .output
      .write(&rendered.bytes, is_text, default_stdout)?;
    if let Some(path) = self.output.file_path() {
      report_written(
        &path.display().to_string(),
        rendered.detail.as_deref(),
        Some(rendered.bytes.len()),
      );
    }
    Ok(())
  }

  /// Loads resources like [`Files::run`] and hands the output target directly to a streaming
  /// encoder (animated images, `ffmpeg` video, or paged images).
  pub(crate) fn run_streaming(
    &self,
    make_media: impl FnOnce(&Input) -> Media,
    deny_warnings: bool,
    render: impl FnOnce(Loaded, &Media, &OutputArgs) -> Result<(), Box<dyn Error>>,
  ) -> Result<(), Box<dyn Error>> {
    let Some((loaded, media)) = self.load_for(make_media, deny_warnings)? else {
      return Ok(());
    };

    render(loaded, &media, &self.output)
  }
}

#[cfg(test)]
mod tests {
  use super::format_bytes;

  #[test]
  fn formats_human_readable_byte_sizes() {
    assert_eq!(format_bytes(0), "0 B");
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(1024), "1.0 KB");
    assert_eq!(format_bytes(87_142), "85.1 KB");
    assert_eq!(format_bytes(25_805), "25.2 KB");
    assert_eq!(format_bytes(1024 * 1024), "1.00 MB");
  }
}

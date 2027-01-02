//! PDF rendering options and execution for `takumi <input> -o <output.pdf>`.

use std::{
  collections::BTreeSet,
  error::Error,
  fs,
  path::{Path, PathBuf},
};

use clap::ValueEnum;
use cssparser::{Parser, Token};
use rayon::prelude::*;
use takumi::{
  prelude::{
    AbsoluteColor, Bitmap, Color, ColorInput, FromCssStr, OutputFormat, PageName, StyleSheet,
    Viewport,
    page_rule::{PageContext, PageKind},
  },
  unstable::{raster::PageCanvas, svg::PageSvg},
  write_image,
};
use takumi_core::{Cache, diagnostics::Warnings, geometry::Size};
use takumi_pdf::{
  Attachment, AttachmentRelationship, PageLayer, PageOptions, PageRange, PageSceneSink,
  PageScenesError, PdfDate, PdfError, PdfMetadata, PdfOptions, PdfStandard, PrintPrep, Tagging,
  UncoveredText, render_document_with, render_page_scenes,
};

use crate::{
  animation::timeline::settled_time_for_boxes,
  document::{BuiltTree, Document},
  image::{ImageFormat, warn_uncovered_characters},
  input::{PagePattern, StagedOutput, UsageError},
  logger::Logger,
  product::{Files, Loaded, Media, Rendered, report_written},
};

#[derive(clap::Args)]
pub(crate) struct PdfFlags {
  /// The CSS `size` of each page, such as `A4`, `A1`, or `letter landscape`. Defaults to A4.
  #[arg(long, value_name = "SIZE")]
  page: Option<String>,

  /// The CSS `margin` of each page, such as `20mm` or `1in 0.75in`. Defaults to 1cm.
  #[arg(long, value_name = "MARGIN")]
  margin: Option<String>,

  /// The pages to keep, such as `1-3,8` or `5-`. Page numbers still count every page.
  #[arg(long, value_name = "RANGES", value_parser = parse_page_ranges)]
  pages: Option<PageRanges>,

  /// A CSS color to fill every page with, margins included.
  #[arg(long, value_name = "COLOR", value_parser = parse_color)]
  background: Option<Color>,

  /// The document title the PDF viewer shows, over the document's `<title>`.
  #[arg(long)]
  title: Option<String>,

  /// An author of the document, over its `<meta name="author">`. Repeat it for more.
  #[arg(long = "author", value_name = "NAME")]
  authors: Vec<String>,

  /// Adds bookmarks for the document's `h1` to `h6` headings.
  #[arg(long)]
  outline: bool,

  /// What a character no font draws turns into.
  #[arg(long, value_name = "MODE", value_enum, default_value_t = UncoveredTextArg::Error)]
  uncovered_text: UncoveredTextArg,

  /// An HTML file drawn in the top margin of every page.
  #[arg(long, value_name = "FILE")]
  header: Option<PathBuf>,

  /// An HTML file drawn in the bottom margin of every page, as `--header` is in the top one.
  #[arg(long, value_name = "FILE")]
  footer: Option<PathBuf>,

  /// A standard the PDF must conform to. Repeat it to pair PDF/A with PDF/UA.
  #[arg(long = "standard", value_name = "STANDARD")]
  standards: Vec<Standard>,

  /// Leaves out the tags that describe the document's structure to screen readers.
  #[arg(long)]
  no_tagged: bool,

  /// A file to attach, such as an invoice's XML. Repeat it for more.
  #[arg(
    long = "attach",
    value_name = "FILE[;KEY=VALUE]",
    value_parser = parse_attachment,
    value_hint = clap::ValueHint::FilePath,
  )]
  attachments: Vec<AttachmentArg>,

  /// When the document was created, as `2026-08-06` or `2026-08-06T10:00:00Z`.
  #[arg(long, value_name = "DATE", value_parser = parse_date)]
  creation_date: Option<PdfDate>,
}

/// What `--standard` takes, by the names the JavaScript `pdfa` and `tagged` options use.
#[derive(Clone, Copy, clap::ValueEnum)]
enum Standard {
  #[value(name = "2a")]
  A2a,
  #[value(name = "2b")]
  A2b,
  #[value(name = "2u")]
  A2u,
  #[value(name = "3a")]
  A3a,
  #[value(name = "3b")]
  A3b,
  #[value(name = "3u")]
  A3u,
  #[value(name = "4")]
  A4,
  #[value(name = "4f")]
  A4f,
  Ua1,
  Ua2,
}

/// One `--attach`, its file not yet read.
#[derive(Clone)]
struct AttachmentArg {
  path: PathBuf,
  attachment: Attachment,
}

#[derive(Clone, Copy, ValueEnum)]
enum UncoveredTextArg {
  /// Fail the render, naming the characters.
  Error,
  /// Draw the font's glyph 0, most often an empty box.
  Placeholder,
  /// Draw nothing, and keep the character's space.
  Blank,
}

impl From<UncoveredTextArg> for UncoveredText {
  fn from(value: UncoveredTextArg) -> Self {
    match value {
      UncoveredTextArg::Error => Self::Error,
      UncoveredTextArg::Placeholder => Self::Placeholder,
      UncoveredTextArg::Blank => Self::Blank,
    }
  }
}

/// Options for rendering paginated sheets as images (`-o page-%d.png`).
pub(crate) struct PageImageOptions {
  pub(crate) pattern: PagePattern,
  pub(crate) format: ImageFormat,
  pub(crate) dpr: f32,
  pub(crate) quality: Option<u8>,
  pub(crate) at_ms: Option<u64>,
}

/// The `--pages` spans, in a type clap can hold.
#[derive(Clone)]
struct PageRanges(Vec<PageRange>);

impl PdfFlags {
  fn page_css(&self) -> Result<Option<String>, UsageError> {
    let declarations: Vec<String> = [("size", &self.page), ("margin", &self.margin)]
      .into_iter()
      .filter_map(|(property, value)| {
        value.as_ref().map(|value| {
          let iso = (property == "size").then(|| iso_page_size(value)).flatten();

          check_page_declaration(property, iso.as_deref().unwrap_or(value))
        })
      })
      .collect::<Result<_, _>>()
      .map_err(UsageError)?;

    Ok((!declarations.is_empty()).then(|| format!("@page {{ {} }}", declarations.join("; "))))
  }

  pub(crate) fn run(
    mut self,
    files: Files,
    at_ms: Option<u64>,
    deny_warnings: bool,
  ) -> Result<(), Box<dyn Error>> {
    let page_css = self.page_css()?;
    let (standard, tagged) = self.conformance().map_err(UsageError)?;
    let bands = [self.header.take(), self.footer.take()];

    files.run(
      |_| Media::Print {
        css: page_css,
        bands,
      },
      deny_warnings,
      false,
      false,
      |loaded, _| self.render(loaded, at_ms, standard, tagged),
    )
  }

  pub(crate) fn run_page_images(
    mut self,
    files: Files,
    image: PageImageOptions,
    deny_warnings: bool,
  ) -> Result<(), Box<dyn Error>> {
    let page_css = self.page_css()?;
    let bands = [self.header.take(), self.footer.take()];

    files.run_streaming(
      |_| Media::Print {
        css: page_css,
        bands,
      },
      deny_warnings,
      |Loaded {
         document,
         bands,
         fonts,
         images,
         print,
         ..
       },
       _,
       _| {
        let [header, footer] = bands.map(|band| band.map(|document| document.node));
        let mut options = PdfOptions::builder()
          .document(document.render_options(Viewport::default(), &fonts, images))
          .page(PageOptions::A4)
          .build();

        options.page_ranges = self.pages.map(|ranges| ranges.0);
        options.background_color = Some(self.background.unwrap_or_else(Color::white));
        options.document.lang = document.lang;
        options.header = header;
        options.footer = footer;
        let prep = prepare_pdf_options(&mut options, print, image.at_ms);

        Logger::deny_warnings(deny_warnings)?;
        drop(StagedOutput::create(&image.pattern.format_path(1))?);

        let warnings = options.document.warnings.clone();
        let cache = options.document.cache.clone();
        let mut sink = PageImageSink {
          pattern: image.pattern,
          output_format: image.format.raster_format(image.quality),
          dpr: image.dpr,
          cache,
          deny_warnings,
          warnings: warnings.clone(),
          batch_max: rayon::current_num_threads().clamp(1, 4),
          current: None,
          pending_bitmaps: Vec::new(),
          pending_bytes: 0,
          staged_files: Vec::new(),
          uncovered: BTreeSet::new(),
          summary: PageSummaryReport::default(),
        };

        let rendered = render_page_scenes(options, prep, &mut sink);
        crate::logger::print(&warnings);
        rendered.map_err(|error| match error {
          PageScenesError::Pdf(err) => Box::new(err) as Box<dyn Error>,
          PageScenesError::Sink(err) => err,
        })?;
        sink.flush_batch()?;
        crate::logger::print(&warnings);
        warn_uncovered_characters(std::mem::take(&mut sink.uncovered));
        Logger::deny_warnings(deny_warnings)?;

        for staged in sink.staged_files {
          staged.commit()?;
        }

        sink.summary.report();
        Ok(())
      },
    )
  }

  /// The PDF/A level and the tagging `--standard` and `--no-tagged` ask for.
  fn conformance(&self) -> Result<(PdfStandard, Tagging), String> {
    let mut archival = None;
    let mut accessibility = None;

    for standard in &self.standards {
      let taken = match standard {
        Standard::Ua1 => accessibility.replace(Tagging::Ua1).is_some(),
        Standard::Ua2 => accessibility.replace(Tagging::Ua2).is_some(),
        level => archival
          .replace(match level {
            Standard::A2a => PdfStandard::A2a,
            Standard::A2b => PdfStandard::A2b,
            Standard::A2u => PdfStandard::A2u,
            Standard::A3a => PdfStandard::A3a,
            Standard::A3b => PdfStandard::A3b,
            Standard::A3u => PdfStandard::A3u,
            Standard::A4 => PdfStandard::A4,
            _ => PdfStandard::A4f,
          })
          .is_some(),
      };

      if taken {
        return Err("`--standard` takes one PDF/A level and one PDF/UA part at most.".into());
      }
    }

    let standard = archival.unwrap_or_default();
    let is_pdf_2 = matches!(standard, PdfStandard::A4 | PdfStandard::A4f);
    let pairs = match accessibility {
      Some(Tagging::Ua1) => !is_pdf_2,
      Some(Tagging::Ua2) => is_pdf_2 || standard == PdfStandard::None,
      _ => true,
    };

    if !pairs {
      return Err("these standards cannot be combined. `ua1` goes with a PDF/A-2 or PDF/A-3 level, and `ua2` with `4` or `4f`.".into());
    }

    if !self.no_tagged {
      return Ok((standard, accessibility.unwrap_or_default()));
    }

    if accessibility.is_some() || matches!(standard, PdfStandard::A2a | PdfStandard::A3a) {
      return Err("this `--standard` needs tags. Remove `--no-tagged`.".into());
    }

    Ok((standard, Tagging::Off))
  }

  /// What the PDF says about itself: the flags, then what the document's head says.
  fn metadata(&mut self, document: &mut Document) -> Option<PdfMetadata> {
    let title = self
      .title
      .take()
      .or_else(|| document.title.take().filter(|title| !title.is_empty()));
    let authors = if self.authors.is_empty() {
      document.meta("author").map(str::to_owned).collect()
    } else {
      std::mem::take(&mut self.authors)
    };
    let description = document.meta("description").next().map(str::to_owned);
    let keywords: Vec<String> = document
      .meta("keywords")
      .flat_map(|content| content.split(','))
      .map(str::trim)
      .filter(|keyword| !keyword.is_empty())
      .map(str::to_owned)
      .collect();
    let creator = document.meta("generator").next().map(str::to_owned);
    let creation_date = self
      .creation_date
      .or_else(|| document.meta("dcterms.created").find_map(PdfDate::parse));
    let says_nothing = title.is_none()
      && authors.is_empty()
      && description.is_none()
      && keywords.is_empty()
      && creator.is_none()
      && creation_date.is_none();

    (!says_nothing).then(|| PdfMetadata {
      title,
      authors,
      description,
      keywords,
      creator,
      creation_date,
      ..PdfMetadata::default()
    })
  }
}

impl AttachmentArg {
  fn read(self) -> Result<Attachment, String> {
    let data = fs::read(&self.path)
      .map_err(|error| format!("`--attach {}`: {error}", self.path.display()))?;

    Ok(Attachment {
      data,
      ..self.attachment
    })
  }
}

/// `--attach`: a path, then `;key=value` settings named as the JavaScript `attachments` are.
fn parse_attachment(value: &str) -> Result<AttachmentArg, String> {
  let mut parts = value.split(';');
  let path = PathBuf::from(parts.next().unwrap_or_default());
  let mut name = None;
  let mut mime_type = None;
  let mut description = None;
  let mut relationship = AttachmentRelationship::default();
  let mut modification_date = None;

  for part in parts {
    let Some((key, setting)) = part.split_once('=') else {
      return Err(format!("`{part}` after `;` is not a `key=value` setting."));
    };

    match key.trim() {
      "name" => name = Some(setting.to_owned()),
      "mimeType" => mime_type = Some(setting.to_owned()),
      "description" => description = Some(setting.to_owned()),
      "relationship" => {
        const RELS: [(&str, AttachmentRelationship); 5] = [
          ("source", AttachmentRelationship::Source),
          ("data", AttachmentRelationship::Data),
          ("alternative", AttachmentRelationship::Alternative),
          ("supplement", AttachmentRelationship::Supplement),
          ("unspecified", AttachmentRelationship::Unspecified),
        ];
        relationship = RELS.iter().find(|(k, _)| *k == setting).map(|&(_, v)| v).ok_or_else(|| {
          format!("`{setting}` is not a relationship. Use `source`, `data`, `alternative`, `supplement`, or `unspecified`.")
        })?;
      }
      "modificationDate" => modification_date = Some(parse_date(setting)?),
      key => {
        return Err(format!(
          "`{key}` is not a setting of an attachment. Use `name`, `mimeType`, `description`, `relationship`, or `modificationDate`."
        ));
      }
    }
  }

  let name = match name {
    Some(name) => name,
    None => path
      .file_name()
      .and_then(|name| name.to_str())
      .map(str::to_owned)
      .ok_or_else(|| format!("`{value}` names no file."))?,
  };

  Ok(AttachmentArg {
    path,
    attachment: Attachment {
      name,
      data: Vec::new(),
      mime_type,
      description,
      relationship,
      modification_date,
    },
  })
}

/// A date as the JavaScript `metadata.creationDate` takes it.
fn parse_date(value: &str) -> Result<PdfDate, String> {
  PdfDate::parse(value).ok_or_else(|| {
    format!("`{value}` is not a date. Write `2026-08-06` or `2026-08-06T10:00:00Z`.")
  })
}

/// The width and height in millimetres of `value`, an ISO 216 A or B size CSS does not name, such
/// as `A1` or `B2 landscape`. CSS names only A3 to A5, B4, and B5.
fn iso_page_size(value: &str) -> Option<String> {
  // Exact ISO 216 millimetre widths (index 0..10); height of n is width of n-1 (first is 1189/1414).
  const A: [u32; 12] = [1189, 841, 594, 420, 297, 210, 148, 105, 74, 52, 37, 26];
  const B: [u32; 12] = [1414, 1000, 707, 500, 353, 250, 176, 125, 88, 62, 44, 31];

  let mut name = None;
  let mut orientation = None;

  for word in value.split_ascii_whitespace() {
    let is_orientation =
      word.eq_ignore_ascii_case("landscape") || word.eq_ignore_ascii_case("portrait");

    if is_orientation {
      if orientation.replace(word).is_some() {
        return None;
      }
    } else if name.replace(word).is_some() {
      return None;
    }
  }

  let landscape = orientation.is_some_and(|word| word.eq_ignore_ascii_case("landscape"));
  let name = name?;
  let (series, number) = name.split_at_checked(1)?;
  let sizes = match series {
    "A" | "a" => &A,
    "B" | "b" => &B,
    _ => return None,
  };
  let number: usize = number.parse().ok()?;
  let named_by_css = match sizes == &A {
    true => (3..=5).contains(&number),
    false => (4..=5).contains(&number),
  };
  let &[height, width] = sizes
    .get(number..number.checked_add(2)?)
    .filter(|_| !named_by_css)?
  else {
    return None;
  };
  let (width, height) = if landscape {
    (height, width)
  } else {
    (width, height)
  };

  Some(format!("{width}mm {height}mm"))
}

/// `property: value` for an `@page` rule, refusing a value takumi does not read or that could escape it.
fn check_page_declaration(property: &str, value: &str) -> Result<String, String> {
  let rejected = || {
    let examples = if property == "size" {
      "a size such as `A4`, `letter landscape`, or `210mm 297mm`"
    } else {
      "one to four lengths such as `1cm` or `1in 0.75in`"
    };

    format!("`{value}` is not a CSS `{property}` value takumi reads. Use {examples}.")
  };

  // Nothing may end the declaration or rule or make it `!important`, so the document's `@page` rule still overrides it.
  if value.contains(['{', '}', ';', '!', '@', '\\']) || value.contains("/*") {
    return Err(rejected());
  }

  // takumi reads a bare number as px, where CSS takes only `0` without a unit. A function such as
  // `calc()` is one token here, so a factor inside it stays.
  if let Some(number) = top_level_unitless_number(value) {
    return Err(format!(
      "`{number}` in `--{}` needs a unit, such as `{number}mm` or `{number}px`.",
      if property == "size" { "page" } else { property }
    ));
  }

  let declaration = format!("{property}: {value}");
  let descriptors = StyleSheet::parse_loosy(&format!("@page {{ {declaration} }}"))
    .page_descriptors(
      Viewport::new((800, 600)),
      PageKind::First,
      &PageName::default(),
      &PageContext::default(),
    );
  let is_read = match property {
    "size" => descriptors.size.is_some(),
    _ => descriptors.margin.top.is_some(),
  };

  if is_read {
    Ok(declaration)
  } else {
    Err(rejected())
  }
}

/// `--pages`: comma-separated pages and spans, such as `1-3,8` or `5-`.
fn parse_page_ranges(value: &str) -> Result<PageRanges, String> {
  let page = |page: &str| -> Result<Option<usize>, String> {
    let page = page.trim();

    if page.is_empty() {
      return Ok(None);
    }

    match page.parse::<usize>() {
      Ok(page) if page > 0 => Ok(Some(page)),
      _ => Err(format!(
        "`{page}` is not a page number. Pages count from 1."
      )),
    }
  };

  value
    .split(',')
    .map(|span| {
      let range = match span.split_once('-') {
        Some((from, to)) => PageRange {
          from: page(from)?,
          to: page(to)?,
        },
        None => PageRange::single(page(span)?.ok_or("a page range is empty.")?),
      };

      match (range.from, range.to) {
        (None, None) => Err(format!(
          "`{span}` names no page. Write a page on at least one side of `-`."
        )),
        (Some(from), Some(to)) if from > to => Err(format!("`{span}` runs backwards.")),
        _ => Ok(range),
      }
    })
    .collect::<Result<_, _>>()
    .map(PageRanges)
}

/// Resolves the print viewport used to evaluate `@media print` and page dimensions for PDF
/// timeline inspection.
fn prepare_pdf_options(
  options: &mut PdfOptions<'_>,
  print: Option<BuiltTree<PrintPrep>>,
  at_ms: Option<u64>,
) -> PrintPrep {
  let mut prep = match print {
    Some(built) => {
      options.document.warnings = built.warnings;
      options.document.cache = built.cache;
      built.tree
    }
    None => PrintPrep::default(),
  };
  match at_ms {
    Some(ms) => {
      options.document.time_ms = ms;
    }
    None => {
      options.document.time_ms = 0;
      prep = prep.with_settle(settled_time_for_boxes);
    }
  }
  prep
}

/// Parses `--background` as a CSS color.
fn parse_color(value: &str) -> Result<Color, String> {
  ColorInput::from_css_str(value)
    .map(|color| color.resolve(AbsoluteColor::BLACK).to_rgba8())
    .map_err(|_| format!("`{value}` is not a CSS color."))
}

impl PdfFlags {
  fn render(
    mut self,
    Loaded {
      mut document,
      bands,
      fonts,
      images,
      print,
      ..
    }: Loaded,
    at_ms: Option<u64>,
    standard: PdfStandard,
    tagged: Tagging,
  ) -> Result<Rendered, Box<dyn Error>> {
    let metadata = self.metadata(&mut document);
    let attachments = self
      .attachments
      .into_iter()
      .map(AttachmentArg::read)
      .collect::<Result<Vec<_>, _>>()?;
    let [header, footer] = bands.map(|band| band.map(|document| document.node));
    let mut options = PdfOptions::builder()
      .document(document.render_options(Viewport::default(), &fonts, images))
      .page(PageOptions::A4)
      .build();

    options.page_ranges = self.pages.map(|ranges| ranges.0);
    options.background_color = self.background;
    options.metadata = metadata;
    options.document.lang = document.lang;
    options.standard = standard;
    options.tagged = tagged;
    options.attachments = attachments;
    options.outline = self.outline;
    options.uncovered_text = self.uncovered_text.into();
    options.header = header;
    options.footer = footer;
    let prep = prepare_pdf_options(&mut options, print, at_ms);

    let warnings = options.document.warnings.clone();
    let rendered = render_document_with(options, prep);

    crate::logger::print(&warnings);
    let rendered = rendered.map_err(|error| -> Box<dyn Error> {
      match error {
        PdfError::UncoveredCharacters(characters) => format!(
          "no font draws {characters}. Pass a font that does with `--font`, check the `font-family` of that text, or pass `--uncovered-text placeholder` to render without them."
        )
        .into(),
        error => error.into(),
      }
    })?;
    let pages = rendered.page_count;
    let detail = Some(format!(
      "{pages} {}",
      if pages == 1 { "page" } else { "pages" }
    ));

    Ok(Rendered {
      bytes: rendered.bytes,
      detail,
    })
  }
}

/// The first non-zero number `value` writes outside any function, as CSS writes it.
fn top_level_unitless_number(value: &str) -> Option<String> {
  let mut parser = Parser::new(value);

  while let Ok(token) = parser.next() {
    if let Token::Number { value: number, .. } = *token
      && number != 0.0
    {
      return Some(number.to_string());
    }
  }

  None
}

/// Soft ceiling on raw RGBA bitmap bytes buffered in one parallel encoding batch.
const BATCH_BITMAP_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct PageSummaryReport {
  count: usize,
  first: Option<PathBuf>,
  last: Option<PathBuf>,
  dims: Option<Option<(u32, u32)>>,
  total_bytes: usize,
}

impl PageSummaryReport {
  fn record(&mut self, path: &Path, dims: (u32, u32), bytes: usize) {
    self.count += 1;
    if self.first.is_none() {
      self.first = Some(path.to_path_buf());
    }
    self.last = Some(path.to_path_buf());
    self.dims = Some(match self.dims {
      None => Some(dims),
      Some(Some(existing)) if existing == dims => Some(existing),
      Some(_) => None,
    });
    self.total_bytes += bytes;
  }

  fn report(&self) {
    let (Some(first), Some(last)) = (&self.first, &self.last) else {
      return;
    };
    let target = if self.count == 1 {
      first.display().to_string()
    } else {
      format!("{}..{}", first.display(), last.display())
    };
    let page_word = if self.count == 1 { "page" } else { "pages" };
    let detail = match self.dims.flatten() {
      Some((width, height)) => format!("{} {page_word}, {width}x{height}", self.count),
      None => format!("{} {page_word}", self.count),
    };
    report_written(&target, Some(&detail), Some(self.total_bytes));
  }
}

enum ActivePage {
  Raster(PageCanvas),
  Svg(PageSvg, (u32, u32)),
}

struct PageImageSink {
  pattern: PagePattern,
  output_format: Option<OutputFormat>,
  dpr: f32,
  cache: Cache,
  deny_warnings: bool,
  warnings: Warnings,
  batch_max: usize,
  current: Option<(usize, ActivePage)>,
  pending_bitmaps: Vec<(PathBuf, Bitmap)>,
  pending_bytes: usize,
  /// Held only under `--deny-warnings` so nothing appears before every page clears cleanly.
  staged_files: Vec<StagedOutput>,
  uncovered: BTreeSet<char>,
  summary: PageSummaryReport,
}

impl PageImageSink {
  fn check_denied_warnings(&mut self) -> Result<(), Box<dyn Error>> {
    if !self.deny_warnings {
      return Ok(());
    }
    crate::logger::print(&self.warnings);
    if !self.uncovered.is_empty() {
      warn_uncovered_characters(std::mem::take(&mut self.uncovered));
    }
    Logger::deny_warnings(true)?;
    Ok(())
  }

  fn emit_encoded(
    &mut self,
    path: PathBuf,
    dims: (u32, u32),
    bytes: Vec<u8>,
  ) -> Result<(), Box<dyn Error>> {
    self.summary.record(&path, dims, bytes.len());
    let staged = StagedOutput::stage_bytes(&path, &bytes)?;
    if self.deny_warnings {
      self.staged_files.push(staged);
      Ok(())
    } else {
      staged.commit()
    }
  }

  fn flush_batch(&mut self) -> Result<(), Box<dyn Error>> {
    if self.pending_bitmaps.is_empty() {
      return Ok(());
    }
    self.check_denied_warnings()?;
    let output_format = self.output_format.expect("raster batch has output format");
    let batch = std::mem::take(&mut self.pending_bitmaps);
    self.pending_bytes = 0;

    let encoded: Vec<((u32, u32), Vec<u8>)> = batch
      .par_iter()
      .map(|(path, bitmap)| -> Result<_, String> {
        let dims = (bitmap.width(), bitmap.height());
        let mut bytes = Vec::new();
        write_image(bitmap, &mut bytes, output_format)
          .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok((dims, bytes))
      })
      .collect::<Result<Vec<_>, _>>()?;

    for ((path, _bitmap), (dims, bytes)) in batch.into_iter().zip(encoded) {
      self.emit_encoded(path, dims, bytes)?;
    }
    Ok(())
  }
}

impl PageSceneSink for PageImageSink {
  type Error = Box<dyn Error>;

  fn begin_page(
    &mut self,
    page_number: usize,
    size: Size<f32>,
    background: Option<Color>,
  ) -> Result<(), Self::Error> {
    let active = match self.output_format {
      None => ActivePage::Svg(
        PageSvg::new(size, background),
        (
          size.width.round().max(1.0) as u32,
          size.height.round().max(1.0) as u32,
        ),
      ),
      Some(_) => ActivePage::Raster(PageCanvas::try_new(
        size,
        self.dpr,
        background,
        self.cache.clone(),
      )?),
    };
    self.current = Some((page_number, active));
    Ok(())
  }

  fn draw_layer(&mut self, layer: PageLayer<'_>) -> Result<(), Self::Error> {
    for ch in layer.scene.uncovered_characters_in(layer.window) {
      self.uncovered.insert(ch);
    }
    let Some((_, active)) = self.current.as_mut() else {
      return Ok(());
    };
    match active {
      ActivePage::Raster(canvas) => {
        canvas.paint_layer(layer.scene, layer.clip, layer.translate, layer.window)?;
      }
      ActivePage::Svg(svg, _) => {
        svg.paint_layer(layer.scene, layer.clip, layer.translate, layer.window)?;
      }
    }
    Ok(())
  }

  fn end_page(&mut self) -> Result<(), Self::Error> {
    let Some((page_number, active)) = self.current.take() else {
      return Ok(());
    };
    let path = self.pattern.format_path(page_number);
    match active {
      ActivePage::Svg(svg, dims) => {
        self.check_denied_warnings()?;
        let bytes = svg.finish().into_bytes();
        self.emit_encoded(path, dims, bytes)?;
      }
      ActivePage::Raster(canvas) => {
        let bitmap = canvas.into_bitmap()?;
        let raw_bytes = bitmap.width() as usize * bitmap.height() as usize * 4;
        self.pending_bytes += raw_bytes;
        self.pending_bitmaps.push((path, bitmap));
        if self.pending_bitmaps.len() >= self.batch_max || self.pending_bytes >= BATCH_BITMAP_BYTES
        {
          self.flush_batch()?;
        }
      }
    }
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_pages_and_spans() {
    let ranges = parse_page_ranges("1-3, 8,5-,-2").unwrap().0;

    assert_eq!(
      ranges,
      [
        PageRange {
          from: Some(1),
          to: Some(3)
        },
        PageRange::single(8),
        PageRange {
          from: Some(5),
          to: None
        },
        PageRange {
          from: None,
          to: Some(2)
        },
      ]
    );
    assert!(parse_page_ranges("0").is_err());
    assert!(parse_page_ranges("3-1").is_err());
    assert!(parse_page_ranges("1,,2").is_err());
    assert!(parse_page_ranges("1,-").is_err());
  }

  #[test]
  fn a_page_flag_takes_what_css_takes() {
    assert!(check_page_declaration("size", "letter landscape").is_ok());
    assert!(check_page_declaration("margin", "1in 0.5in").is_ok());
    assert!(check_page_declaration("margin", "0 1cm").is_ok());
    assert!(check_page_declaration("size", "bogus").is_err());
    assert_eq!(iso_page_size("A1").as_deref(), Some("594mm 841mm"));
    assert_eq!(
      iso_page_size("a0 landscape").as_deref(),
      Some("1189mm 841mm")
    );
    assert_eq!(iso_page_size("portrait B2").as_deref(), Some("500mm 707mm"));
    assert_eq!(iso_page_size("A4"), None);
    assert_eq!(iso_page_size("A10").as_deref(), Some("26mm 37mm"));
    assert_eq!(iso_page_size("A11"), None);
    assert_eq!(iso_page_size("A18446744073709551615"), None);
    assert_eq!(iso_page_size("B18446744073709551615"), None);
    assert_eq!(iso_page_size("A18446744073709551614"), None);
    assert_eq!(iso_page_size("A1 A2"), None);
    assert_eq!(iso_page_size("A1 landscape portrait"), None);
    assert_eq!(iso_page_size("landscape A1 landscape"), None);
    assert_eq!(
      check_page_declaration("margin", "5").unwrap_err(),
      "`5` in `--margin` needs a unit, such as `5mm` or `5px`."
    );
    assert!(check_page_declaration("size", "210 297mm").is_err());
    assert!(check_page_declaration("margin", "calc(1mm * 2 + 1mm)").is_ok());
    assert!(check_page_declaration("margin", "1in !important").is_err());
    assert!(
      check_page_declaration("margin", "1cm } body { display: none } @page { margin: 1cm").is_err()
    );
  }

  #[test]
  fn print_render_uses_one_style_tree_without_missing_assets_and_matches_unprepared_pdf() {
    use std::path::Path;

    use takumi::prelude::Fonts;
    use takumi_pdf::{PdfDate, PdfMetadata, render_document};
    use url::Url;

    use crate::{
      document::{Document, ImageCache},
      sandbox::Sandbox,
      stylesheet::StyleSheetLoader,
    };

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let base = Url::from_file_path(root.join("index.html")).unwrap();
    let sandbox = Sandbox::new_local([root.to_path_buf()], false).unwrap();
    let mut loader = StyleSheetLoader::new(&sandbox);
    let html = r#"<!doctype html><html><body style="margin:0"><h1>Report</h1><p>Printed once.</p></body></html>"#;
    let (document, _) = Document::load(html, base, None, [None, None], &[], &mut loader).unwrap();
    let mut fonts = Fonts::default();
    let mut images = ImageCache::default();
    let mut warnings = Vec::new();
    let mut style_trees = 0usize;

    let print = document
      .load_tree_resources(
        &mut fonts,
        &mut images,
        &sandbox,
        &mut warnings,
        |watched, image_snapshot| {
          style_trees += 1;
          let mut options = document.render_options(Viewport::default(), watched, image_snapshot);
          options.lang = document.lang;
          let tree_warnings = options.warnings.clone();
          let cache = options.cache.clone();
          let (prep, needs) = PrintPrep::discover(options, PageOptions::A4);
          (prep, needs, tree_warnings, cache)
        },
      )
      .unwrap();
    assert_eq!(style_trees, 1);
    let images = images.into_images();

    let fixed_date = PdfDate::parse("2026-08-06T00:00:00Z").unwrap();
    let metadata = PdfMetadata {
      creation_date: Some(fixed_date),
      ..PdfMetadata::default()
    };

    let mut prepared_options = PdfOptions::builder()
      .document(document.render_options(Viewport::default(), &fonts, images.clone()))
      .page(PageOptions::A4)
      .build();
    prepared_options.metadata = Some(metadata.clone());
    let prep = prepare_pdf_options(&mut prepared_options, Some(print), None);
    let with_prebuilt = render_document_with(prepared_options, prep).unwrap();

    let mut baseline_options = PdfOptions::builder()
      .document(document.render_options(Viewport::default(), &fonts, images))
      .page(PageOptions::A4)
      .build();
    baseline_options.metadata = Some(metadata);
    let baseline = render_document(baseline_options).unwrap();

    assert_eq!(with_prebuilt.bytes, baseline.bytes);
  }
}

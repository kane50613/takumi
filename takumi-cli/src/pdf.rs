//! `takumi pdf`: the document paged into a PDF.

use std::{
  error::Error,
  fs,
  io::Write as IoWrite,
  path::{Path, PathBuf},
  sync::Arc,
};

use clap::ValueEnum;
use cssparser::{Parser, Token};
use takumi::prelude::{
  AbsoluteColor, Color, ColorInput, Fonts, FromCssStr, PageName, RenderNeeds, StyleSheet, Viewport,
  page_rule::{PageContext, PageKind},
};
use takumi_pdf::{
  Attachment, AttachmentRelationship, MeasureOptions, PageOptions, PageRange, PdfDate, PdfError,
  PdfMetadata, PdfOptions, PdfStandard, Tagging, UncoveredText, needs as pdf_needs, render_to,
};

use crate::{
  document::Document,
  input::{InputArgs, OutputArgs, UsageError},
  product::{Images, Product},
};

/// Renders an HTML file to a paged PDF.
#[derive(clap::Args)]
#[command(after_help = "Examples:
  takumi pdf invoice.html -o invoice.pdf
  takumi pdf report.html -o report.pdf --page \"letter landscape\" --margin \"0.5in\"
  takumi pdf book.html -o excerpt.pdf --pages 1-3,8 --outline
  takumi pdf report.html -o report.pdf --margin \"2cm 1cm\" --footer footer.html
  takumi pdf invoice.html -o invoice.pdf --standard 3b --creation-date 2026-08-06 \\
    --attach \"invoice.xml;mimeType=text/xml;description=Invoice data;relationship=data\"

The PDF takes its title from `<title>`, its language from `<html lang>`, and its authors,
description, keywords, and creator from the `<meta>` elements `author`, `description`,
`keywords`, and `generator`.

A header or footer fills elements with the class `pageNumber` or `totalPages`
with the page number or the page count, as in
  <div style=\"text-align: center\"><span class=\"pageNumber\"></span> / <span class=\"totalPages\"></span></div>")]
pub(crate) struct PdfArgs {
  #[command(flatten)]
  pub(crate) input: InputArgs,

  #[command(flatten)]
  pub(crate) output: OutputArgs,

  /// The CSS `size` of each page, such as `A4`, `A1`, or `letter landscape`. Defaults to A4.
  #[arg(
    long,
    value_name = "SIZE",
    long_help = "The page size as the CSS `size` property takes it, such as `A4`, `letter landscape`, or `210mm 297mm`, or an ISO size CSS does not name, A0 to A10 and B0 to B10, such as `A1` or `A0 landscape`. Defaults to A4. The document's `@page` rule wins."
  )]
  page: Option<String>,

  /// The CSS `margin` of each page, such as `20mm` or `1in 0.75in`. Defaults to 1cm.
  #[arg(
    long,
    value_name = "MARGIN",
    long_help = "The page margins as the CSS `margin` property takes them, such as `20mm` or `1in 0.75in`. Defaults to 1cm, grown to fit a header or footer. The document's `@page` rule wins."
  )]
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
  #[arg(
    long,
    value_name = "FILE",
    long_help = "An HTML file drawn in the top margin of every page. Its references resolve against the file and read through the same directories as the input's."
  )]
  header: Option<PathBuf>,

  /// An HTML file drawn in the bottom margin of every page, as `--header` is in the top one.
  #[arg(long, value_name = "FILE")]
  footer: Option<PathBuf>,

  /// A standard the PDF must conform to. Repeat it to pair PDF/A with PDF/UA.
  #[arg(
    long = "standard",
    value_name = "STANDARD",
    long_help = "A standard the PDF must conform to: a PDF/A level, such as `3b`, or a PDF/UA part, `ua1` or `ua2`. Repeat it to pair the two. A document that breaks a rule of the standard fails to render."
  )]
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
    long_help = "A file to attach to the PDF, such as an invoice's XML, then any of these after `;`: `name` (the file name in the PDF), `mimeType`, `description`, `relationship` (`source`, `data`, `alternative`, `supplement`, or `unspecified`), and `modificationDate`. Repeat it for more files."
  )]
  attachments: Vec<AttachmentArg>,

  /// When the document was created, as `2026-08-06` or `2026-08-06T10:00:00Z`.
  #[arg(
    long,
    value_name = "DATE",
    value_parser = parse_date,
    long_help = "When the document was created, as `2026-08-06` or `2026-08-06T10:00:00Z`, over its `<meta name=\"dcterms.created\">`. PDF/A needs one."
  )]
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

/// The `--pages` spans, in a type clap can hold.
#[derive(Clone)]
struct PageRanges(Vec<PageRange>);

/// A PDF product with its settings checked.
pub(crate) struct Pdf {
  page_css: Option<String>,
  header: Option<PathBuf>,
  footer: Option<PathBuf>,
  page_ranges: Option<Vec<PageRange>>,
  background: Option<Color>,
  title: Option<String>,
  authors: Vec<String>,
  creation_date: Option<PdfDate>,
  standard: PdfStandard,
  tagged: Tagging,
  attachments: Vec<AttachmentArg>,
  outline: bool,
  uncovered_text: UncoveredText,
}

impl PdfArgs {
  /// The PDF product these flags describe, refusing an output named for another format.
  pub(crate) fn product(&self) -> Result<Pdf, Box<dyn Error>> {
    if let Some(extension) = self.output.extension()
      && extension != "pdf"
    {
      return Err(Box::new(UsageError(format!(
        "`takumi pdf` writes PDF, but the output ends in `.{extension}`. Name it `.pdf` or use `takumi image`."
      ))));
    }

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
    let (standard, tagged) = self.conformance().map_err(UsageError)?;

    Ok(Pdf {
      header: self.header.clone(),
      footer: self.footer.clone(),
      // Ahead of the document's CSS, so its `@page` rule wins, as over Chromium's print dialog: https://www.w3.org/TR/css-page-3/
      page_css: (!declarations.is_empty())
        .then(|| format!("@page {{ {} }}", declarations.join("; "))),
      page_ranges: self.pages.clone().map(|ranges| ranges.0),
      background: self.background,
      title: self.title.clone(),
      authors: self.authors.clone(),
      creation_date: self.creation_date,
      standard,
      tagged,
      attachments: self.attachments.clone(),
      outline: self.outline,
      uncovered_text: self.uncovered_text.into(),
    })
  }

  /// The PDF/A level and the tagging `--standard` and `--no-tagged` ask for.
  fn conformance(&self) -> Result<(PdfStandard, Tagging), String> {
    let mut archival = None;
    let mut accessibility = None;

    for standard in &self.standards {
      let taken = match standard {
        Standard::A2a => archival.replace(PdfStandard::A2a).is_some(),
        Standard::A2b => archival.replace(PdfStandard::A2b).is_some(),
        Standard::A2u => archival.replace(PdfStandard::A2u).is_some(),
        Standard::A3a => archival.replace(PdfStandard::A3a).is_some(),
        Standard::A3b => archival.replace(PdfStandard::A3b).is_some(),
        Standard::A3u => archival.replace(PdfStandard::A3u).is_some(),
        Standard::A4 => archival.replace(PdfStandard::A4).is_some(),
        Standard::A4f => archival.replace(PdfStandard::A4f).is_some(),
        Standard::Ua1 => accessibility.replace(Tagging::Ua1).is_some(),
        Standard::Ua2 => accessibility.replace(Tagging::Ua2).is_some(),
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
}

impl Pdf {
  /// What the PDF says about itself: the flags, then what the document's head says.
  fn metadata(&self, document: &Document) -> Option<PdfMetadata> {
    let title = self
      .title
      .clone()
      .or_else(|| document.title.clone().filter(|title| !title.is_empty()));
    let authors = if self.authors.is_empty() {
      document.meta("author").map(str::to_owned).collect()
    } else {
      self.authors.clone()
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
  fn read(&self) -> Result<Attachment, String> {
    let data = fs::read(&self.path)
      .map_err(|error| format!("`--attach {}`: {error}", self.path.display()))?;

    Ok(Attachment {
      data,
      ..self.attachment.clone()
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
        relationship = match setting {
          "source" => AttachmentRelationship::Source,
          "data" => AttachmentRelationship::Data,
          "alternative" => AttachmentRelationship::Alternative,
          "supplement" => AttachmentRelationship::Supplement,
          "unspecified" => AttachmentRelationship::Unspecified,
          _ => {
            return Err(format!(
              "`{setting}` is not a relationship. Use `source`, `data`, `alternative`, `supplement`, or `unspecified`."
            ));
          }
        };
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
  const A: [(u32, u32); 11] = [
    (841, 1189),
    (594, 841),
    (420, 594),
    (297, 420),
    (210, 297),
    (148, 210),
    (105, 148),
    (74, 105),
    (52, 74),
    (37, 52),
    (26, 37),
  ];
  const B: [(u32, u32); 11] = [
    (1000, 1414),
    (707, 1000),
    (500, 707),
    (353, 500),
    (250, 353),
    (176, 250),
    (125, 176),
    (88, 125),
    (62, 88),
    (44, 62),
    (31, 44),
  ];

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
  let &(width, height) = sizes.get(number).filter(|_| !named_by_css)?;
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

/// Parses `--background` as a CSS color.
fn parse_color(value: &str) -> Result<Color, String> {
  ColorInput::from_css_str(value)
    .map(|color| color.resolve(AbsoluteColor::BLACK).to_rgba8())
    .map_err(|_| format!("`{value}` is not a CSS color."))
}

impl Product for Pdf {
  fn default_css(&self) -> Option<String> {
    self.page_css.clone()
  }

  fn band_files(&self) -> Vec<&Path> {
    self
      .header
      .iter()
      .chain(&self.footer)
      .map(PathBuf::as_path)
      .collect()
  }

  fn needs(
    &self,
    document: &Document,
    fonts: &Fonts,
    images: &Images,
  ) -> Result<RenderNeeds, Box<dyn Error>> {
    Ok(crate::logger::report(|warnings| {
      pdf_needs(
        MeasureOptions::builder()
          .fonts(fonts)
          .node(document.node.clone())
          .stylesheet(Arc::clone(&document.stylesheet))
          .images(images.clone())
          .page(PageOptions::A4)
          .lang(document.language())
          .build(),
        warnings,
      )
    })?)
  }

  fn render(
    &self,
    document: Document,
    bands: Vec<Document>,
    fonts: &Fonts,
    images: Images,
    writer: &mut dyn IoWrite,
  ) -> Result<(), Box<dyn Error>> {
    let metadata = self.metadata(&document);
    let lang = document.language();
    let attachments = self
      .attachments
      .iter()
      .map(AttachmentArg::read)
      .collect::<Result<Vec<_>, _>>()?;
    let mut bands = bands.into_iter().map(|band| band.node);
    let header = self.header.as_ref().and_then(|_| bands.next());
    let footer = self.footer.as_ref().and_then(|_| bands.next());
    let mut options = PdfOptions::builder()
      .fonts(fonts)
      .node(document.node)
      .stylesheet(document.stylesheet)
      .images(images)
      .page(PageOptions::A4)
      .build();

    options.page_ranges = self.page_ranges.clone();
    options.background_color = self.background;
    options.metadata = metadata;
    options.lang = lang;
    options.standard = self.standard;
    options.tagged = self.tagged;
    options.attachments = attachments;
    options.outline = self.outline;
    options.uncovered_text = self.uncovered_text;
    options.header = header;
    options.footer = footer;

    crate::logger::report(|warnings| render_to(options, writer, warnings)).map_err(|error| match error {
      PdfError::UncoveredCharacters(characters) => format!(
        "no font draws {characters}. Pass a font that does with `--font`, check the `font-family` of that text, or pass `--uncovered-text placeholder` to render without them."
      )
      .into(),
      error => error.into(),
    })
  }

  fn is_text(&self) -> bool {
    false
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
    assert_eq!(iso_page_size("A11"), None);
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
}

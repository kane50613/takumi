//! Deserialization of the render/measure option object, and the geometry and
//! image resolution it drives.

use std::fmt;

use crate::{input::ImageSource, number};
use serde::{
  Deserialize, Deserializer,
  de::{
    self, MapAccess, SeqAccess, Visitor,
    value::{MapAccessDeserializer, SeqAccessDeserializer},
  },
};
use takumi_core::{
  html::{FromHtmlOptions, ParsedHtml, parse_element},
  layout::node::Node,
  style::{Color, CssSource, FromCssStr},
  viewport::Viewport,
};
use takumi_pdf::{
  Band, PageMargin, PageMargins, PageOptions, PageOverride, PageRange, PageRules, UncoveredText,
};

#[cfg(feature = "wasm")]
mod from_js;

use super::{
  InvalidOption,
  metadata::{AttachmentInput, MetadataInput, PdfaInput, TaggedInput},
};

/// Explicit page or viewport dimensions in CSS px.
#[derive(Deserialize, Clone, Copy)]
struct Dimensions {
  width: f32,
  height: f32,
}

/// Viewport for single-page output. A missing height sizes the page to the
/// laid-out content.
#[derive(Deserialize, Clone, Copy)]
struct ViewportInput {
  #[serde(deserialize_with = "number::width")]
  width: u32,
  #[serde(default, deserialize_with = "number::optional_height")]
  height: Option<u32>,
}

/// A page size: a preset name (`"a4"`, `"letter"`) or explicit dimensions.
#[derive(Deserialize)]
#[serde(untagged)]
enum SizeInput {
  Named(String),
  Dimensions(Dimensions),
}

/// A page margin: one value for all sides, or per-side values (a side left out
/// is `auto`).
#[derive(Deserialize)]
#[serde(untagged)]
enum MarginInput {
  Uniform(SideInput),
  Sides {
    top: Option<SideInput>,
    right: Option<SideInput>,
    bottom: Option<SideInput>,
    left: Option<SideInput>,
  },
}

/// One side: a length in px, or a keyword for a size the renderer works out.
#[derive(Deserialize)]
#[serde(untagged)]
enum SideInput {
  Px(f32),
  Keyword(MarginKeyword),
}

/// A margin the renderer sizes itself.
#[derive(Deserialize)]
#[serde(try_from = "String")]
enum MarginKeyword {
  /// The space the band on that side takes.
  Auto,
}

impl TryFrom<String> for MarginKeyword {
  type Error = String;

  fn try_from(name: String) -> Result<Self, String> {
    match name.as_str() {
      "auto" => Ok(Self::Auto),
      _ => Err(format!("a margin keyword must be auto, got {name}")),
    }
  }
}

impl SideInput {
  fn margin(&self) -> PageMargin {
    match self {
      Self::Px(value) => PageMargin::Px(*value),
      Self::Keyword(MarginKeyword::Auto) => PageMargin::Auto,
    }
  }
}

fn side_margin(side: &Option<SideInput>) -> PageMargin {
  side.as_ref().map(SideInput::margin).unwrap_or_default()
}

fn resolve_page(
  size: Option<&SizeInput>,
  landscape: bool,
  margin: Option<&MarginInput>,
) -> Result<PageOptions, InvalidOption> {
  let mut page = match size {
    None => PageOptions::A4,
    Some(SizeInput::Dimensions(dimensions)) => PageOptions {
      width: dimensions.width,
      height: dimensions.height,
      ..PageOptions::A4
    },
    Some(SizeInput::Named(name)) => match name.to_ascii_lowercase().as_str() {
      "a3" => PageOptions::A3,
      "a4" => PageOptions::A4,
      "a5" => PageOptions::A5,
      "b4" => PageOptions::B4,
      "b5" => PageOptions::B5,
      "jis-b4" => PageOptions::JIS_B4,
      "jis-b5" => PageOptions::JIS_B5,
      "ledger" => PageOptions::LEDGER,
      "legal" => PageOptions::LEGAL,
      "letter" => PageOptions::LETTER,
      other => {
        return Err(InvalidOption(format!("unknown page size: {other}")));
      }
    },
  };

  if landscape {
    page = page.landscape();
  }
  match margin {
    None => {}
    Some(MarginInput::Uniform(value)) => {
      let side = value.margin();

      page.margin = PageMargins {
        top: side,
        right: side,
        bottom: side,
        left: side,
      };
    }
    Some(MarginInput::Sides {
      top,
      right,
      bottom,
      left,
    }) => {
      page.margin = PageMargins {
        top: side_margin(top),
        right: side_margin(right),
        bottom: side_margin(bottom),
        left: side_margin(left),
      };
    }
  }
  Ok(page)
}

/// One entry of `pageRanges`: a 1-based page number, or an inclusive span.
#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
pub(crate) enum PageRangeInput {
  Single(usize),
  Span {
    from: Option<usize>,
    to: Option<usize>,
  },
}

impl From<PageRangeInput> for PageRange {
  fn from(input: PageRangeInput) -> Self {
    match input {
      PageRangeInput::Single(page) => PageRange::single(page),
      PageRangeInput::Span { from, to } => PageRange { from, to },
    }
  }
}

/// The paper color, parsed from a CSS color.
pub(crate) fn page_background(color: Option<&str>) -> Result<Option<Color>, InvalidOption> {
  color
    .map(|color| {
      Color::from_css_str(color)
        .map_err(|_| InvalidOption(format!("backgroundColor is not a color: {color}")))
    })
    .transpose()
}

/// Options for rendering a PDF.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PdfRenderOptions {
  /// Fixed viewport for single-page output: percentage heights resolve
  /// against it and overflowing content is clipped. Mutually exclusive with
  /// the paged fields.
  viewport: Option<ViewportInput>,
  /// Page size for paged output. Defaults to A4.
  size: Option<SizeInput>,
  /// Swaps the page's width and height, including explicit sizes.
  landscape: Option<bool>,
  /// Page margin in CSS px: one number or per-side values.
  margin: Option<MarginInput>,
  /// Paper color as a CSS color, painted under everything on every page.
  pub(crate) background_color: Option<String>,
  /// Band repeated at the top of every page. Nodes classed `pageNumber` /
  /// `totalPages` receive the counters, optionally formatted by a
  /// supported `@counter-style` name in the same class list.
  pub(crate) header: Option<BandInput>,
  /// Band repeated at the bottom of every page; same class hooks as `header`.
  pub(crate) footer: Option<BandInput>,
  /// What some pages draw differently from the rest.
  pub(crate) pages: Option<PageRulesInput>,
  /// The pages the output keeps, 1-based. Page counters keep their full-output
  /// numbers.
  pub(crate) page_ranges: Option<Vec<PageRangeInput>>,
  /// Pre-fetched images keyed by URL.
  pub(crate) images: Option<Vec<ImageSource>>,
  /// CSS to apply before layout: stylesheet text, or a rule written as an
  /// object.
  pub(crate) css: Option<Vec<CssSource>>,
  /// Default BCP-47 language tag applied to the root.
  pub(crate) lang: Option<String>,
  /// Document metadata written to the PDF's info dictionary.
  pub(crate) metadata: Option<MetadataInput>,
  /// Generates a PDF outline (bookmarks) from `h1`–`h6` headings.
  pub(crate) outline: Option<bool>,
  /// PDF/A conformance level: "2a", "2b", "2u", "3a", "3b", "3u", "4" or
  /// "4f".
  pub(crate) pdfa: Option<PdfaInput>,
  /// Structure-tree emission: `false`, `true` (default), or `"ua1"` / `"ua2"`
  /// to also validate against that accessibility standard.
  pub(crate) tagged: Option<TaggedInput>,
  /// Files attached to the document.
  pub(crate) attachments: Option<Vec<AttachmentInput>>,
  /// What a character no registered font covers turns into: `"error"`
  /// (default), `"placeholder"` or `"blank"`.
  pub(crate) uncovered_text: Option<UncoveredTextInput>,
}

/// `uncoveredText` names accepted from JS.
#[derive(Deserialize, Clone, Copy)]
#[serde(try_from = "String")]
pub(crate) enum UncoveredTextInput {
  Error,
  Placeholder,
  Blank,
}

impl TryFrom<String> for UncoveredTextInput {
  type Error = String;

  fn try_from(name: String) -> Result<Self, String> {
    match name.as_str() {
      "error" => Ok(Self::Error),
      "placeholder" => Ok(Self::Placeholder),
      "blank" => Ok(Self::Blank),
      _ => Err(format!(
        "`uncoveredText` must be error, placeholder, or blank, got {name}"
      )),
    }
  }
}

impl From<UncoveredTextInput> for UncoveredText {
  fn from(input: UncoveredTextInput) -> Self {
    match input {
      UncoveredTextInput::Error => Self::Error,
      UncoveredTextInput::Placeholder => Self::Placeholder,
      UncoveredTextInput::Blank => Self::Blank,
    }
  }
}

/// A band as the caller writes it, told apart by its JSON type: `false` for none, a string of HTML,
/// a number as its text, or an element tree. Reading turns an element tree into its node and the CSS of its `<style>`
/// elements, and `read_document` turns HTML into the same before the options convert.
pub(crate) enum BandInput {
  Off,
  Html(String),
  Parsed(Box<(Node, Vec<String>)>),
}

impl BandInput {
  /// The tree this band draws, once `read_document` parsed its HTML.
  pub(crate) fn node(&self) -> Option<&Node> {
    match self {
      Self::Parsed(parsed) => Some(&parsed.0),
      Self::Off | Self::Html(_) => None,
    }
  }
}

impl<'de> Deserialize<'de> for BandInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(BandVisitor)
  }
}

struct BandVisitor;

impl<'de> Visitor<'de> for BandVisitor {
  type Value = BandInput;

  fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
    formatter.write_str("an element tree, HTML, or false")
  }

  fn visit_bool<E: de::Error>(self, value: bool) -> Result<BandInput, E> {
    if value {
      return Err(E::custom(
        "a band is an element tree, HTML, or false; true names nothing",
      ));
    }

    Ok(BandInput::Off)
  }

  fn visit_str<E: de::Error>(self, html: &str) -> Result<BandInput, E> {
    Ok(BandInput::Html(html.into()))
  }

  fn visit_i64<E: de::Error>(self, number: i64) -> Result<BandInput, E> {
    Ok(BandInput::Html(number.to_string()))
  }

  fn visit_u64<E: de::Error>(self, number: u64) -> Result<BandInput, E> {
    Ok(BandInput::Html(number.to_string()))
  }

  fn visit_f64<E: de::Error>(self, number: f64) -> Result<BandInput, E> {
    Ok(BandInput::Html(number.to_string()))
  }

  fn visit_string<E: de::Error>(self, html: String) -> Result<BandInput, E> {
    Ok(BandInput::Html(html))
  }

  fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<BandInput, A::Error> {
    parse_element(MapAccessDeserializer::new(map), FromHtmlOptions::default()).map(parsed_band)
  }

  fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<BandInput, A::Error> {
    parse_element(SeqAccessDeserializer::new(seq), FromHtmlOptions::default()).map(parsed_band)
  }
}

/// The band an element tree parsed to.
fn parsed_band(parsed: ParsedHtml) -> BandInput {
  BandInput::Parsed(Box::new((parsed.node, parsed.css)))
}

impl From<BandInput> for Band {
  fn from(input: BandInput) -> Self {
    match input {
      BandInput::Off => Self::Off,
      BandInput::Parsed(parsed) => Self::from(parsed.0),
      // `read_document` parses every HTML band into a node before the options convert.
      BandInput::Html(_) => {
        debug_assert!(false, "an HTML band reached conversion unparsed");

        Self::Off
      }
    }
  }
}

/// What one kind of page draws instead of the document's own setting.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PageOverrideInput {
  header: Option<BandInput>,
  footer: Option<BandInput>,
}

impl From<PageOverrideInput> for PageOverride {
  fn from(input: PageOverrideInput) -> Self {
    Self {
      header: input.header.map(Band::from),
      footer: input.footer.map(Band::from),
    }
  }
}

/// Overrides keyed by the pages they cover.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PageRulesInput {
  first: Option<PageOverrideInput>,
  last: Option<PageOverrideInput>,
  odd: Option<PageOverrideInput>,
  even: Option<PageOverrideInput>,
}

impl PdfRenderOptions {
  /// Every band, the page rules' included.
  pub(crate) fn bands_mut(&mut self) -> impl Iterator<Item = &mut BandInput> {
    let rules = self.pages.iter_mut().flat_map(|pages| {
      [
        &mut pages.first,
        &mut pages.last,
        &mut pages.odd,
        &mut pages.even,
      ]
      .into_iter()
      .flatten()
      .flat_map(|rule| [&mut rule.header, &mut rule.footer])
    });

    [&mut self.header, &mut self.footer]
      .into_iter()
      .chain(rules)
      .flatten()
  }
}

impl From<PageRulesInput> for PageRules {
  fn from(input: PageRulesInput) -> Self {
    let rule = |rule: Option<PageOverrideInput>| rule.map(PageOverride::from).unwrap_or_default();

    Self {
      first: rule(input.first),
      last: rule(input.last),
      odd: rule(input.odd),
      even: rule(input.even),
    }
  }
}

/// Splits the options into single-page viewport or paged geometry, rejecting
/// a mix of both.
pub(crate) fn resolve_geometry(
  options: &PdfRenderOptions,
) -> Result<(Option<Viewport>, Option<PageOptions>), InvalidOption> {
  let paged_field_set = options.size.is_some()
    || options.landscape.is_some()
    || options.margin.is_some()
    || options.header.is_some()
    || options.footer.is_some()
    || options.pages.is_some()
    || options.page_ranges.is_some();

  match options.viewport {
    Some(_) if paged_field_set => Err(InvalidOption(String::from(
      "viewport is mutually exclusive with the paged options (size, landscape, margin, header, footer, pages, pageRanges)",
    ))),
    Some(input) => Ok((Some(Viewport::new((input.width, input.height))), None)),
    None => Ok((
      None,
      Some(resolve_page(
        options.size.as_ref(),
        options.landscape.unwrap_or(false),
        options.margin.as_ref(),
      )?),
    )),
  }
}

#[cfg(test)]
mod tests {
  use serde_json::from_str;

  use super::*;

  #[test]
  fn names_read_into_their_variants() {
    let options: PdfRenderOptions =
      from_str(r#"{"pdfa":"2b","tagged":"ua1","uncoveredText":"blank","margin":{"top":"auto"}}"#)
        .unwrap();

    assert!(matches!(options.pdfa, Some(PdfaInput::A2b)));
    assert!(matches!(
      options.tagged,
      Some(TaggedInput::Accessibility(_))
    ));
    assert!(matches!(
      options.uncovered_text,
      Some(UncoveredTextInput::Blank)
    ));
    assert!(matches!(
      options.margin,
      Some(MarginInput::Sides {
        top: Some(SideInput::Keyword(MarginKeyword::Auto)),
        ..
      })
    ));
  }

  #[test]
  fn an_unknown_name_names_the_option() {
    let error = from_str::<PdfRenderOptions>(r#"{"pdfa":"9z"}"#)
      .err()
      .unwrap()
      .to_string();

    assert!(error.starts_with("`pdfa` must be 2a, 2b, 2u, 3a, 3b, 3u, 4, or 4f, got 9z"));
  }
}

//! Deserialization of the render/measure option object, and the geometry and
//! image resolution it drives.

use serde::{Deserialize, Deserializer};
use takumi_core::{
  layout::inline::GraphemeImages,
  style::{Color, CssSource, FromCssStr},
  viewport::Viewport,
};
use takumi_pdf::{
  Attachment, PageMargin, PageMargins, PageOptions, PageRange, PdfMetadata, UncoveredText,
};

use super::{
  choice::{Choice, Shape},
  metadata::{PdfaInput, TaggedInput},
};
use crate::{FontScope, input::ImageSource, number};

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
enum SizeInput {
  Named(String),
  Dimensions(Dimensions),
}

impl<'de> Deserialize<'de> for SizeInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(Choice {
      expected: "a page size name or dimensions with width and height",
      invalid_str: None,
      scalar: Self::Named,
      object: Self::Dimensions,
      shape: Shape::Dimensions,
    })
  }
}

/// A page margin: one value for all sides, or per-side values (a side left out
/// is `auto`).
enum MarginInput {
  Uniform(SideInput),
  Sides(Sides),
}

impl<'de> Deserialize<'de> for MarginInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(Choice {
      expected: "a number in CSS px, `\"auto\"`, or `{ top?, right?, bottom?, left? }`",
      invalid_str: Some(|expected, value| margin_str_error("`margin`", expected, value)),
      scalar: Self::Uniform,
      object: Self::Sides,
      shape: Shape::Fields,
    })
  }
}

#[derive(Deserialize)]
struct Sides {
  top: Option<SideInput>,
  right: Option<SideInput>,
  bottom: Option<SideInput>,
  left: Option<SideInput>,
}

/// One side: a length in px, or a keyword for a size the renderer works out.
enum SideInput {
  Px(f32),
  Keyword(MarginKeyword),
}

impl<'de> Deserialize<'de> for SideInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(Choice {
      expected: "a number in CSS px or `\"auto\"`",
      invalid_str: Some(|expected, value| margin_str_error("`margin` side", expected, value)),
      scalar: Self::Px,
      object: Self::Keyword,
      shape: Shape::Keyword,
    })
  }
}

/// A margin the renderer sizes itself.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum MarginKeyword {
  /// The space the band on that side takes.
  Auto,
}

impl SideInput {
  fn margin(&self) -> PageMargin {
    match self {
      Self::Px(value) => PageMargin::Px(*value),
      Self::Keyword(MarginKeyword::Auto) => PageMargin::Auto,
    }
  }
}

fn margin_str_error(subject: &str, expected: &str, value: &str) -> String {
  format!(
    "{subject} takes {expected}, not \"{value}\". Set `margin` in a CSS `@page` rule for lengths with units."
  )
}

fn side_margin(side: &Option<SideInput>) -> PageMargin {
  side.as_ref().map(SideInput::margin).unwrap_or_default()
}

fn resolve_page(
  size: Option<&SizeInput>,
  landscape: bool,
  margin: Option<&MarginInput>,
) -> Result<PageOptions, String> {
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
        return Err(format!("unknown page size: {other}"));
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
    Some(MarginInput::Sides(Sides {
      top,
      right,
      bottom,
      left,
    })) => {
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
pub(super) enum PageRangeInput {
  Single(usize),
  Span(Span),
}

impl<'de> Deserialize<'de> for PageRangeInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(Choice {
      expected: "a page number or a span with from or to",
      invalid_str: None,
      scalar: Self::Single,
      object: Self::Span,
      shape: Shape::Fields,
    })
  }
}

#[derive(Deserialize)]
pub(super) struct Span {
  from: Option<usize>,
  to: Option<usize>,
}

impl From<PageRangeInput> for PageRange {
  fn from(input: PageRangeInput) -> Self {
    match input {
      PageRangeInput::Single(page) => PageRange::single(page),
      PageRangeInput::Span(Span { from, to }) => PageRange { from, to },
    }
  }
}

/// The paper color, parsed from a CSS color.
pub(super) fn page_background(color: Option<&str>) -> Result<Option<Color>, String> {
  color
    .map(|color| {
      Color::from_css_str(color).map_err(|_| format!("backgroundColor is not a color: {color}"))
    })
    .transpose()
}

/// Options for rendering a PDF, with each band as the binding's type `B` reads it.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PdfRenderOptions<B> {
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
  pub(super) background_color: Option<String>,
  /// Band repeated at the top of every page. Nodes classed `pageNumber` /
  /// `totalPages` receive the counters, optionally formatted by a
  /// supported `@counter-style` name in the same class list.
  pub(super) header: Option<B>,
  /// Band repeated at the bottom of every page; same class hooks as `header`.
  pub(super) footer: Option<B>,
  /// What some pages draw differently from the rest.
  pub(super) pages: Option<PageRulesInput<B>>,
  /// The pages the output keeps, 1-based. Page counters keep their full-output
  /// numbers.
  pub(super) page_ranges: Option<Vec<PageRangeInput>>,
  /// Pre-fetched images keyed by URL.
  pub(super) images: Option<Vec<ImageSource>>,
  /// The image `src` each grapheme cluster draws as, in place of its glyphs.
  pub(super) grapheme_images: Option<GraphemeImages>,
  /// CSS to apply before layout: stylesheet text, or a rule written as an
  /// object.
  pub(super) css: Option<Vec<CssSource>>,
  /// Per-render font stack: ordered family names used as the fallback chain.
  pub font_families: Option<Vec<String>>,
  /// The fonts the render lists and the ones that failed.
  #[serde(default)]
  pub font_scope: FontScope,
  /// Default BCP-47 language tag applied to the root.
  pub(super) lang: Option<String>,
  /// Document metadata written to the PDF's info dictionary.
  pub(super) metadata: Option<PdfMetadata>,
  /// Generates a PDF outline (bookmarks) from `h1`–`h6` headings.
  pub(super) outline: Option<bool>,
  /// PDF/A conformance level: "2a", "2b", "2u", "3a", "3b", "3u", "4" or
  /// "4f".
  pub(super) pdfa: Option<PdfaInput>,
  /// Structure-tree emission: `false`, `true` (default), or `"ua1"` / `"ua2"`
  /// to also validate against that accessibility standard.
  pub(super) tagged: Option<TaggedInput>,
  /// Files attached to the document.
  pub(super) attachments: Option<Vec<Attachment>>,
  /// What a character no registered font covers turns into: `"error"`
  /// (default), `"placeholder"` or `"blank"`.
  pub(super) uncovered_text: Option<UncoveredTextInput>,
}

/// `uncoveredText` names accepted from JS.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum UncoveredTextInput {
  Error,
  Placeholder,
  Blank,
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

/// What one kind of page draws instead of the document's own setting.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PageOverrideInput<B> {
  pub(super) header: Option<B>,
  pub(super) footer: Option<B>,
}

/// Overrides keyed by the pages they cover.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PageRulesInput<B> {
  pub(super) first: Option<PageOverrideInput<B>>,
  pub(super) last: Option<PageOverrideInput<B>>,
  pub(super) odd: Option<PageOverrideInput<B>>,
  pub(super) even: Option<PageOverrideInput<B>>,
}

impl<B> PdfRenderOptions<B> {
  /// The single-page viewport or the paged geometry, rejecting a mix of both.
  pub(super) fn geometry(&self) -> Result<(Viewport, Option<PageOptions>), String> {
    let paged_field_set = self.size.is_some()
      || self.landscape.is_some()
      || self.margin.is_some()
      || self.header.is_some()
      || self.footer.is_some()
      || self.pages.is_some()
      || self.page_ranges.is_some();

    match self.viewport {
      Some(_) if paged_field_set => Err(
        "viewport is mutually exclusive with the paged options (size, landscape, margin, header, footer, pages, pageRanges)"
          .to_owned(),
      ),
      Some(input) => Ok((Viewport::new((input.width, input.height)), None)),
      None => Ok((
        Viewport::default(),
        Some(resolve_page(
          self.size.as_ref(),
          self.landscape.unwrap_or(false),
          self.margin.as_ref(),
        )?),
      )),
    }
  }
}

#[cfg(test)]
mod tests {
  use serde_json::{from_value, json};

  use super::PdfRenderOptions;

  #[test]
  fn pdf_option_shapes() {
    for (field, accepted, rejected) in [
      (
        "size",
        json!(["a4", {"width": 4.5, "height": 9}, [1, 2]]),
        json!([true, 5, {"width": 1}, [1], [1, 2, 3], {"width": {}, "height": 2}]),
      ),
      (
        "margin",
        json!([0, -1.5, "auto", {}, {"left": null, "top": "auto", "right": 3}, {"bottom": {"auto": null}}]),
        json!([false, "zero", [], {"top": false}, {"left": {"auto": null, "other": 0}}, {"right": []}]),
      ),
      (
        "pageRanges",
        json!([[1, {"to": 4}, {"from": 5}, {}, {"from": null, "to": 7}]]),
        json!([1, [-1], [1.5], ["2"], [[1, 2]], [{"from": []}], [{"to": -2}]]),
      ),
      (
        "tagged",
        json!([true, false, "ua1", "ua2", {"ua1": null}]),
        json!([1, "ua3", [], {}, {"ua2": true}, {"ua1": null, "ua2": null}]),
      ),
    ] {
      for (values, valid) in [(accepted, true), (rejected, false)] {
        for value in values.as_array().unwrap() {
          let input = json!({(field): value});
          let result = from_value::<PdfRenderOptions<()>>(input.clone());
          assert_eq!(result.is_ok(), valid, "{input}: {:?}", result.err());
        }
      }
    }
  }

  #[test]
  fn margin_string_error_explains_accepted_forms() {
    let uniform = from_value::<PdfRenderOptions<()>>(json!({"margin": "16mm"}))
      .err()
      .expect("margin string should fail")
      .to_string();
    assert!(
      uniform.contains("CSS px") && uniform.contains("@page") && uniform.contains("16mm"),
      "unexpected uniform margin error: {uniform}"
    );

    let side = from_value::<PdfRenderOptions<()>>(json!({"margin": {"top": "16mm"}}))
      .err()
      .expect("margin side string should fail")
      .to_string();
    assert!(
      side.contains("CSS px") && side.contains("@page") && side.contains("16mm"),
      "unexpected side margin error: {side}"
    );
  }
}

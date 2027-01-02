//! Deserialization of the render/measure option object, and the geometry and
//! image resolution it drives.

use std::fmt;

use serde::{
  Deserialize, Deserializer,
  de::{Error, Visitor},
};
use takumi_core::{
  geometry::{Rect, Size},
  layout::inline::GraphemeImages,
  style::{
    Color, CssSource, FromCssStr, Length, SizingContext,
    page_rule::{PageDescriptors, PageSize},
  },
  viewport::Viewport,
};
use takumi_pdf::{
  Attachment, PageMargin, PageMargins, PageOptions, PageRange, PdfMetadata, UncoveredText,
};

use super::{
  choice::{Shape, impl_choice},
  metadata::{PdfaInput, TaggedInput},
};
use crate::{FontScope, input::ImageSource, number};

/// Visitor that accepts a number in CSS px or a CSS length string.
struct PxOrCss<T> {
  expected: &'static str,
  from_px: fn(f64) -> T,
  from_str: fn(&str) -> Result<T, String>,
}

impl<T> Visitor<'_> for PxOrCss<T> {
  type Value = T;

  fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(self.expected)
  }

  fn visit_u64<E: Error>(self, value: u64) -> Result<T, E> {
    Ok((self.from_px)(value as f64))
  }

  fn visit_i64<E: Error>(self, value: i64) -> Result<T, E> {
    Ok((self.from_px)(value as f64))
  }

  fn visit_f64<E: Error>(self, value: f64) -> Result<T, E> {
    Ok((self.from_px)(value))
  }

  fn visit_str<E: Error>(self, value: &str) -> Result<T, E> {
    (self.from_str)(value).map_err(E::custom)
  }
}

fn default_page_sizing() -> SizingContext {
  SizingContext::builder()
    .viewport(Viewport::print_page(Size {
      width: PageOptions::A4.width,
      height: PageOptions::A4.height,
    }))
    .build()
}

/// A non-negative length in CSS px or a CSS length string such as `"210mm"`.
#[derive(Clone)]
enum SheetLength {
  Px(f64),
  Css(Length),
}

impl SheetLength {
  fn to_px(&self, sizing: &SizingContext) -> f32 {
    match self {
      Self::Px(value) => *value as f32,
      Self::Css(length) => length.to_px(sizing, 0.0),
    }
  }

  fn to_u32<E: Error>(&self, name: &str, sizing: &SizingContext) -> Result<u32, E> {
    let value = match self {
      Self::Px(value) => *value,
      Self::Css(length) => f64::from(length.to_px(sizing, 0.0)),
    };

    number::round(name, value)
  }
}

impl<'de> Deserialize<'de> for SheetLength {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(PxOrCss {
      expected: "a number in CSS px or a CSS length such as \"210mm\" or \"8.5in\"",
      from_px: Self::Px,
      from_str: |value| {
        PageSize::parse_length(value)
          .map(Self::Css)
          .ok_or_else(|| {
            format!(
              "invalid CSS length \"{value}\". Pass a number in CSS px or a non-negative CSS length such as \"210mm\", \"8.5in\", or \"800px\"."
            )
          })
      },
    })
  }
}

fn viewport_width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
  SheetLength::deserialize(deserializer)?.to_u32("width", &default_page_sizing())
}

fn viewport_optional_height<'de, D: Deserializer<'de>>(
  deserializer: D,
) -> Result<Option<u32>, D::Error> {
  Option::<SheetLength>::deserialize(deserializer)?
    .map(|length| length.to_u32("height", &default_page_sizing()))
    .transpose()
}

/// Explicit page dimensions in CSS px or CSS length strings.
#[derive(Deserialize)]
struct Dimensions {
  width: SheetLength,
  height: SheetLength,
}

/// Viewport for single-page output. A missing height sizes the page to the
/// laid-out content.
#[derive(Deserialize, Clone, Copy)]
struct ViewportInput {
  #[serde(deserialize_with = "viewport_width")]
  width: u32,
  #[serde(default, deserialize_with = "viewport_optional_height")]
  height: Option<u32>,
}

/// A CSS `@page` `size` string: preset, orientation, or one/two lengths.
struct PageSizeInput(PageSize);

impl<'de> Deserialize<'de> for PageSizeInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct PageSizeVisitor;

    impl Visitor<'_> for PageSizeVisitor {
      type Value = PageSizeInput;

      fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a page size string such as \"a4\", \"letter landscape\", or \"210mm 297mm\"")
      }

      fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
        PageSize::parse_str(value)
          .map(PageSizeInput)
          .ok_or_else(|| {
            E::custom(format!(
              "unknown page size \"{value}\". Pass a preset such as \"a4\" or \"letter\", an orientation such as \"letter landscape\", or CSS lengths such as \"210mm 297mm\"."
            ))
          })
      }
    }

    deserializer.deserialize_str(PageSizeVisitor)
  }
}

/// A page size: a CSS `@page` `size` string (`"a4"`, `"letter landscape"`,
/// `"210mm 297mm"`) or explicit dimensions.
enum SizeInput {
  Css(PageSizeInput),
  Dimensions(Dimensions),
}

impl_choice!(
  SizeInput,
  "a page size string or dimensions with width and height",
  Self::Css,
  Self::Dimensions,
  Shape::Dimensions
);

/// A page margin: one value or CSS shorthand for all sides, or per-side values
/// (a side left out is `auto`).
enum MarginInput {
  Shorthand(MarginShorthand),
  Sides(Sides),
}

impl_choice!(
  MarginInput,
  "a number in CSS px, a CSS margin such as `\"2cm\"` or `\"1cm 2cm\"`, `\"auto\"`, or `{ top?, right?, bottom?, left? }`",
  Self::Shorthand,
  Self::Sides,
  Shape::Fields
);

/// A uniform number in CSS px, or a CSS `margin` shorthand string (1–4 lengths or `auto`).
enum MarginShorthand {
  Px(f32),
  Css(Rect<Length>),
}

impl<'de> Deserialize<'de> for MarginShorthand {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(PxOrCss {
      expected: "a number in CSS px, a CSS margin such as \"2cm\" or \"1cm 2cm\", or \"auto\"",
      from_px: |value| Self::Px(value as f32),
      from_str: |value| {
        PageDescriptors::parse_margin(value)
          .map(Self::Css)
          .ok_or_else(|| {
            format!(
              "`margin` takes a number in CSS px, a CSS margin such as \"2cm\" or \"1cm 2cm\", \"auto\", or `{{ top?, right?, bottom?, left? }}`, not \"{value}\"."
            )
          })
      },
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

/// One side: a length in px, a CSS length string, or `"auto"`.
enum SideInput {
  Px(f32),
  Css(Length),
}

impl<'de> Deserialize<'de> for SideInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(PxOrCss {
      expected: "a number in CSS px, a CSS length such as \"20mm\" or \"1in\", or \"auto\"",
      from_px: |value| Self::Px(value as f32),
      from_str: |value| {
        PageDescriptors::parse_margin_side(value)
          .map(Self::Css)
          .ok_or_else(|| {
            format!(
              "`margin` side takes a number in CSS px, a CSS length such as \"20mm\" or \"1in\", or \"auto\", not \"{value}\"."
            )
          })
      },
    })
  }
}

fn resolve_length_margin(length: &Length, sizing: &SizingContext, basis: f32) -> PageMargin {
  match length {
    Length::Auto => PageMargin::Auto,
    other => PageMargin::Px(other.to_px(sizing, basis)),
  }
}

impl SideInput {
  fn resolve(&self, sizing: &SizingContext, basis: f32) -> PageMargin {
    match self {
      Self::Px(value) => PageMargin::Px(*value),
      Self::Css(length) => resolve_length_margin(length, sizing, basis),
    }
  }
}

fn side_margin(side: &Option<SideInput>, sizing: &SizingContext, basis: f32) -> PageMargin {
  side
    .as_ref()
    .map(|side| side.resolve(sizing, basis))
    .unwrap_or_default()
}

fn resolve_page(
  size: Option<&SizeInput>,
  landscape: bool,
  margin: Option<&MarginInput>,
) -> PageOptions {
  let mut page = match size {
    None => PageOptions::A4,
    Some(SizeInput::Dimensions(dimensions)) => {
      let sizing = default_page_sizing();

      PageOptions {
        width: dimensions.width.to_px(&sizing),
        height: dimensions.height.to_px(&sizing),
        ..PageOptions::A4
      }
    }
    Some(SizeInput::Css(PageSizeInput(size))) => {
      let base = Size {
        width: PageOptions::A4.width,
        height: PageOptions::A4.height,
      };
      let sizing = default_page_sizing();
      let Size { width, height } = size.clone().resolve(base, &sizing);

      PageOptions {
        width,
        height,
        ..PageOptions::A4
      }
    }
  };

  if landscape {
    page = page.landscape();
  }

  let sizing = SizingContext::builder()
    .viewport(Viewport::print_page(Size {
      width: page.width,
      height: page.height,
    }))
    .build();

  match margin {
    None => {}
    Some(MarginInput::Shorthand(MarginShorthand::Px(value))) => {
      page.margin = PageMargins::uniform(*value);
    }
    Some(MarginInput::Shorthand(MarginShorthand::Css(sides))) => {
      page.margin = PageMargins {
        top: resolve_length_margin(&sides.top, &sizing, page.height),
        right: resolve_length_margin(&sides.right, &sizing, page.width),
        bottom: resolve_length_margin(&sides.bottom, &sizing, page.height),
        left: resolve_length_margin(&sides.left, &sizing, page.width),
      };
    }
    Some(MarginInput::Sides(Sides {
      top,
      right,
      bottom,
      left,
    })) => {
      page.margin = PageMargins {
        top: side_margin(top, &sizing, page.height),
        right: side_margin(right, &sizing, page.width),
        bottom: side_margin(bottom, &sizing, page.height),
        left: side_margin(left, &sizing, page.width),
      };
    }
  }

  page
}

/// One entry of `pageRanges`: a 1-based page number, or an inclusive span.
pub(super) enum PageRangeInput {
  Single(usize),
  Span(Span),
}

impl_choice!(
  PageRangeInput,
  "a page number or a span with from or to",
  Self::Single,
  Self::Span,
  Shape::Fields
);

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
  /// Page margin: a number in CSS px, a CSS margin string, `"auto"`, or
  /// per-side values.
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
        )),
      )),
    }
  }
}

#[cfg(test)]
mod tests {
  use serde_json::{from_value, json};
  use takumi_core::units::{ONE_CM_IN_PX, ONE_IN_PX, ONE_MM_IN_PX};
  use takumi_pdf::PageMargin;

  use super::PdfRenderOptions;

  #[test]
  fn pdf_option_shapes() {
    for (field, accepted, rejected) in [
      (
        "size",
        json!([
          "a4",
          "letter landscape",
          "210mm 297mm",
          "100mm",
          {"width": 4.5, "height": 9},
          {"width": "210mm", "height": "297mm"},
          [1, 2],
          ["8.5in", "11in"]
        ]),
        json!([
          true,
          5,
          "tabloid",
          "210",
          {"width": 1},
          {"width": "auto", "height": "297mm"},
          {"width": "-10mm", "height": "297mm"},
          [1],
          [1, 2, 3],
          {"width": {}, "height": 2}
        ]),
      ),
      (
        "viewport",
        json!([
          {"width": 600},
          {"width": 600, "height": 300},
          {"width": "80mm"},
          {"width": "80mm", "height": "200mm"}
        ]),
        json!([
          {"width": -1},
          {"width": "80"},
          {"width": "auto"},
          {"width": "50%"},
          {"width": "80mm", "height": "-10mm"}
        ]),
      ),
      (
        "margin",
        json!([
          0,
          -1.5,
          "auto",
          "2cm",
          "1cm 2cm",
          "auto 20mm",
          "10%",
          {},
          {"left": null, "top": "auto", "right": 3, "bottom": "1in"}
        ]),
        json!([
          false,
          "zero",
          "20",
          "1cm extra",
          [],
          {"top": false},
          {"top": "1cm 2cm"},
          {"left": {"auto": null}},
          {"right": []}
        ]),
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
      (
        "pdfa",
        json!(["2a", "2b", "2u", "3a", "3b", "3u", "4", "4f", {"2b": null}]),
        json!([4, true, "1b", [], {}, {"2b": true}]),
      ),
      (
        "uncoveredText",
        json!(["error", "placeholder", "blank", {"blank": null}]),
        json!([false, 0, "warn", [], {}, {"blank": true}]),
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
  fn resolves_css_lengths_in_margin_size_and_viewport() {
    let options = from_value::<PdfRenderOptions<()>>(json!({
      "size": "letter landscape",
      "margin": "auto 2cm"
    }))
    .unwrap();
    let (_, page) = options.geometry().unwrap();
    let page = page.unwrap();

    assert!((page.width - 11.0 * ONE_IN_PX).abs() < 0.01);
    assert!((page.height - 8.5 * ONE_IN_PX).abs() < 0.01);
    assert!(matches!(page.margin.top, PageMargin::Auto));
    assert!(matches!(page.margin.bottom, PageMargin::Auto));
    match (page.margin.left, page.margin.right) {
      (PageMargin::Px(left), PageMargin::Px(right)) => {
        assert!((left - 2.0 * ONE_CM_IN_PX).abs() < 0.01);
        assert!((right - 2.0 * ONE_CM_IN_PX).abs() < 0.01);
      }
      _ => panic!("expected px left/right margins"),
    }

    let viewport_opts = from_value::<PdfRenderOptions<()>>(json!({
      "viewport": { "width": "80mm", "height": "200mm" }
    }))
    .unwrap();
    let (viewport, page) = viewport_opts.geometry().unwrap();
    assert!(page.is_none());
    assert_eq!(
      viewport.size.width,
      Some((80.0 * ONE_MM_IN_PX).round() as u32)
    );
    assert_eq!(
      viewport.size.height,
      Some((200.0 * ONE_MM_IN_PX).round() as u32)
    );
  }

  #[test]
  fn invalid_string_errors_quote_the_value() {
    let uniform = from_value::<PdfRenderOptions<()>>(json!({"margin": "20"}))
      .err()
      .expect("unitless margin should fail")
      .to_string();
    assert!(
      uniform.contains("\"20\"") && uniform.contains("2cm"),
      "{uniform}"
    );

    let side = from_value::<PdfRenderOptions<()>>(json!({"margin": {"top": "1cm 2cm"}}))
      .err()
      .expect("multi-value margin side should fail")
      .to_string();
    assert!(side.contains("\"1cm 2cm\""), "{side}");

    let size = from_value::<PdfRenderOptions<()>>(json!({"size": "tabloid"}))
      .err()
      .expect("unknown size should fail")
      .to_string();
    assert!(
      size.contains("unknown page size") && size.contains("\"tabloid\""),
      "{size}"
    );

    let viewport = from_value::<PdfRenderOptions<()>>(json!({"viewport": {"width": "80"}}))
      .err()
      .expect("unitless viewport width should fail")
      .to_string();
    assert!(viewport.contains("\"80\""), "{viewport}");
  }
}

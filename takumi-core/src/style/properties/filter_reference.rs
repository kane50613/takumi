//! SVG `<filter>` references in `filter: url(data:image/svg+xml,...)`.

use std::{str::from_utf8, sync::Arc};

use crate::{
  html::{
    dom::{AttributeNamespace, NodeData, NodeRef},
    markup::parse,
  },
  resources::data_url::{DataUrl, DataUrlError},
  svg::element::SvgElementKind,
};
#[cfg(feature = "svg-raster")]
use crate::{
  resources::{
    cache::Cache,
    image::{ImageError, resolve_svg_filter},
  },
  scene::SceneBounds,
  style::MapDirection,
  svg::filter::SvgFilter,
};

/// Error produced while parsing a filter reference.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum FilterReferenceError {
  /// The URL is not a `data:image/svg+xml` URI.
  #[error("filter url() must be a data:image/svg+xml URI")]
  UnsupportedUrl,
  /// The data URI could not be decoded.
  #[error("invalid data URI: {0}")]
  InvalidDataUri(&'static str),
  /// The document contains no `<filter>` element.
  #[error("no <filter> element found")]
  MissingFilterElement,
}

/// A validated SVG filter reference.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterReference {
  /// The `<filter>` markup, its `id` replaced with [`FilterReference::ID`].
  pub markup: Arc<str>,
}

impl FilterReference {
  /// The `id` attribute value guaranteed on [`FilterReference::markup`].
  pub const ID: &str = "takumi-filter";
  /// Parses a `filter: url(...)` value, `data:image/svg+xml` URIs only.
  pub(crate) fn from_url(url: &str) -> Result<Self, FilterReferenceError> {
    let decoded = DataUrl::decode(url).map_err(|error| match error {
      DataUrlError::Malformed => FilterReferenceError::UnsupportedUrl,
      DataUrlError::Undecodable => FilterReferenceError::InvalidDataUri("undecodable body"),
    })?;

    if decoded.mime != "image/svg+xml" {
      return Err(FilterReferenceError::UnsupportedUrl);
    }

    let text = from_utf8(&decoded.bytes)
      .map_err(|_| FilterReferenceError::InvalidDataUri("body is not UTF-8"))?;

    Self::from_markup(text)
  }

  /// The first `<filter>` element in `markup`, a filter or an `<svg>` document holding one, as
  /// [`filter_markup`] writes it.
  fn from_markup(markup: &str) -> Result<Self, FilterReferenceError> {
    // Inside `<svg>`, the parser keeps a lone `<filter>` and its primitives in the SVG namespace.
    let dom = parse(&format!("<svg>{markup}</svg>"), false);
    let filter = first_filter(dom.document()).ok_or(FilterReferenceError::MissingFilterElement)?;

    Ok(Self {
      markup: filter_markup(filter).into(),
    })
  }
}

#[cfg(feature = "svg-raster")]
impl FilterReference {
  /// The filter resolved against `reference_box`, Blink's `FilterReferenceBox`, none where the
  /// reference is invalid, which hides the element.
  pub fn filter(&self, reference_box: SceneBounds) -> Result<Option<Arc<SvgFilter>>, ImageError> {
    self.filter_with_cache(&Cache::shared(), reference_box)
  }

  /// The filter with the image limits of the renderer's cache.
  pub fn filter_with_cache(
    &self,
    cache: &Cache,
    reference_box: SceneBounds,
  ) -> Result<Option<Arc<SvgFilter>>, ImageError> {
    self.resolve(Some(cache), reference_box)
  }

  fn resolve(
    &self,
    cache: Option<&Cache>,
    reference_box: SceneBounds,
  ) -> Result<Option<Arc<SvgFilter>>, ImageError> {
    resolve_svg_filter(
      &self.markup,
      Self::ID,
      reference_box.right.abs_diff(reference_box.left),
      reference_box.bottom.abs_diff(reference_box.top),
      cache,
    )
  }

  /// Skia's `SkImageFilter::filterBounds` for the image filter Blink builds the reference as, in a
  /// layer whose reference box is at `reference_box`: forward the filter region its crops keep,
  /// and in reverse the source its primitives read. An invalid reference maps `bounds` unchanged,
  /// as cc's `FilterOperation::MapRect` maps one with no image filter.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:cc/paint/filter_operation.cc>
  pub(crate) fn map_bounds(
    &self,
    bounds: SceneBounds,
    reference_box: SceneBounds,
    direction: MapDirection,
  ) -> SceneBounds {
    let Ok(Some(filter)) = self.resolve(None, reference_box) else {
      return bounds;
    };

    match direction {
      MapDirection::Forward => filter.region_in(reference_box),
      MapDirection::Reverse => {
        filter
          .source_bounds_in(bounds, reference_box)
          .unwrap_or(SceneBounds {
            right: bounds.left,
            bottom: bounds.top,
            ..bounds
          })
      }
    }
  }
}

/// The first `filter` element at or under `root`, in document order.
fn first_filter(root: NodeRef<'_>) -> Option<NodeRef<'_>> {
  let mut pending = vec![root];

  while let Some(node) = pending.pop() {
    if node.svg_element_name() == Some("filter") {
      return Some(node);
    }

    let start = pending.len();

    pending.extend(node.children());
    pending[start..].reverse();
  }

  None
}

/// `filter` as XML under the id [`FilterReference::ID`], with only the filter primitives under it
/// and only the attributes [`FILTER_ATTRIBUTES`] names. The SVG backend writes this markup into its
/// output as is, so text and values are escaped and stay inside the filter.
fn filter_markup(filter: NodeRef<'_>) -> String {
  enum Step<'a> {
    Open(NodeRef<'a>),
    Close(&'a str),
  }

  let mut out = format!(r#"<filter id="{}""#, FilterReference::ID);

  write_attributes(&mut out, filter);
  out.push('>');

  let mut steps = vec![Step::Close("filter")];

  steps.extend(filter.children().rev().map(Step::Open));

  while let Some(step) = steps.pop() {
    match step {
      Step::Open(node) => match node.data() {
        NodeData::Text(text) => escape_into(&mut out, text, false),
        NodeData::Element { .. } => {
          let Some(name) = node
            .svg_element_name()
            .filter(|name| SvgElementKind::from_tag(name) == SvgElementKind::FilterPrimitive)
          else {
            continue;
          };

          out.push('<');
          out.push_str(name);
          write_attributes(&mut out, node);

          if node.children().next().is_none() {
            out.push_str("/>");
            continue;
          }

          out.push('>');
          steps.push(Step::Close(name));
          steps.extend(node.children().rev().map(Step::Open));
        }
        _ => {}
      },
      Step::Close(name) => {
        out.push_str("</");
        out.push_str(name);
        out.push('>');
      }
    }
  }

  out
}

/// The attributes a `filter` element and its primitives read, in Filter Effects Level 1.
/// <https://drafts.fxtf.org/filter-effects/>
const FILTER_ATTRIBUTES: [&str; 63] = [
  "amplitude",
  "azimuth",
  "baseFrequency",
  "bias",
  "color",
  "color-interpolation-filters",
  "diffuseConstant",
  "divisor",
  "dx",
  "dy",
  "edgeMode",
  "elevation",
  "exponent",
  "filterUnits",
  "flood-color",
  "flood-opacity",
  "height",
  "href",
  "image-rendering",
  "in",
  "in2",
  "intercept",
  "k1",
  "k2",
  "k3",
  "k4",
  "kernelMatrix",
  "kernelUnitLength",
  "lighting-color",
  "limitingConeAngle",
  "mode",
  "numOctaves",
  "offset",
  "operator",
  "order",
  "pointsAtX",
  "pointsAtY",
  "pointsAtZ",
  "preserveAlpha",
  "preserveAspectRatio",
  "primitiveUnits",
  "radius",
  "result",
  "scale",
  "seed",
  "slope",
  "specularConstant",
  "specularExponent",
  "stdDeviation",
  "stitchTiles",
  "style",
  "surfaceScale",
  "tableValues",
  "targetX",
  "targetY",
  "type",
  "values",
  "width",
  "x",
  "xChannelSelector",
  "y",
  "yChannelSelector",
  "z",
];

/// Writes the attributes of `element` that [`FILTER_ATTRIBUTES`] names, an `xlink:href` as the
/// `href` it stands for where the element has none.
fn write_attributes(out: &mut String, element: NodeRef<'_>) {
  let NodeData::Element { attrs, .. } = element.data() else {
    return;
  };

  for attribute in attrs {
    let name = &*attribute.local;
    let is_read = match attribute.ns {
      AttributeNamespace::None => FILTER_ATTRIBUTES.contains(&name),
      AttributeNamespace::Xlink => {
        name == "href"
          && !attrs
            .iter()
            .any(|other| other.ns == AttributeNamespace::None && &*other.local == "href")
      }
      AttributeNamespace::Xml | AttributeNamespace::Xmlns => false,
    };

    if !is_read {
      continue;
    }

    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape_into(out, &attribute.value, true);
    out.push('"');
  }
}

/// Appends `text` to `out` with the characters XML gives meaning escaped. In an `attribute` those
/// include the white space an XML reader turns into spaces.
/// <https://www.w3.org/TR/xml/#AVNormalize>
fn escape_into(out: &mut String, text: &str, attribute: bool) {
  for character in text.chars() {
    match character {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      '\t' if attribute => out.push_str("&#9;"),
      '\n' if attribute => out.push_str("&#10;"),
      '\r' => out.push_str("&#13;"),
      _ => out.push(character),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  #[cfg(all(feature = "svg-raster", feature = "png"))]
  use crate::resources::{
    cache::CacheOptions,
    image::{ImageLimits, to_data_url},
    image_buffer::ImageBuffer,
  };

  #[test]
  fn extracts_filter_and_injects_id() {
    let reference = FilterReference::from_markup(
      r#"<filter color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="2"/></filter>"#,
    )
    .unwrap();
    assert!(
      reference
        .markup
        .starts_with(r#"<filter id="takumi-filter""#)
    );
    assert!(reference.markup.ends_with("</filter>"));
  }

  #[test]
  fn replaces_existing_id() {
    let reference =
      FilterReference::from_markup(r#"<filter id="dither"><feFlood flood-color="red"/></filter>"#)
        .unwrap();
    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter"><feFlood flood-color="red"/></filter>"#
    );
  }

  #[test]
  fn replaces_whitespace_and_entity_id() {
    let reference =
      FilterReference::from_markup("<filter id = 'a&#98;c'><feFlood/></filter>").unwrap();
    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter"><feFlood/></filter>"#
    );
  }

  #[test]
  fn finds_filter_inside_svg_document() {
    let reference = FilterReference::from_markup(
      r#"<svg xmlns="http://www.w3.org/2000/svg"><defs><filter id="f"><feFlood/></filter></defs><rect/></svg>"#,
    )
    .unwrap();
    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter"><feFlood/></filter>"#
    );
  }

  #[test]
  fn rejects_missing_filter() {
    assert_eq!(
      FilterReference::from_markup(r"<svg><rect/></svg>",),
      Err(FilterReferenceError::MissingFilterElement)
    );
  }

  #[test]
  fn keeps_only_filter_primitives() {
    let reference = FilterReference::from_markup(
      "<filter><feFlood/><script>alert(1)</script><foreignObject><style></filter><script>x</script></style></foreignObject></filter>",
    )
    .unwrap();

    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter"><feFlood/></filter>"#
    );
  }

  #[test]
  fn keeps_only_the_attributes_a_filter_reads() {
    let reference = FilterReference::from_markup(
      r#"<filter class="a" onload="b" x="0"><feFlood id="c" data-name="d" onclick="e" flood-color="red"/><feImage xlink:href="f"/><feImage xlink:href="g" href="h"/></filter>"#,
    )
    .unwrap();

    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter" x="0"><feFlood flood-color="red"/><feImage href="f"/><feImage href="h"/></filter>"#
    );
  }

  #[test]
  fn escapes_attribute_values_and_drops_unreadable_names() {
    let reference = FilterReference::from_markup(
      r#"<filter><feFlood flood-color='"><script>' a"b="c"/></filter>"#,
    )
    .unwrap();

    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter"><feFlood flood-color="&quot;&gt;&lt;script&gt;"/></filter>"#
    );
  }

  #[test]
  fn white_space_in_an_attribute_reads_back_the_same() {
    let reference = FilterReference::from_markup(
      r#"<filter><feFlood result="a&#9;b"/><feOffset in="a&#9;b" dx="2"/></filter>"#,
    )
    .unwrap();

    assert_eq!(
      &*reference.markup,
      r#"<filter id="takumi-filter"><feFlood result="a&#9;b"/><feOffset in="a&#9;b" dx="2"/></filter>"#
    );
  }

  #[test]
  fn from_url_decodes_percent_encoding() {
    let reference = FilterReference::from_url(
      "data:image/svg+xml,%3Cfilter%3E%3CfeGaussianBlur stdDeviation='2'/%3E%3C/filter%3E",
    )
    .unwrap();
    assert!(reference.markup.contains("feGaussianBlur"));
  }

  #[test]
  fn from_url_rejects_non_data() {
    assert_eq!(
      FilterReference::from_url("https://example.com/f.svg"),
      Err(FilterReferenceError::UnsupportedUrl)
    );
    assert_eq!(
      FilterReference::from_url("#local"),
      Err(FilterReferenceError::UnsupportedUrl)
    );
  }

  #[cfg(all(feature = "svg-raster", feature = "png"))]
  #[test]
  fn image_limits_reach_the_images_of_a_filter() {
    let png = ImageBuffer::new(8, 8).unwrap().encode_png().unwrap();
    let reference = FilterReference::from_markup(&format!(
      r#"<filter><feImage href="{}"/></filter>"#,
      to_data_url("image/png", &png)
    ))
    .unwrap();
    let reference_box = SceneBounds {
      left: 0,
      top: 0,
      right: 8,
      bottom: 8,
    };
    let filter = |limits| {
      let cache = CacheOptions::builder().image_limits(limits).build();

      format!(
        "{:?}",
        reference.filter_with_cache(&cache, reference_box).unwrap()
      )
    };

    assert_ne!(
      filter(ImageLimits::default()),
      filter(ImageLimits::builder().max_dimension(4).build())
    );
  }
}

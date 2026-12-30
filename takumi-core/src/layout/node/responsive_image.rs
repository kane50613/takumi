//! Which candidate of `srcset` and `<picture>` an `<img>` draws, chosen once before the cascade so
//! that layout, painting and `RenderNeeds` read one URL.

use std::{cmp::Ordering, mem::replace, sync::Arc};

use cssparser::Parser;

use crate::{
  layout::node::{HtmlTag, ImageSourceInput, Node, NodeKind, image::size_attribute},
  resources::image_decoder::decodes_mime,
  style::{FromCss, Length, MediaQueryList, SizingContext, values::number},
  viewport::Viewport,
};

/// What source selection changed on an `<img>`.
#[derive(Debug, Clone)]
pub(crate) struct Selection {
  /// The source as given, which the `src` attribute keeps reading.
  pub authored_src: Option<ImageSourceInput>,
  /// The chosen candidate's pixel density, Blink's `ImageCandidate::Density`.
  pub density: f32,
  /// The `width` and `height` of the chosen `<source>`, when it has either.
  pub dimensions: Option<[Option<Length>; 2]>,
}

/// An entry of `srcset`, or the `src` of the `<img>`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Candidate<'a> {
  url: &'a str,
  width: Option<u32>,
  density: Option<f32>,
  is_src: bool,
}

/// Chooses the source of each `<img>` under `root` for `viewport`.
pub(crate) fn select_image_sources(root: &mut Node, viewport: Viewport) {
  if root.is_element(HtmlTag::Img) {
    root.select_source(&[], viewport);
  }

  let mut stack = vec![root];

  while let Some(node) = stack.pop() {
    let in_picture = node.is_element(HtmlTag::Picture);
    let NodeKind::Container { children } = &mut node.kind else {
      continue;
    };

    for index in 0..children.len() {
      let (preceding, rest) = children.split_at_mut(index);

      if let Some(img) = rest
        .first_mut()
        .filter(|child| child.is_element(HtmlTag::Img))
      {
        img.select_source(if in_picture { preceding } else { &[] }, viewport);
      }
    }

    stack.extend(children);
  }
}

impl Node {
  /// The density of the image the node draws.
  pub(crate) fn image_density(&self) -> f32 {
    self
      .metadata
      .selection
      .as_ref()
      .map_or(1.0, |selection| selection.density)
  }

  /// The URL of each candidate in the element's `srcset`.
  pub(crate) fn srcset_urls(&self) -> impl Iterator<Item = &str> {
    self
      .attribute("srcset")
      .map(parse_srcset)
      .into_iter()
      .flatten()
      .map(|candidate| candidate.url)
  }

  /// Takes the candidate of the first `<source>` in `preceding` that applies, else of the
  /// `<img>`'s own `srcset` and `src`. Blink's `HTMLImageElement::FindBestFitImageFromPictureParent`
  /// and `BestFitSourceForImageAttributes`.
  fn select_source(&mut self, preceding: &[Node], viewport: Viewport) {
    let from_source = preceding
      .iter()
      .filter(|node| node.is_element(HtmlTag::Source))
      .find_map(|source| {
        let srcset = source.attribute("srcset")?;

        if !source.attribute("type").is_none_or(is_supported_type)
          || !source
            .attribute("media")
            .is_none_or(|media| media_matches(media, viewport))
        {
          return None;
        }

        let chosen = pick_best(
          parse_srcset(srcset),
          source_size(source.attribute("sizes"), viewport),
          viewport.effective_dpr(),
        )?;
        let dimensions = ["width", "height"].map(|name| source.attribute(name));
        let dimensions = dimensions
          .iter()
          .any(Option::is_some)
          .then(|| dimensions.map(|value| value.and_then(|value| size_attribute("img", value))));

        Some((chosen, dimensions))
      });
    let chosen = from_source.or_else(|| {
      let mut candidates = parse_srcset(self.attribute("srcset")?);
      let src = self
        .attribute("src")
        .map(str::trim_ascii)
        .filter(|src| !src.is_empty());

      candidates.extend(src.map(|url| Candidate {
        url,
        width: None,
        density: None,
        is_src: true,
      }));

      let chosen = pick_best(
        candidates,
        source_size(self.attribute("sizes"), viewport),
        viewport.effective_dpr(),
      )?;

      Some((chosen, None))
    });
    let Some(((candidate, density), dimensions)) = chosen else {
      return;
    };
    // The `src` candidate is what the node draws already.
    let url: Option<Arc<str>> = (!candidate.is_src).then(|| candidate.url.into());
    let NodeKind::Image(image) = &mut self.kind else {
      return;
    };
    let authored_src = url.map(|url| replace(&mut image.src, ImageSourceInput::Url(url)));

    self.metadata.selection = Some(Box::new(Selection {
      authored_src,
      // A `0x` candidate draws as large as a size can be. The floor keeps that size finite, as
      // Blink's saturated `LayoutUnit` does.
      density: density.max(f32::EPSILON),
      dimensions,
    }));
  }
}

/// Whether a `<source>` of `type` can be drawn. Blink's `SupportedImageType`.
fn is_supported_type(mime: &str) -> bool {
  let essence = mime.split(';').next().unwrap_or_default().trim_ascii();

  essence.is_empty() || decodes_mime(essence)
}

/// Whether the `media` of a `<source>` matches, a blank one matching all.
fn media_matches(media: &str, viewport: Viewport) -> bool {
  media.trim_ascii().is_empty()
    || MediaQueryList::parse(&mut Parser::new(media)).is_ok_and(|list| list.matches(viewport))
}

/// The CSS width `sizes` gives the image, `100vw` when no entry applies. `None` when it takes its
/// width from a viewport that has none. Blink's `SizesAttributeParser`; `auto` needs layout, so
/// its fallbacks apply.
fn source_size(sizes: Option<&str>, viewport: Viewport) -> Option<f32> {
  let sizing = SizingContext::for_media(viewport);
  let length = sizes.and_then(|sizes| {
    Parser::new(sizes)
      .parse_comma_separated(|entry| {
        let size = parse_source_size(entry, viewport, &sizing);

        while entry.next().is_ok() {}
        Ok::<_, cssparser::ParseError<()>>(size)
      })
      .ok()?
      .into_iter()
      .flatten()
      .next()
  });
  let size = length.unwrap_or_else(|| viewport.to_css(viewport.unit_width()));

  (size > 0.0 || viewport.size.width.is_some()).then_some(size.max(0.0))
}

/// The CSS width of one `<media-condition>? <length>` entry whose condition holds.
fn parse_source_size(
  entry: &mut Parser<'_>,
  viewport: Viewport,
  sizing: &SizingContext,
) -> Option<f32> {
  let start = entry.state();

  if !MediaQueryList::parse_condition(entry).is_some_and(|condition| condition.matches(viewport)) {
    entry.reset(&start);
  }

  let length = Length::from_css(entry).ok()?;
  let is_negative = length.literal().is_some_and(|(value, _)| value < 0.0);

  if length == Length::Auto || length.has_percentage() || is_negative || !entry.is_exhausted() {
    return None;
  }

  Some(viewport.to_css(length.to_px(sizing, 0.0)).max(0.0))
}

/// The candidates of a `srcset`, leaving out each one with a descriptor in error. Blink's
/// `ParseImageCandidatesFromSrcsetAttribute`, after
/// <https://html.spec.whatwg.org/multipage/images.html#parsing-a-srcset-attribute>.
fn parse_srcset(srcset: &str) -> Vec<Candidate<'_>> {
  let is_separator = |c: char| c == ',' || c.is_ascii_whitespace();
  let mut candidates = Vec::new();
  let mut rest = srcset.trim_start_matches(is_separator);

  while !rest.is_empty() {
    let end = rest
      .find(|c: char| c.is_ascii_whitespace())
      .unwrap_or(rest.len());
    let (url, after) = rest.split_at(end);
    let (url, descriptors, after) = if url.ends_with(',') {
      (url.trim_end_matches(','), Vec::new(), after)
    } else {
      let (descriptors, after) = tokenize_descriptors(after.trim_ascii_start());

      (url, descriptors, after)
    };

    if !url.is_empty()
      && let Some(candidate) = parse_descriptors(url, &descriptors)
    {
      candidates.push(candidate);
    }

    rest = after.trim_start_matches(is_separator);
  }

  candidates
}

/// The descriptors up to the next comma outside parentheses, and what follows it.
fn tokenize_descriptors(input: &str) -> (Vec<&str>, &str) {
  let mut tokens = Vec::new();
  let mut start = 0;
  let mut in_parentheses = false;

  for (index, byte) in input.bytes().enumerate() {
    if in_parentheses {
      in_parentheses = byte != b')';
    } else if byte == b',' {
      tokens.push(&input[start..index]);
      tokens.retain(|token| !token.is_empty());

      return (tokens, &input[index + 1..]);
    } else if byte.is_ascii_whitespace() {
      tokens.push(&input[start..index]);
      start = index + 1;
    } else if byte == b'(' {
      in_parentheses = true;
    }
  }

  tokens.push(&input[start..]);
  tokens.retain(|token| !token.is_empty());

  (tokens, "")
}

/// The candidate `url` with its `w` and `x` descriptors, `None` when one is in error. `h` is
/// checked and unused, as Blink's `SrcsetTwoDimensionalSizes` is not stable.
fn parse_descriptors<'a>(url: &'a str, descriptors: &[&str]) -> Option<Candidate<'a>> {
  let mut width = None;
  let mut height = None;
  let mut density = None;

  for descriptor in descriptors {
    let mut characters = descriptor.chars();
    let unit = characters.next_back()?;
    let value = characters.as_str();

    match unit {
      'w' if width.is_none() && density.is_none() => width = Some(parse_positive_integer(value)?),
      'h' if height.is_none() && density.is_none() => height = Some(parse_positive_integer(value)?),
      'x' if width.is_none() && height.is_none() && density.is_none() => {
        density = Some(parse_density(value)?);
      }
      _ => return None,
    }
  }

  (height.is_none() || width.is_some()).then_some(Candidate {
    url,
    width,
    density,
    is_src: false,
  })
}

fn parse_positive_integer(value: &str) -> Option<u32> {
  value
    .bytes()
    .all(|byte| byte.is_ascii_digit())
    .then(|| value.parse().ok())
    .flatten()
    .filter(|number| (1..=i32::MAX as u32).contains(number))
}

/// A non-negative
/// [valid floating-point number](https://html.spec.whatwg.org/multipage/common-microsyntaxes.html#valid-floating-point-number).
fn parse_density(value: &str) -> Option<f32> {
  if value.starts_with('+') || value.ends_with('.') {
    return None;
  }

  number::parse(value)
    .map(|density| density as f32)
    .filter(|density| density.is_finite() && *density >= 0.0)
}

/// The candidate for a `device_pixel_ratio` with its density, at the CSS width `source_size`.
/// Blink's `PickBestImageCandidate` and its `SrcsetSelectionMatchesImageSet` `SelectionLogic`.
fn pick_best(
  mut candidates: Vec<Candidate<'_>>,
  source_size: Option<f32>,
  device_pixel_ratio: f32,
) -> Option<(Candidate<'_>, f32)> {
  let has_widths = candidates.iter().any(|candidate| candidate.width.is_some());

  // No width to compare against: the widest candidate draws at its own size, as a `src` does.
  if has_widths && source_size.is_none() {
    let widest = candidates
      .into_iter()
      .filter(|candidate| candidate.width.is_some())
      .rev()
      .max_by_key(|candidate| candidate.width)?;

    return Some((widest, 1.0));
  }

  let density = |candidate: &Candidate| match (candidate.width, source_size) {
    (Some(width), Some(size)) => (f64::from(width) / f64::from(size)) as f32,
    _ => candidate.density.unwrap_or(1.0),
  };

  // Stable, so the first written of equal densities stays, and `src` comes after all of them.
  // Densities are never NaN, and `partial_cmp` holds `-0x` and `0x` equal, as `dedup_by` does.
  candidates.sort_by(|a, b| {
    density(a)
      .partial_cmp(&density(b))
      .unwrap_or(Ordering::Equal)
  });
  candidates.dedup_by(|later, kept| density(later) == density(kept));

  if has_widths {
    candidates.retain(|candidate| !candidate.is_src);
  }

  let chosen = candidates
    .iter()
    .find(|candidate| density(candidate) >= device_pixel_ratio)
    .or(candidates.last())?;

  Some((*chosen, density(chosen)))
}

#[cfg(test)]
mod tests {
  use std::collections::{BTreeMap, BTreeSet};

  use super::{Candidate, parse_srcset, pick_best, source_size};
  use crate::{
    Fonts,
    context::{BoxStyle, RenderResources},
    geometry::Size,
    layout::{node::Node, replaced::ReplacedPlacement, tree::Boxes},
    style::{ObjectFit, SizingContext},
    viewport::Viewport,
  };

  /// Cases of Blink's `html_srcset_parser_test.cc`: DPR, source size, `src`, `srcset`, the URL
  /// chosen and its density.
  #[test]
  fn candidates_are_chosen_as_blink_chooses_them() {
    const LONG: &str =
      "1x,,  ,   x    ,2x  , 1x.gif, 3x, 4x.gif 4x 100z, 5x.gif 5, dx.gif dx, 2x.gif   2x ,";
    let cases: &[(f32, f32, &str, &str, &str, f32)] = &[
      (2.0, 0.5, "", "data:,a 1w, data:,b 2x", "data:,a", 2.0),
      (2.0, 1.0, "", "data:,a 2w, data:,b 2x", "data:,a", 2.0),
      (2.0, -1.0, "", "1x.gif 1x, 2x.gif 2x", "2x.gif", 2.0),
      (1.0, -1.0, "", "1x.gif 1q, 2x.gif 2x", "2x.gif", 2.0),
      (1.0, -1.0, "", "1x.gif 1x 100h, 2x.gif 2x", "2x.gif", 2.0),
      (1.0, -1.0, "", "1x.gif 1x 100w, 2x.gif 2x", "2x.gif", 2.0),
      (2.0, -1.0, "", "1x.gif 1x, 2x.gif -2x", "1x.gif", 1.0),
      (2.0, -1.0, "", "0x.gif 0x", "0x.gif", 0.0),
      (2.0, -1.0, "", "0x.gif -0x", "0x.gif", 0.0),
      (
        2.0,
        -1.0,
        "",
        "first.gif 0x, second.gif -0x",
        "first.gif",
        0.0,
      ),
      (2.0, -1.0, "", "neg.gif -2x", "", 1.0),
      (2.0, -1.0, "", "1x.gif  , 2x.gif 2q", "1x.gif", 1.0),
      (
        1.0,
        -1.0,
        "1x.gif 1x, 2x.gif 2x",
        "",
        "1x.gif 1x, 2x.gif 2x",
        1.0,
      ),
      (2.0, -1.0, "src.gif", "1x.gif 1x, 2x.gif 2x", "2x.gif", 2.0),
      (1.0, -1.0, "src.gif", "2x.gif 2x", "src.gif", 1.0),
      (2.0, -1.0, "src.gif", "2x.gif 2px", "src.gif", 1.0),
      (10.0, -1.0, "src.gif", "2x.gif 2e1x", "2x.gif", 20.0),
      (2.0, -1.0, "src.gif", "2x.gif +2x", "src.gif", 1.0),
      (1.5, -1.0, "src.gif", "2x.gif 2x", "2x.gif", 2.0),
      (2.5, -1.0, "src.gif", "2x.gif 2x, 3x.gif 3x", "3x.gif", 3.0),
      (2.0, -1.0, "", ",,1x,,  ,   x    ,2x  ", "1x", 1.0),
      (2.0, -1.0, "", ",1x,", "1x", 1.0),
      (
        2.0,
        -1.0,
        "",
        "data:image/png;base64,iVBOR 1x, 2x.gif 2x",
        "2x.gif",
        2.0,
      ),
      (2.0, -1.0, "", LONG, "2x.gif", 2.0),
      (1.0, -1.0, "", LONG, "1x", 1.0),
      (5.0, -1.0, "", LONG, "2x.gif", 2.0),
      (
        2.0,
        -1.0,
        "1x.svg#red",
        "1x.svg#green 2x",
        "1x.svg#green",
        2.0,
      ),
      (
        1.0,
        400.0,
        "",
        "400.gif 400w, 6000.gif 6000w",
        "400.gif",
        1.0,
      ),
      (
        1.0,
        400.0,
        "",
        "400.gif 400pw, 6000.gif 6000w",
        "6000.gif",
        15.0,
      ),
      (
        1.0,
        400.0,
        "fallback.gif",
        "400.gif +400w",
        "fallback.gif",
        1.0,
      ),
      (
        1.0,
        400.0,
        "",
        "400.gif 400w 400h, 6000.gif 6000w",
        "400.gif",
        1.0,
      ),
      (
        3.8,
        400.0,
        "",
        "400.gif 400w, 6000.gif 6000w",
        "6000.gif",
        15.0,
      ),
      (0.9, 800.0, "src.gif", "400.gif 400w", "400.gif", 0.5),
      (
        0.9,
        800.0,
        "src.gif",
        "1x.gif 0.6x, 400.gif 400w",
        "1x.gif",
        0.6,
      ),
      (
        0.9,
        800.0,
        "src.gif",
        "1x.gif 1x, 400.gif 720w",
        "400.gif",
        0.9,
      ),
      (
        0.9,
        800.0,
        "src.gif",
        "1x.gif 1x, 400.gif 719w",
        "1x.gif",
        1.0,
      ),
      (
        1.0,
        400.0,
        "src.gif",
        "0.gif 0w, 800.gif 800w",
        "800.gif",
        2.0,
      ),
      (1.0, 400.0, "src.gif", "0.gif 0w, 2x.gif 2x", "src.gif", 1.0),
      (
        1.0,
        400.0,
        "src.gif",
        "800.gif 2x, 1600.gif 1600w",
        "800.gif",
        2.0,
      ),
      (2.0, 400.0, "", "400.gif 400w, 2x.gif 2x", "2x.gif", 2.0),
      (
        1.0,
        0.0,
        "",
        "400.gif 400w, 6000.gif 6000w",
        "400.gif",
        f32::INFINITY,
      ),
      (1.0, -1.0, "", ",1x.gif 1.x , 2x.gif 2x", "2x.gif", 2.0),
      (
        1.2,
        -1.0,
        "",
        ",1x.gif 1x, 1.4x.gif 1.4x, 2x.gif 2x",
        "1.4x.gif",
        1.4,
      ),
      (1.0, -1.0, "", "inf.gif 0.00000000001x", "inf.gif", 1e-11),
      (
        1.0,
        -1.0,
        "",
        "data:,a ( , data:,b 1x, ), data:,c",
        "data:,c",
        1.0,
      ),
      (1.0, 1.0, "", "data:,a 1w 1h", "data:,a", 1.0),
      (
        2.0,
        -1.0,
        "",
        ",1x.gif 1x future-descriptor(3x, 4h, whatever), 2x.gif 2x",
        "2x.gif",
        2.0,
      ),
      (1.0, -1.0, "", "data:,a 1  w", "", 1.0),
      (1.0, -1.0, "", "data:,a   +1x", "", 1.0),
      (
        1.0,
        700.0,
        "",
        "data:,a 0.5x, data:,b 1400w",
        "data:,b",
        2.0,
      ),
    ];

    for &(dpr, size, src, srcset, url, density) in cases {
      let mut candidates = parse_srcset(srcset);

      candidates.extend((!src.is_empty()).then_some(Candidate {
        url: src,
        width: None,
        density: None,
        is_src: true,
      }));

      let chosen = pick_best(candidates, Some(size), dpr)
        .map_or(("", 1.0), |(candidate, density)| (candidate.url, density));

      assert_eq!(chosen, (url, density), "{dpr} {size} {src:?} {srcset:?}");
    }
  }

  #[test]
  fn sizes_take_the_first_entry_that_applies() {
    let viewport = Viewport::new((800, 600));

    for (sizes, width) in [
      (None, 800.0),
      (Some(""), 800.0),
      (Some("300px"), 300.0),
      (Some("(max-width: 900px) 50vw, 300px"), 400.0),
      (Some("(min-width: 900px) 50vw, 300px"), 300.0),
      (Some("calc(100vw - 100px)"), 700.0),
      (Some("50%, -1px, screen 10px, 20px 30px, 10em"), 160.0),
      (Some("auto, 100px"), 100.0),
      (Some("nonsense"), 800.0),
    ] {
      assert_eq!(source_size(sizes, viewport), Some(width), "{sizes:?}");
    }

    let dense = Viewport::new((800, 600)).with_device_pixel_ratio(2.0);

    assert_eq!(source_size(None, dense), Some(400.0));
    assert_eq!(source_size(Some("300px"), dense), Some(300.0));

    let unsized_width = Viewport::new((None, 600));

    assert_eq!(source_size(None, unsized_width), None);
    assert_eq!(source_size(Some("50vw"), unsized_width), None);
    assert_eq!(source_size(Some("300px"), unsized_width), Some(300.0));
  }

  fn element(tag: &str, node: Node, attributes: &[(&str, &str)]) -> Node {
    node.with_tag_name(tag).with_attributes(
      attributes
        .iter()
        .map(|&(name, value)| (name.into(), value.into()))
        .collect::<BTreeMap<Box<str>, Box<str>>>(),
    )
  }

  fn needed(node: Node, viewport: Viewport) -> BTreeSet<String> {
    let context = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .build(),
      SizingContext::builder().viewport(viewport).build(),
    );

    Boxes::from_node(&context, node).needs().images
  }

  #[test]
  fn needs_lists_only_the_chosen_source() {
    let img = || {
      element(
        "img",
        Node::image("a.png"),
        &[("srcset", "b.png 2x, c.png 3x")],
      )
    };
    let picture = || {
      let source = |attributes| element("source", Node::container([]), attributes);

      element(
        "picture",
        Node::container([
          source(&[("srcset", "no.avif"), ("type", "image/avif")]),
          source(&[("srcset", "wide.png"), ("media", "(min-width: 900px)")]),
          source(&[
            ("srcset", "small.png 400w, large.png 800w"),
            ("type", "image/png"),
          ]),
          img(),
        ]),
        &[],
      )
    };
    let viewport = Viewport::new((400, 300));
    let dense = Viewport::new((800, 600)).with_device_pixel_ratio(2.0);

    for (node, viewport, url) in [
      (img(), viewport, "a.png"),
      (img(), dense, "b.png"),
      (picture(), viewport, "small.png"),
      (picture(), dense, "large.png"),
      (picture(), Viewport::new((None, 300)), "large.png"),
    ] {
      assert_eq!(needed(node, viewport), BTreeSet::from([url.to_owned()]));
    }
  }

  #[test]
  fn image_urls_list_every_candidate() {
    let source = element(
      "source",
      Node::container([]),
      &[("srcset", "b.png 1x, c.png 2x")],
    );
    let img = element("img", Node::image("a.png"), &[("srcset", "d.png 2x")]);
    let picture = element("picture", Node::container([source, img]), &[]);

    assert_eq!(
      picture.image_urls().collect::<BTreeSet<_>>(),
      BTreeSet::from(["a.png", "b.png", "c.png", "d.png"])
    );
  }

  #[test]
  fn a_zero_density_image_still_fits_its_box() {
    let mut node = element("img", Node::image(""), &[("srcset", "b.png 0x")]);

    super::select_image_sources(&mut node, Viewport::new((800, 600)));

    let mut context = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((800, 600)))
        .build(),
    );

    context.image_density = node.image_density();
    context.style_mut().misc_data_mut().object_fit = ObjectFit::Contain;

    let side = |width, height| Size { width, height };
    let placement = ReplacedPlacement::new(&context, side(100.0, 50.0), side(20.0, 10.0));

    assert_eq!(placement.size, side(100.0, 50.0));
  }

  #[test]
  fn the_src_attribute_stays_as_written() {
    let dense = Viewport::new((800, 600)).with_device_pixel_ratio(2.0);
    let mut node = element("img", Node::image("a.png"), &[("srcset", "b.png 2x")]);

    super::select_image_sources(&mut node, dense);

    assert_eq!(node.attribute("src"), Some("a.png"));
    assert_eq!(node.image_density(), 2.0);
  }
}

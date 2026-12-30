//! Collection of link, heading and anchor targets, and emission of link
//! annotations and the outline.

use std::{
  collections::{HashMap, hash_map::Entry},
  iter::once,
  str::from_utf8,
  sync::Arc,
};
use takumi_core::layout::tree::LayoutResults;

use rustc_hash::FxHashMap;
use takumi_core::{
  font_style::SizedFontStyle,
  geometry::{Point, Rect, Size, transformed_rect_extents},
  layout::{
    node::Node,
    page_sizes::PageSizes,
    tree::{BoxId, BoxRef, Boxes},
  },
  painter::OwnContent,
  scene::{NodePaint, PageWindows, SceneRef, SceneView},
  style::{Affine, Position},
};

use crate::{
  counters::any_node,
  options::{PT_PER_PX, PdfError},
  tags::{TagCollector, tag_id, text_content},
  tree::PreparedTree,
  writer::{
    annotation::{Annotation, Target},
    destination::XyzDestination,
    outline::{Outline, OutlineNode},
    page::Page,
    tagging::TagId,
  },
};

/// A hyperlink box in content coordinates.
pub(crate) struct LinkTarget {
  uri: Arc<LinkUri>,
  rect: Rect<f32>,
  /// The source node's box, so the annotation can join that node's `Link` element.
  node: BoxId,
  /// Whether a repeated fragment, such as a table header on a later page, paints this link.
  repeated: bool,
}

struct LinkUri {
  original: Arc<str>,
  fragment: Option<String>,
}

impl LinkUri {
  fn new(original: Arc<str>) -> Self {
    let fragment = original.strip_prefix('#').map(percent_decode);
    Self { original, fragment }
  }

  fn shared(uri: Arc<str>, uris: &mut FxHashMap<*const str, Arc<Self>>) -> Arc<Self> {
    Arc::clone(
      uris
        .entry(Arc::as_ptr(&uri))
        .or_insert_with(|| Arc::new(Self::new(uri))),
    )
  }
}

/// Link, heading and anchor targets collected from one tree.
pub(crate) struct Interactive {
  pub(crate) links: Vec<LinkTarget>,
  pub(crate) summary: PageSummary,
}

/// The anchors, headings, and box extents a scene paints, for outlines, links, and counters.
#[derive(Debug, PartialEq)]
pub(crate) struct PageSummary {
  /// Element ids to the box they name, for `href="#id"`.
  pub(crate) anchors: HashMap<Box<str>, AnchorTarget>,
  pub(crate) headings: Vec<HeadingTarget>,
  /// Where every box sits, by its node's source order, when asked for.
  pub(crate) extents: Option<FxHashMap<usize, BoxExtent>>,
}

/// A laid-out box's vertical extent in content coordinates.
#[derive(Debug, PartialEq)]
pub(crate) struct BoxExtent {
  pub(crate) top: f32,
  /// The bottom the flow continues from, absent for an out-of-flow box, whose
  /// position says nothing about what comes after it.
  pub(crate) flow_bottom: Option<f32>,
}

impl BoxExtent {
  /// Adds another fragment of the box: it starts where its first fragment does, and its flow goes
  /// on where its last one ends.
  fn extend(&mut self, flow_bottom: Option<f32>) {
    self.flow_bottom = match (self.flow_bottom, flow_bottom) {
      (Some(bottom), Some(next)) => Some(bottom.max(next)),
      (bottom, next) => bottom.or(next),
    };
  }
}

/// An element carrying an `id`, in content coordinates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnchorTarget {
  pub(crate) top: f32,
  node: BoxId,
  pub(crate) id: TagId,
}

/// A heading in content coordinates, for the outline.
#[derive(Debug, PartialEq)]
pub(crate) struct HeadingTarget {
  level: u8,
  text: String,
  pub(crate) top: f32,
  node: BoxId,
  pub(crate) id: TagId,
}

/// A destination at `point` on output page `page`. PDF/UA-2 destinations
/// also name the target's structure element.
pub(crate) fn xyz_destination(
  page: usize,
  point: Point<f32>,
  id: &TagId,
  structural: bool,
) -> XyzDestination {
  let destination = XyzDestination::new(page, point);

  if structural {
    destination.with_structure(id.clone())
  } else {
    destination
  }
}

/// The axis-aligned bounding box of a node-local rect under the node's
/// absolute transform, in content coordinates.
fn transformed_rect(transform: Affine, origin: Point<f32>, size: Size<f32>) -> Option<Rect<f32>> {
  let (left, top, right, bottom) = transformed_rect_extents(origin, size, transform)?;

  Rect::from_ltrb(left, top, right, bottom)
}

fn heading_level(tag: &str) -> Option<u8> {
  let mut bytes = tag.bytes();

  if !bytes.next()?.eq_ignore_ascii_case(&b'h') {
    return None;
  }
  let level = bytes.next()?;

  if bytes.next().is_none() && (b'1'..=b'6').contains(&level) {
    Some(level - b'0')
  } else {
    None
  }
}

impl Interactive {
  /// Collects hyperlinks and headings from the prepared scene, in paint order.
  pub(crate) fn collect(tree: &PreparedTree) -> Self {
    let scene = tree.view();

    Self {
      links: collect_links(scene),
      summary: PageSummary::collect(scene, false).finished(),
    }
  }
}

impl PageSummary {
  /// A summary of no page, which pages are added to with [`Self::absorb`].
  pub(crate) fn new(extents: bool) -> Self {
    Self {
      anchors: HashMap::new(),
      headings: Vec::new(),
      extents: extents.then(FxHashMap::default),
    }
  }

  /// The summary of the boxes `scene` paints, in paint order, with the headings not yet sorted.
  pub(crate) fn collect(scene: SceneView<'_>, extents: bool) -> Self {
    let mut summary = Self::new(extents);

    scene.for_each_paint(|paint| summary.add_paint(scene, paint));
    summary
  }

  /// The summary of the root fragment of one page and the fragments `pages` names.
  pub(crate) fn of_page(
    boxes: &Boxes,
    layout: &LayoutResults,
    sizes: &PageSizes,
    pages: &[usize],
    extents: bool,
  ) -> Result<Self, PdfError> {
    let scene = SceneRef::window(boxes, layout, sizes, pages, false)?;

    Ok(Self::collect(scene.view(), extents))
  }

  /// The summary of a laid-out document: those of its pages, in page order.
  pub(crate) fn of_pages(
    boxes: &Boxes,
    layout: &LayoutResults,
    sizes: &PageSizes,
    windows: &PageWindows,
    extents: bool,
  ) -> Result<Self, PdfError> {
    let mut summary = Self::new(extents);

    for page in 0..windows.page_count() {
      summary.absorb(Self::of_page(
        boxes,
        layout,
        sizes,
        &windows.pages_of(page),
        extents,
      )?);
    }
    Ok(summary.finished())
  }

  /// Adds the summary of the next page. An anchor, a heading or a box seen on an earlier page
  /// keeps its place, as the first paint of a whole scene does.
  pub(crate) fn absorb(&mut self, page: Self) {
    for (id, anchor) in page.anchors {
      self.anchors.entry(id).or_insert(anchor);
    }
    for heading in page.headings {
      if !self
        .headings
        .iter()
        .any(|collected| collected.node == heading.node)
      {
        self.headings.push(heading);
      }
    }
    if let (Some(extents), Some(page)) = (self.extents.as_mut(), page.extents) {
      for (index, extent) in page {
        match extents.entry(index) {
          Entry::Occupied(mut entry) => entry.get_mut().extend(extent.flow_bottom),
          Entry::Vacant(entry) => {
            entry.insert(extent);
          }
        }
      }
    }
  }

  pub(crate) fn finished(mut self) -> Self {
    self.headings.sort_by(|a, b| a.top.total_cmp(&b.top));
    self
  }

  fn add_paint(&mut self, scene: SceneView<'_>, paint: &NodePaint) {
    let Some(painted) = PaintedBox::of(scene, paint) else {
      return;
    };
    let PaintedBox {
      node,
      source,
      size,
      rect,
      repeated,
    } = painted;

    // A repeated fragment, such as a table header on a later page, leaves no flow of its own.
    if let Some(extents) = self.extents.as_mut()
      && let Some(index) = node.source_order().filter(|_| !repeated)
    {
      // `transform` moves where a box paints without moving the flow it left
      // behind, so the flow edge is measured with the box's own transform undone.
      let in_flow = !matches!(
        node.context.style.base_data.position,
        Position::Absolute | Position::Fixed
      );
      let flow_bottom = in_flow
        .then(|| {
          node
            .context
            .local_transform(size.width, size.height)
            .invert()
        })
        .flatten()
        .and_then(|undo| transformed_rect(paint.transform * undo, Point::ZERO, size))
        .map(|flow| flow.bottom);

      extents
        .entry(index)
        .and_modify(|extent| extent.extend(flow_bottom))
        .or_insert(BoxExtent {
          top: rect.top,
          flow_bottom,
        });
    }

    if let Some(id) = source.id() {
      // The first box wins: a duplicated id is invalid HTML, and the earlier one
      // is what a browser would scroll to.
      self
        .anchors
        .entry(id.into())
        .or_insert_with(|| AnchorTarget {
          top: rect.top,
          node: node.id,
          id: tag_id(&node.child_path()),
        });
    }

    // The heading itself paints only when it holds the text directly; markup
    // like `<h1>Plain <strong>bold</strong></h1>` paints the children instead.
    let Some((heading, level)) = heading_ancestor(node) else {
      return;
    };

    if self
      .headings
      .iter()
      .any(|collected| collected.node == heading.id)
    {
      return;
    }
    let text = text_content(heading);

    if !text.is_empty() {
      self.headings.push(HeadingTarget {
        level,
        text,
        top: rect.top,
        node: heading.id,
        id: tag_id(&heading.child_path()),
      });
    }
  }

  /// Structure ids by box, for the boxes a destination names: the ones `is_written` finds on a
  /// page of the output, from their place in the content.
  pub(crate) fn destination_targets(
    &self,
    is_written: impl Fn(f32, &TagId) -> bool,
  ) -> FxHashMap<BoxId, &TagId> {
    self
      .anchors
      .values()
      .map(|anchor| (anchor.top, anchor.node, &anchor.id))
      .chain(
        self
          .headings
          .iter()
          .map(|heading| (heading.top, heading.node, &heading.id)),
      )
      .filter(|&(top, _, id)| is_written(top, id))
      .map(|(_, node, id)| (node, id))
      .collect()
  }

  /// Nests flat headings into an outline tree, a heading without a destination yielding its place.
  pub(crate) fn outline(
    &self,
    destination: impl Fn(&HeadingTarget) -> Option<XyzDestination>,
  ) -> Outline {
    fn take(
      headings: &[HeadingTarget],
      index: &mut usize,
      level: u8,
      destination: &impl Fn(&HeadingTarget) -> Option<XyzDestination>,
    ) -> Vec<OutlineNode> {
      let mut nodes = Vec::new();

      while let Some(heading) = headings.get(*index) {
        if heading.level < level {
          break;
        }
        *index += 1;
        let children = take(headings, index, heading.level + 1, destination);

        match destination(heading) {
          Some(dest) => {
            nodes.push(OutlineNode {
              text: heading.text.clone(),
              destination: dest,
              children,
            });
          }
          None => nodes.extend(children),
        }
      }
      nodes
    }

    take(&self.headings, &mut 0, 1, &destination)
  }
}

struct PaintedBox<'s> {
  node: BoxRef<'s>,
  source: &'s Node,
  size: Size<f32>,
  rect: Rect<f32>,
  /// Whether a repeated fragment, such as a table header on a later page, paints it.
  repeated: bool,
}

impl<'s> PaintedBox<'s> {
  fn of(scene: SceneView<'s>, paint: &NodePaint) -> Option<Self> {
    let node = paint.resolve(scene.boxes);
    let layout = paint.layout(scene.results).ok()?;
    let source = node.get().node.as_ref()?;
    let rect = transformed_rect(paint.transform, Point::ZERO, layout.size)?;
    let repeated = scene
      .results
      .is_repeated_fragment(paint.node_id, paint.fragment_index);

    Some(Self {
      node,
      source,
      size: layout.size,
      rect,
      repeated,
    })
  }
}

pub(crate) fn collect_links(scene: SceneView<'_>) -> Vec<LinkTarget> {
  let mut links = Vec::new();

  scene.for_each_paint(|paint| collect_paint_links(scene, paint, &mut links));
  links
}

fn collect_paint_links(scene: SceneView<'_>, paint: &NodePaint, links: &mut Vec<LinkTarget>) {
  let Some(painted) = PaintedBox::of(scene, paint) else {
    return;
  };

  match painted.source.href().filter(|uri| allowed_link_uri(uri)) {
    // The whole box is one link; per-run collection would double-annotate it.
    Some(uri) => links.push(LinkTarget {
      uri: Arc::new(LinkUri::new(Arc::from(uri))),
      rect: painted.rect,
      node: painted.node.id,
      repeated: painted.repeated,
    }),
    None if painted.node.should_create_inline_layout() => {
      collect_inline_links((scene, painted.node), paint, painted.repeated, links);
    }
    None => {}
  }
}

/// The nearest heading containing this box, including the box itself.
fn heading_ancestor(node: BoxRef<'_>) -> Option<(BoxRef<'_>, u8)> {
  once(node)
    .chain(node.ancestors())
    .find_map(|node| Some((node, heading_level(node.node.as_ref()?.tag_name()?)?)))
}

/// Whether a tree links to an element inside the document, whose page the link needs to know.
pub(crate) fn has_internal_links(node: &Node) -> bool {
  any_node(node, &|node| {
    node.href().is_some_and(|href| href.starts_with('#'))
  })
}

/// Whether a tree holds an element a [`PageSummary`] collects: one with an `id`, or a heading.
pub(crate) fn has_summary_targets(node: &Node) -> bool {
  any_node(node, &|node| {
    node.id().is_some() || node.tag_name().and_then(heading_level).is_some()
  })
}

/// Decodes the percent escapes an `id` fragment carries in a URL, so
/// `#section%201` finds the element with `id="section 1"`.
pub(crate) fn percent_decode(fragment: &str) -> String {
  let mut decoded = Vec::with_capacity(fragment.len());
  let bytes = fragment.as_bytes();
  let mut index = 0;

  while index < bytes.len() {
    let escape = (bytes[index] == b'%' && index + 2 < bytes.len())
      .then(|| from_utf8(&bytes[index + 1..index + 3]).ok())
      .flatten()
      .and_then(|hex| u8::from_str_radix(hex, 16).ok());

    match escape {
      Some(byte) => {
        decoded.push(byte);
        index += 3;
      }
      None => {
        decoded.push(bytes[index]);
        index += 1;
      }
    }
  }

  String::from_utf8(decoded).unwrap_or_else(|_| fragment.to_string())
}

/// Whether an `href` is written to the PDF: a `#fragment` pointing inside the
/// document, or an `http`, `https`, `mailto` or `tel` URI. Other schemes (and
/// scheme-less values, which have no meaning inside a standalone document) are
/// dropped.
fn allowed_link_uri(uri: &str) -> bool {
  if let Some(id) = uri.strip_prefix('#') {
    return !id.is_empty();
  }
  let Some((scheme, _)) = uri.split_once(':') else {
    return false;
  };

  ["http", "https", "mailto", "tel"]
    .iter()
    .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
}

/// Measures a box's inline layout and records one link box per glyph run that
/// sits inside an anchor.
fn collect_inline_links(
  (scene, node): (SceneView<'_>, BoxRef<'_>),
  paint: &NodePaint,
  repeated: bool,
  links: &mut Vec<LinkTarget>,
) {
  let font_style = SizedFontStyle::from_style(&node.context.style, &node.context);
  let Some(items) = OwnContent::of_paint(scene, node, paint).fragment_items(&font_style) else {
    return;
  };
  let mut uris = FxHashMap::default();
  for run in items.measure_runs(node) {
    let Some(uri) = run.link.filter(|uri| allowed_link_uri(uri)) else {
      continue;
    };
    let Some(rect) = transformed_rect(
      paint.transform,
      Point { x: run.x, y: run.y },
      Size {
        width: run.width,
        height: run.height,
      },
    ) else {
      continue;
    };

    links.push(LinkTarget {
      uri: LinkUri::shared(uri, &mut uris),
      rect,
      node: node.id,
      repeated,
    });
  }
}

/// Adds this page's slice of every link as annotations. `(y0, y1)` is the page's span in content
/// coordinates; `offset` maps content to page coordinates.
pub(crate) fn add_link_annotations<'l>(
  page: &mut Page,
  links: impl IntoIterator<Item = &'l LinkTarget>,
  (y0, y1): (f32, f32),
  offset: Point<f32>,
  mut tags: Option<&mut TagCollector>,
  anchor: impl Fn(&str) -> Option<XyzDestination>,
) {
  for link in links {
    let top = link.rect.top.max(y0);
    let bottom = link.rect.bottom.min(y1);

    if bottom <= top {
      continue;
    }
    let Some(rect) = Rect::from_ltrb(
      (link.rect.left + offset.x) * PT_PER_PX,
      (top - y0 + offset.y) * PT_PER_PX,
      (link.rect.right + offset.x) * PT_PER_PX,
      (bottom - y0 + offset.y) * PT_PER_PX,
    ) else {
      continue;
    };

    // A fragment that matches no element is dropped: the annotation would be a
    // clickable box that goes nowhere.
    let target = match link.uri.fragment.as_deref() {
      Some(id) => match anchor(id) {
        Some(destination) => Target::Destination(destination),
        None => continue,
      },
      None => Target::Uri(&link.uri.original),
    };
    // A repeated fragment is an artifact, and its paths do not join the tag tree.
    let tags = tags.as_deref_mut().filter(|_| !link.repeated);
    let annotation = Annotation::new_link(
      rect,
      target,
      // Tagged output requires alt text on link annotations; the target URI
      // is the honest description available.
      tags.is_some().then_some(link.uri.original.as_ref()),
    );

    match tags {
      Some(tags) => {
        let identifier = page.add_tagged_annotation(annotation);

        tags.record_annotation(link.node, identifier);
      }
      None => page.add_annotation(annotation),
    }
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use rustc_hash::FxHashMap;

  use super::LinkUri;

  #[test]
  fn runs_of_one_link_share_the_decoded_fragment() {
    let uri: Arc<str> = Arc::from("#section%201");
    let mut uris = FxHashMap::default();
    let first = LinkUri::shared(Arc::clone(&uri), &mut uris);
    let second = LinkUri::shared(uri, &mut uris);

    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(first.fragment.as_deref(), Some("section 1"));
    assert_eq!(first.original.as_ref(), "#section%201");
  }
}

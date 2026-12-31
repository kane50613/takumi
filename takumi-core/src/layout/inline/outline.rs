//! Outlines of inline elements: the rects of each element's line fragments and the boxes inside
//! them, and the right-angle path around their union.

use std::{cmp::Reverse, ops::Range};

use rustc_hash::FxHashMap;

use super::{
  inline_layout_algorithm::LineBoxFragment,
  line_item::{LineContent, PlacedItem},
};
use crate::{
  context::ResolvedStyle,
  geometry::{ComputedLayout, PathBuilder, PathCommand, Point, Rect},
  layout::{
    border::BorderProperties,
    corner_shape::KAPPA,
    tree::{BoxId, BoxRef},
  },
  layout_unit::UnitRect,
  sort_key::{sort_by, sort_by_key},
  style::{AbsoluteColor, Affine, BorderStyle, Sides, SpacePair},
};

/// How an inline element draws its outline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InlineOutline {
  /// `outline-width`, in pixels.
  pub width: f32,
  /// `outline-offset`, in pixels.
  pub offset: f32,
  /// `outline-color`.
  pub color: AbsoluteColor,
  /// `outline-style`.
  pub style: BorderStyle,
}

impl InlineOutline {
  /// The outline an element in `context` paints, or `None` when it paints none.
  pub(crate) fn of(context: &ResolvedStyle) -> Option<Self> {
    let style = &context.style;
    let width = style
      .misc3_data
      .outline_width
      .to_used_px(context.zoom())
      .max(0.0);
    let color = style
      .misc3_data
      .outline_color
      .resolve(context.current_color());

    (width > 0.0 && style.misc_data.outline_style.is_rendered() && !color.is_fully_transparent())
      .then(|| Self {
        width,
        offset: style
          .misc3_data
          .outline_offset
          .to_border_px(context.zoom(), 0.0),
        color,
        style: style.misc_data.outline_style,
      })
  }

  /// How far the outline's outer edge reaches past the element's border box.
  pub(crate) fn reach(self) -> f32 {
    self.offset + self.width
  }

  /// The width and offset it paints with, in whole pixels as Blink's `OutlineInfo` holds them.
  pub(crate) fn painted(self) -> (f32, f32) {
    (self.width.trunc(), self.offset.trunc())
  }
}

/// One rect of an outlined inline element, in border-box space: a line fragment of the element,
/// or the border box of an atomic inline or float inside it.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct InlineOutlineRect {
  /// The element the rect belongs to, unique within its inline layout.
  pub(crate) owner: BoxId,
  pub(crate) rect: Rect<f32>,
  /// The element's corner radii resolved against its fragment, wrapped edges included.
  pub(crate) radius: Sides<SpacePair<f32>>,
  /// Whether the element has corner radii, as Blink's `ComputedStyle::HasBorderRadius`.
  pub(crate) rounded: bool,
  /// The element's outline.
  pub(crate) outline: InlineOutline,
  /// The span whose layer paints the outline, none for the block's own content.
  pub(crate) layer: Option<BoxId>,
  /// Where the outline phase paints the element's outline.
  pub(crate) order: OutlineOrder,
}

/// Where Blink's outline phase reaches an item of an inline formatting context as
/// `BoxFragmentPainter::PaintInlineItems` walks the lines: after the items before it, and after
/// the items inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OutlineOrder {
  line: u32,
  /// The index past the item's last descendant on its line.
  end: u32,
  start: Reverse<u32>,
}

impl OutlineOrder {
  /// The item at `index` on line `line`, holding `descendants` other items.
  fn new(line: usize, index: usize, descendants: usize) -> Self {
    Self {
      line: line as u32,
      end: (index + 1 + descendants) as u32,
      start: Reverse(index as u32),
    }
  }

  /// Each block-in-inline among `lines`, with where the outline phase paints its outline.
  pub(super) fn of_block_in_inlines(lines: &[LineBoxFragment<'_, '_>]) -> Vec<(BoxId, Self)> {
    lines
      .iter()
      .enumerate()
      .flat_map(|(line_index, line)| {
        line
          .items
          .iter()
          .enumerate()
          .filter_map(move |(index, child)| match &child.content {
            LineContent::BlockInInline { node, .. } => {
              Some((node.id, Self::new(line_index, index, 0)))
            }
            _ => None,
          })
      })
      .collect()
  }
}

/// The rect the atomic inline or float `item` adds to the outlines of the spans around it on `line`,
/// in the box whose content box sits at `content`: its border box, mapped through its transform as
/// Blink's `LocalToAncestorRect` maps it.
fn outline_box(
  line: &LineBoxFragment<'_, '_>,
  item: &PlacedItem<'_, '_>,
  content: Point<f32>,
) -> Option<UnitRect> {
  if line.is_hidden_due_to_layout || item.is_hidden {
    return None;
  }

  let line_top = line.line_box_bfc_block_offset?;
  let (node, origin, width, height) = match &item.content {
    LineContent::AtomicInline {
      node,
      layout_result,
    } => {
      let (paint_offset, paint_block_size) = layout_result.paint_block_extent();

      (
        *node,
        Point {
          x: line.bfc_line_offset.to_float() + item.offset.inline_offset.to_float(),
          y: line_top.to_float() + item.offset.block_offset.to_float() - paint_offset.to_float(),
        },
        layout_result.inline_size,
        paint_block_size,
      )
    }
    LineContent::Float {
      node,
      positioned_float,
    } => {
      let offset = positioned_float.bfc_offset;
      let size = positioned_float.layout_result.size;

      (
        *node,
        Point {
          x: offset.line_offset.to_float(),
          y: offset.block_offset.to_float(),
        },
        size.inline_size,
        size.block_size,
      )
    }
    _ => return None,
  };
  let (width, height) = (width.to_float(), height.to_float());
  let context = &node.context;
  let placed = Affine::translation(content.x + origin.x, content.y + origin.y)
    * context.local_transform(width, height);
  let rect = Rect {
    left: 0.0,
    top: 0.0,
    right: width,
    bottom: height,
  };

  rect.transformed(placed).map(UnitRect::enclosing)
}

impl InlineOutlineRect {
  /// The rects of every outlined span among `lines`, laid out in the content box at `content`,
  /// grouped by span in the order Blink's outline phase paints them, each span's rects in the
  /// order Blink's `PhysicalBoxFragment::AddOutlineRectsForInlineBox` collects them: each line
  /// fragment of the span unless it has no size at all, then the items inside it through
  /// `AddOutlineRectsForCursor`. An atomic inline or float among them adds its rect, and a nested
  /// span, at its first fragment, adds the rects of every box inside it on any line, in source
  /// order, as `LayoutBoxModelObject::AddOutlineRectsForNormalChildren` walks them.
  pub(super) fn collect(
    lines: &[LineBoxFragment<'_, '_>],
    block: BoxRef<'_>,
    layout: ComputedLayout,
  ) -> Vec<Self> {
    let content = layout.content_box_offset();
    let is_outlined = lines.iter().flat_map(|line| &line.items).any(|item| {
      item.inline_box().is_some_and(|fragment| {
        fragment.node.opens_inline() && InlineOutline::of(&fragment.node.context).is_some()
      })
    });

    if !is_outlined {
      return Vec::new();
    }

    let mut fragments: FxHashMap<BoxId, Vec<(usize, Range<usize>)>> = FxHashMap::default();

    for (line_index, line) in lines.iter().enumerate() {
      let children = &line.items;

      for (child_index, child) in children.iter().enumerate() {
        if let LineContent::InlineBox(fragment) = &child.content
          && fragment.node.opens_inline()
        {
          let end = child_index + 1 + fragment.descendants;

          fragments
            .entry(fragment.node.id)
            .or_default()
            .push((line_index, child_index + 1..end));
        }
      }
    }

    // The rects of the boxes inside a span's fragments, in source order.
    let boxes_inside = |span: BoxId| {
      let mut inside: Vec<(BoxId, UnitRect)> = fragments
        .get(&span)
        .into_iter()
        .flatten()
        .flat_map(|(line_index, range)| {
          let line = &lines[*line_index];

          line.items[range.clone()].iter().filter_map(move |item| {
            let (LineContent::AtomicInline { node, .. } | LineContent::Float { node, .. }) =
              &item.content
            else {
              return None;
            };

            Some((node.id, outline_box(line, item, content)?))
          })
        })
        .collect();

      sort_by_key(&mut inside, |(id, _)| *id);
      inside
    };
    // Blink paints an element's outline from its first fragment.
    let mut first_fragments: FxHashMap<BoxId, OutlineOrder> = FxHashMap::default();
    let mut rects: Vec<Self> = Vec::new();

    // An empty line has no block offset, so its fragments add no rect of their own, but the first
    // fragment of a span may sit on one and add the boxes inside the span there.
    for (line_index, line) in lines.iter().enumerate() {
      let origin = line.line_box_bfc_block_offset.map(|line_top| Point {
        x: content.x + line.bfc_line_offset.to_float(),
        y: content.y + line_top.to_float(),
      });
      let children = &line.items;

      for (child_index, child) in children.iter().enumerate() {
        let LineContent::InlineBox(fragment) = &child.content else {
          continue;
        };
        if !fragment.node.opens_inline() {
          continue;
        }
        let decoration = fragment
          .node
          .inline_decoration(layout.content_box_size().width);

        let order = *first_fragments
          .entry(fragment.node.id)
          .or_insert_with(|| OutlineOrder::new(line_index, child_index, fragment.descendants));

        let Some(outline) = decoration.outline.filter(|_| decoration.paints) else {
          continue;
        };
        let layer = block.inline_layer(fragment.node.id);
        let rounded = decoration.has_border_radius();
        let outlined = |rect: Rect<f32>| Self {
          owner: fragment.node.id,
          rect,
          radius: BorderProperties {
            radius: decoration.radii(rect.size()),
            ..BorderProperties::default()
          }
          .scaled_corner_radii(rect.size()),
          rounded,
          outline,
          layer,
          order,
        };
        let (width, height) = (
          fragment.size.inline_size.to_float(),
          fragment.size.block_size.to_float(),
        );

        if let Some(origin) = origin
          && (width != 0.0 || height != 0.0)
          && !fragment.is_opaque
        {
          let left = origin.x + child.offset.inline_offset.to_float();
          let top = origin.y + child.offset.block_offset.to_float();

          rects.push(outlined(Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
          }));
        }

        let end = child_index + 1 + fragment.descendants;
        let mut index = child_index + 1;

        while index < end {
          let item = &children[index];

          // Approximate: a nested span adds only the boxes inside it, as Blink's
          // `AddOutlineRectsForDescendant` does for an unlayered one. Blink also maps a layered
          // span's own fragment rects to the ancestor, which takumi leaves out.
          if let LineContent::InlineBox(nested) = &item.content {
            if nested.node.opens_inline() {
              let id = nested.node.id;
              let order = OutlineOrder::new(line_index, index, nested.descendants);

              if *first_fragments.entry(id).or_insert(order) == order {
                rects.extend(
                  boxes_inside(id)
                    .into_iter()
                    .map(|(_, inner)| outlined(inner.to_rect())),
                );
              }
            }
            index += nested.descendants + 1;
            continue;
          }
          rects.extend(outline_box(line, item, content).map(|unit| outlined(unit.to_rect())));
          index += 1;
        }
      }
    }

    sort_by(&mut rects, |a, b| {
      (a.layer, a.order).cmp(&(b.layer, b.order))
    });
    rects
  }

  /// The pixel-snapped rect grown by `offset`, no further in than half its size, then by
  /// `outset`, as Blink's `ComputeRightAnglePath` grows it: left, top, right, bottom.
  pub(super) fn grown(self, offset: f32, outset: f32) -> [f32; 4] {
    let rect = self.pixel_snapped();
    let grow = |size: f32| offset.max(-(size / 2.0).trunc()) + outset;
    let Rect {
      left,
      top,
      right,
      bottom,
    } = rect.outset(grow(rect.width()), grow(rect.height()));

    [left, top, right, bottom]
  }

  /// The rect as Blink's `ToPixelSnappedRect` snaps it.
  pub(crate) fn pixel_snapped(self) -> Rect<f32> {
    UnitRect::nearest(self.rect.top_left(), self.rect.size())
      .pixel_snapped()
      .to_rect()
  }
}

/// The rects of one element's outline, as Blink's `VectorOutlineRectCollector` gathers them for
/// `OutlinePainter::PaintOutlineRects`: its line fragments in line order, each followed by the
/// boxes inside it.
pub(crate) struct ElementOutlineRects {
  rects: Vec<InlineOutlineRect>,
}

impl ElementOutlineRects {
  /// Each element's rects, which come grouped by element.
  pub fn of(rects: &[InlineOutlineRect]) -> Vec<Self> {
    rects
      .chunk_by(|a, b| a.owner == b.owner)
      .map(|rects| Self {
        rects: rects.to_vec(),
      })
      .collect()
  }

  /// The first rect when, pixel-snapped, it covers all the others, which Blink paints as a box
  /// border.
  pub(crate) fn lone_rect(&self) -> Option<InlineOutlineRect> {
    let first = self.rects[0];
    let united = self
      .rects
      .iter()
      .map(|rect| rect.pixel_snapped())
      .reduce(|united, rect| united.union(&rect));

    (united == Some(first.pixel_snapped())).then_some(first)
  }

  /// The element's outline.
  pub fn outline(&self) -> InlineOutline {
    self.rects[0].outline
  }

  /// Blink's `ComputeRightAnglePath`: the pixel-snapped rects, each grown by `offset` (no further
  /// in than half its size) and `outset`, united.
  pub(crate) fn right_angle_path(&self, offset: f32, outset: f32) -> Option<RightAnglePath> {
    let grown: Vec<[i32; 4]> = self
      .rects
      .iter()
      .map(|rect| rect.grown(offset, outset).map(|edge| edge as i32))
      .filter(|[left, top, right, bottom]| left < right && top < bottom)
      .collect();

    RightAnglePath::of(region_boundary(&grown))
  }

  /// The element's corner radii, resolved against its first rect.
  pub fn radius(&self) -> Sides<SpacePair<f32>> {
    self.rects[0].radius
  }

  /// The element's corner radii, resolved against its first rect, when it has any.
  pub(crate) fn rounded_radius(&self) -> Option<Sides<SpacePair<f32>>> {
    self.rects[0].rounded.then(|| self.radius())
  }
}

/// Which columns of a sweep down the page some rect covers: a segment tree over the columns
/// between the rects' vertical edges, counting for each node the rects that cover all of it.
struct Coverage {
  /// The edges the columns lie between, left to right.
  edges: Vec<i32>,
  nodes: Vec<CoverageNode>,
}

#[derive(Clone, Copy, Default)]
struct CoverageNode {
  rects: u32,
  /// Whether some column below is covered, and whether every one is, by this node or those under it.
  any: bool,
  all: bool,
}

impl Coverage {
  fn new(mut edges: Vec<i32>) -> Self {
    edges.sort_unstable();
    edges.dedup();

    let columns = edges.len().saturating_sub(1).next_power_of_two();

    Self {
      edges,
      nodes: vec![CoverageNode::default(); 2 * columns],
    }
  }

  /// The columns from `left` to `right`, both among the edges.
  fn columns(&self, left: i32, right: i32) -> Range<usize> {
    let column = |x: i32| self.edges.partition_point(|&edge| edge < x);

    column(left)..column(right)
  }

  /// The node that covers every column, with its columns.
  fn root(&self) -> (usize, Range<usize>) {
    (1, 0..self.nodes.len() / 2)
  }

  /// Covers the columns from `left` to `right` once more and hands `uncovered` those no rect
  /// covered before, left to right.
  fn enter(&mut self, left: i32, right: i32, uncovered: &mut impl FnMut(i32, i32)) {
    let columns = self.columns(left, right);

    self.visit_uncovered(self.root(), &columns, uncovered);
    self.change(self.root(), &columns, &|rects| *rects += 1);
  }

  /// Takes back one [`Self::enter`] and hands `uncovered` the columns no rect covers after.
  fn leave(&mut self, left: i32, right: i32, uncovered: &mut impl FnMut(i32, i32)) {
    let columns = self.columns(left, right);

    self.change(self.root(), &columns, &|rects| *rects -= 1);
    self.visit_uncovered(self.root(), &columns, uncovered);
  }

  fn visit_uncovered(
    &self,
    (node, held): (usize, Range<usize>),
    columns: &Range<usize>,
    visit: &mut impl FnMut(i32, i32),
  ) {
    let (start, end) = (held.start.max(columns.start), held.end.min(columns.end));
    let CoverageNode { any, all, .. } = self.nodes[node];

    if start >= end || all {
      return;
    }
    if !any {
      return visit(self.edges[start], self.edges[end]);
    }

    let middle = usize::midpoint(held.start, held.end);

    self.visit_uncovered((2 * node, held.start..middle), columns, visit);
    self.visit_uncovered((2 * node + 1, middle..held.end), columns, visit);
  }

  fn change(
    &mut self,
    (node, held): (usize, Range<usize>),
    columns: &Range<usize>,
    count: &impl Fn(&mut u32),
  ) {
    if held.start >= columns.end || columns.start >= held.end {
      return;
    }

    let is_leaf = held.len() == 1;

    if columns.start <= held.start && held.end <= columns.end {
      count(&mut self.nodes[node].rects);
    } else {
      let middle = usize::midpoint(held.start, held.end);

      self.change((2 * node, held.start..middle), columns, count);
      self.change((2 * node + 1, middle..held.end), columns, count);
    }

    let (left, right) = if is_leaf {
      Default::default()
    } else {
      (self.nodes[2 * node], self.nodes[2 * node + 1])
    };
    let covered = self.nodes[node].rects > 0;

    self.nodes[node].any = covered || left.any || right.any;
    self.nodes[node].all = covered || (left.all && right.all);
  }
}

/// A horizontal edge of a region's boundary: the columns from `left` to `right` are covered on one
/// side of it only, below it when the region `starts` there.
#[derive(Clone, Copy)]
struct RegionStep {
  left: i32,
  right: i32,
  starts: bool,
}

/// A vertical edge of a region's boundary.
struct RegionEdge {
  x: i32,
  top: i32,
  bottom: i32,
  /// Whether the region lies to its right, which a clockwise contour climbs.
  climbs: bool,
  /// The edge the contour goes on to.
  next: usize,
}

impl RegionEdge {
  /// Where a contour enters it and where it leaves it.
  fn ends(&self) -> (i32, i32) {
    if self.climbs {
      (self.bottom, self.top)
    } else {
      (self.top, self.bottom)
    }
  }
}

/// The contours around the union of `rects` (left, top, right, bottom), each the points a path
/// visits before it closes, clockwise around the region and counter-clockwise around its holes, as
/// Skia's `SkRegion::getBoundaryPath` traces them. Follows Skia under the notice in
/// LICENSE-CHROMIUM.
///
/// Skia cuts the region into bands and links the vertical edges of each. At a row where bands meet
/// it links them in pairs from left to right, which joins an edge that goes on to itself, so only
/// the columns that change there have edges to link.
fn region_boundary(rects: &[[i32; 4]]) -> Vec<Vec<Point<f32>>> {
  let mut coverage = Coverage::new(rects.iter().flat_map(|rect| [rect[0], rect[2]]).collect());
  let mut sides: Vec<(i32, bool, [i32; 2])> = rects
    .iter()
    .flat_map(|&[left, top, right, bottom]| {
      [(top, false, [left, right]), (bottom, true, [left, right])]
    })
    .collect();
  let mut edges: Vec<RegionEdge> = Vec::new();
  // The edges the row above ends with, by where they stand.
  let mut open: FxHashMap<i32, usize> = FxHashMap::default();
  let mut steps: Vec<RegionStep> = Vec::new();

  // The rects that start at a row come before those that end there, so no column changes twice.
  sides.sort_unstable();
  for row in sides.chunk_by(|a, b| a.0 == b.0) {
    let y = row[0].0;

    steps.clear();
    for &(_, ends, [left, right]) in row {
      let mut step = |left, right| {
        steps.push(RegionStep {
          left,
          right,
          starts: !ends,
        });
      };

      if ends {
        coverage.leave(left, right, &mut step);
      } else {
        coverage.enter(left, right, &mut step);
      }
    }
    sort_by_key(&mut steps, |step| step.left);
    steps.dedup_by(|step, before| {
      let joins = step.starts == before.starts && step.left == before.right;

      if joins {
        before.right = step.right;
      }
      joins
    });

    for &RegionStep {
      left,
      right,
      starts,
    } in &steps
    {
      // The edge at `x` ends at this row when one comes down to it, or else starts here. Second,
      // whether a contour leaves it at the row.
      let mut meet = |x: i32, climbs: bool| match open.remove(&x) {
        Some(edge) => {
          edges[edge].bottom = y;
          (edge, !edges[edge].climbs)
        }
        None => {
          open.insert(x, edges.len());
          edges.push(RegionEdge {
            x,
            top: y,
            bottom: y,
            climbs,
            next: usize::MAX,
          });
          (edges.len() - 1, climbs)
        }
      };
      let (first, leaves_first) = meet(left, starts);
      let (second, _) = meet(right, !starts);

      if leaves_first {
        edges[first].next = second;
      } else {
        edges[second].next = first;
      }
    }
  }

  let point = |x: i32, y: i32| Point {
    x: x as f32,
    y: y as f32,
  };

  if let [left, right] = &edges[..] {
    return vec![vec![
      point(left.x, left.top),
      point(right.x, right.top),
      point(right.x, right.bottom),
      point(left.x, left.bottom),
    ]];
  }

  // `extract_path`: each contour from its leftmost edge, the highest of them.
  let mut order: Vec<usize> = (0..edges.len()).collect();
  let mut traced = vec![false; edges.len()];
  let mut contours = Vec::new();

  sort_by_key(&mut order, |&edge| (edges[edge].x, edges[edge].top));
  for base in order {
    let mut points = Vec::new();
    let mut edge = base;

    while !traced[edge] {
      let (from, to) = edges[edge].ends();

      traced[edge] = true;
      points.push(point(edges[edge].x, from));
      points.push(point(edges[edge].x, to));
      edge = edges[edge].next;
    }
    if !points.is_empty() {
      contours.push(points);
    }
  }

  contours
}

/// The contours of an outline path, each turning a right angle at every corner.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RightAnglePath {
  contours: Vec<RightAngleContour>,
}

impl RightAnglePath {
  /// The path through each of `contours`, those that enclose nothing left out, or `None` once
  /// none is left.
  pub fn of(contours: Vec<Vec<Point<f32>>>) -> Option<Self> {
    let contours: Vec<RightAngleContour> = contours
      .into_iter()
      .filter_map(RightAngleContour::of)
      .collect();

    (!contours.is_empty()).then_some(Self { contours })
  }

  /// Its contours.
  pub fn contours(&self) -> &[RightAngleContour] {
    &self.contours
  }

  /// Blink's `ShrinkRightAnglePath`, read back as `IterateRightAnglePath` reads it.
  pub(crate) fn shrunk(&self, inset: f32) -> Option<Self> {
    Self::of(
      self
        .contours
        .iter()
        .map(|contour| contour.shrunk(inset))
        .collect(),
    )
  }

  /// The path.
  pub fn path(&self) -> Vec<PathCommand> {
    self
      .contours
      .iter()
      .flat_map(RightAngleContour::path)
      .collect()
  }

  /// Blink's `AddCornerRadiiToPath`, a quarter ellipse at each corner.
  pub fn rounded(
    &self,
    convex: Sides<SpacePair<f32>>,
    concave: Sides<SpacePair<f32>>,
  ) -> Vec<PathCommand> {
    self
      .contours
      .iter()
      .flat_map(|contour| contour.rounded(convex, concave))
      .collect()
  }

  /// The top-left and bottom-right corners of the rect around the path.
  pub fn bounds(&self) -> (Point<f32>, Point<f32>) {
    self
      .contours
      .iter()
      .flat_map(|contour| &contour.corners)
      .fold(
        (self.contours[0].corners[0], self.contours[0].corners[0]),
        |(low, high), corner| {
          (
            Point {
              x: low.x.min(corner.x),
              y: low.y.min(corner.y),
            },
            Point {
              x: high.x.max(corner.x),
              y: high.y.max(corner.y),
            },
          )
        },
      )
  }
}

/// A clockwise contour turning a right angle at every corner, as Blink's `IterateRightAnglePath`
/// reads it. Follows Blink's `outline_painter.cc` under the notice in LICENSE-CHROMIUM.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RightAngleContour {
  corners: Vec<Point<f32>>,
}

impl RightAngleContour {
  /// The contour a path draws through `points` before it closes, as Blink's
  /// `IterateRightAnglePath` reads it, or `None` once it encloses nothing.
  fn of(points: Vec<Point<f32>>) -> Option<Self> {
    let corners = right_angle_corners(&points)?;

    Some(Self { corners })
  }

  fn at(&self, index: usize) -> Point<f32> {
    self.corners[index % self.corners.len()]
  }

  fn before(&self, index: usize) -> Point<f32> {
    self.at(index + self.corners.len() - 1)
  }

  /// Each edge, from a corner to the next.
  pub fn lines(&self) -> impl Iterator<Item = (Point<f32>, Point<f32>)> + '_ {
    (0..self.corners.len()).map(|index| (self.at(index), self.at(index + 1)))
  }

  /// The corners of Blink's `ShrinkRightAnglePath`.
  fn shrunk(&self, inset: f32) -> Vec<Point<f32>> {
    (0..self.corners.len())
      .map(|index| {
        let (previous, corner, next) = (self.before(index), self.at(index), self.at(index + 1));
        let (x, y) = if previous.x == corner.x {
          match (previous.y < corner.y, corner.x < next.x) {
            (true, true) => (-inset, inset),
            (true, false) => (-inset, -inset),
            (false, true) => (inset, inset),
            (false, false) => (inset, -inset),
          }
        } else {
          match (previous.x < corner.x, corner.y < next.y) {
            (true, true) => (-inset, inset),
            (true, false) => (inset, inset),
            (false, true) => (-inset, -inset),
            (false, false) => (inset, -inset),
          }
        };

        Point {
          x: corner.x + x,
          y: corner.y + y,
        }
      })
      .collect()
  }

  /// The contour as a path.
  fn path(&self) -> Vec<PathCommand> {
    let mut path = Vec::with_capacity(self.corners.len() + 2);

    path.move_to((self.corners[0].x, self.corners[0].y));
    for corner in &self.corners[1..] {
      path.line_to((corner.x, corner.y));
    }
    path.close();
    path
  }

  /// Each edge shortened by its corners' radii, Blink's `AdjustLineBetweenCorners`.
  fn rounded_lines(
    &self,
    convex: Sides<SpacePair<f32>>,
    concave: Sides<SpacePair<f32>>,
  ) -> Vec<(Point<f32>, Point<f32>)> {
    let radius = |index: usize| {
      corner_radius(
        convex,
        concave,
        self.before(index),
        self.at(index),
        self.at(index + 1),
      )
    };

    (0..self.corners.len())
      .map(|index| {
        let (start, end) = (self.at(index), self.at(index + 1));
        let (first, second) = (radius(index), radius(index + 1));
        let vertical = start.x == end.x;
        let length = if vertical {
          (end.y - start.y).abs()
        } else {
          (end.x - start.x).abs()
        };
        let (mut near, mut far) = if vertical {
          (first.y, second.y)
        } else {
          (first.x, second.x)
        };

        if near + far > length {
          let scale = length / (near + far);

          near = (near * scale).floor();
          far = (far * scale).floor();
        }

        let step = |from: Point<f32>, toward: Point<f32>, by: f32| Point {
          x: from.x + (toward.x - from.x).signum() * if vertical { 0.0 } else { by },
          y: from.y + (toward.y - from.y).signum() * if vertical { by } else { 0.0 },
        };

        (step(start, end, near), step(end, start, far))
      })
      .collect()
  }

  /// Blink's `AddCornerRadiiToPath` for this contour.
  fn rounded(
    &self,
    convex: Sides<SpacePair<f32>>,
    concave: Sides<SpacePair<f32>>,
  ) -> Vec<PathCommand> {
    let lines = self.rounded_lines(convex, concave);
    let count = lines.len();
    let mut path = Vec::with_capacity(count * 2 + 2);
    let mut current = lines[count - 1].1;

    path.move_to((current.x, current.y));
    for (index, &(start, end)) in lines.iter().enumerate() {
      path.push(arc(current, self.at(index), start));
      path.line_to((end.x, end.y));
      current = end;
    }
    path.close();
    path
  }

  /// Blink's `RoundedEdgePathIterator`: each edge's stroke through its whole corner arcs, the
  /// ends run on by `extension` so they fill the corner's mitre.
  pub(crate) fn rounded_edges(
    &self,
    convex: Sides<SpacePair<f32>>,
    concave: Sides<SpacePair<f32>>,
    extension: f32,
  ) -> Vec<Vec<PathCommand>> {
    let lines = self.rounded_lines(convex, concave);
    let count = lines.len();

    (0..count)
      .map(|index| {
        let (line_start, line_end) = lines[index];
        let arc_start = lines[(index + count - 1) % count].1;
        let arc_end = lines[(index + 1) % count].0;
        let (first_corner, second_corner) = (self.at(index), self.at(index + 1));
        let mut path = Vec::with_capacity(6);

        if arc_start == line_start {
          let start = extended(line_start, second_corner, extension);

          path.move_to((start.x, start.y));
        } else {
          let start = extended(arc_start, first_corner, extension);

          path.move_to((start.x, start.y));
          path.line_to((arc_start.x, arc_start.y));
          path.push(arc(arc_start, first_corner, line_start));
        }
        if line_end == arc_end {
          let end = extended(line_end, first_corner, extension);

          path.line_to((end.x, end.y));
        } else {
          let end = extended(arc_end, second_corner, extension);

          path.line_to((line_end.x, line_end.y));
          path.push(arc(line_end, second_corner, arc_end));
          path.line_to((end.x, end.y));
        }
        path
      })
      .collect()
  }
}

/// The quarter ellipse from `from` to `to` about the right-angle `corner`.
fn arc(from: Point<f32>, corner: Point<f32>, to: Point<f32>) -> PathCommand {
  PathCommand::CubicTo(
    Point {
      x: from.x + (corner.x - from.x) * KAPPA,
      y: from.y + (corner.y - from.y) * KAPPA,
    },
    Point {
      x: to.x + (corner.x - to.x) * KAPPA,
      y: to.y + (corner.y - to.y) * KAPPA,
    },
    to,
  )
}

/// `point` moved `by` away from `other`, along the axis they share, Blink's `ExtendLineAtEndpoint`.
fn extended(point: Point<f32>, other: Point<f32>, by: f32) -> Point<f32> {
  if point.x == other.x {
    Point {
      x: point.x,
      y: point.y + if point.y < other.y { -by } else { by },
    }
  } else {
    Point {
      x: point.x + if point.x < other.x { -by } else { by },
      y: point.y,
    }
  }
}

/// The corners of the lines a path draws through `points` before it closes, as Blink's
/// `IterateRightAnglePath` reads them: a line that continues the one before merges into it, the
/// closing line too, and the last line into the first. `None` for fewer than four lines, which
/// enclose nothing.
fn right_angle_corners(points: &[Point<f32>]) -> Option<Vec<Point<f32>>> {
  let (&first, &last) = (points.first()?, points.last()?);
  let closing = (last != first).then_some(first);
  let mut lines: Vec<(Point<f32>, Point<f32>)> = Vec::with_capacity(points.len());

  for (start, end) in points
    .iter()
    .copied()
    .zip(points[1..].iter().copied().chain(closing))
  {
    if let Some(previous) = lines.last_mut()
      && continues(*previous, end)
    {
      previous.1 = end;
    } else {
      lines.push((start, end));
    }
  }

  if lines.len() < 4 {
    return None;
  }
  if let Some(&back) = lines.last()
    && continues(back, lines[0].1)
  {
    lines[0].0 = back.0;
    lines.pop();
  }

  (lines.len() >= 4).then(|| lines.into_iter().map(|(start, _)| start).collect())
}

/// Blink's `MergeLineIfPossible`: whether a line on to `end` continues `line` straight on.
fn continues(line: (Point<f32>, Point<f32>), end: Point<f32>) -> bool {
  let (start, corner) = line;

  (start.x == corner.x && start.x == end.x) || (start.y == corner.y && start.y == end.y)
}

/// The radius of the corner at `point`, after Blink's `GetRadiiCorner`.
fn corner_radius(
  convex: Sides<SpacePair<f32>>,
  concave: Sides<SpacePair<f32>>,
  previous: Point<f32>,
  point: Point<f32>,
  next: Point<f32>,
) -> SpacePair<f32> {
  let [convex_tl, convex_tr, convex_br, convex_bl] = convex.0;
  let [concave_tl, concave_tr, concave_br, concave_bl] = concave.0;

  if previous.x == point.x {
    if point.y < previous.y {
      if next.x > point.x {
        convex_tl
      } else {
        concave_tr
      }
    } else if next.x > point.x {
      concave_bl
    } else {
      convex_br
    }
  } else if previous.x < point.x {
    if next.y > point.y {
      convex_tr
    } else {
      concave_br
    }
  } else if next.y > point.y {
    concave_tl
  } else {
    convex_bl
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Any set of non-empty rects, extreme ones included, traces to contours that close around the
  /// points the rects hold, and tracing always ends.
  #[test]
  fn tracing_any_rects_ends_with_closed_contours() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |range: i32| {
      seed ^= seed << 13;
      seed ^= seed >> 7;
      seed ^= seed << 17;
      (seed % range as u64) as i32 - range / 2
    };

    for round in 0..2_000 {
      let count = 1 + (round % 9) as usize;
      let rects: Vec<[i32; 4]> = (0..count)
        .map(|_| {
          let (x, y) = (next(40), next(40));
          let (w, h) = (1 + next(12).abs(), 1 + next(12).abs());

          if round % 50 == 0 {
            [i32::MIN, y, i32::MAX, y + h]
          } else {
            [x, y, x + w, y + h]
          }
        })
        .collect();

      let contours = region_boundary(&rects);

      for contour in &contours {
        assert!(contour.len() >= 4, "{rects:?}");
      }
      if round % 50 != 0 {
        for (x, y) in (-20..32).flat_map(|x| (-20..32).map(move |y| (x, y))) {
          let holds = |&[left, top, right, bottom]: &[i32; 4]| {
            (left..right).contains(&x) && (top..bottom).contains(&y)
          };

          assert_eq!(
            winding(&contours, x as f32 + 0.5, y as f32 + 0.5),
            i32::from(rects.iter().any(holds)),
            "around ({x}, {y}) of {rects:?}"
          );
        }
      }
    }
  }

  /// How often `contours` wind clockwise around a point.
  fn winding(contours: &[Vec<Point<f32>>], x: f32, y: f32) -> i32 {
    contours
      .iter()
      .flat_map(|points| points.iter().zip(points.iter().cycle().skip(1)))
      .filter(|(from, _)| from.x < x)
      .map(|(from, to)| i32::from(to.y < y && y < from.y) - i32::from(from.y < y && y < to.y))
      .sum()
  }

  /// Bars side by side, each starting and ending a row below the one before.
  #[test]
  fn overlapping_bars_trace_a_contour_each() {
    let bars: Vec<[i32; 4]> = (0..4_000)
      .map(|index| [index * 7, index, index * 7 + 1, index + 8_000])
      .collect();
    let contours = corners(&bars);

    assert_eq!(contours.len(), bars.len());
    assert!(contours.iter().all(|contour| contour.len() == 4));
  }

  fn corners(rects: &[[i32; 4]]) -> Vec<Vec<(f32, f32)>> {
    RightAnglePath::of(region_boundary(rects))
      .map(|path| {
        path
          .contours
          .iter()
          .map(|contour| {
            contour
              .corners
              .iter()
              .map(|point| (point.x, point.y))
              .collect()
          })
          .collect()
      })
      .unwrap_or_default()
  }

  #[test]
  fn a_lone_rect_starts_at_its_top_left() {
    assert_eq!(
      corners(&[[0, 0, 10, 10]]),
      [[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]]
    );
  }

  #[test]
  fn boxes_above_a_line_raise_one_contour_from_its_bottom_left() {
    assert_eq!(
      corners(&[[0, 10, 100, 20], [10, 0, 20, 10], [50, 0, 60, 10]]),
      [[
        (0.0, 20.0),
        (0.0, 10.0),
        (10.0, 10.0),
        (10.0, 0.0),
        (20.0, 0.0),
        (20.0, 10.0),
        (50.0, 10.0),
        (50.0, 0.0),
        (60.0, 0.0),
        (60.0, 10.0),
        (100.0, 10.0),
        (100.0, 20.0),
      ]]
    );
  }

  #[test]
  fn rects_apart_trace_a_contour_each() {
    assert_eq!(corners(&[[0, 0, 10, 10], [20, 30, 40, 50]]).len(), 2);
  }

  #[test]
  fn a_hole_winds_the_other_way() {
    let contours = corners(&[
      [0, 0, 30, 10],
      [0, 10, 10, 20],
      [20, 10, 30, 20],
      [0, 20, 30, 30],
    ]);

    assert_eq!(
      contours,
      [
        vec![(0.0, 30.0), (0.0, 0.0), (30.0, 0.0), (30.0, 30.0)],
        vec![(10.0, 10.0), (10.0, 20.0), (20.0, 20.0), (20.0, 10.0)],
      ]
    );
  }

  #[test]
  fn a_contour_merges_lines_that_continue_each_other() {
    assert_eq!(
      corners(&[[0, 0, 10, 10], [0, 10, 20, 20]]),
      [[
        (0.0, 20.0),
        (0.0, 0.0),
        (10.0, 0.0),
        (10.0, 10.0),
        (20.0, 10.0),
        (20.0, 20.0),
      ]]
    );
  }
}

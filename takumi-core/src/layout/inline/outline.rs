//! Outlines of inline elements: the rects of each element's line fragments and of the boxes and,
//! for a focus ring, the text inside them, the right-angle path around their union, and what a
//! block's inline content adds to a focus ring around the block.

use std::{cmp::Reverse, collections::VecDeque, iter::successors, ops::Range};

use rustc_hash::FxHashMap;

use super::{
  InlineBoxItem, VisualInlineBox, background::fitted_radii,
  inline_layout_algorithm::LineBoxFragment, items::InlineSpans, logical_line_item::LineFragment,
};
use crate::{
  context::{BoxId, RenderContext},
  geometry::{ComputedLayout, PathBuilder, PathCommand, Point, Rect, Size},
  layout::{corner_shape::KAPPA, decoration::FocusRing, outline::InlineFocusRing},
  layout_unit::UnitRect,
  sort_key::{sort_by, sort_by_key},
  style::{Affine, BorderStyle, Color, Sides, SpacePair},
};

/// How an inline element draws its outline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InlineOutline {
  /// `outline-width`, in pixels.
  pub width: f32,
  /// `outline-offset`, in pixels.
  pub offset: f32,
  /// `outline-color`.
  pub color: Color,
  /// The border style its lines draw in.
  pub style: BorderStyle,
  /// The focus ring it draws instead, for `outline-style: auto`.
  pub focus_ring: Option<FocusRing>,
}

impl InlineOutline {
  /// The outline an element in `context` paints, or `None` when it paints none.
  pub(crate) fn of(context: &RenderContext) -> Option<Self> {
    let style = &context.style;
    let width = style
      .misc3_data
      .outline_width
      .to_used_px(&context.sizing)
      .max(0.0);
    let color = style
      .misc3_data
      .outline_color
      .resolve(context.current_color);

    let focus_ring = FocusRing::of(context);
    let line_style = style.misc_data.outline_style.line_style();

    (focus_ring.is_some() || (width > 0.0 && line_style.is_rendered() && color.0[3] != 0)).then(
      || Self {
        width,
        offset: style
          .misc3_data
          .outline_offset
          .to_border_px(&context.sizing, 0.0),
        color,
        style: line_style,
        focus_ring,
      },
    )
  }

  /// How far the outline's outer edge reaches past the element's border box.
  pub(crate) fn reach(self) -> f32 {
    self
      .focus_ring
      .map_or(self.offset + self.width, |ring| ring.reach())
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
  pub(crate) owner: usize,
  /// Left edge in border-box space.
  pub(crate) x: f32,
  /// Top edge in border-box space.
  pub(crate) y: f32,
  /// The rect's width.
  pub(crate) width: f32,
  /// The rect's height.
  pub(crate) height: f32,
  /// The element's corner radii resolved against its fragment, wrapped edges included.
  pub(crate) radius: Sides<SpacePair<f32>>,
  /// Whether the element has corner radii, as Blink's `ComputedStyle::HasBorderRadius`.
  pub(crate) rounded: bool,
  /// The element's outline.
  pub(crate) outline: InlineOutline,
}

/// Where Blink's outline phase reaches an item of an inline formatting context as
/// `BoxFragmentPainter::PaintInlineItems` walks the lines: after the items before it, and after
/// the items inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct OutlineOrder {
  line: u32,
  /// The index past the item's last descendant on its line.
  end: u32,
  start: Reverse<u32>,
}

impl OutlineOrder {
  /// The item at `index` on line `line`, holding `count` items with itself.
  fn new(line: usize, index: usize, count: usize) -> Self {
    Self {
      line: line as u32,
      end: (index + count.max(1)) as u32,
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
          .children
          .iter()
          .enumerate()
          .filter_map(move |(index, child)| match &child.layout_result {
            Some(LineFragment::BlockInInline { node, .. }) => {
              Some((node.context.box_id(), Self::new(line_index, index, 1)))
            }
            _ => None,
          })
      })
      .collect()
  }
}

/// An atomic inline or float, the item at `child_index` on line `line_index`, with the rect it adds
/// to the outlines of the spans around it.
pub(super) struct OutlineBox {
  pub(super) line_index: usize,
  pub(super) child_index: usize,
  /// Its span, whose index follows the source order.
  pub(super) span: usize,
  pub(super) rect: UnitRect,
}

/// How Blink reaches an item of an inline formatting context as it collects outline rects:
/// through the fragment items, as `AddOutlineRectsForCursor` walks them, or through the children of
/// an inline box with a box fragment and no layer, as `AddOutlineRectsForDescendant` hands them to
/// `LayoutInline::AddOutlineRectsForNormalChildren`. A culled inline box has no item, so the
/// fragment items reach what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutlinePath {
  Fragments,
  Children,
}

/// An item of a line, kept from layout so each outline collects its rects from the items as it
/// paints, as Blink's `AddOutlineRectsForCursor` walks the fragment items.
#[derive(Clone, Copy)]
pub(crate) struct OutlineLineItem {
  /// Its line.
  line: u32,
  /// Its index on its line.
  index: u32,
  /// The items on its line it holds, itself included.
  count: u32,
  /// Where it sits, in border-box space, none on an empty line, which has no block offset.
  at: Option<Point<f32>>,
  kind: OutlineLineItemKind,
}

#[derive(Clone, Copy)]
enum OutlineLineItemKind {
  /// A fragment of an inline box, by the box's decoration id.
  InlineBox {
    id: Option<usize>,
    layer: bool,
    /// Whether it is the box's first fragment, as Blink's `IsOutlineOwner` decides.
    first: bool,
    /// The item index of the box's next fragment.
    next: Option<u32>,
    opaque: bool,
    size: Size<f32>,
  },
  /// A text item.
  Text(Size<f32>),
  /// An atomic inline, a float, or a block-in-inline, with the rect it adds to the outlines of the
  /// spans around it and its span, whose index follows the source order.
  Box {
    id: BoxId,
    rect: Option<(UnitRect, usize)>,
  },
  /// An item that adds no rect.
  Other,
}

impl OutlineLineItem {
  /// The items of `lines`, laid out in the content box at `content`, each atomic inline or float
  /// with the rect `boxes` gives it.
  pub(super) fn collect(
    lines: &[LineBoxFragment<'_, '_>],
    spans: &InlineSpans<'_>,
    content: Point<f32>,
    boxes: &[OutlineBox],
  ) -> Vec<Self> {
    let box_rects: FxHashMap<(usize, usize), (UnitRect, usize)> = boxes
      .iter()
      .map(|outline_box| {
        (
          (outline_box.line_index, outline_box.child_index),
          (outline_box.rect, outline_box.span),
        )
      })
      .collect();
    let mut last_fragments: FxHashMap<usize, usize> = FxHashMap::default();
    let mut items: Vec<Self> = Vec::new();

    for (line_index, line) in lines.iter().enumerate() {
      let origin = line.line_box_bfc_block_offset.map(|line_top| Point {
        x: content.x + line.bfc_line_offset.to_float(),
        y: content.y + line_top.to_float(),
      });
      let children = &line.items.children;

      for (child_index, child) in children.iter().enumerate() {
        let kind = match &child.layout_result {
          Some(LineFragment::InlineBox(fragment)) => {
            let link = spans.decoration_of(fragment.node);
            let previous =
              link.and_then(|link| last_fragments.insert(link.decoration.id, items.len()));

            let index = items.len() as u32;

            if let Some(previous) = previous
              && let OutlineLineItemKind::InlineBox { next, .. } = &mut items[previous].kind
            {
              *next = Some(index);
            }

            OutlineLineItemKind::InlineBox {
              id: link.map(|link| link.decoration.id),
              layer: link.is_some_and(|link| link.decoration.layer),
              first: link.is_some() && previous.is_none(),
              next: None,
              opaque: fragment.is_opaque,
              size: Size {
                width: fragment.size.inline_size.to_float(),
                height: fragment.size.block_size.to_float(),
              },
            }
          }
          Some(
            LineFragment::AtomicInline { node, .. }
            | LineFragment::BlockInInline { node, .. }
            | LineFragment::Float { node, .. },
          ) => OutlineLineItemKind::Box {
            id: node.context.box_id(),
            rect: box_rects.get(&(line_index, child_index)).copied(),
          },
          None if child.shape_result.is_some() => OutlineLineItemKind::Text(Size {
            width: child.inline_size.to_float(),
            height: child.rect.size.block_size.to_float(),
          }),
          None => OutlineLineItemKind::Other,
        };

        items.push(Self {
          line: line_index as u32,
          index: child_index as u32,
          count: child.children_count.clamp(1, children.len() - child_index) as u32,
          at: origin.map(|origin| Point {
            x: origin.x + child.rect.offset.inline_offset.to_float(),
            y: origin.y + child.rect.offset.block_offset.to_float(),
          }),
          kind,
        });
      }
    }
    items
  }

  /// The items it holds, past itself.
  fn inner(&self, index: usize) -> Range<usize> {
    index + 1..index + self.count as usize
  }
}

/// An item of a line that adds to the outline of a box or element holding it.
enum OutlineItem {
  /// A text item, which only the fragment items reach.
  Text(Point<f32>, Size<f32>),
  /// A fragment of an inline box with a layer of its own.
  Layer(Point<f32>, Size<f32>),
  /// The first fragment of an inline box without one, by its item index, whose children the walk
  /// reaches from here on.
  Children(usize),
  /// An atomic inline, a float, or a block-in-inline, with the rect it adds.
  Box { id: BoxId, rect: Option<UnitRect> },
}

/// Blink's `AddOutlineRectsForCursor` over `items[range]`, reached through `path`, handing each
/// item that adds a rect or holds a box to `visit` with its path. An inline box with a layer of
/// its own adds its fragment, as `AddOutlineRectsForInlineBox` adds it unless it has no size or is
/// opaque, or as `LayoutInline::CollectLineBoxRects` adds it, and its items keep the path. Past an
/// inline box without one, its items are its children, which its first fragment, Blink's
/// `IsOutlineOwner`, hands on.
fn visit_outline_items(
  items: &[OutlineLineItem],
  range: Range<usize>,
  path: OutlinePath,
  visit: &mut impl FnMut(OutlineItem, OutlinePath),
) {
  let mut index = range.start;

  while index < range.end {
    let item = &items[index];

    match item.kind {
      OutlineLineItemKind::InlineBox {
        id,
        layer,
        first,
        opaque,
        size,
        ..
      } => {
        if layer
          && let Some(at) = item.at
          && (path == OutlinePath::Children
            || ((size.width != 0.0 || size.height != 0.0) && !opaque))
        {
          visit(OutlineItem::Layer(at, size), path);
        }
        if id.is_some() && first && !layer && path == OutlinePath::Fragments {
          visit(OutlineItem::Children(index), path);
        }
        visit_outline_items(
          items,
          item.inner(index),
          if layer { path } else { OutlinePath::Children },
          visit,
        );
        index += item.count as usize;
        continue;
      }
      OutlineLineItemKind::Box { id, rect } => visit(
        OutlineItem::Box {
          id,
          rect: rect.map(|(rect, _)| rect),
        },
        path,
      ),
      OutlineLineItemKind::Text(size) if path == OutlinePath::Fragments => {
        if let Some(at) = item.at {
          visit(OutlineItem::Text(at, size), path);
        }
      }
      OutlineLineItemKind::Text(_) | OutlineLineItemKind::Other => {}
    }
    index += 1;
  }
}

/// The rects of the boxes inside the inline box whose first fragment is `items[first]`, in source
/// order, as `LayoutInline::AddOutlineRectsForNormalChildren` walks them.
fn boxes_inside(items: &[OutlineLineItem], first: usize) -> Vec<UnitRect> {
  let fragments = successors(Some(first), |&fragment| match items[fragment].kind {
    OutlineLineItemKind::InlineBox { next, .. } => next.map(|next| next as usize),
    _ => None,
  });
  let mut boxes: Vec<(usize, UnitRect)> = fragments
    .flat_map(|fragment| &items[items[fragment].inner(fragment)])
    .filter_map(|item| match item.kind {
      OutlineLineItemKind::Box {
        rect: Some((rect, span)),
        ..
      } => Some((span, rect)),
      _ => None,
    })
    .collect();

  sort_by_key(&mut boxes, |&(span, _)| span);
  boxes.into_iter().map(|(_, rect)| rect).collect()
}

/// `rect`'s corner and size, in pixels.
fn rect_parts(rect: UnitRect) -> (Point<f32>, Size<f32>) {
  let Rect {
    left,
    top,
    right,
    bottom,
  } = rect.to_rect();

  (Point::new(left, top), Size::new(right - left, bottom - top))
}

/// What a block's inline content adds to the focus ring around the block or a box around it, past
/// the boxes in it, which only the finished layout places.
#[derive(Default)]
pub(crate) struct InlineContentOutline {
  /// The rects the block's `AddOutlineRectsForCursor` adds, in border-box space: its text items and
  /// the fragments of its inline boxes with a layer of their own. A rect that continues the one
  /// before it on its line joins it, which leaves their union as it was.
  pub(crate) rects: Vec<UnitRect>,
  /// The boxes it reaches through `LayoutInline::AddOutlineRectsForNormalChildren`; the fragment
  /// items reach the rest.
  pub(crate) children_boxes: Vec<BoxId>,
}

impl InlineContentOutline {
  /// What the inline content made of `items` adds.
  pub(super) fn collect(items: &[OutlineLineItem]) -> Self {
    let mut outline = Self::default();

    visit_outline_items(
      items,
      0..items.len(),
      OutlinePath::Fragments,
      &mut |item, path| match item {
        OutlineItem::Text(at, size) | OutlineItem::Layer(at, size) => {
          outline.push(UnitRect::nearest(at, size));
        }
        OutlineItem::Children(_) => {}
        OutlineItem::Box { id, .. } => {
          if path == OutlinePath::Children {
            outline.children_boxes.push(id);
          }
        }
      },
    );
    outline.rects.shrink_to_fit();
    outline.children_boxes.shrink_to_fit();
    outline
  }

  fn push(&mut self, rect: UnitRect) {
    if let Some(last) = self.rects.last_mut()
      && last.y() == rect.y()
      && last.height() == rect.height()
      && last.right() == rect.x()
    {
      last.size.width += rect.width();
      return;
    }
    self.rects.push(rect);
  }
}

/// An outlined element of an inline formatting context, which collects its rects from the line
/// items each time they are needed, as Blink's `AddOutlineRectsForInlineBox` collects them.
#[derive(Clone)]
pub(crate) struct InlineOutlineOwner {
  /// The element, by its decoration id.
  pub(crate) owner: usize,
  pub(crate) outline: InlineOutline,
  /// The span whose layer paints the outline, none for the block's own content.
  pub(crate) layer: Option<usize>,
  /// Where the outline phase paints it.
  pub(crate) order: OutlineOrder,
  /// Its corner radii, resolved against its first rect.
  radius: Sides<SpacePair<f32>>,
  /// Whether it has corner radii, as Blink's `ComputedStyle::HasBorderRadius`.
  rounded: bool,
  /// Its fragments, by their index among the line items.
  fragments: Vec<u32>,
}

impl InlineOutlineOwner {
  /// Every outlined element among `items`, in the order Blink's outline phase paints them, each
  /// with what its rects reach handed to `ink`. An element whose outline encloses no rect paints
  /// none and is left out.
  pub(super) fn collect(
    items: &[OutlineLineItem],
    spans: &InlineSpans<'_>,
    ink: &mut impl FnMut(Point<f32>, Size<f32>),
  ) -> Vec<Self> {
    let links = spans.links();
    let mut owners: FxHashMap<usize, Self> = FxHashMap::default();
    let mut order: Vec<usize> = Vec::new();

    for (index, item) in items.iter().enumerate() {
      let OutlineLineItemKind::InlineBox { id: Some(id), .. } = item.kind else {
        continue;
      };
      let Some(link) = links.get(&id) else {
        continue;
      };
      let decoration = &link.decoration;
      let Some(outline) = decoration.outline.filter(|_| decoration.paints) else {
        continue;
      };

      owners
        .entry(id)
        .or_insert_with(|| {
          order.push(id);
          Self {
            owner: id,
            outline,
            layer: link.layer(),
            // Blink paints an element's outline from its first fragment.
            order: OutlineOrder::new(item.line as usize, item.index as usize, item.count as usize),
            radius: Sides::default(),
            rounded: decoration
              .radius
              .0
              .iter()
              .any(|corner| !(corner.x.is_zero() && corner.y.is_zero())),
            fragments: Vec::new(),
          }
        })
        .fragments
        .push(index as u32);
    }

    let mut owners: Vec<Self> = order
      .into_iter()
      .filter_map(|id| {
        let mut owner = owners.remove(&id)?;
        let decoration = &links[&id].decoration;
        let mut first = None;

        owner.each_rect(items, |at, size| {
          first.get_or_insert(size);
          ink(at, size);
        });

        let Size { width, height } = first?;
        let radii = decoration.radius.0.map(|radius| {
          let radius = radius.to_px(&decoration.sizing, width, height);

          (radius.x, radius.y)
        });

        owner.radius = fitted_radii(radii, width, height);
        owner.fragments.shrink_to_fit();
        Some(owner)
      })
      .collect();

    sort_by(&mut owners, |a, b| {
      (a.layer, a.order).cmp(&(b.layer, b.order))
    });
    owners
  }

  /// Hands `add` each rect of its outline in border-box space, in the order Blink's
  /// `AddOutlineRectsForInlineBox` collects them: each line fragment unless it has no size at all
  /// or is opaque, then the items inside it through `AddOutlineRectsForCursor`. An atomic inline or
  /// float among them adds its rect, a nested inline box without a layer adds the rects of the
  /// boxes inside it, and under a focus ring a text item the fragment items reach adds its own.
  fn each_rect(&self, items: &[OutlineLineItem], mut add: impl FnMut(Point<f32>, Size<f32>)) {
    let focus_ring = self.outline.focus_ring.is_some();

    for &fragment in &self.fragments {
      let fragment = fragment as usize;
      let item = &items[fragment];
      let OutlineLineItemKind::InlineBox { opaque, size, .. } = item.kind else {
        continue;
      };

      if let Some(at) = item.at
        && (size.width != 0.0 || size.height != 0.0)
        && !opaque
      {
        add(at, size);
      }
      visit_outline_items(
        items,
        item.inner(fragment),
        OutlinePath::Fragments,
        &mut |inner, path| match inner {
          OutlineItem::Text(at, size) => {
            if focus_ring {
              add(at, size);
            }
          }
          OutlineItem::Layer(at, size) => add(at, size),
          OutlineItem::Children(first) => {
            for rect in boxes_inside(items, first) {
              let (at, size) = rect_parts(rect);

              add(at, size);
            }
          }
          OutlineItem::Box {
            rect: Some(rect), ..
          } if path == OutlinePath::Fragments => {
            let (at, size) = rect_parts(rect);

            add(at, size);
          }
          OutlineItem::Box { .. } => {}
        },
      );
    }
  }

  /// Its rects, to paint.
  pub(crate) fn rects(&self, items: &[OutlineLineItem]) -> Vec<InlineOutlineRect> {
    let mut rects = Vec::new();

    self.each_rect(items, |at, size| {
      rects.push(InlineOutlineRect {
        owner: self.owner,
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
        radius: self.radius,
        rounded: self.rounded,
        outline: self.outline,
      });
    });
    rects
  }

  /// The boxes inside it, each with how the walk reaches it, whose descendants a focus ring takes
  /// in too.
  pub(crate) fn boxes(&self, items: &[OutlineLineItem]) -> Vec<(BoxId, OutlinePath)> {
    let mut boxes = Vec::new();

    for &fragment in &self.fragments {
      let fragment = fragment as usize;

      visit_outline_items(
        items,
        items[fragment].inner(fragment),
        OutlinePath::Fragments,
        &mut |inner, path| {
          if let OutlineItem::Box { id, .. } = inner {
            boxes.push((id, path));
          }
        },
      );
    }
    boxes
  }
}

impl InlineBoxItem<'_> {
  /// The rect the box adds to the outlines of the spans around it: its border box, where
  /// `positioned` places its margin box in the container laid out at `container`, mapped through
  /// its transform as Blink's `LocalToAncestorRect` maps it.
  pub(super) fn outline_rect(
    &self,
    positioned: &VisualInlineBox,
    container: ComputedLayout,
  ) -> Option<UnitRect> {
    let border_box = self.placed_border_box(positioned, container);
    let Size { width, height } = border_box.size;
    let context = &self.render_node.context;
    let placed = Affine::translation(border_box.location.x, border_box.location.y)
      * context
        .style
        .local_transform(width, height, &context.sizing);
    let rect = Rect {
      left: 0.0,
      top: 0.0,
      right: width,
      bottom: height,
    }
    .transformed(placed)?;

    Some(UnitRect::enclosing(rect))
  }
}

impl InlineOutlineRect {
  /// `rects`, grouped by element, with what each element's focus ring among `focus_rings` takes
  /// in after its own.
  pub(crate) fn with_focus_rings(
    mut rects: Vec<Self>,
    focus_rings: &[InlineFocusRing],
  ) -> Vec<Self> {
    for focus_ring in focus_rings {
      let Some(last) = rects
        .iter()
        .rposition(|rect| rect.owner == focus_ring.owner)
      else {
        continue;
      };
      let owned = rects[last];
      let taken_in = focus_ring.rects.rects().iter().map(|rect| {
        let Rect {
          left,
          top,
          right,
          bottom,
        } = rect.to_rect();

        Self {
          x: left,
          y: top,
          width: right - left,
          height: bottom - top,
          ..owned
        }
      });

      rects.splice(last + 1..last + 1, taken_in);
    }
    rects
  }

  /// The rect as Blink's `ToPixelSnappedRect` snaps it: left, top, right, bottom.
  pub(crate) fn pixel_snapped(self) -> [f32; 4] {
    let rect = UnitRect::nearest(
      Point {
        x: self.x,
        y: self.y,
      },
      Size {
        width: self.width,
        height: self.height,
      },
    )
    .pixel_snapped()
    .to_rect();

    [rect.left, rect.top, rect.right, rect.bottom]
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
    let united = self.rects.iter().map(|rect| rect.pixel_snapped()).reduce(
      |[left, top, right, bottom], rect| {
        [
          left.min(rect[0]),
          top.min(rect[1]),
          right.max(rect[2]),
          bottom.max(rect[3]),
        ]
      },
    );

    (united == Some(first.pixel_snapped())).then_some(first)
  }

  /// The element's outline.
  pub fn outline(&self) -> InlineOutline {
    self.rects[0].outline
  }

  /// Blink's `ComputeRightAnglePath` around the pixel-snapped rects.
  pub(crate) fn right_angle_path(&self, offset: f32, outset: f32) -> Option<RightAnglePath> {
    RightAnglePath::of(right_angle_region(&self.snapped_rects(), offset, outset))
  }

  /// The rects as Blink's `ToPixelSnappedRect` snaps them: left, top, right, bottom.
  pub(crate) fn snapped_rects(&self) -> Vec<[f32; 4]> {
    self.rects.iter().map(|rect| rect.pixel_snapped()).collect()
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

/// Blink's `ComputeRightAnglePath`: each pixel-snapped rect (left, top, right, bottom) grown by
/// `offset`, no further in than half its size, then by `outset`, and their union traced as
/// `SkRegion::getBoundaryPath` traces it.
pub(crate) fn right_angle_region(
  rects: &[[f32; 4]],
  offset: f32,
  outset: f32,
) -> Vec<Vec<Point<f32>>> {
  let grown: Vec<[i32; 4]> = rects
    .iter()
    .map(|&[left, top, right, bottom]| {
      let horizontal = offset.max(-((right - left) / 2.0).trunc()) + outset;
      let vertical = offset.max(-((bottom - top) / 2.0).trunc()) + outset;

      [
        left - horizontal,
        top - vertical,
        right + horizontal,
        bottom + vertical,
      ]
      .map(|edge| edge as i32)
    })
    .filter(|[left, top, right, bottom]| left < right && top < bottom)
    .collect();

  region_boundary(&grown)
}

/// A band of a region: the rows from `top` to `bottom`, and the runs they cover, left to right.
struct RegionBand {
  top: i32,
  bottom: i32,
  runs: Vec<(i32, i32)>,
}

impl RegionBand {
  /// The union of `rects` (left, top, right, bottom) as bands down the page, in the canonical form
  /// of Skia's `SkRegion`: runs that touch merged, and a band that repeats the runs of the band
  /// right above merged into it.
  fn of(rects: &[[i32; 4]]) -> Vec<Self> {
    let mut edges: Vec<i32> = rects.iter().flat_map(|rect| [rect[1], rect[3]]).collect();
    let mut by_top: Vec<&[i32; 4]> = rects.iter().collect();

    edges.sort_unstable();
    edges.dedup();
    sort_by_key(&mut by_top, |rect| rect[1]);

    let mut entering = by_top.into_iter().peekable();
    let mut active: Vec<&[i32; 4]> = Vec::new();
    let mut bands: Vec<Self> = Vec::new();

    for band in edges.windows(2) {
      let (top, bottom) = (band[0], band[1]);

      while let Some(rect) = entering.next_if(|rect| rect[1] <= top) {
        active.push(rect);
      }
      active.retain(|rect| rect[3] > top);

      let mut spans: Vec<(i32, i32)> = active.iter().map(|rect| (rect[0], rect[2])).collect();

      spans.sort_unstable();

      let mut runs: Vec<(i32, i32)> = Vec::with_capacity(spans.len());

      for (left, right) in spans {
        match runs.last_mut() {
          Some(run) if left <= run.1 => run.1 = run.1.max(right),
          _ => runs.push((left, right)),
        }
      }

      if runs.is_empty() {
        continue;
      }
      if let Some(above) = bands.last_mut()
        && above.bottom == top
        && above.runs == runs
      {
        above.bottom = bottom;
        continue;
      }
      bands.push(Self { top, bottom, runs });
    }

    bands
  }
}

/// A vertical edge of a region's boundary, from `y0` to `y1`, as Skia's `SkRegion_path.cpp`
/// links them.
#[derive(Clone, Copy)]
struct RegionEdge {
  x: i32,
  y0: i32,
  y1: i32,
  /// Whether an edge already leads into `y0`, and whether this one already leads out of `y1`.
  linked: (bool, bool),
  next: usize,
}

/// The contours around the union of `rects` (left, top, right, bottom), each the points a path
/// visits before it closes, clockwise around the region and counter-clockwise around its holes, as
/// Skia's `SkRegion::getBoundaryPath` traces them. Follows Skia under the notice in
/// LICENSE-CHROMIUM.
fn region_boundary(rects: &[[i32; 4]]) -> Vec<Vec<Point<f32>>> {
  let bands = RegionBand::of(rects);
  let point = |x: i32, y: i32| Point {
    x: x as f32,
    y: y as f32,
  };

  if let [RegionBand { top, bottom, runs }] = &bands[..]
    && let [(left, right)] = runs[..]
  {
    return vec![vec![
      point(left, *top),
      point(right, *top),
      point(right, *bottom),
      point(left, *bottom),
    ]];
  }

  let mut edges: Vec<RegionEdge> = Vec::new();

  for RegionBand { top, bottom, runs } in &bands {
    for &(left, right) in runs {
      let edge = |x, y0, y1| RegionEdge {
        x,
        y0,
        y1,
        linked: (false, false),
        next: usize::MAX,
      };

      edges.push(edge(left, *bottom, *top));
      edges.push(edge(right, *top, *bottom));
    }
  }
  sort_by_key(&mut edges, |edge| (edge.x, edge.y0.min(edge.y1)));

  // `find_link`: an edge into each edge's `y0` and out of its `y1`, the first after it, which the
  // edges ending and starting at each y find without Skia's scan.
  let mut ending: FxHashMap<i32, VecDeque<usize>> = FxHashMap::default();
  let mut starting: FxHashMap<i32, VecDeque<usize>> = FxHashMap::default();

  for (index, edge) in edges.iter().enumerate() {
    ending.entry(edge.y1).or_default().push_back(index);
    starting.entry(edge.y0).or_default().push_back(index);
  }

  for base in 0..edges.len() {
    let RegionEdge { y0, y1, linked, .. } = edges[base];
    if !linked.0
      && let Some(into) = first_free(ending.get_mut(&y0), base, &edges, |edge| edge.linked.1)
    {
      edges[into].next = base;
      edges[into].linked.1 = true;
    }
    if !linked.1
      && let Some(out) = first_free(starting.get_mut(&y1), base, &edges, |edge| edge.linked.0)
    {
      edges[base].next = out;
      edges[out].linked.0 = true;
    }
    edges[base].linked = (true, true);
  }

  // `extract_path`: each contour from the first edge not yet traced, a horizontal run joining one
  // edge to the next unless they continue each other.
  let mut used = vec![false; edges.len()];
  let mut contours = Vec::new();
  let mut untraced = 0;

  while let Some(base) = (untraced..edges.len()).find(|&edge| !used[edge]) {
    untraced = base;
    let mut previous = base;
    let mut edge = edges[base].next;
    let mut points = vec![point(edges[base].x, edges[base].y0)];

    used[base] = true;
    loop {
      let (from, to) = (edges[previous], edges[edge]);

      if from.x != to.x || from.y1 != to.y0 {
        points.push(point(from.x, from.y1));
        points.push(point(to.x, to.y0));
      }
      previous = edge;
      edge = to.next;
      used[previous] = true;
      if edge == base {
        break;
      }
    }
    points.push(point(edges[previous].x, edges[previous].y1));
    contours.push(points);
  }

  contours
}

/// The first edge in `queue` after `base` that `taken` leaves free. The edges it passes are never
/// free again for a later base.
fn first_free(
  queue: Option<&mut VecDeque<usize>>,
  base: usize,
  edges: &[RegionEdge],
  taken: fn(&RegionEdge) -> bool,
) -> Option<usize> {
  let queue = queue?;

  while queue
    .front()
    .is_some_and(|&edge| edge <= base || taken(&edges[edge]))
  {
    queue.pop_front();
  }
  queue.front().copied()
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

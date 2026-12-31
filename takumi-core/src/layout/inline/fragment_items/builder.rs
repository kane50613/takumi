//! Unified `FragmentItems` and `InlineGeometry` builder.

#[cfg(feature = "fragmentation")]
use super::{LineItem, NamedRect};
#[cfg(feature = "fragmentation")]
use crate::layout::inline::{inline_box_state::scaled_font_height, line_builder::LineEntry};
#[cfg(feature = "fragmentation")]
use std::collections::BTreeMap;
use std::{ops::Range, rc::Rc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{ContentBox, FragmentItems, Ink, InkBox, InlineLayerRect, TextItem};
use crate::{
  geometry::{AvailableSpace, ComputedLayout, Point, Size},
  layout::{
    alignment::Edge,
    block::inline_content::PlacedMarker,
    inline::{
      background::{PaddingBox, SpanFragment, containing_blocks},
      decorations::{
        BoxFont, DecoratedLeaf, DecoratedLeaves, DecorationInset, DecorationPlacement,
      },
      image_glyph::ImageGlyph,
      inline_item::{InlineItem, LayoutObject},
      inline_item_result::LineBoxStrut,
      inline_layout_algorithm::PlacedLine,
      inline_node_data::InlineNodeData,
      items::InlineDecoration,
      line_builder::{LineEntryKind, LineText},
      outline::{InlineOutlineRect, OutlineOrder},
      runs::RunMetrics,
      text_fit::LineScaleState,
    },
    layout_result::{LayoutResult as BoxLayoutResult, StaticPosition},
    list_marker::{SymbolMarker, inline_margins_for_outside},
    tree::{BoxId, BoxRef},
  },
  layout_unit::LayoutUnit,
  scene::text_ink_reach,
  sort_key::sort_by_key,
  style::{Affine, Direction},
};

pub(crate) struct InlineGeometry<'c> {
  pub(crate) out_of_flow: Vec<Option<StaticPosition>>,
  pub(crate) containing_blocks: Vec<Option<PaddingBox>>,
  pub(crate) inline_content_boxes: Vec<InlineContentBox<'c>>,
}

impl InlineGeometry<'_> {
  pub(crate) fn containing_block(&self, index: usize, layout: ComputedLayout) -> PaddingBox {
    self.containing_blocks[index].unwrap_or_else(|| PaddingBox::of(layout))
  }
}

pub(crate) struct InlineContentBox<'c> {
  pub(crate) node: BoxRef<'c>,
  pub(crate) offset: Point<f32>,
  pub(crate) line_result: Option<Rc<BoxLayoutResult>>,
}

pub(crate) struct InlineContent<'c> {
  pub(crate) geometry: InlineGeometry<'c>,
  pub(crate) available_space: Size<AvailableSpace>,
  pub(crate) fragment_items: Option<FragmentItems>,
}

impl<'c> InlineContent<'c> {
  pub(crate) fn from_lines(
    (items_data, lines): (&InlineNodeData<'c>, &mut [PlacedLine<'_, 'c>]),
    marker: Option<PlacedMarker<'c>>,
    block: BoxRef<'c>,
    (layout, content_offset): (ComputedLayout, LayoutUnit),
    (containers, paints, available_space): (&[BoxRef<'c>], bool, Size<AvailableSpace>),
  ) -> Self {
    let content = layout.content_box_offset();
    let content_width = layout.content_box_size().width;
    let direction = block.context.style.inherited_data.direction;
    let has_containers = containers.iter().any(|&c| c != block);
    let collect_spans = paints || has_containers;
    let mut placed_oof: FxHashMap<BoxId, StaticPosition> = FxHashMap::default();
    let mut inline_content_boxes = Vec::new();
    let mut span_fragments = Vec::new();
    let insets = if paints && items_data.has_decoration_inset {
      insets_of_lines(lines)
    } else {
      FxHashMap::default()
    };
    let mut paint_items = paints.then(|| FragmentItems {
      content_box: ContentBox::of(layout),
      text: Rc::clone(&items_data.text_content),
      line_boxes: SmallVec::with_capacity(lines.len()),
      ink: Ink::default(),
      span_ink_reach: 0.0,
      text_items: SmallVec::with_capacity(lines.len()),
      layered_runs: SmallVec::new(),
      #[cfg(feature = "paint-tree")]
      run_baselines: Default::default(),
      outline_rects: Vec::new(),
      block_in_inline_outlines: Vec::new(),
      spans: Vec::new(),
      layers: Vec::new(),
      #[cfg(feature = "fragmentation")]
      named_rects: Vec::new(),
    });
    let mut ink = Ink::default();
    let mut root_font = None;
    #[cfg(feature = "fragmentation")]
    let mut bounds = BTreeMap::new();

    for (line_index, line) in lines.iter_mut().enumerate() {
      line.static_top += content_offset;
      let geom_top = line.static_top;
      let line_left_lu = line.bfc_line_offset;
      let line_left = line_left_lu.to_float();
      let top_f = geom_top.to_float();
      let paints_line = !line.is_hidden_due_to_layout
        && (line.has_line_box
          || line
            .items
            .iter()
            .any(|item| matches!(item.content, LineEntryKind::Block { .. })));
      let baseline_f = top_f + line.metrics.ascent.to_float();
      let line_box = (top_f, top_f + line.block_size.to_float());
      let mut span_baselines: FxHashMap<BoxId, f32> = FxHashMap::default();

      if let Some(items) = &mut paint_items
        && !line.is_hidden_due_to_layout
        && line.has_line_box
      {
        items.line_boxes.push(line_box);
      }

      for (child_index, child) in line.items.iter_mut().enumerate() {
        if content_offset != LayoutUnit::ZERO
          && let LineEntryKind::Float {
            positioned_float, ..
          } = &mut child.content
        {
          positioned_float.bfc_offset.block_offset += content_offset;
        }
        if let LineEntryKind::OutOfFlow {
          node,
          container_direction,
        } = &child.content
        {
          placed_oof.insert(
            node.id,
            StaticPosition {
              offset: Point::new(
                line_left_lu + child.offset.inline_offset,
                geom_top + child.offset.block_offset,
              ),
              inline_edge: Edge::end_if(*container_direction == Direction::Rtl),
              ..StaticPosition::default()
            },
          );
        }
        if !child.is_hidden {
          let content_box = match &child.content {
            LineEntryKind::Atomic { node, .. } if node.participates_as_inline_box() => {
              Some(InlineContentBox {
                node: *node,
                offset: Point::new(
                  (line_left_lu + child.offset.inline_offset).to_float(),
                  (geom_top + child.offset.block_offset).to_float(),
                ),
                line_result: None,
              })
            }
            LineEntryKind::Float {
              node,
              positioned_float,
            } => Some(InlineContentBox {
              node: *node,
              offset: Point::new(
                positioned_float.bfc_offset.line_offset.to_float(),
                positioned_float.bfc_offset.block_offset.to_float(),
              ),
              line_result: Some(Rc::clone(&positioned_float.layout_result)),
            }),
            LineEntryKind::Block { node, result, .. } => Some(InlineContentBox {
              node: *node,
              offset: Point::new(
                (line_left_lu + child.offset.inline_offset).to_float(),
                (geom_top + child.offset.block_offset).to_float(),
              ),
              line_result: Some(Rc::clone(result)),
            }),
            _ => None,
          };
          inline_content_boxes.extend(content_box);
        }

        let origin = Point::new(
          line_left + child.offset.inline_offset.to_float(),
          top_f + child.offset.block_offset.to_float(),
        );
        if collect_spans
          && line.has_line_box
          && let LineEntryKind::Box(fragment) = &child.content
          && !fragment.is_opaque
          && fragment.node.opens_inline()
        {
          let dec = fragment.node.inline_decoration(content_width);
          let (has_start, has_end) = match dec.direction {
            Direction::Rtl => (fragment.has_line_right_edge, fragment.has_line_left_edge),
            Direction::Ltr => (fragment.has_line_left_edge, fragment.has_line_right_edge),
          };
          span_fragments.push((
            dec,
            SpanFragment {
              id: fragment.node.id,
              line_index,
              origin: Point::new(content.x + origin.x, content.y + origin.y),
              size: Size::new(
                fragment.size.inline_size.to_float(),
                fragment.size.block_size.to_float(),
              ),
              baseline: content.y + baseline_f,
              line_box,
              has_start,
              has_end,
            },
          ));
        }

        let Some(items) = &mut paint_items else {
          continue;
        };
        if let LineEntryKind::Block { node, .. } = &child.content {
          items
            .block_in_inline_outlines
            .push((node.id, OutlineOrder::new(line_index, child_index, 0)));
        }
        if !paints_line || child.is_hidden {
          continue;
        }

        #[cfg(feature = "fragmentation")]
        if !items_data.named_spans.is_empty()
          && let Some((node, size)) = named_rect_source(child)
        {
          let is_box = matches!(child.content, LineEntryKind::Box(_));
          for span in block.inline_ancestors_up(node.id).map(|span| span.id) {
            let own = is_box && span == node.id;
            if !own && span_baselines.contains_key(&span) {
              break;
            }
            if let Some(&(_, layer)) = items_data.named_spans.get(&span) {
              let key = (layer, span, line_index, own.then_some(child_index));
              let (_, extent) = bounds
                .entry(key)
                .or_insert(((baseline_f + content.y, line_box), None));
              InkBox::include(extent, origin + content, size);
            }
          }
        }

        match &child.content {
          LineEntryKind::Box(fragment) if !fragment.is_opaque && fragment.node.opens_inline() => {
            let ascent = fragment
              .node
              .context
              .inline_font()
              .primary_font_metrics()
              .map_or(0.0, |m| m.font_height().ascent.to_float());
            span_baselines.insert(
              fragment.node.id,
              origin.y + fragment.line_over_edge.to_float() + ascent,
            );
          }
          LineEntryKind::Text(text) if text.shape_result.is_some() => {
            let child_insets = insets.get(&(line_index, child_index)).map(Vec::as_slice);
            items.push_text(
              block,
              (child.inline_size, text, origin),
              (content, baseline_f, line_box),
              (&mut root_font, &span_baselines),
              child_insets,
              &mut ink,
            );
          }
          _ => {}
        }
      }
    }

    if let Some((marker_node, result, idx, float_offset)) = marker {
      let line = &lines[idx];
      let baseline = line
        .line_top()
        .zip(line.baseline())
        .map_or(LayoutUnit::ZERO, |(top, b)| top + b);
      let marker_ascent = result.baseline_metrics(&LineBoxStrut::default()).ascent;
      let inline_offset = (inline_margins_for_outside(&marker_node.context, result.inline_size).0
        + float_offset)
        .to_float();
      let border_x = match direction {
        Direction::Ltr => inline_offset,
        Direction::Rtl => layout.size.width - inline_offset - result.inline_size.to_float(),
      };
      inline_content_boxes.push(InlineContentBox {
        node: marker_node,
        offset: Point::new(border_x - content.x, (baseline - marker_ascent).to_float()),
        line_result: None,
      });
    }

    sort_by_key(&mut span_fragments, |(_, fragment)| {
      (fragment.id, fragment.line_index)
    });

    let containing_blocks = if !has_containers {
      vec![None; containers.len()]
    } else {
      let mut padding_boxes: FxHashMap<BoxId, PaddingBox> = FxHashMap::default();
      for span in containing_blocks(&span_fragments, direction) {
        padding_boxes
          .entry(span.owner.id)
          .or_insert(span.padding_box);
      }
      containers
        .iter()
        .map(|c| padding_boxes.get(&c.id).copied())
        .collect()
    };

    if let Some(items) = &mut paint_items {
      items.layers = InlineLayerRect::of(&span_fragments);
      #[cfg(feature = "fragmentation")]
      for ((layer, span, _, _), ((baseline, line_box), extent)) in bounds {
        if let Some(extent) = extent {
          let (origin, size) = extent.rect();
          items.named_rects.push(NamedRect {
            layer,
            id: items_data.named_spans[&span].0.into(),
            origin,
            size,
            line: LineItem {
              baseline,
              top: origin.y,
              bottom: origin.y + size.height,
              line: (line_box.0 + content.y, line_box.1 + content.y),
            },
          });
        }
      }
      if items_data.has_outline {
        items.outline_rects = InlineOutlineRect::collect(lines, block, content, content_width);
      }
      span_fragments.retain(|(dec, _)| dec.paints);
      for (origin, size) in span_fragments
        .iter()
        .map(|(_, span)| (span.origin, span.size))
        .chain(
          items
            .outline_rects
            .iter()
            .map(|r| (r.rect.top_left(), r.rect.size())),
        )
      {
        InkBox::include(&mut ink.content, origin - content, size);
      }
      for (dec, span) in span_fragments {
        items.span_ink_reach = items.span_ink_reach.max(dec.reach());
        items.spans.push(span);
      }
      sort_by_key(&mut items.spans, |span| block.inline_layer(span.id));
      match items.text_items.len() {
        0 => {}
        1 => items.layered_runs.push(0),
        len => {
          let layers: SmallVec<[_; 1]> = items
            .text_items
            .iter()
            .map(|item| block.inline_layer(item.owner))
            .collect();
          items.layered_runs = (0..len).collect();
          sort_by_key(&mut items.layered_runs, |&i| layers[i]);
        }
      }
      items.ink = ink;
      items.shrink_to_fit();
    }

    let out_of_flow = block
      .layout_children()
      .iter()
      .map(|child| placed_oof.get(child).copied())
      .collect();

    Self {
      geometry: InlineGeometry {
        out_of_flow,
        containing_blocks,
        inline_content_boxes,
      },
      available_space,
      fragment_items: paint_items,
    }
  }
}

impl FragmentItems {
  pub(crate) fn of_single_line<'c>(
    items_data: &InlineNodeData<'c>,
    line: PlacedLine<'_, 'c>,
    block: BoxRef<'c>,
    layout: ComputedLayout,
  ) -> Option<Self> {
    InlineContent::from_lines(
      (items_data, &mut [line]),
      None,
      block,
      (layout, LayoutUnit::ZERO),
      (&[], true, Size::all(AvailableSpace::MaxContent)),
    )
    .fragment_items
  }

  fn push_text<'c>(
    &mut self,
    block: BoxRef<'c>,
    (inline_size, text, origin): (LayoutUnit, &LineText<'_, 'c>, Point<f32>),
    (content, line_baseline, line_box): (Point<f32>, f32, (f32, f32)),
    (root_font, span_baselines): (&mut Option<BoxFont>, &FxHashMap<BoxId, f32>),
    insets: Option<&[DecorationInset]>,
    ink: &mut Ink,
  ) {
    let context = &block.context;
    let (Some(shape_result), Some(object)) = (&text.shape_result, text.object) else {
      return;
    };
    let node = object.node();
    self.span_ink_reach = self.span_ink_reach.max(text_ink_reach(object.context()));
    let applied = &node.context.text_decorations;
    let mut decorating = Vec::new();
    let mut text_font = None;
    if !applied.is_empty() {
      let base_font = *root_font.get_or_insert_with(|| BoxFont::of(&block.context));
      let mut current_font = base_font;
      let ancestors: SmallVec<[BoxRef<'_>; 8]> = block.inline_ancestors_up(node.id).collect();
      for (depth, ancestor) in ancestors.iter().enumerate().rev() {
        let decorates = ancestor
          .context
          .style
          .visual_data
          .text_decoration_line
          .is_some_and(|l| !l.is_empty());
        if decorates || depth == 0 {
          current_font = BoxFont::of(&ancestor.get().context);
        }
        if decorates {
          decorating.push((
            current_font,
            span_baselines
              .get(&ancestor.id)
              .copied()
              .unwrap_or(line_baseline),
          ));
        }
      }
      text_font = Some((base_font, current_font));
    }
    let scale = text.scale();
    let font = text.font(object);
    let ascent = font
      .primary_font_metrics()
      .map_or(0.0, |m| m.font_height().ascent.to_float());
    let baseline = origin.y + ascent * scale;
    let symbol_marker = if text.item.is_some_and(InlineItem::is_symbol_marker) {
      SymbolMarker::of(object.context())
    } else {
      None
    };
    let image_glyph = text
      .item
      .is_some_and(InlineItem::is_image_glyph)
      .then(|| ImageGlyph::of(text.slice(&self.text), object.context()))
      .flatten()
      .map(Rc::new);
    let spans = shape_result.font_spans();
    let total_advance = spans.last().map_or(0.0, |span| span.end);

    for (index, span) in spans.iter().enumerate() {
      let (start_x, end_x) = (span.start, span.end);
      let (first, last) =
        fragment_ends(index..index + 1, spans.len(), start_x..end_x, total_advance);
      let Some(font_data) = shape_result.span_font(span) else {
        continue;
      };
      let next = if shape_result.is_rtl() {
        index.checked_sub(1)
      } else {
        Some(index + 1)
      };
      let span_end = next
        .and_then(|n| spans.get(n))
        .map(|n| n.character as usize);
      let face = context.resources.share_face(
        font_data,
        RunMetrics::of(font_data, |m| text.line_height.of_run(m, scale)),
      );
      let line_scale = LineScaleState {
        scale,
        layout_origin: Point::new(content.x + origin.x, content.y + baseline),
      };
      let decorated_start = if first { 0.0 } else { start_x };
      let decorated_end = if last && scale != 0.0 {
        inline_size.to_float() / scale
      } else {
        end_x
      };
      let mut run = TextItem {
        has_text_owner: matches!(object, LayoutObject::Text(_)),
        owner: node.id,
        symbol_marker,
        image_glyph: image_glyph.clone(),
        shape_result: Rc::clone(shape_result),
        span: span.clone(),
        shape_origin: origin.x,
        offset: origin.x + start_x,
        baseline,
        advance: end_x - start_x,
        text_end: span_end.unwrap_or(text.range.end),
        generated: text.generated.clone(),
        face,
        line_scale,
        decoration_placement: DecorationPlacement::default(),
        line_box,
      };
      if let Some((base_font, current_font)) = text_font {
        let run_insets = match insets {
          Some(list) => list.iter().map(|i| i.for_run(first, last)).collect(),
          None => applied
            .as_slice()
            .iter()
            .map(|item| DecorationInset::default_of(item, first, last))
            .collect(),
        };
        run.decoration_placement = DecorationPlacement::for_run(
          (
            &run,
            applied,
            origin.x + decorated_start..origin.x + decorated_end,
          ),
          line_scale.transform(Affine::IDENTITY),
          content,
          (current_font, scale),
          (base_font, line_baseline),
          &decorating,
          run_insets,
        );
        for dec_line in run.decoration_lines(
          applied,
          &run.decoration_placement,
          Affine::IDENTITY,
          Affine::IDENTITY,
          Point::ZERO,
          true,
        ) {
          let area = dec_line.bounds();
          InkBox::include(
            &mut ink.decorations,
            Point::new(area.left, area.top),
            Size::new(area.right - area.left, area.bottom - area.top),
          );
        }
      }
      let RunMetrics {
        ascent, descent, ..
      } = run.metrics;
      let scaled = |pt: Point<f32>| {
        Point::new(
          origin.x + (pt.x - origin.x) * scale,
          baseline + (pt.y - baseline) * scale,
        )
      };
      InkBox::include(
        &mut ink.content,
        scaled(Point::new(run.offset, baseline - ascent)),
        Size::new(run.advance * scale, (ascent + descent) * scale),
      );
      self.push_run(&context.resources, run, |glyph, resolved| {
        if let Some((x0, y0, x1, y1)) = resolved.ink_extents() {
          InkBox::include(
            &mut ink.content,
            scaled(Point::new(glyph.x + x0, glyph.y + y0)),
            Size::new((x1 - x0) * scale, (y1 - y0) * scale),
          );
        }
      });
    }
  }
}

fn insets_of_lines(
  lines: &[PlacedLine<'_, '_>],
) -> FxHashMap<(usize, usize), Vec<DecorationInset>> {
  let mut places = Vec::new();
  let mut leaves = Vec::new();
  for (li, line) in lines.iter().enumerate() {
    if line.is_hidden_due_to_layout {
      continue;
    }
    for (ci, child) in line.items.iter().enumerate() {
      if child.is_hidden {
        continue;
      }
      let text = match &child.content {
        LineEntryKind::Text(text) => Some(text),
        LineEntryKind::Atomic { .. } | LineEntryKind::Block { .. } => None,
        _ => continue,
      };
      let line_break = text
        .and_then(|t| t.item)
        .is_some_and(InlineItem::is_forced_line_break);
      if text.is_some_and(|t| t.shape_result.is_none() && !line_break) {
        continue;
      }
      let object = text.and_then(|t| t.object);
      let ctx = object.map(LayoutObject::context);
      places.push((li, ci));
      leaves.push(DecoratedLeaf {
        line: li,
        text: text.is_some(),
        line_break,
        width: child.inline_size,
        decorations: ctx.map(|c| c.text_decorations.clone()).unwrap_or_default(),
        object: object.map(|o| o.node().id),
        rtl: ctx.is_some_and(|c| c.style.inherited_data.direction == Direction::Rtl),
      });
    }
  }
  places
    .into_iter()
    .zip(DecoratedLeaves(leaves).insets())
    .collect()
}

#[cfg(feature = "fragmentation")]
fn named_rect_source<'c>(child: &LineEntry<'_, 'c>) -> Option<(BoxRef<'c>, Size<f32>)> {
  let (node, width, height) = match &child.content {
    LineEntryKind::Box(fragment) if !fragment.is_opaque => (
      fragment.node,
      fragment.size.inline_size,
      fragment.size.block_size,
    ),
    LineEntryKind::Atomic {
      node,
      layout_result,
    }
    | LineEntryKind::Block {
      node,
      layout_result,
      ..
    } => (*node, layout_result.inline_size, layout_result.block_size),
    LineEntryKind::Text(text) if text.shape_result.is_some() => {
      let object = text.object?;
      let height = scaled_font_height(&text.font(object), text.scale()).line_height();
      (object.node(), child.inline_size, height)
    }
    _ => return None,
  };
  node
    .context
    .style
    .is_visible()
    .then(|| (node, Size::new(width.to_float(), height.to_float())))
}

impl InlineLayerRect {
  fn of(fragments: &[(InlineDecoration<'_>, SpanFragment)]) -> Vec<Self> {
    fragments
      .chunk_by(|(_, a), (_, b)| a.id == b.id)
      .filter(|span| span[0].0.layer)
      .filter_map(|span| {
        let mut extent = None;
        for (_, fragment) in span {
          InkBox::include(&mut extent, fragment.origin, fragment.size);
        }
        let (origin, size) = extent?.rect();
        Some(Self {
          span: span[0].1.id,
          origin,
          size,
        })
      })
      .collect()
  }
}

fn fragment_ends(
  group: Range<usize>,
  span_count: usize,
  span: Range<f32>,
  total_advance: f32,
) -> (bool, bool) {
  (
    group.start == 0 || span.start <= 0.0,
    group.end == span_count || span.end >= total_advance,
  )
}

#[cfg(test)]
mod tests {
  use super::fragment_ends;

  #[test]
  fn a_group_before_a_trailing_zero_advance_group_holds_the_end() {
    assert_eq!(fragment_ends(0..1, 2, 0.0..10.0, 10.0), (true, true));
    assert_eq!(fragment_ends(1..2, 2, 10.0..10.0, 10.0), (false, true));
  }

  #[test]
  fn a_middle_group_holds_neither_end() {
    assert_eq!(fragment_ends(1..2, 3, 10.0..20.0, 30.0), (false, false));
  }
}

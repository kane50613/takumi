//! Blink's [`FragmentItemsBuilder`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/fragment_items_builder.cc):
//! the items the inline layout port's line boxes place, as fragment items for painting.

#[cfg(feature = "fragmentation")]
use super::{LineItem, NamedRect};
#[cfg(feature = "fragmentation")]
use crate::layout::inline::{inline_box_state::scaled_font_height, inline_item::InlineItemType};
#[cfg(feature = "fragmentation")]
use std::collections::BTreeMap;
use std::{ops::Range, rc::Rc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{ContentBox, FragmentItems, Ink, InkBox, InlineLayerRect, TextItem};
use crate::{
  font_style::SizedFontStyle,
  fonts::font::Font,
  geometry::{ComputedLayout, Point, Size},
  layout::{
    inline::{
      background::SpanFragment,
      decorations::{
        BoxFont, DecoratedLeaf, DecoratedLeaves, DecorationInset, DecorationPlacement,
      },
      image_glyph::ImageGlyph,
      inline_item::{InlineItem, LayoutObject},
      inline_layout_algorithm::LineBoxFragment,
      inline_node_data::InlineNodeData,
      items::InlineDecoration,
      line_item::{LineContent, LineText, PlacedItem},
      outline::{InlineOutlineRect, OutlineOrder},
      runs::{PositionedGlyph, RunMetrics},
      text_fit::LineScaleState,
    },
    list_marker::SymbolMarker,
    tree::{BoxId, BoxRef},
  },
  resources::glyph::ResolvedGlyph,
  scene::text_ink_reach,
  sort_key::sort_by_key,
  style::{Affine, Direction},
};

/// What a line gives the texts on it: where its content box sits, its baseline and line box, its
/// root box's font, and the baselines of the spans on it.
struct TextLine<'l> {
  content: Point<f32>,
  baseline: f32,
  /// The line box's top and bottom.
  line_box: (f32, f32),
  root_font: BoxFont,
  span_baselines: &'l FxHashMap<BoxId, f32>,
}

impl FragmentItems {
  /// Blink's `FragmentItemsBuilder::AddLine` for each of `lines`, laid out in the content box of
  /// `layout`, with the boxes of `block`.
  pub(crate) fn from_lines<'c>(
    items_data: &InlineNodeData<'c>,
    lines: &[LineBoxFragment<'_, 'c>],
    block: BoxRef<'c>,
    layout: ComputedLayout,
  ) -> Self {
    let context = &block.context;
    let texts = lines
      .iter()
      .flat_map(|line| &line.items)
      .filter(|child| child.text().is_some())
      .count();
    let mut items = Self {
      content_box: ContentBox::of(layout),
      text: items_data.text_content.clone(),
      #[cfg(feature = "paint-tree")]
      generated_text_start: items_data.text_content.len(),
      line_boxes: SmallVec::with_capacity(lines.len()),
      ink: Ink::default(),
      span_ink_reach: 0.0,
      text_items: SmallVec::with_capacity(texts),
      layered_runs: SmallVec::new(),
      #[cfg(feature = "paint-tree")]
      run_baselines: Default::default(),
      outline_rects: Vec::new(),
      block_in_inline_outlines: Vec::new(),
      spans: Vec::new(),
      layers: Vec::new(),
      #[cfg(feature = "fragmentation")]
      named_rects: Vec::new(),
    };
    #[cfg(feature = "fragmentation")]
    let named = named_spans(items_data, block);
    #[cfg(feature = "fragmentation")]
    let mut bounds = BTreeMap::new();
    let mut ink = Ink::default();
    let content = layout.content_box_offset();
    let root_font = BoxFont::of(context);
    let insets = DecoratedLeaves::insets_of_lines(lines);

    for (line_index, line) in lines.iter().enumerate() {
      // Blink's `PropagateBaselineFromLineBox` skips a line past the clamp point, and its items
      // are hidden.
      if line.is_hidden_due_to_layout {
        continue;
      }

      let Some(line_top) = line.line_box_bfc_block_offset.or_else(|| {
        line
          .block_in_inline_layout_result()
          .map(|_| line.static_bfc_block_offset)
      }) else {
        continue;
      };
      let line_top = line_top.to_float();
      let line_left = line.bfc_line_offset.to_float();
      let baseline = line_top + line.metrics.ascent.to_float();
      let line_box = (line_top, line_top + line.block_size.to_float());
      // Where each span on the line has its baseline, for the decorations it paints.
      let mut span_baselines: FxHashMap<BoxId, f32> = FxHashMap::default();

      if line.line_box_bfc_block_offset.is_some() {
        items.line_boxes.push(line_box);
      }

      for (child_index, child) in line.items.iter().enumerate() {
        // Blink's `PhysicalFragment::IsHiddenDueToLayout` also reads the `IsTruncated` that
        // `LineTruncator::HideChild` sets on an atomic inline's layout object.
        if child.is_hidden {
          continue;
        }

        let origin = Point {
          x: line_left + child.offset.inline_offset.to_float(),
          y: line_top + child.offset.block_offset.to_float(),
        };

        #[cfg(feature = "fragmentation")]
        if !named.is_empty()
          && let Some((node, size)) = child.named_rect_source()
        {
          // A box precedes its contents in the line. Its baseline marks where a descendant
          // stops contributing, as in Blink's InlineCursor::MoveToIncludingCulledInline.
          for span in block.inline_ancestors_up(node.id).map(|span| span.id) {
            let own = child.inline_box().is_some() && span == node.id;
            if !own && span_baselines.contains_key(&span) {
              break;
            }
            if let Some(&(_, layer)) = named.get(&span) {
              let key = (layer, span, line_index, own.then_some(child_index));
              let (_, extent) = bounds
                .entry(key)
                .or_insert(((baseline + content.y, line_box), None));

              InkBox::include(extent, origin + content, size);
            }
          }
        }

        match &child.content {
          LineContent::InlineBox(fragment) => {
            if fragment.is_opaque || !fragment.node.opens_inline() {
              continue;
            }
            let ascent = fragment
              .node
              .context
              .inline_font()
              .primary_font_metrics()
              .map_or(0.0, |metrics| metrics.font_height().ascent.to_float());

            span_baselines.insert(
              fragment.node.id,
              origin.y + fragment.line_over_edge.to_float() + ascent,
            );
          }
          LineContent::Text(text) => {
            if text.shape_result.is_some() {
              let text_line = TextLine {
                content,
                baseline,
                line_box,
                root_font,
                span_baselines: &span_baselines,
              };

              let child_insets = insets
                .get(&(line_index, child_index))
                .map_or(&[][..], Vec::as_slice);

              items.push_text(
                block,
                (child, text),
                origin,
                &text_line,
                child_insets,
                &mut ink,
              );
            }
          }
          LineContent::AtomicInline { .. }
          | LineContent::BlockInInline { .. }
          | LineContent::Float { .. }
          | LineContent::UnpositionedFloat { .. }
          | LineContent::OutOfFlow { .. }
          | LineContent::BidiControl => {}
        }
      }
    }

    let mut span_fragments = line_span_fragments(lines, layout);

    items.layers = InlineLayerRect::of(&span_fragments);
    #[cfg(feature = "fragmentation")]
    for ((layer, span, _, _), ((baseline, line_box), extent)) in bounds {
      if let Some(extent) = extent {
        let (origin, size) = extent.rect();
        items.named_rects.push(NamedRect {
          layer,
          id: named[&span].0.into(),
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

    let outline_rects = InlineOutlineRect::collect(lines, block, layout);
    let outline_extents = outline_rects
      .iter()
      .map(|InlineOutlineRect { rect, .. }| (rect.top_left(), rect.size()));

    span_fragments.retain(|(decoration, _)| decoration.paints);
    for (origin, size) in span_fragments
      .iter()
      .map(|(_, span)| (span.origin, span.size))
      .chain(outline_extents)
    {
      InkBox::include(&mut ink.content, origin - content, size);
    }

    items.outline_rects = outline_rects;
    items.block_in_inline_outlines = OutlineOrder::of_block_in_inlines(lines);

    for (decoration, span) in span_fragments {
      items.span_ink_reach = items.span_ink_reach.max(decoration.reach());
      items.spans.push(span);
    }
    sort_by_key(&mut items.spans, |span| block.inline_layer(span.id));
    let layers: SmallVec<[_; 1]> = items
      .text_items
      .iter()
      .map(|item| block.inline_layer(item.owner))
      .collect();
    items.layered_runs = (0..layers.len()).collect();
    sort_by_key(&mut items.layered_runs, |&index| layers[index]);
    items.ink = ink;
    items.shrink_to_fit();
    items
  }

  /// Blink's `FragmentItemsBuilder::AddText`: `child`'s glyphs at `origin`, the top of its text,
  /// a run per font.
  fn push_text<'c>(
    &mut self,
    block: BoxRef<'c>,
    (child, text): (&PlacedItem<'_, 'c>, &LineText<'_, 'c>),
    origin: Point<f32>,
    line: &TextLine<'_>,
    insets: &[DecorationInset],
    ink: &mut Ink,
  ) {
    let context = &block.context;
    let (Some(shape_result), Some(object)) = (&text.shape_result, text.object) else {
      return;
    };
    let node = object.node();
    let style = SizedFontStyle::from_style(object.style(), object.context());
    self.span_ink_reach = self.span_ink_reach.max(text_ink_reach(&style));
    let mut decorating = Vec::new();
    let mut text_font = line.root_font;
    let ancestors: SmallVec<[BoxRef<'_>; 8]> = block.inline_ancestors_up(node.id).collect();
    for (depth, ancestor) in ancestors.iter().enumerate().rev() {
      let decorates = ancestor
        .context
        .style
        .visual_data
        .text_decoration_line
        .is_some_and(|line| !line.is_empty());
      if decorates || depth == 0 {
        text_font = BoxFont::of(&ancestor.get().context);
      }
      if decorates {
        let baseline = line
          .span_baselines
          .get(&ancestor.id)
          .copied()
          .unwrap_or(line.baseline);
        decorating.push((text_font, baseline));
      }
    }
    let scale = text.scale();
    let font: Rc<Font> = text
      .text_fit_scale
      .as_ref()
      .and_then(|text_fit_scale| text_fit_scale.font.clone())
      .unwrap_or_else(|| object.context().inline_font());
    let ascent = font
      .primary_font_metrics()
      .map_or(0.0, |metrics| metrics.font_height().ascent.to_float());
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
    let text_start = match &text.generated {
      // An ellipsis or hyphen counts its offsets from its own start, and takes the text's end.
      Some(generated) => {
        let start = self.text.len();

        self.text.push_str(generated);
        start
      }
      None => 0,
    };
    let text_end = if text.generated.is_some() {
      self.text.len()
    } else {
      text.range.end
    };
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
      let text_range = text_start + span.character as usize
        ..next
          .and_then(|next| spans.get(next))
          .map_or(text_end, |next| text_start + next.character as usize);
      let face = context.resources.share_face(
        font_data,
        RunMetrics::of(font_data, |metrics| text.line_height.of_run(metrics, scale)),
      );
      let line_scale = LineScaleState {
        scale,
        layout_origin: Point {
          x: line.content.x + origin.x,
          y: line.content.y + baseline,
        },
      };
      // A fragment's own ends are its `LayoutUnit` rect's, as Blink decorates the whole fragment;
      // only a boundary between two of its fonts falls between glyphs. The rect is in the line's
      // space, which `text-fit` scales the glyphs into.
      let decorated_start = if first { 0.0 } else { start_x };
      // A zero `text-fit` scale collapses the fragment to a point, which any finite end maps to.
      let decorated_end = if last && scale != 0.0 {
        child.inline_size.to_float() / scale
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
        text_start,
        offset: origin.x + start_x,
        baseline,
        advance: end_x - start_x,
        text_range,
        face,
        line_scale,
        decoration_placement: DecorationPlacement::default(),
        line_box: line.line_box,
      };
      run.decoration_placement = DecorationPlacement::for_run(
        (
          &run,
          &node.context.text_decorations,
          origin.x + decorated_start..origin.x + decorated_end,
        ),
        line_scale.transform(Affine::IDENTITY),
        line.content,
        (text_font, scale),
        (line.root_font, line.baseline),
        &decorating,
        // The fragment's ends pull in, which its first and last runs hold.
        insets
          .iter()
          .map(|inset| inset.for_run(first, last))
          .collect(),
      );

      if !node.context.text_decorations.is_empty() {
        for decoration_line in run.decoration_lines(
          &node.context.text_decorations,
          &run.decoration_placement,
          Affine::IDENTITY,
          Affine::IDENTITY,
          Point::ZERO,
          true,
        ) {
          let area = decoration_line.bounds();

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
      let scaled = |point: Point<f32>| Point {
        x: origin.x + (point.x - origin.x) * scale,
        y: baseline + (point.y - baseline) * scale,
      };

      InkBox::include(
        &mut ink.content,
        scaled(Point {
          x: run.offset,
          y: baseline - ascent,
        }),
        Size {
          width: run.advance * scale,
          height: (ascent + descent) * scale,
        },
      );
      self.push_run(&context.resources, run, |glyph, resolved| {
        include_glyph_ink(&mut ink.content, glyph, resolved, scaled, scale);
      });
    }
  }
}

impl DecoratedLeaves {
  /// The insets of each decorated text on `lines`, by line and child.
  fn insets_of_lines(
    lines: &[LineBoxFragment<'_, '_>],
  ) -> FxHashMap<(usize, usize), Vec<DecorationInset>> {
    let children = || {
      lines.iter().enumerate().flat_map(|(line, fragment)| {
        let children = fragment.items.iter().enumerate();

        children.map(move |(index, child)| ((line, index), child))
      })
    };
    let decorated = children().any(|(_, child)| {
      child
        .text()
        .and_then(|text| text.object)
        .is_some_and(|object| !object.context().text_decorations.is_empty())
    });

    if !decorated {
      return FxHashMap::default();
    }

    let (places, leaves): (Vec<_>, Vec<_>) = children()
      .filter_map(|(place, child)| Some((place, DecoratedLeaf::of(child, place.0)?)))
      .unzip();

    places.into_iter().zip(Self(leaves).insets()).collect()
  }
}

impl DecoratedLeaf {
  /// `child` of the line at `line` as a leaf of Blink's `InlineCursor`, none for a box that is not
  /// one: an inline box, a float, an out-of-flow box, or one a line hides.
  fn of(child: &PlacedItem<'_, '_>, line: usize) -> Option<Self> {
    if child.is_hidden {
      return None;
    }

    let text = match &child.content {
      LineContent::Text(text) => Some(text),
      LineContent::AtomicInline { .. } | LineContent::BlockInInline { .. } => None,
      _ => return None,
    };
    let line_break = text
      .and_then(|text| text.item)
      .is_some_and(InlineItem::is_forced_line_break);

    if text.is_some_and(|text| text.shape_result.is_none() && !line_break) {
      return None;
    }

    let object = text.and_then(|text| text.object);
    let context = object.map(LayoutObject::context);

    Some(Self {
      line,
      text: text.is_some(),
      line_break,
      width: child.inline_size,
      decorations: context
        .map(|context| context.text_decorations.clone())
        .unwrap_or_default(),
      object: object.map(|object| object.node().id),
      rtl: context.is_some_and(|context| context.style.inherited_data.direction == Direction::Rtl),
    })
  }
}

/// `ink` grown to take the ink of `glyph`, which `resolved` draws, placed by `scaled` and sized by
/// `scale`: what the run's metrics box misses, such as synthetic-italic skew, faux-bold outset,
/// negative bearings, and glyphs taller than the font's metrics.
fn include_glyph_ink(
  ink: &mut Option<InkBox>,
  glyph: &PositionedGlyph,
  resolved: &ResolvedGlyph,
  scaled: impl Fn(Point<f32>) -> Point<f32>,
  scale: f32,
) {
  let Some((min_x, min_y, max_x, max_y)) = resolved.ink_extents() else {
    return;
  };

  InkBox::include(
    ink,
    scaled(Point {
      x: glyph.x + min_x,
      y: glyph.y + min_y,
    }),
    Size {
      width: (max_x - min_x) * scale,
      height: (max_y - min_y) * scale,
    },
  );
}

/// The visible spans of `block` with an `id`, by order, and the layer that paints each one.
#[cfg(feature = "fragmentation")]
fn named_spans<'c>(
  items_data: &InlineNodeData<'c>,
  block: BoxRef<'_>,
) -> FxHashMap<BoxId, (&'c str, Option<BoxId>)> {
  if items_data.items.plain().is_some() {
    return FxHashMap::default();
  }
  items_data
    .items
    .iter()
    .filter(|item| item.item_type == InlineItemType::OpenTag)
    .filter_map(|item| {
      let node = item.layout_object?.node();
      let id = node.get().node.as_ref()?.id()?;

      (node.opens_inline() && node.context.style.is_visible())
        .then(|| (node.id, (id, block.inline_layer(node.id))))
    })
    .collect()
}

#[cfg(feature = "fragmentation")]
impl<'c> PlacedItem<'_, 'c> {
  /// The box and border-box size this item contributes to named spans.
  fn named_rect_source(&self) -> Option<(BoxRef<'c>, Size<f32>)> {
    let (node, width, height) = match &self.content {
      LineContent::InlineBox(fragment) if !fragment.is_opaque => (
        fragment.node,
        fragment.size.inline_size,
        fragment.size.block_size,
      ),
      LineContent::AtomicInline {
        node,
        layout_result,
      }
      | LineContent::BlockInInline {
        node,
        layout_result,
        ..
      } => (*node, layout_result.inline_size, layout_result.block_size),
      LineContent::Text(text) if text.shape_result.is_some() => {
        let object = text.object?;
        let font = text
          .text_fit_scale
          .as_ref()
          .and_then(|fit| fit.font.clone())
          .unwrap_or_else(|| object.context().inline_font());

        (
          object.node(),
          self.inline_size,
          scaled_font_height(&font, text.scale()).line_height(),
        )
      }
      _ => return None,
    };
    node
      .context
      .style
      .is_visible()
      .then(|| (node, Size::new(width.to_float(), height.to_float())))
  }
}

impl InlineLayerRect {
  /// The layers among the spans of `fragments`, which come grouped by span.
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

/// Each span's line fragments, in the border box whose content box sits at `content`, grouped by
/// span in line order.
pub(in crate::layout::inline) fn line_span_fragments<'c>(
  lines: &[LineBoxFragment<'_, 'c>],
  layout: ComputedLayout,
) -> Vec<(InlineDecoration<'c>, SpanFragment)> {
  let content = layout.content_box_offset();
  let mut fragments = Vec::new();

  for (line_index, line) in lines.iter().enumerate() {
    let Some(line_top) = line.line_box_bfc_block_offset else {
      continue;
    };
    let line_top = line_top.to_float();
    let line_left = line.bfc_line_offset.to_float();
    let baseline = line_top + line.metrics.ascent.to_float();

    for child in &line.items {
      let LineContent::InlineBox(fragment) = &child.content else {
        continue;
      };

      if fragment.is_opaque {
        continue;
      }

      if !fragment.node.opens_inline() {
        continue;
      }
      let decoration = fragment
        .node
        .inline_decoration(layout.content_box_size().width);
      let (has_start, has_end) = match decoration.direction {
        Direction::Rtl => (fragment.has_line_right_edge, fragment.has_line_left_edge),
        Direction::Ltr => (fragment.has_line_left_edge, fragment.has_line_right_edge),
      };

      fragments.push((
        decoration,
        SpanFragment {
          id: fragment.node.id,
          line_index,
          origin: Point::new(
            content.x + line_left + child.offset.inline_offset.to_float(),
            content.y + line_top + child.offset.block_offset.to_float(),
          ),
          size: Size::new(
            fragment.size.inline_size.to_float(),
            fragment.size.block_size.to_float(),
          ),
          baseline: content.y + baseline,
          line_box: (line_top, line_top + line.block_size.to_float()),
          has_start,
          has_end,
        },
      ));
    }
  }

  sort_by_key(&mut fragments, |(_, fragment)| {
    (fragment.id, fragment.line_index)
  });
  fragments
}

/// Whether the font spans in `group`, spanning `span` of a fragment's `total_advance`, hold its
/// line-left and line-right ends. A zero-advance group at an end paints no decoration, so the
/// group beside it holds that end too.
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

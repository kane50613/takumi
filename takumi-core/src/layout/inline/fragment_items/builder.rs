//! Blink's [`FragmentItemsBuilder`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/fragment_items_builder.cc):
//! the items the inline layout port's line boxes place, as fragment items for painting.

#[cfg(feature = "fragmentation")]
use super::{LineItem, NamedRect};
#[cfg(feature = "fragmentation")]
use crate::layout::inline::inline_item::InlineItemType;
#[cfg(feature = "fragmentation")]
use std::collections::BTreeMap;
use std::{cell::RefCell, ops::Range, ptr, rc::Rc};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{
  ContentBox, FragmentItems, FullGlyph, GlyphStore, Ink, InkBox, InlineLayerRect, RunGlyphs,
  SimpleGlyph, TextItem,
};
use crate::{
  font_style::SizedFontStyle,
  fonts::{font::Font, simple_font_data::SimpleFontData},
  geometry::{AvailableSpace, ComputedLayout, Point, Size},
  layout::{
    inline::{
      atomic_inline::BoxAtomicInline,
      background::{SpanFragment, resolve_span_fragments},
      decorations::{
        BoxFont, DecoratedLeaf, DecoratedLeaves, DecorationInset, DecorationPlacement,
      },
      image_glyph::ImageGlyph,
      inline_item::{InlineItem, LayoutObject},
      inline_layout_algorithm::LineBoxFragment,
      inline_node_data::InlineNodeData,
      items::InlineDecoration,
      logical_line_item::{LineFragment, LogicalLineItem},
      metrics::VisualInlineBox,
      outline::{InlineOutlineRect, OutlineBox, OutlineOrder},
      runs::{PositionedGlyph, RunMetrics, TextFace, glyph_skips_ink},
      text_fit::LineScaleState,
      unpositioned_list_marker::UnpositionedListMarker,
    },
    list_marker::SymbolMarker,
    tree::RenderNode,
  },
  layout_unit::LayoutUnit,
  resources::glyph::ResolvedGlyph,
  scene::text_ink_reach,
  sort_key::{sort_by_key, sort_order},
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
  span_baselines: &'l FxHashMap<usize, f32>,
}

/// A glyph of a text item, in the order Blink's `ForEachGlyph` visits them.
struct ItemGlyph<'a> {
  cluster: Range<usize>,
  glyph: u16,
  /// The glyph's origin past the item's start, its offset included.
  x: f32,
  y: f32,
  /// The pen position before the glyph, past the item's start.
  advance: f32,
  font_data: Option<&'a SimpleFontData>,
}

impl GlyphStore {
  /// Encodes a nonempty group directly from the shaping result.
  fn push(
    &mut self,
    group: &[ItemGlyph<'_>],
    position: impl Fn(&ItemGlyph<'_>) -> PositionedGlyph,
  ) -> RunGlyphs {
    let first = &group[0];
    let cluster_start = first.cluster.start;
    let y = position(first).y;
    let adjoining = group.windows(2).all(|pair| {
      pair[0].cluster.end == pair[1].cluster.start && pair[0].cluster.start < pair[1].cluster.start
    });
    if adjoining {
      let start = self.simple.len();
      self.simple.reserve(group.len());
      for glyph in group {
        let Some(encoded) =
          SimpleGlyph::of(&position(glyph), glyph.cluster.start - cluster_start, y)
        else {
          self.simple.truncate(start);
          break;
        };
        self.simple.push(encoded);
      }
      if self.simple.len() > start {
        return RunGlyphs::Simple {
          glyphs: start as u32..self.simple.len() as u32,
          y,
          cluster_start,
          cluster_end: group[group.len() - 1].cluster.end,
        };
      }
    }
    let start = self.full.len() as u32;
    self.full.extend(group.iter().map(|glyph| FullGlyph {
      glyph: position(glyph),
      cluster: (glyph.cluster.start as u32, glyph.cluster.end as u32),
    }));
    RunGlyphs::Full {
      glyphs: start..self.full.len() as u32,
    }
  }
}

impl ItemGlyph<'_> {
  /// Blink's `ClusterStarts::Finish` in logical order, including nonadjacent repeated starts.
  fn finish_clusters(glyphs: &mut [Self], text_end: usize) {
    let order = sort_order(glyphs.len(), &|left, right| {
      glyphs[left].cluster.start.cmp(&glyphs[right].cluster.start)
    });
    let mut end = text_end;
    let mut next = None;

    for offset in (0..glyphs.len()).rev() {
      let index = order.get(offset).copied().unwrap_or(offset);
      let cluster = &mut glyphs[index].cluster;

      if let Some(start) = next
        && start != cluster.start
      {
        end = start;
      }

      cluster.end = end;
      next = Some(cluster.start);
    }
  }
}

impl FragmentItems {
  /// Blink's `FragmentItemsBuilder::AddLine` for each of `lines`, laid out in the content box of
  /// `layout`, with the boxes of `block`.
  pub(crate) fn from_lines<'c>(
    items_data: &InlineNodeData<'c>,
    lines: &[LineBoxFragment<'_, 'c>],
    block: &'c RenderNode,
    layout: ComputedLayout,
    atomic_inline: &mut BoxAtomicInline<'_, 'c>,
  ) -> Self {
    let context = &block.context;
    let texts = lines
      .iter()
      .flat_map(|line| &line.items.children)
      .filter(|child| child.shape_result.is_some())
      .count();
    let mut items = Self {
      content_box: ContentBox::of(layout),
      text: items_data.text_content.clone(),
      #[cfg(feature = "paint-tree")]
      generated_text_start: items_data.text_content.len(),
      line_boxes: Vec::with_capacity(lines.len()),
      baselines: None,
      ink: Ink::default(),
      span_ink_reach: 0.0,
      text_items: Vec::with_capacity(texts),
      glyphs: GlyphStore::default(),
      inline_boxes: Vec::new(),
      outline_rects: Vec::new(),
      block_in_inline_outlines: Vec::new(),
      backgrounds: Vec::new(),
      layers: Vec::new(),
      #[cfg(feature = "fragmentation")]
      named_rects: Vec::new(),
    };
    #[cfg(feature = "fragmentation")]
    let named = named_spans(items_data, block);
    #[cfg(feature = "fragmentation")]
    let mut bounds = BTreeMap::new();
    let mut ink = Ink::default();
    let mut first_baseline = None;
    let mut last_baseline = None;
    let content = layout.content_box_offset();
    let root_font = BoxFont::of(context);
    let mut outline_boxes = Vec::new();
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
      let mut span_baselines: FxHashMap<usize, f32> = FxHashMap::default();

      if line.line_box_bfc_block_offset.is_some() {
        items.line_boxes.push(line_box);
      }

      if let Some(line_baseline) = line.bfc_baseline().map(LayoutUnit::to_float) {
        first_baseline.get_or_insert(line_baseline);
        last_baseline = Some(line_baseline);
      }

      for (child_index, child) in line.items.children.iter().enumerate() {
        // Blink's `PhysicalFragment::IsHiddenDueToLayout` also reads the `IsTruncated` that
        // `LineTruncator::HideChild` sets on an atomic inline's layout object.
        if child.is_hidden_due_to_layout || child.is_truncated {
          continue;
        }

        let origin = Point {
          x: line_left + child.rect.offset.inline_offset.to_float(),
          y: line_top + child.rect.offset.block_offset.to_float(),
        };

        if let Some(node) = child.out_of_flow_positioned_box {
          items.inline_boxes.push(VisualInlineBox {
            id: node.order,
            x: origin.x,
            y: origin.y,
            width: 0.0,
            height: 0.0,
            line_baseline: Some(baseline),
            kind: node.inline_box_kind(),
          });

          continue;
        }

        #[cfg(feature = "fragmentation")]
        if !named.is_empty()
          && let Some((node, size)) = child.named_rect_source()
        {
          let spans: SmallVec<[usize; 8]> = block
            .inline_ancestors(node.order)
            .map(|span| span.order)
            .collect();

          // A box precedes its contents in the line. Its baseline marks where a descendant
          // stops contributing, as in Blink's InlineCursor::MoveToIncludingCulledInline.
          for span in spans.into_iter().rev() {
            let own = child.is_inline_box() && span == node.order;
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

        match &child.layout_result {
          Some(
            LineFragment::AtomicInline {
              node,
              layout_result,
            }
            | LineFragment::BlockInInline {
              node,
              layout_result,
              ..
            },
          ) => {
            let (paint_offset, paint_block_size) = layout_result.paint_block_extent();
            let margin = node.margin_px(items.content_box.width());
            let size = Size::new(
              layout_result.inline_size.to_float() + margin.left + margin.right,
              paint_block_size.to_float() + margin.top + margin.bottom,
            );
            let visual = VisualInlineBox {
              id: node.order,
              x: origin.x - margin.left,
              y: origin.y - margin.top - paint_offset.to_float(),
              width: size.width,
              height: size.height,
              line_baseline: Some(baseline),
              kind: node.inline_box_kind(),
            };

            // A block in an inline sits in an anonymous block, which adds no outline rect.
            if matches!(child.layout_result, Some(LineFragment::AtomicInline { .. }))
              && let Some(rect) = visual.outline_rect(node, layout)
            {
              outline_boxes.push(OutlineBox {
                line_index,
                child_index,
                span: node.order,
                rect,
              });
            }
            items.push_inline_box(&mut ink.content, visual);
          }
          Some(LineFragment::Float {
            node,
            positioned_float,
          }) => {
            let size = positioned_float.layout_result.size;
            let margin = node.margin_px(items.content_box.width());
            let size = Size::new(
              size.inline_size.to_float() + margin.left + margin.right,
              size.block_size.to_float() + margin.top + margin.bottom,
            );
            let visual = VisualInlineBox {
              id: node.order,
              x: positioned_float.bfc_offset.line_offset.to_float() - margin.left,
              y: positioned_float.bfc_offset.block_offset.to_float() - margin.top,
              width: size.width,
              height: size.height,
              line_baseline: None,
              kind: node.inline_box_kind(),
            };

            if let Some(rect) = visual.outline_rect(node, layout) {
              outline_boxes.push(OutlineBox {
                line_index,
                child_index,
                span: node.order,
                rect,
              });
            }
            items.push_inline_box(&mut ink.content, visual);
          }
          Some(LineFragment::InlineBox(fragment)) => {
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
              fragment.node.order,
              origin.y
                + (fragment.borders.line_over + fragment.padding.line_over).to_float()
                + ascent,
            );
          }
          None => {
            if child.shape_result.is_some() {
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

              items.push_text(block, child, origin, &text_line, child_insets, &mut ink);
            }
          }
        }
      }
    }

    items.place_outside_list_marker(
      items_data,
      lines,
      (layout, context.style.inherited_data.direction),
      &mut ink.content,
      atomic_inline,
    );
    let span_fragments = line_span_fragments(lines, layout);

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

    let backgrounds = resolve_span_fragments(&span_fragments);
    let outline_rects = InlineOutlineRect::collect(lines, block, layout, &outline_boxes);
    let outline_extents = outline_rects
      .iter()
      .map(|rect| (rect.x, rect.y, rect.width, rect.height));

    for (x, y, width, height) in backgrounds
      .iter()
      .map(|background| {
        (
          background.x,
          background.y,
          background.width,
          background.height,
        )
      })
      .chain(outline_extents)
    {
      InkBox::include(
        &mut ink.content,
        Point::new(x - content.x, y - content.y),
        Size::new(width, height),
      );
    }

    items.backgrounds = backgrounds;
    items.outline_rects = outline_rects;
    items.block_in_inline_outlines = OutlineOrder::of_block_in_inlines(lines);

    for (decoration, _) in &span_fragments {
      items.span_ink_reach = items.span_ink_reach.max(decoration.reach());
    }
    items.baselines = first_baseline.zip(last_baseline);
    items.ink = ink;
    sort_by_key(&mut items.inline_boxes, |inline_box| inline_box.id);
    items.shrink_to_fit();
    items
  }

  /// Blink's `FragmentItemsBuilder::AddText`: `child`'s glyphs at `origin`, the top of its text,
  /// a run per font.
  fn push_text<'c>(
    &mut self,
    block: &'c RenderNode,
    child: &LogicalLineItem<'_, 'c>,
    origin: Point<f32>,
    line: &TextLine<'_>,
    insets: &[DecorationInset],
    ink: &mut Ink,
  ) {
    let context = &block.context;
    let Some(shape_result) = &child.shape_result else {
      return;
    };
    let Some(object) = DecoratedLeaf::object_of(child) else {
      return;
    };
    let node = object.node();
    let style = SizedFontStyle::from_style(object.style(), object.context());
    self.span_ink_reach = self.span_ink_reach.max(text_ink_reach(&style));
    let mut decorating = Vec::new();
    let mut text_font = line.root_font;
    let mut ancestors = block.inline_ancestors(node.order).peekable();
    while let Some(ancestor) = ancestors.next() {
      let decorates = ancestor
        .context
        .style
        .visual_data
        .text_decoration_line
        .is_some_and(|line| !line.is_empty());
      if decorates || ancestors.peek().is_none() {
        text_font = BoxFont::of(&ancestor.context);
      }
      if decorates {
        let baseline = line
          .span_baselines
          .get(&ancestor.order)
          .copied()
          .unwrap_or(line.baseline);
        decorating.push((text_font, baseline));
      }
    }
    let scale = child
      .text_fit_scale
      .as_ref()
      .map_or(1.0, |text_fit_scale| text_fit_scale.scale);
    let font: Rc<Font> = child
      .text_fit_scale
      .as_ref()
      .and_then(|text_fit_scale| text_fit_scale.font.clone())
      .unwrap_or_else(|| object.context().inline_font());
    let ascent = font
      .primary_font_metrics()
      .map_or(0.0, |metrics| metrics.font_height().ascent.to_float());
    let baseline = origin.y + ascent * scale;
    let symbol_marker = if child.inline_item.is_some_and(InlineItem::is_symbol_marker) {
      SymbolMarker::of(object.context())
    } else {
      None
    };
    let image_glyph = child
      .inline_item
      .is_some_and(InlineItem::is_image_glyph)
      .then(|| ImageGlyph::of(child.text_slice(&self.text), object.context()))
      .flatten()
      .map(Rc::new);
    let index_offset = match &child.text_content {
      // An ellipsis or hyphen counts its offsets from its own start, and takes the text's end.
      Some(generated) => {
        let start = self.text.len() as u32;

        self.text.push_str(generated);
        start
      }
      None => 0,
    };
    let mut glyphs: SmallVec<[ItemGlyph<'_>; 32]> =
      SmallVec::with_capacity(shape_result.num_glyphs());
    let total_advance =
      shape_result.for_each_glyph(0.0, |character_index, glyph, offset, advance, font_data| {
        let start = (character_index + index_offset) as usize;

        glyphs.push(ItemGlyph {
          cluster: start..start,
          glyph,
          x: advance + offset.x,
          y: offset.y,
          advance,
          font_data,
        });
      });
    let text_end = if child.text_content.is_some() {
      self.text.len()
    } else {
      child.text_offset.end
    };
    ItemGlyph::finish_clusters(&mut glyphs, text_end);

    let mut group_start = 0;

    while group_start < glyphs.len() {
      let font_data = glyphs[group_start].font_data;
      let group_end = glyphs[group_start..]
        .iter()
        .position(|glyph| !same_font(glyph.font_data, font_data))
        .map_or(glyphs.len(), |length| group_start + length);
      let group = &glyphs[group_start..group_end];
      let start_x = group[0].advance;
      let end_x = glyphs
        .get(group_end)
        .map_or(total_advance, |next| next.advance);

      let (first, last) = fragment_ends(
        group_start..group_end,
        glyphs.len(),
        start_x..end_x,
        total_advance,
      );

      group_start = group_end;

      let Some(font_data) = font_data else {
        continue;
      };
      let face = &font_data.face;
      let is_color = face.typeface.is_color;
      let text_range = group
        .iter()
        .map(|glyph| glyph.cluster.start)
        .min()
        .unwrap_or(0)
        ..group
          .iter()
          .map(|glyph| glyph.cluster.end)
          .max()
          .unwrap_or(0);
      let positioned = |glyph: &ItemGlyph<'_>| PositionedGlyph {
        id: u32::from(glyph.glyph),
        x: origin.x + glyph.x,
        y: baseline + glyph.y,
        skips_ink: !is_color && glyph_skips_ink(&self.text, glyph.cluster.clone()),
      };
      let stored = self.glyphs.push(group, positioned);
      let metrics = font_data.font_metrics();
      let synthesis = font_data.synthesis();
      let face = context.resources.inline_cache().share_face(TextFace {
        metrics: RunMetrics {
          ascent: metrics.map_or(0.0, |metrics| metrics.exact.ascent),
          descent: metrics.map_or(0.0, |metrics| metrics.exact.descent),
          line_height: child.line_height.map_or_else(
            || child.rect.size.block_size.to_float(),
            |line_height| line_height.of_run(metrics, scale),
          ),
          underline_offset: metrics
            .and_then(|metrics| metrics.underline)
            .map_or(0.0, |underline| -underline.position),
          underline_size: metrics
            .and_then(|metrics| metrics.underline)
            .map_or(0.0, |underline| underline.thickness),
        },
        font_size: font_data.size,
        font_index: face.typeface.index,
        variations: font_data.variation_settings(),
        synthetic_bold: synthesis.embolden,
        synthetic_skew: synthesis.skew,
        normalized_coords: font_data.normalized_coords(),
        font_data: face.typeface.blob(),
        glyph_table: RefCell::default(),
      });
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
        owner: node.order,
        symbol_marker,
        image_glyph: image_glyph.clone(),
        glyphs: stored,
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
        let children = fragment.items.children.iter().enumerate();

        children.map(move |(index, child)| ((line, index), child))
      })
    };
    let decorated = children().any(|(_, child)| {
      DecoratedLeaf::object_of(child)
        .is_some_and(|object| !object.context().text_decorations.as_slice().is_empty())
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
  fn object_of<'c>(child: &LogicalLineItem<'_, 'c>) -> Option<LayoutObject<'c>> {
    child
      .layout_object
      .or_else(|| child.inline_item?.layout_object)
  }

  /// `child` of the line at `line` as a leaf of Blink's `InlineCursor`, none for a box that is not
  /// one: an inline box, a float, an out-of-flow box, or one a line hides.
  fn of(child: &LogicalLineItem<'_, '_>, line: usize) -> Option<Self> {
    if child.is_hidden_due_to_layout
      || child.is_truncated
      || child.out_of_flow_positioned_box.is_some()
      || child.unpositioned_float.is_some()
    {
      return None;
    }

    let line_break = child
      .inline_item
      .is_some_and(InlineItem::is_forced_line_break);
    let text = match &child.layout_result {
      Some(LineFragment::InlineBox(_) | LineFragment::Float { .. }) => return None,
      Some(_) => false,
      None if child.shape_result.is_some() || line_break => true,
      None => return None,
    };
    let object = Self::object_of(child);
    let context = object.map(LayoutObject::context);

    Some(Self {
      line,
      text,
      line_break,
      width: child.inline_size,
      decorations: context
        .map(|context| context.text_decorations.clone())
        .unwrap_or_default(),
      object: object.map(|object| object.node().order),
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

/// Whether two glyphs draw in the same font data.
fn same_font(left: Option<&SimpleFontData>, right: Option<&SimpleFontData>) -> bool {
  match (left, right) {
    (Some(left), Some(right)) => ptr::eq(left, right),
    (None, None) => true,
    _ => false,
  }
}

impl FragmentItems {
  /// Blink's `BlockLayoutAlgorithm::PositionOrPropagateListMarker`: the outside list marker beside
  /// the line it aligns with, in the content box of `layout` laid out in `direction`.
  fn place_outside_list_marker<'c>(
    &mut self,
    items_data: &InlineNodeData<'c>,
    lines: &[LineBoxFragment<'_, 'c>],
    (layout, direction): (ComputedLayout, Direction),
    ink: &mut Option<InkBox>,
    atomic_inline: &mut BoxAtomicInline<'_, 'c>,
  ) {
    let Some(marker) = UnpositionedListMarker::of(items_data) else {
      return;
    };
    let Some(line) = UnpositionedListMarker::line_beside(lines) else {
      return;
    };
    atomic_inline.available_space = Size {
      width: AvailableSpace::Definite(self.content_box.size.width),
      height: AvailableSpace::MaxContent,
    };

    let result = marker.layout(atomic_inline);
    let node = marker.node;
    let margin = node.margin_px(self.content_box.width());
    let size = Size::new(
      result.inline_size.to_float() + margin.left + margin.right,
      result.block_size.to_float() + margin.top + margin.bottom,
    );
    let offset = marker.offset(&result, line, layout, direction);

    self.push_inline_box(
      ink,
      VisualInlineBox {
        id: node.order,
        x: offset.x,
        y: offset.y,
        width: size.width,
        height: size.height,
        line_baseline: line.0.bfc_baseline().map(LayoutUnit::to_float),
        kind: marker.node.inline_box_kind(),
      },
    );
  }

  /// Places `inline_box`, growing `ink` to take it.
  fn push_inline_box(&mut self, ink: &mut Option<InkBox>, inline_box: VisualInlineBox) {
    InkBox::include(
      ink,
      Point::new(inline_box.x, inline_box.y),
      Size::new(inline_box.width, inline_box.height),
    );
    self.inline_boxes.push(inline_box);
  }
}

/// The visible spans of `block` with an `id`, by order, and the layer that paints each one.
#[cfg(feature = "fragmentation")]
fn named_spans<'c>(
  items_data: &InlineNodeData<'c>,
  block: &RenderNode,
) -> FxHashMap<usize, (&'c str, Option<usize>)> {
  items_data
    .items
    .iter()
    .filter(|item| item.item_type == InlineItemType::OpenTag)
    .filter_map(|item| {
      let node = item.layout_object?.node();
      let id = node.node.as_ref()?.id()?;

      (node.opens_inline() && node.context.style.is_visible())
        .then(|| (node.order, (id, block.inline_layer(node.order))))
    })
    .collect()
}

#[cfg(feature = "fragmentation")]
impl<'c> LogicalLineItem<'_, 'c> {
  /// The box and border-box size this item contributes to named spans.
  fn named_rect_source(&self) -> Option<(&'c RenderNode, Size<f32>)> {
    let (node, width, height) = match &self.layout_result {
      Some(LineFragment::InlineBox(fragment)) if !fragment.is_opaque => (
        fragment.node,
        fragment.size.inline_size,
        fragment.size.block_size,
      ),
      Some(
        LineFragment::AtomicInline {
          node,
          layout_result,
        }
        | LineFragment::BlockInInline {
          node,
          layout_result,
          ..
        },
      ) => (*node, layout_result.inline_size, layout_result.block_size),
      None if self.shape_result.is_some() => (
        DecoratedLeaf::object_of(self)?.node(),
        self.inline_size,
        self.rect.size.block_size,
      ),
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
          InkBox::include(
            &mut extent,
            Point::new(fragment.x, fragment.y),
            Size::new(fragment.width, fragment.height),
          );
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

    for child in &line.items.children {
      let Some(LineFragment::InlineBox(fragment)) = &child.layout_result else {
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
          id: fragment.node.order,
          line_index,
          x: content.x + line_left + child.rect.offset.inline_offset.to_float(),
          y: content.y + line_top + child.rect.offset.block_offset.to_float(),
          width: fragment.size.inline_size.to_float(),
          height: fragment.size.block_size.to_float(),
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

/// Whether the glyphs in `group`, spanning `span` of a fragment's `total_advance`, hold its
/// line-left and line-right ends. A zero-advance group at an end paints no decoration, so the
/// group beside it holds that end too.
fn fragment_ends(
  group: Range<usize>,
  glyph_count: usize,
  span: Range<f32>,
  total_advance: f32,
) -> (bool, bool) {
  (
    group.start == 0 || span.start <= 0.0,
    group.end == glyph_count || span.end >= total_advance,
  )
}

#[cfg(test)]
mod tests {
  use super::{ItemGlyph, fragment_ends};

  #[test]
  fn clusters_end_at_the_next_logical_start_in_any_glyph_order() {
    for starts in [
      &[][..],
      &[0, 2, 2, 4, 6],
      &[6, 4, 4, 2, 0],
      &[6, 4, 6, 0, 0, 2, 6, 4, 2, 0],
    ] {
      let mut glyphs: Vec<_> = starts
        .iter()
        .map(|&start| ItemGlyph {
          cluster: start..start,
          glyph: 1,
          x: 0.0,
          y: 0.0,
          advance: 0.0,
          font_data: None,
        })
        .collect();

      ItemGlyph::finish_clusters(&mut glyphs, 9);
      for (glyph, &start) in glyphs.iter().zip(starts) {
        let end = if start == 6 { 9 } else { start + 2 };

        assert_eq!(glyph.cluster, start..end);
      }
    }
  }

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

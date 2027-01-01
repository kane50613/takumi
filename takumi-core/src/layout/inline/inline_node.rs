//! Blink's [`InlineNode`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/inline_node.cc).

use std::{mem, ptr, rc::Rc};

use smallvec::{SmallVec, smallvec};

use crate::{
  fonts::{
    font::Font,
    shaping::{
      harfbuzz_shaper::HarfBuzzShaper,
      run_segmenter::{RunSegmenter, RunSegmenterRange},
      shape_result::ShapeResult,
      shape_result_spacing::ShapeResultSpacing,
    },
  },
  layout::{
    inline::{
      ImageGlyph, InlineContentKind,
      inline_item::{
        InlineItem, InlineItemType, LayoutObject, inline_box_edges_empty, set_bidi_level,
        set_segment_data,
      },
      inline_item_segment::InlineItemSegments,
      inline_items_builder::InlineItemsBuilder,
      inline_node_data::InlineNodeData,
      previous_character::PreviousCharacter,
    },
    list_marker::SymbolMarker,
    node::{HtmlTag, Node, NodeKind},
    tree::{BoxFlags, BoxRef, LayoutBox, NodeOrigin},
  },
  style::{
    Direction as TextDirection, Display, Float, ListStylePosition, TextBoxTrim, UnicodeBidi,
    VerticalAlign,
  },
  text::{
    bidi_paragraph::BidiParagraph,
    character::{OBJECT_REPLACEMENT_CHARACTER, ZERO_WIDTH_NON_JOINER, is_8bit},
  },
};

/// A box's content in Blink's child order: the marker, the box's own text, then its children.
#[derive(Clone, Copy)]
enum Child<'c> {
  Text(&'c str),
  Box(BoxRef<'c>),
}

/// A box being walked, and whether it opened an inline box.
struct Frame<'c> {
  node: BoxRef<'c>,
  parent: Option<BoxRef<'c>>,
  is_inline: bool,
  marker: Option<BoxRef<'c>>,
  own_text: Option<&'c str>,
  /// The next of its children after the marker.
  next_child: Option<BoxRef<'c>>,
}

impl<'c> Frame<'c> {
  fn new(node: BoxRef<'c>, parent: Option<BoxRef<'c>>, is_inline: bool) -> Self {
    Self::with_children(node, parent, is_inline, true)
  }

  /// The frame of the context's block, whose block-level children the block algorithm lays out.
  fn root(block: BoxRef<'c>) -> Self {
    let has_inline_children = block.flags.contains(BoxFlags::FORCES_INLINE_LAYOUT)
      || block
        .children()
        .all(|child| child.participates_in_inline_formatting_context());

    Self::with_children(block, None, false, has_inline_children)
  }

  fn with_children(
    node: BoxRef<'c>,
    parent: Option<BoxRef<'c>>,
    is_inline: bool,
    has_inline_children: bool,
  ) -> Self {
    Self {
      node,
      parent,
      is_inline,
      marker: node.marker(),
      own_text: node.get().own_text(),
      next_child: node
        .children_after_marker()
        .next()
        .filter(|_| has_inline_children),
    }
  }

  fn next_child(&mut self) -> Option<Child<'c>> {
    if let Some(marker) = self.marker.take() {
      return Some(Child::Box(marker));
    }

    if let Some(text) = self.own_text.take() {
      return Some(Child::Text(text));
    }

    let child = self.next_child?;

    self.next_child = child.next_sibling();
    Some(Child::Box(child))
  }

  /// Blink's `FindSymbolMarkerLayoutText`: whether this box's text is a symbol marker's.
  fn is_symbol_marker_text(&self) -> bool {
    self.parent.unwrap_or(self.node).origin == NodeOrigin::Marker
      && self
        .node
        .context
        .style
        .misc_inherited1_data
        .list_style_type
        .is_symbolic()
  }
}

/// Blink's `InlineNode`: the inline formatting context `block` establishes.
#[derive(Clone, Copy)]
pub(crate) struct InlineNode<'c> {
  pub(crate) block: BoxRef<'c>,
  /// Blink's `IsSvgText`: whether `block` is an SVG `text`, whose spacing applies anywhere.
  is_svg_text: bool,
}

impl<'c> InlineNode<'c> {
  pub(crate) fn new(block: BoxRef<'c>) -> Self {
    Self {
      block,
      is_svg_text: false,
    }
  }

  /// The inline formatting context of the SVG `text` whose box is `block`.
  #[cfg(feature = "svg")]
  pub(crate) fn svg_text(block: BoxRef<'c>) -> Self {
    Self {
      block,
      is_svg_text: true,
    }
  }

  /// Blink's `CollectInlinesInternal`: the items and text content of the context.
  pub(crate) fn collect_inlines(self) -> InlineNodeData<'c> {
    let root = Frame::root(self.block);
    let mut builder = InlineItemsBuilder::with_capacity(
      self.block.children().count()
        + usize::from(root.own_text.is_some())
        + usize::from(root.marker.is_some()),
    );
    let mut stack: SmallVec<[Frame<'c>; 2]> = smallvec![root];
    let mut previous_character = PreviousCharacter::new();

    builder.enter_block(self.block);

    while let Some(frame) = stack.last_mut() {
      let Some(child) = frame.next_child() else {
        if frame.is_inline {
          builder.exit_inline(frame.node);
        }
        stack.pop();

        continue;
      };
      let parent = frame.node;

      match child {
        Child::Text(text) => {
          let text = previous_character.transform_text(&frame.node.context.style, text);

          builder.append_text(&text, LayoutObject::Text(frame.node));

          if frame.is_symbol_marker_text() {
            builder.set_is_symbol_marker();
          }
        }
        Child::Box(node) => {
          // An out-of-flow box does not float: CSS 2.1 §9.7 computes its `float` to `none`, which
          // takumi's computed style leaves as specified.
          if node.is_out_of_flow() {
            builder.append_out_of_flow_positioned(LayoutObject::Box(node));
            previous_character.pass_box(node);
          } else if node.context.style.base_data.float != Float::None {
            builder.append_floating(LayoutObject::Box(node));
            previous_character.pass_box(node);
          } else if node.is_wbr() {
            builder.append_break_opportunity(LayoutObject::Box(node));
          } else if node.is_atomic_inline() {
            if node.is_outside_list_marker() {
              builder.append_opaque(InlineItemType::ListMarker, LayoutObject::Box(node));
            } else {
              builder.append_atomic_inline(LayoutObject::Box(node));
            }

            previous_character.pass_box(node);
          } else if node.opens_inline() {
            builder.enter_inline(node);
            stack.push(Frame::new(node, Some(parent), true));
          } else if node.flags.contains(BoxFlags::BLOCK_IN_INLINE) {
            builder.append_block_in_inline(LayoutObject::Box(node));
            previous_character.pass_box(node);
          } else {
            previous_character.enter_box(node);
            stack.push(Frame::new(node, Some(parent), false));
          }
        }
      }
    }

    builder.exit_block();
    builder.finish()
  }

  fn plain_text(self) -> Option<InlineNodeData<'c>> {
    let block = self.block;
    let style = &block.context.style;
    if self.is_svg_text
      || block.marker().is_some()
      || block.origin == NodeOrigin::Marker
      || style.inherited_data.direction != TextDirection::Ltr
      || style
        .misc_data
        .unicode_bidi
        .block_controls(TextDirection::Ltr)
        .is_some()
      || style.misc_data.unicode_bidi == UnicodeBidi::Plaintext
      || !block.context.resources.grapheme_images().is_empty()
    {
      return None;
    }
    let mut children = block.children();
    let owner = match (block.get().own_text(), children.next()) {
      (Some(_), None) => block,
      (None, Some(child))
        if children.next().is_none()
          && child.is_dom_text()
          && child.participates_in_inline_formatting_context()
          && !child.is_out_of_flow()
          && child.context.style.base_data.float == Float::None
          && !child.is_atomic_inline()
          && child.marker().is_none()
          && child.children().next().is_none() =>
      {
        child
      }
      _ => return None,
    };
    let text = owner.get().own_text()?;
    if text.is_empty()
      || !owner
        .context
        .style
        .inherited_data
        .white_space_collapse
        .should_collapse_white_spaces()
      || text.starts_with(' ')
      || text.ends_with(' ')
      || text.contains("  ")
      || !text.bytes().all(|b| (32..=126).contains(&b))
      || owner.context.style.apply_text_transform(text, ' ') != text
    {
      return None;
    }
    let font = owner.context.inline_font();
    if font.description.letter_spacing != 0.0 || font.description.word_spacing != 0.0 {
      return None;
    }
    let range = RunSegmenterRange::latin(text.len());
    let shape = font.fallback_list.shape_cache.get_or_create(
      text,
      0,
      text.len(),
      TextDirection::Ltr,
      &font.description,
      &|| {
        HarfBuzzShaper::new(text).shape_pre_segmented(
          &font,
          TextDirection::Ltr,
          0,
          text.len(),
          &range,
        )
      },
    );
    Some(InlineNodeData::plain_text(block, owner, text.into(), shape))
  }

  /// Blink's `PrepareLayout`: the items of the context, segmented and shaped.
  pub(crate) fn prepare_layout(self) -> InlineNodeData<'c> {
    let mut data = self.plain_text().unwrap_or_else(|| {
      let mut data = self.collect_inlines();
      self.segment_text(&mut data);
      data.index_items(self.block);
      self.shape_text(&mut data);
      data
    });
    if self.block.boxes().has_text_box_trim {
      data.trim = self.trim_edges();
    }
    data
  }

  // Only the first and last in-flow children can carry a block's trim down to its lines.
  fn trim_edges(self) -> (bool, bool) {
    let mut block = self.block;
    if !std::iter::successors(Some(block), |b| b.parent())
      .any(|b| b.context.style.misc3_data.text_box_trim != TextBoxTrim::None)
    {
      return (false, false);
    }
    let (mut start, mut end) = (false, false);
    let (mut first, mut last) = (true, true);
    loop {
      let trim = block.context.style.misc3_data.text_box_trim;
      start |= first && matches!(trim, TextBoxTrim::Start | TextBoxTrim::Both);
      end |= last && matches!(trim, TextBoxTrim::End | TextBoxTrim::Both);
      let Some(parent) = block.parent() else { break };
      let display = parent.context.style.base_data.display;
      if block.is_atomic_inline()
        || block.context.style.base_data.float != Float::None
        || block.is_out_of_flow()
        || display.should_blockify_children()
        || display.is_table()
      {
        break;
      }
      let inflow = |node: &BoxRef<'_>| {
        !node.is_out_of_flow()
          && node.context.style.base_data.float == Float::None
          && !node.is_outside_list_marker()
          && !(node.is_inline_level()
            && node
              .own_text()
              .is_some_and(|text| text.trim_ascii().is_empty()))
      };
      first &= !start
        && !std::iter::successors(block.previous_sibling(), |node| node.previous_sibling())
          .any(|node| inflow(&node));
      last &= !end
        && !std::iter::successors(block.next_sibling(), |node| node.next_sibling())
          .any(|node| inflow(&node));
      if !first && !last {
        break;
      }
      let padding = block.may_have_padding();
      let border = block.border_px();
      first &= !padding.top && border.top == 0.0;
      last &= !padding.bottom && border.bottom == 0.0;
      block = parent;
    }
    (start, end)
  }

  /// Blink's `SegmentText`, without font orientation.
  fn segment_text(self, data: &mut InlineNodeData<'c>) {
    self.segment_bidi_runs(data);
    self.segment_script_runs(data);
    let context = &self.block.context;

    context
      .resources
      .grapheme_images()
      .split(&mut data.items, &data.text_content, |cluster| {
        ImageGlyph::of(cluster, context).is_some()
      });

    if let Some(segments) = &mut data.segments {
      segments.compute_item_index(&data.items);
    }
  }

  /// Blink's `SegmentBidiRuns`: resolves the bidi levels, splitting items where they change.
  /// <http://unicode.org/reports/tr9/#Resolving_Embedding_Levels>
  fn segment_bidi_runs(self, data: &mut InlineNodeData<'c>) {
    if !data.is_bidi_enabled {
      data.base_direction = TextDirection::Ltr;

      return;
    }

    let style = &self.block.context.style;
    // Blink's `SetParagraph` leaves a `plaintext` paragraph's direction to its first strong
    // character.
    let base_direction = (style.misc_data.unicode_bidi != UnicodeBidi::Plaintext)
      .then_some(style.inherited_data.direction);
    let mut bidi = BidiParagraph::new(&data.text_content, base_direction);

    data.base_direction = bidi.base_direction();

    if bidi.is_unidirectional() && bidi.base_direction() == TextDirection::Ltr {
      data.is_bidi_enabled = false;

      return;
    }
    if base_direction.is_none() {
      data.resolve_plaintext_paragraphs();
    }

    // Floats and out-of-flow boxes act as U+FFFC neutrals, as in every browser, though css-text-3
    // ignores them. <https://drafts.csswg.org/css-text-3/#text-encoding>
    let mut out_of_flow_offsets = Vec::new();
    let mut text_length = data.text_content.len();

    if data.has_floating_or_out_of_flow_positioned() {
      let mut text = String::with_capacity(data.text_content.len() + 16);
      let mut last_offset = 0;

      for item in data.items.iter() {
        if item.is_floating_or_out_of_flow_positioned() {
          let offset = item.start_offset();

          text.push_str(&data.text_content[last_offset..offset]);
          last_offset = offset;
          out_of_flow_offsets.push(text.len());
          text.push(OBJECT_REPLACEMENT_CHARACTER);
        }
      }

      if !out_of_flow_offsets.is_empty() {
        text.push_str(&data.text_content[last_offset..]);
        bidi.set_paragraph(&text, base_direction);
        text_length = text.len();
        out_of_flow_offsets.push(usize::MAX);
      }
    }

    let character_length = OBJECT_REPLACEMENT_CHARACTER.len_utf8();
    let mut out_of_flow_index = 0;
    let item_count = data.items.len();
    let mut source = mem::replace(&mut *data.items, Vec::with_capacity(item_count))
      .into_iter()
      .peekable();
    let mut start = 0;

    while start < text_length {
      let (end, level) = bidi.get_logical_run(start);
      let mut num_out_of_flow = 0;

      while !out_of_flow_offsets.is_empty() && end > out_of_flow_offsets[out_of_flow_index] {
        out_of_flow_index += 1;
        num_out_of_flow += 1;
      }

      set_bidi_level(
        &mut source,
        &mut data.items,
        end - out_of_flow_index * character_length,
        level,
        num_out_of_flow,
      );
      start = end;
    }

    data.items.extend(source);
  }

  /// Blink's `SegmentScriptRuns`: the script and font fallback priority of each run, segmented as
  /// `RunSegmenter` does.
  fn segment_script_runs(self, data: &mut InlineNodeData<'c>) {
    if data.text_content.is_empty() {
      data.segments = None;

      return;
    }

    if (is_8bit(&data.text_content) || !data.has_non_orc_16bit) && !data.is_bidi_enabled {
      let range = RunSegmenterRange::latin(data.text_content.len());

      set_segment_data(&range, &mut data.items);
      data.segments = None;

      return;
    }

    let mut segmenter = RunSegmenter::new(&data.text_content);
    let Some(range) = segmenter.consume() else {
      return;
    };

    if range.end == data.text_content.len() {
      set_segment_data(&range, &mut data.items);
      data.segments = None;

      return;
    }

    data.segments = Some(InlineItemSegments::compute_segments(&mut segmenter, range));
  }

  /// Blink's `ShapeText`: shapes adjacent text items together, then splits the result among them.
  /// Without reusing earlier results, `text-autospace`, or `HanKerning`.
  fn shape_text(self, data: &mut InlineNodeData<'c>) {
    let mut spacing = ShapeResultSpacing::new(
      &data.text_content,
      self.is_svg_text
        || self
          .block
          .context
          .style
          .inherited_data
          .white_space_collapse
          .should_preserve_white_spaces(),
    );
    let allow_shape_cache = is_shape_cache_allowed(data, &mut spacing);
    let shaper = HarfBuzzShaper::new(&data.text_content);
    let mut index = 0;

    debug_assert!(
      data
        .segments
        .as_ref()
        .is_none_or(|segments| segments.end_offset() == data.text_content.len())
    );

    while index < data.items.len() {
      let start_item = &data.items[index];
      let Some(layout_object) = start_item
        .layout_object
        .filter(|_| start_item.item_type == InlineItemType::Text && start_item.length() > 0)
      else {
        index += 1;

        continue;
      };
      let start_context = &layout_object.node().context;
      let font = start_context.inline_font();
      let direction = start_item.direction();
      let start_offset = start_item.start_offset();
      let mut end_index = index + 1;
      let mut end_offset = start_item.end_offset();

      // A symbol marker paints as a shape, so spaces of its width stand in for its glyphs.
      if start_item.is_symbol_marker() {
        let symbol_width = SymbolMarker::of(start_context).map_or(0.0, |symbol| symbol.width());

        let slots: Vec<_> = data.text_content[start_offset..end_offset]
          .char_indices()
          .map(|(offset, _)| {
            (
              start_offset + offset,
              if offset == 0 { symbol_width } else { 0.0 },
            )
          })
          .collect();
        data.items[index].shape_result = Some(Rc::new(ShapeResult::of_spaces(
          font.primary_font().cloned(),
          direction,
          start_offset..end_offset,
          slots,
        )));
        index += 1;

        continue;
      }

      while end_index < data.items.len() {
        let item = &data.items[end_index];

        match item.item_type {
          InlineItemType::Text => {
            if item.length() == 0 {
              end_index += 1;

              continue;
            }

            // A zero width non-joiner starts its own item, so breaking there prevents kerning.
            if start_item.is_image_glyph()
              || item.is_symbol_marker()
              || item.is_image_glyph()
              || should_break_shaping_before_text(item, start_item, &font)
              || data.text_content[item.start_offset()..].starts_with(ZERO_WIDTH_NON_JOINER)
            {
              break;
            }

            end_offset = item.end_offset();
          }
          // SVG text boxes take no padding, margin, or border.
          InlineItemType::OpenTag if self.is_svg_text || !should_break_shaping_before_box(item) => {
          }
          InlineItemType::CloseTag if self.is_svg_text || !should_break_shaping_after_box(item) => {
          }
          _ => break,
        }

        end_index += 1;
      }

      let shape = || {
        data.shape_item(
          &shaper,
          start_item,
          &font,
          (start_offset, end_offset, start_offset),
        )
      };
      let mut shape_result = if !start_item.is_image_glyph() && allow_shape_cache {
        font.fallback_list.shape_cache.get_or_create(
          &data.text_content,
          start_offset,
          end_offset,
          direction,
          &font.description,
          &shape,
        )
      } else {
        Rc::new(shape())
      };

      // The cache allows no spacing, so this result is not one it shares.
      if spacing.set_spacing_from(
        font.description.letter_spacing,
        font.description.word_spacing,
      ) {
        Rc::make_mut(&mut shape_result).apply_spacing(&mut spacing);
      }

      if end_offset == start_item.end_offset() {
        data.items[index].shape_result = Some(shape_result);
        index += 1;
        continue;
      }
      for item in &mut data.items[index..end_index] {
        if item.item_type == InlineItemType::Text && item.length() > 0 {
          let range = item.start_offset()..item.end_offset();

          item.shape_result = Some(Rc::new(shape_result.slice(range)));
        }
      }

      index = end_index;
    }
  }
}

/// Blink's `IsNGShapeCacheAllowed`: whether `data` is only text, or text in one span, in one font
/// with no spacing. Without Blink's `HasSimpleFontFeatures` check, which every font here passes:
/// `FontFeature::into_harfrust` gives each feature the whole text.
fn is_shape_cache_allowed(data: &InlineNodeData<'_>, spacing: &mut ShapeResultSpacing) -> bool {
  if data.text_content.is_empty() {
    return false;
  }

  let mut font = None;
  let mut previous_text_end_offset = 0;

  for (index, item) in data.items.iter().enumerate() {
    match item.item_type {
      InlineItemType::Control | InlineItemType::Text => {
        if font.is_none()
          && item.item_type == InlineItemType::Text
          && let Some(layout_object) = item.layout_object
        {
          font = Some(layout_object.node().context.inline_font());
        }
        if previous_text_end_offset != item.start_offset() {
          return false;
        }
        previous_text_end_offset = item.end_offset();
      }
      InlineItemType::Floating | InlineItemType::OutOfFlowPositioned => {}
      InlineItemType::OpenTag if index == 0 => {}
      InlineItemType::CloseTag if index == data.items.len() - 1 => {}
      InlineItemType::OpenTag
      | InlineItemType::CloseTag
      | InlineItemType::AtomicInline
      | InlineItemType::BlockInInline
      | InlineItemType::ListMarker
      | InlineItemType::BidiControl => return false,
    }
  }

  if previous_text_end_offset != data.text_content.len() {
    return false;
  }

  font.is_some_and(|font| {
    !spacing.set_spacing_from(
      font.description.letter_spacing,
      font.description.word_spacing,
    )
  })
}

/// Blink's `ShouldBreakShapingBeforeText`: shaping runs on across items of one font, direction,
/// and run segment.
fn should_break_shaping_before_text(
  item: &InlineItem<'_>,
  start_item: &InlineItem<'_>,
  start_font: &Rc<Font>,
) -> bool {
  let context = item.layout_object.map(LayoutObject::context);
  let start_context = start_item.layout_object.map(LayoutObject::context);

  if let Some(context) = context
    && start_context.is_none_or(|start| !ptr::eq(context, start))
  {
    let font = context.inline_font();

    if !Rc::ptr_eq(&font, start_font) && font.description != start_font.description {
      return true;
    }
  }

  item.direction() != start_item.direction() || !item.equals_run_segment(start_item)
}

/// Blink's `ShouldBreakShapingBeforeBox`: padding, a margin, a border, or a vertical alignment at
/// the box's start breaks shaping. <https://drafts.csswg.org/css-text-3/#boundary-shaping>
fn should_break_shaping_before_box(item: &InlineItem<'_>) -> bool {
  item.layout_object.is_some_and(|object| {
    !inline_box_edges_empty(object.node()).0
      || object.style().base_data.vertical_align != VerticalAlign::default()
  })
}

/// Blink's `ShouldBreakShapingAfterBox`.
fn should_break_shaping_after_box(item: &InlineItem<'_>) -> bool {
  item.layout_object.is_some_and(|object| {
    !inline_box_edges_empty(object.node()).1
      || object.style().base_data.vertical_align != VerticalAlign::default()
  })
}

impl LayoutBox {
  /// The text of this box's own `LayoutText`, if it has one.
  pub(crate) fn own_text(&self) -> Option<&str> {
    if let Some(text) = self.anonymous_text_content.as_deref() {
      return Some(text);
    }

    match &self.node.as_ref()?.kind {
      NodeKind::Text(text) => Some(&text.text),
      _ => None,
    }
  }

  pub(in crate::layout) fn opens_inline(&self) -> bool {
    self.context.style.base_data.display == Display::Inline
      && !self.is_dom_text()
      && !self.is_atomic_inline()
      && !self.is_wbr()
      && !self.is_out_of_flow()
      && self.context.style.base_data.float == Float::None
  }

  /// Whether this is a DOM text node, without a box of its own: Blink's `LayoutText` alone.
  fn is_dom_text(&self) -> bool {
    // A `<br>` is Blink's `LayoutBR`, a text, whatever styles it. Generated text has no node,
    // and opens a box of its own for the style it carries.
    self.node.as_ref().is_some_and(|node| {
      node.is_br()
        || (self.flags.contains(BoxFlags::TEXT_RUN) && !self.flags.contains(BoxFlags::OPENS_INLINE))
    })
  }

  /// Blink's `LayoutWordBreak`, which `HTMLWBRElement` creates whatever styles it.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/html/html_wbr_element.cc>
  fn is_wbr(&self) -> bool {
    self
      .node
      .as_ref()
      .is_some_and(|node| node.is_element(HtmlTag::Wbr))
  }

  /// Blink's `IsAtomicInline`.
  pub(crate) fn is_atomic_inline(&self) -> bool {
    self.is_inline_atomic_container()
      || matches!(
        self.node.as_ref().and_then(Node::inline_content),
        Some(InlineContentKind::Box)
      )
  }

  /// Blink's `IsLayoutOutsideListMarker`.
  pub(crate) fn is_outside_list_marker(&self) -> bool {
    self.origin == NodeOrigin::Marker
      && self.context.style.inherited_data.list_style_position == ListStylePosition::Outside
  }
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;

  use crate::{
    fonts::shaping::testing::GEIST,
    layout::{
      inline::{
        inline_item::{InlineItem, InlineItemType, LayoutObject, inline_box_edges_empty},
        inline_node::InlineNode,
        inline_node_data::InlineNodeData,
        testing::render_root,
      },
      list_marker::{DisclosureOrientation, SymbolMarker, SymbolShape},
      node::Node,
      tree::{BoxFlags, BoxRef, Boxes},
    },
    style::{Direction as TextDirection, Display, Lang},
  };

  use InlineItemType::*;
  use TextDirection::{Ltr, Rtl};

  const CSS: &str = ".block { display: block; font: 16px Geist } .span { display: inline } \
    .atomic { display: inline-block } .float { float: left } .abs { position: absolute } \
    .list { list-style-type: disc } .item { display: list-item }";

  fn render_tree(root: Node, css: &str) -> Boxes {
    render_root(GEIST, "Geist", root, &format!("{CSS} {css}"))
  }

  /// The text content and each item's type and text.
  fn collect(block: BoxRef<'_>) -> (String, Vec<(InlineItemType, String)>) {
    let data = InlineNode::new(block).collect_inlines();
    let text = &data.text_content;
    let items = data
      .items
      .iter()
      .map(|item| {
        (
          item.item_type,
          text[item.start_offset()..item.end_offset()].to_owned(),
        )
      })
      .collect();

    (data.text_content.to_string(), items)
  }

  fn span(text: &str) -> Node {
    Node::text(text).with_class_name("span")
  }

  /// The anonymous block wrapping `block`'s children beside a block-level float.
  fn anonymous_block(block: BoxRef<'_>) -> BoxRef<'_> {
    block.child(0)
  }

  fn block(children: impl Into<Vec<Node>>) -> Node {
    Node::container(children).with_class_name("block")
  }

  #[test]
  fn spaces_collapse_across_inline_boxes() {
    let tree = render_tree(block([span("a  "), span(" b "), span("  c")]), "");

    assert_eq!(
      collect(tree.root()),
      (
        "a b c".to_owned(),
        vec![
          (OpenTag, String::new()),
          (Text, "a ".to_owned()),
          (CloseTag, String::new()),
          (OpenTag, String::new()),
          (Text, "b ".to_owned()),
          (CloseTag, String::new()),
          (OpenTag, String::new()),
          (Text, "c".to_owned()),
          (CloseTag, String::new()),
        ]
      )
    );
  }

  #[test]
  fn many_collapsed_boxes_look_back_once() {
    let mut children = vec![span("a ")];

    children.resize(40_000, span(" "));
    children.push(span("b"));

    let tree = render_tree(block(children), "");

    assert_eq!(collect(tree.root()).0, "a b");
  }

  #[test]
  fn many_bidi_runs_split_before_many_items() {
    let text = "a\u{5d0}".repeat(80_000) + &"\n".repeat(80_000);
    let tree = render_tree(block([span(&text)]), ".span { white-space: pre }");
    let node = InlineNode::new(tree.root());
    let mut data = node.collect_inlines();

    node.segment_text(&mut data);

    let texts = data.items.iter().filter(|item| item.item_type == Text);

    assert_eq!(texts.count(), 160_000);
  }

  /// `capitalize` starts a word only after a word break, which the text before an inline box
  /// decides, and leaves the rest of the word's case.
  #[test]
  fn capitalize_continues_a_word_across_inline_boxes() {
    let tree = render_tree(
      block([span("hel"), span("lo wORLD")]),
      ".block { text-transform: capitalize }",
    );

    assert_eq!(collect(tree.root()).0, "Hello WORLD");
  }

  /// A text after an atomic inline continues the last text in it.
  #[test]
  fn capitalize_continues_the_text_of_an_atomic_inline() {
    let tree = render_tree(
      block([
        span("a "),
        Node::container([Node::text("b")]).with_class_name("atomic"),
        span("c d"),
      ]),
      ".block { text-transform: capitalize }",
    );

    assert_eq!(collect(tree.root()).0, "A \u{FFFC}c D");
  }

  /// An atomic inline that ends in a box ends a word.
  #[test]
  fn capitalize_starts_a_word_after_an_atomic_inline_ending_in_a_box() {
    let tree = render_tree(
      block([
        span("a"),
        Node::container([
          Node::text("b"),
          Node::container([]).with_class_name("atomic"),
        ])
        .with_class_name("atomic"),
        span("c"),
      ]),
      ".block { text-transform: capitalize }",
    );

    assert_eq!(collect(tree.root()).0, "A\u{FFFC}C");
  }

  /// Case conversion follows the language's rules.
  #[test]
  fn uppercase_follows_the_language() {
    let turkish = Lang::parse("tr").expect("a language tag");
    let tree = render_tree(
      block([span("istanbul")]).with_lang(turkish),
      ".block { text-transform: uppercase }",
    );

    assert_eq!(collect(tree.root()).0, "\u{130}STANBUL");
  }

  /// An empty `lang` stops the inherited language, as Blink's `Element::ComputeInheritedLanguage`
  /// stops at the nearest `lang` attribute whatever its value.
  #[test]
  fn an_empty_lang_drops_the_inherited_language() {
    let turkish = Lang::parse("tr").expect("a language tag");
    let unset = span("istanbul").with_attributes(BTreeMap::from([("lang".into(), "".into())]));
    let tree = render_tree(
      block([unset]).with_lang(turkish),
      ".block { text-transform: uppercase }",
    );

    assert_eq!(collect(tree.root()).0, "ISTANBUL");
  }

  /// Georgian keeps its Mkhedruli letters, which fonts have, when uppercased.
  #[test]
  fn uppercase_keeps_georgian_letters() {
    let tree = render_tree(
      block([span("\u{10E5}\u{10D0}a")]),
      ".block { text-transform: uppercase }",
    );

    assert_eq!(collect(tree.root()).0, "\u{10E5}\u{10D0}A");
  }

  #[test]
  fn a_br_is_a_forced_break() {
    let tree = render_tree(
      block([span("a"), Node::text("\n").with_tag_name("br"), span("b")]),
      "",
    );
    let (text, items) = collect(tree.root());

    assert_eq!(text, "a\nb");
    assert!(items.contains(&(Control, "\n".to_owned())));
  }

  /// Blink's `InlineItemsBuilderTest.BlockInInline`: the spaces around a block-in-inline collapse
  /// away, as around a forced break.
  #[test]
  fn spaces_around_a_block_in_inline_collapse() {
    let inline_box = Node::container([
      Node::text("Hello "),
      block([Node::text("block")]),
      Node::text(" World"),
    ])
    .with_class_name("span");
    let tree = render_tree(block([inline_box]), "");

    assert_eq!(
      collect(tree.root()),
      (
        "Hello\u{FFFC}World".to_owned(),
        vec![
          (OpenTag, String::new()),
          (Text, "Hello".to_owned()),
          (BlockInInline, "\u{FFFC}".to_owned()),
          (Text, "World".to_owned()),
          (CloseTag, String::new()),
        ]
      )
    );
  }

  /// Blink's `LayoutInline::AddChildAsBlockInInline`: consecutive blocks in an inline box share an
  /// anonymous block, and the box stays inline.
  #[test]
  fn consecutive_blocks_in_an_inline_box_share_a_block_in_inline() {
    let inline_box =
      Node::container([span("a"), block([]), block([]), span("b")]).with_class_name("span");
    let tree = render_tree(block([inline_box]), "");
    let inline_box = tree.root().child(0);
    let children: Vec<_> = inline_box.children().collect();

    assert_eq!(inline_box.context.style.base_data.display, Display::Inline);
    assert_eq!(
      children
        .iter()
        .map(|child| child.flags.contains(BoxFlags::BLOCK_IN_INLINE))
        .collect::<Vec<_>>(),
      [false, true, false]
    );
    assert_eq!(children[1].children().count(), 2);
  }

  /// A flex item blockifies, so the blocks in it are its own and its inline content goes in an
  /// anonymous block.
  #[test]
  fn a_flex_item_holds_its_blocks_as_a_block() {
    let item = Node::container([span("a"), block([])]).with_class_name("span");
    let tree = render_tree(
      Node::container([item]).with_class_name("flex"),
      ".flex { display: flex }",
    );
    let item = tree.root().child(0);
    let children: Vec<_> = item.children().collect();

    assert_eq!(item.context.style.base_data.display, Display::Block);
    assert!(
      children
        .iter()
        .all(|child| !child.flags.contains(BoxFlags::BLOCK_IN_INLINE))
    );
    assert_eq!(children.len(), 2);
  }

  /// A `<br>` opens no inline box, so its own font does not grow the line.
  #[test]
  fn a_br_opens_no_inline_box() {
    let tree = render_tree(
      block([
        Node::text("a"),
        Node::text("\n").with_tag_name("br").with_class_name("big"),
        Node::text("b"),
      ]),
      ".big { font-size: 40px }",
    );
    let (_, items) = collect(tree.root());

    assert!(!items.iter().any(|(item_type, _)| *item_type == OpenTag));
  }

  #[test]
  fn an_atomic_inline_is_an_object_replacement_character() {
    let tree = render_tree(
      block([span("a "), block([]).with_class_name("atomic"), span(" b")]),
      "",
    );
    let (text, items) = collect(tree.root());

    assert_eq!(text, "a \u{FFFC} b");
    assert!(items.contains(&(AtomicInline, "\u{FFFC}".to_owned())));
  }

  /// Floats and out-of-flow boxes are opaque, so the spaces around them collapse together.
  #[test]
  fn an_absolute_float_is_out_of_flow() {
    let tree = render_tree(block([block([]).with_class_name("abs float")]), "");
    let (_, items) = collect(tree.root());

    assert_eq!(items, [(OutOfFlowPositioned, String::new())]);
  }

  #[test]
  fn floats_and_out_of_flow_boxes_are_opaque_to_collapsing() {
    let tree = render_tree(
      block([
        span("a "),
        block([]).with_class_name("float"),
        span(" b "),
        block([]).with_class_name("abs"),
        span(" c"),
      ]),
      "",
    );
    let (text, items) = collect(anonymous_block(tree.root()));

    assert_eq!(text, "a b c");
    assert!(items.contains(&(Floating, String::new())));
    assert!(items.contains(&(OutOfFlowPositioned, String::new())));
  }

  #[test]
  fn text_transform_applies_before_collapsing() {
    let tree = render_tree(
      block([span("abc  def")]),
      ".span { text-transform: uppercase }",
    );

    assert_eq!(collect(tree.root()).0, "ABC DEF");
  }

  #[test]
  fn an_rtl_block_enables_bidi() {
    let tree = render_tree(block([span("a")]), ".block { direction: rtl }");

    assert!(
      InlineNode::new(tree.root())
        .collect_inlines()
        .is_bidi_enabled
    );
  }

  /// Tabs and newlines take control items of their own, so the line breaker needs no special case.
  #[test]
  fn preserved_tabs_and_newlines_are_control_items() {
    let tree = render_tree(block([span("a\t\tb\nc")]), ".span { white-space: pre }");

    assert_eq!(
      collect(tree.root()).1,
      vec![
        (OpenTag, String::new()),
        (Text, "a".to_owned()),
        (Control, "\t\t".to_owned()),
        (Text, "b".to_owned()),
        (Control, "\n".to_owned()),
        (Text, "c".to_owned()),
        (CloseTag, String::new()),
      ]
    );
  }

  /// `pre-line` keeps its newlines and collapses the spaces around them.
  #[test]
  fn preserved_breaks_drop_the_spaces_around_them() {
    let tree = render_tree(block([span("a  \n  b")]), ".span { white-space: pre-line }");

    assert_eq!(collect(tree.root()).0, "a\nb");
  }

  /// Text after a preserved newline may start with a multi-byte character.
  #[test]
  fn preserved_breaks_before_non_ascii_text() {
    let tree = render_tree(
      block([span("\u{E9}\na\n\u{4E2D}")]),
      ".span { white-space: pre-line }",
    );

    assert_eq!(collect(tree.root()).0, "\u{E9}\na\n\u{4E2D}");
  }

  /// css-text-3 §4.1.3: a segment break next to a zero width space goes.
  #[test]
  fn a_newline_next_to_a_zero_width_space_goes() {
    let tree = render_tree(block([span("a\u{200B}\nb")]), "");

    assert_eq!(collect(tree.root()).0, "a\u{200B}b");
  }

  /// Spaces leading a wrapping `pre-wrap` line end with a soft wrap opportunity.
  #[test]
  fn leading_preserved_spaces_end_with_a_break_opportunity() {
    let tree = render_tree(block([span("  a")]), ".span { white-space: pre-wrap }");

    assert_eq!(collect(tree.root()).0, "  \u{200B}a");
  }

  #[test]
  fn an_empty_inline_box_creates_a_box_fragment() {
    let tree = render_tree(
      block([Node::container([]).with_class_name("span"), span("a")]),
      "",
    );
    let items = InlineNode::new(tree.root()).collect_inlines().items;

    assert!(items[0].should_create_box_fragment);
    assert_eq!(items[2].item_type, InlineItemType::OpenTag);
    assert!(!items[2].should_create_box_fragment);
  }

  #[test]
  fn an_inline_edge_of_zero_percent_is_empty() {
    for (css, empty) in [
      (".span { padding: 0px; margin: 0px }", true),
      (".span { padding: 0%; margin: 0% }", true),
      (".span { padding: 1% }", false),
      (".span { margin: 1% }", false),
    ] {
      let tree = render_tree(
        block([Node::container([]).with_class_name("span"), span("a")]),
        css,
      );
      let children: Vec<_> = tree.root().children().collect();

      assert_eq!(inline_box_edges_empty(children[0]), (empty, empty), "{css}");
    }
  }

  #[test]
  fn a_decorated_inline_box_creates_a_box_fragment() {
    let tree = render_tree(
      block([
        span("a").with_class_name("span padded"),
        span("b").with_class_name("span positioned"),
        span("c").with_class_name("span painted"),
        span("d"),
        span("e").with_class_name("span unpainted"),
      ]),
      ".padded { padding-left: 1px } .positioned { position: relative } \
        .painted { background-color: red } .unpainted { background-image: none }",
    );

    let items = InlineNode::new(tree.root()).collect_inlines().items;
    let open_tags: Vec<_> = items
      .iter()
      .filter(|item| item.item_type == InlineItemType::OpenTag)
      .map(|item| item.should_create_box_fragment)
      .collect();

    assert_eq!(open_tags, [true, true, true, false, false]);
  }

  /// Blink's `LayoutOutsideListMarker` is an opaque `kListMarker` item ahead of the content.
  #[test]
  fn an_outside_marker_is_a_list_marker_item() {
    let list = Node::container([Node::text(" a").with_class_name("item")]).with_class_name("list");
    let tree = render_tree(list, "");
    let (text, items) = collect(tree.root().child(0));

    assert_eq!(text, "a");
    assert_eq!(items[0], (ListMarker, String::new()));
  }

  /// Blink's `LayoutInsideListMarker` is an inline box, and a symbol's text paints as a shape.
  #[test]
  fn an_inside_marker_is_an_inline_box() {
    let list = Node::container([Node::text("a").with_class_name("item")]).with_class_name("list");
    let tree = render_tree(list, ".list { list-style-position: inside }");
    let item = tree.root().child(0);
    let data = InlineNode::new(item).collect_inlines();
    let items = &data.items;
    let types: Vec<_> = items.iter().map(|item| item.item_type).collect();

    assert_eq!(&*data.text_content, "\u{2022}a");
    assert_eq!(types, [OpenTag, Text, CloseTag, Text]);
    assert!(items[1].is_symbol_marker());
    assert!(!items[3].is_symbol_marker());
  }

  /// Blink's `LayoutOutsideListMarker` lays its text out itself, and a symbol's paints as a shape.
  #[test]
  fn an_outside_marker_text_is_a_symbol_marker() {
    let list = Node::container([Node::text("a").with_class_name("item")]).with_class_name("list");
    let tree = render_tree(list, "");
    let item = tree.root().child(0);
    let marker = item.marker().expect("marker");
    let data = InlineNode::new(marker).collect_inlines();

    assert_eq!(&*data.text_content, "\u{2022}");
    assert!(data.items[0].is_symbol_marker());
  }

  /// Blink's `InlineNodeForTest`: items appended as they are, without collapsing.
  struct TestNode<'c> {
    block: BoxRef<'c>,
    data: InlineNodeData<'c>,
  }

  impl<'c> TestNode<'c> {
    fn new(block: BoxRef<'c>) -> Self {
      Self {
        block,
        data: InlineNodeData::default(),
      }
    }

    fn append(&mut self, text: &str) {
      let start = self.data.text_content.len();

      self.data.text_content = format!("{}{text}", self.data.text_content).into();
      self.data.items.push(InlineItem::new(
        Text,
        start,
        self.data.text_content.len(),
        Some(LayoutObject::Text(self.block)),
      ));
    }

    fn append_control(&mut self, character: char) {
      let start = self.data.text_content.len();

      self.data.text_content = format!("{}{character}", self.data.text_content).into();
      self.data.items.push(InlineItem::new(
        BidiControl,
        start,
        self.data.text_content.len(),
        None,
      ));
    }

    /// Each item's offsets and direction once segmented.
    fn segment_text(mut self) -> Vec<(usize, usize, TextDirection)> {
      self.data.is_bidi_enabled = true;
      InlineNode::new(self.block).segment_text(&mut self.data);

      self
        .data
        .items
        .iter()
        .map(|item| (item.start_offset(), item.end_offset(), item.direction()))
        .collect()
    }
  }

  const HEBREW: &str = "\u{05E2}\u{05D1}\u{05E8}\u{05D9}\u{05EA}";

  #[test]
  fn segment_ascii() {
    let tree = render_tree(block([]), "");
    let mut node = TestNode::new(tree.root());

    node.append("Hello");

    assert_eq!(node.segment_text(), [(0, 5, Ltr)]);
  }

  #[test]
  fn segment_hebrew() {
    let tree = render_tree(block([]), "");
    let mut node = TestNode::new(tree.root());

    node.append(HEBREW);

    assert_eq!(node.segment_text(), [(0, 10, Rtl)]);
  }

  #[test]
  fn segment_split_1_to_2() {
    let tree = render_tree(block([]), "");
    let mut node = TestNode::new(tree.root());

    node.append(&format!("Hello {HEBREW}"));

    assert_eq!(node.segment_text(), [(0, 6, Ltr), (6, 16, Rtl)]);
  }

  #[test]
  fn segment_split_3_to_4() {
    let tree = render_tree(block([]), "");
    let mut node = TestNode::new(tree.root());

    node.append("Hel");
    node.append("lo \u{05E2}");
    node.append("\u{05D1}\u{05E8}\u{05D9}\u{05EA}");

    assert_eq!(
      node.segment_text(),
      [(0, 3, Ltr), (3, 6, Ltr), (6, 8, Rtl), (8, 16, Rtl)]
    );
  }

  #[test]
  fn segment_bidi_override() {
    let tree = render_tree(block([]), "");
    let mut node = TestNode::new(tree.root());

    node.append("Hello ");
    node.append_control('\u{202E}');
    node.append("ABC");
    node.append_control('\u{202C}');

    assert_eq!(
      node.segment_text(),
      [(0, 6, Ltr), (6, 9, Rtl), (9, 12, Rtl), (12, 15, Ltr)]
    );
  }

  #[test]
  fn segment_bidi_isolate() {
    let tree = render_tree(block([]), "");
    let mut node = TestNode::new(tree.root());

    node.append("Hello ");
    node.append_control('\u{2067}');
    node.append(&format!("{HEBREW} "));
    node.append_control('\u{2066}');
    node.append("A");
    node.append_control('\u{2069}');
    node.append(HEBREW);
    node.append_control('\u{2069}');
    node.append(" World");

    assert_eq!(
      node.segment_text(),
      [
        (0, 6, Ltr),
        (6, 9, Ltr),
        (9, 20, Rtl),
        (20, 23, Rtl),
        (23, 24, Ltr),
        (24, 27, Rtl),
        (27, 37, Rtl),
        (37, 40, Ltr),
        (40, 46, Ltr),
      ]
    );
  }

  /// Floats and out-of-flow boxes resolve as U+FFFC, so they take the level around them.
  #[test]
  fn segment_bidi_with_out_of_flow() {
    let tree = render_tree(
      block([span(HEBREW), block([]).with_class_name("abs"), span(HEBREW)]),
      ".block { direction: rtl }",
    );
    let node = InlineNode::new(anonymous_block(tree.root()));
    let mut data = node.collect_inlines();

    node.segment_text(&mut data);

    let out_of_flow = data
      .items
      .iter()
      .find(|item| item.item_type == OutOfFlowPositioned)
      .expect("an out-of-flow item");

    assert_eq!(out_of_flow.bidi_level(), 1);
    assert_eq!(data.base_direction, Rtl);
  }

  #[test]
  fn segment_ranges() {
    let tree = render_tree(block([span("\u{306F}orange\u{304C}"), span("text")]), "");
    let node = InlineNode::new(tree.root());
    let mut data = node.collect_inlines();

    node.segment_text(&mut data);

    let segments = data.segments.as_ref().expect("several segments");
    let second = data
      .items
      .iter()
      .rposition(|item| item.item_type == OpenTag)
      .expect("the second span");
    let ends = |start, end, item_index| -> Vec<usize> {
      segments
        .ranges(start, end, item_index)
        .map(|range| range.end)
        .collect()
    };

    assert_eq!(&*data.text_content, "\u{306F}orange\u{304C}text");
    assert_eq!(ends(0, 16, 1), [3, 9, 12, 16]);
    assert_eq!(ends(0, 3, 1), [3]);
    assert_eq!(ends(4, 6, 1), [6]);
    assert_eq!(ends(9, 12, 1), [12]);
    assert_eq!(ends(0, 12, 1), [3, 9, 12]);
    assert_eq!(ends(4, 12, 1), [9, 12]);
    assert_eq!(ends(4, 14, 1), [9, 12, 14]);
    assert_eq!(ends(9, 14, 1), [12, 14]);
    assert_eq!(ends(12, 13, second), [13]);
    assert_eq!(ends(12, 14, second), [14]);
    assert_eq!(ends(13, 16, second), [16]);
  }

  /// Each text item's shaped width.
  fn shaped_widths(boxes: &Boxes) -> Vec<f32> {
    let data = InlineNode::new(boxes.root()).prepare_layout();

    data
      .items
      .iter()
      .filter(|item| item.item_type == Text && item.length() > 0)
      .map(|item| {
        let shape_result = item.shape_result.as_ref().expect("a shaped text item");

        assert_eq!(shape_result.range, item.start_offset()..item.end_offset());

        shape_result.width()
      })
      .collect()
  }

  /// Adjacent items shape as one text, so kerning across them survives the split.
  #[test]
  fn adjacent_items_shape_together() {
    let whole = shaped_widths(&render_tree(block([span("AVAV")]), ""));
    let split = shaped_widths(&render_tree(block([span("AV"), span("AV")]), ""));

    assert_eq!(whole.len(), 1);
    assert_eq!(split.len(), 2);
    assert!((split.iter().sum::<f32>() - whole[0]).abs() < 1e-3);
  }

  /// css-text-3 §7.3: padding at a box's edge breaks shaping there.
  #[test]
  fn padding_breaks_shaping() {
    let together = shaped_widths(&render_tree(block([span("AV"), span("AV")]), ""));
    let apart = shaped_widths(&render_tree(
      block([span("AV"), span("AV").with_class_name("padded")]),
      ".padded { padding-left: 1px }",
    ));

    // The kerning between "V" and "A" widens or narrows the first item.
    assert!((together[0] - apart[0]).abs() > 1e-3);
  }

  #[test]
  fn letter_spacing_widens_every_character() {
    let plain = shaped_widths(&render_tree(block([span("abc")]), ""));
    let spaced = shaped_widths(&render_tree(
      block([span("abc")]),
      ".span { letter-spacing: 2px }",
    ));

    assert!((spaced[0] - plain[0] - 6.0).abs() < 1e-3);
  }

  /// Blink paints a symbol marker as a shape, so its text shapes as spaces of the symbol's width.
  #[test]
  fn a_symbol_marker_shapes_to_its_symbol_width() {
    let list = Node::container([Node::text("a").with_class_name("item")]).with_class_name("list");
    let tree = render_tree(
      list,
      ".list { list-style-position: inside; font: 16px Geist }",
    );
    let item = tree.root().child(0);
    let data = InlineNode::new(item).prepare_layout();
    let marker = data
      .items
      .iter()
      .find(|item| item.is_symbol_marker())
      .expect("a symbol marker");
    let width = marker.shape_result.as_ref().expect("shaped").width();

    // Blink's `(ascent * 2 / 3 + 1) / 2 + 2`, with Geist's 16px ascent rounding to 16.
    assert_eq!(width, 7.0);
  }

  /// Blink's `RelativeSymbolMarkerRect` of the marker's text, from its start on its baseline.
  #[test]
  fn symbol_markers_sit_on_the_baseline() {
    let symbol_marker = |list_style_type: &str| {
      let list = Node::container([Node::text("a").with_class_name("item")]).with_class_name("list");
      let tree = render_tree(
        list,
        &format!(".list {{ list-style: inside {list_style_type}; font: 16px Geist }}"),
      );
      let item = tree.root().child(0);
      let marker = item.marker().expect("marker");
      let content = marker.child(0);

      SymbolMarker::of(&content.context).expect("a symbol marker")
    };
    let disc = symbol_marker("disc");
    let disclosure = symbol_marker("disclosure-closed");

    // Geist's 16px ascent rounds to 16: `(16 * 2 / 3 + 1) / 2` wide, `3 * (16 - 10) / 2` down.
    assert_eq!(disc.shape, SymbolShape::Disc);
    assert_eq!((disc.offset.x, disc.offset.y, disc.side), (1.0, -7.0, 5.0));
    // `DisclosureSymbolSize` is 0.66em, its bottom on the baseline.
    assert_eq!(
      disclosure.shape,
      SymbolShape::Disclosure(DisclosureOrientation::Right)
    );
    assert_eq!(disclosure.offset.y, -disclosure.side);
    assert!((disclosure.side - 10.56).abs() < 0.02);
  }

  /// Items of one bidi level shape in that direction.
  #[test]
  fn right_to_left_items_shape_right_to_left() {
    let tree = render_tree(block([span(&format!("abc {HEBREW}"))]), "");
    let data = InlineNode::new(tree.root()).prepare_layout();
    let directions: Vec<_> = data
      .items
      .iter()
      .filter_map(|item| item.shape_result.as_ref())
      .map(|shape_result| shape_result.is_rtl())
      .collect();

    assert_eq!(directions, [false, true]);
  }
}

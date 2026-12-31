//! Blink's [`BlockNode`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/block_node.cc),
//! without `contain: size` or scrollbars.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

use std::{mem::take, rc::Rc};

use crate::{
  form_control::is_drop_down_select,
  geometry::{AvailableSpace, ComputedLayout, Point, Size},
  layout::{
    alignment::Alignment,
    block::{BlockLayoutAlgorithm, block_min_max_sizes},
    constraint_space::{AutoSizeBehavior, CacheSlot, ConstraintSpace},
    flex::FlexLayoutAlgorithm,
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    grid::GridLayoutAlgorithm,
    inline::{
      InlineContent, atomic_inline::BoxAtomicInline, inline_layout_algorithm::LineBoxFragment,
      inline_node::InlineNode, inline_node_data::InlineNodeData,
    },
    layout_cache::MinMaxKey,
    layout_result::{
      CellPlacement, FragmentContent, LayoutResult, LayoutStatus, OutOfFlowCandidate, PlacedChild,
      StaticPosition,
    },
    layout_style::LayoutLength,
    length_utils::{LengthResolver, NaturalSize, ReplacedSizeMode, default_natural_size},
    logical_rect::LogicalSize,
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult, SizeType},
    out_of_flow::{ContainingBlock, ContainingBlockClaims, OutOfFlowLayoutPart},
    table::TableLayoutAlgorithm,
    text_control::TextControlBox,
    tree::{BoxFlags, BoxFragment, BoxId, LayoutTree, NodeOrigin},
    widget::default_checkable_size,
  },
  layout_unit::LayoutUnit,
  style::{ContainerType, Display, JustifyContent},
};
#[cfg(feature = "fragmentation")]
use crate::{
  layout::{
    block_break_token::BlockBreakToken,
    box_fragment_builder::BoxFragmentBuilder,
    fragmentation_utils::{FragmentationChild, fragment_index},
    out_of_flow::StitchedSize,
    tree::FragmentBreak,
  },
  style::{FlexDirection, FlexWrap, Overflow},
};

/// Which algorithm lays a box out, as Blink's `DetermineAlgorithmAndRun` picks it.
enum Algorithm {
  Hidden,
  Table,
  Flex,
  Grid,
  Replaced,
  Block,
}

impl<'r> LayoutTree<'r> {
  /// Blink's `BlockNode::Layout`: the box `node` laid out in `space`, or the layout it kept for it.
  pub(crate) fn layout(&mut self, node: BoxId, space: &ConstraintSpace) -> Rc<LayoutResult> {
    self.layout_fragment(node, space, &FragmentationLayoutInput::default())
  }

  /// [`Self::layout`] resuming the box as `input` says.
  pub(crate) fn layout_fragment(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> Rc<LayoutResult> {
    if !self.begin_layout_call() {
      return Rc::new(LayoutResult::new(LogicalSize::default()));
    }
    // Count the boxes layout actually enters, including anonymous table sections, rows and cells.
    #[cfg(target_family = "wasm")]
    if self.at_depth_limit() {
      return Rc::new(LayoutResult::new(LogicalSize::default()));
    }
    if let Some(result) = self.node_state_mut(node).cache.get(space, input) {
      return result;
    }
    self.running.push(node);
    let mut result = self.run_algorithm(node, space, input);
    result.is_line_clamp_clipped_float = space.is_line_clamp_clipped_float;
    result.is_hidden_due_to_layout = space.is_hidden_due_to_layout;
    let result = Rc::new(result);
    self.running.pop();

    if result.status == LayoutStatus::Success {
      self.node_state_mut(node).cache.store(space, input, &result);
      #[cfg(feature = "fragmentation")]
      if space.cache_slot == CacheSlot::Measure {
        self.note_measured(node);
        self.release_unplaced_batch();
      }
    }
    result
  }

  /// The height a flex or grid item takes when neither its size nor its limits need its children.
  pub(super) fn definite_item_block_size(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
  ) -> Option<LayoutUnit> {
    let style = self.layout_style(node);
    if !matches!(self.algorithm(node), Algorithm::Grid | Algorithm::Flex)
      || style.block_limits_depend_on_content()
    {
      return None;
    }
    let resolver = LengthResolver::new(space, style);
    let inline = style
      .aspect_ratio
      .map(|_| resolver.inline_size_for_fragment(&mut |ty| self.min_max_sizes(node, space, ty)));
    resolver.initial_block_size_for_fragment(None, inline)
  }

  /// A measure of `node` that gives the box the border box `space` lays it out at, which serves a
  /// layout whose fragments nothing places, as Blink's `CachedLayoutResult` serves a first layout
  /// from the measures.
  pub(crate) fn measure_for_layout(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
  ) -> Option<Rc<LayoutResult>> {
    if space.table_part.is_some() {
      return None;
    }

    let measure_space = ConstraintSpace {
      cache_slot: CacheSlot::Measure,
      ..space.clone()
    };
    let measures = self
      .node_state(node)
      .cache
      .measures_sized_apart(&measure_space);

    measures
      .into_iter()
      .find(|(cached, result)| self.size_matches(node, cached, result, &measure_space))
      .map(|(_, result)| result)
  }

  /// Blink's `CalculateSizeBasedLayoutCacheStatus` returning `kHit`: whether `space` gives `node`
  /// the border box and padding `result` has from `cached`.
  ///
  /// Approximate: the %-block-size dependence comes from the styles of the box and its children,
  /// where Blink records it on the fragments they laid out, so a child that lays out no fragment
  /// can make a box miss where Blink hits.
  fn size_matches(
    &mut self,
    node: BoxId,
    cached: &ConstraintSpace,
    result: &LayoutResult,
    space: &ConstraintSpace,
  ) -> bool {
    let algorithm = self.algorithm(node);

    if matches!(algorithm, Algorithm::Hidden)
      || cached.available_inline_size.is_none() != space.available_inline_size.is_none()
    {
      return false;
    }

    let style = self.layout_style(node);
    let resolver = LengthResolver::new(space, style);
    let cached_resolver = LengthResolver::new(cached, style);

    if resolver.border_padding != cached_resolver.border_padding {
      return false;
    }

    let inline_size = resolver
      .inline_size_for_fragment(&mut |size_type| self.min_max_sizes(node, space, size_type));

    if inline_size != result.size.inline_size {
      return false;
    }

    let render_node = self.layout_box(node);
    let depends_on_percentage_block_size = render_node.depends_on_percentage_block_size(style);
    let percentage_block_size_changed =
      cached.percentage_resolution_block_size != space.percentage_resolution_block_size;

    // A table's block size is known only after layout, so it hits only on equal constraints.
    if matches!(algorithm, Algorithm::Table) {
      return space.are_block_size_constraints_equal(cached)
        && !space.block_size_may_change(cached, style, depends_on_percentage_block_size);
    }

    let is_flex_or_grid = matches!(algorithm, Algorithm::Flex | Algorithm::Grid);
    let initial_block_size = resolver.initial_block_size_for_fragment(None, Some(inline_size));
    let block_size = if initial_block_size.is_some() {
      initial_block_size
    } else {
      #[cfg(feature = "fragmentation")]
      if !result.break_info.is_first_for_node || result.break_info.break_token.is_some() {
        return false;
      }
      // Flex and grid items can size against the final block size of a box that stretched or had a
      // fixed one, or resolve the %-block-size, so its intrinsic block size no longer predicts it.
      if is_flex_or_grid
        && (cached.is_fixed_block_size
          || (cached.is_block_auto_behavior_stretch() && style.size.height.is_auto())
          || (depends_on_percentage_block_size && percentage_block_size_changed))
      {
        return false;
      }
      resolver.block_size_for_fragment(Some(result.intrinsic_block_size), Some(inline_size))
    };

    if block_size != Some(result.size.block_size) {
      return false;
    }

    let has_dependent_descendant =
      render_node.has_descendant_that_depends_on_percentage_block_size();
    let was_initial_block_size_indefinite = cached_resolver
      .initial_block_size_for_fragment(None, Some(result.size.inline_size))
      .is_none();
    let is_initial_block_size_indefinite = initial_block_size.is_none();

    if (was_initial_block_size_indefinite != is_initial_block_size_indefinite
      && (is_flex_or_grid || has_dependent_descendant))
      || (has_dependent_descendant
        && is_initial_block_size_indefinite
        && depends_on_percentage_block_size
        && percentage_block_size_changed)
    {
      return false;
    }

    let (baseline, cached_baseline) = (
      space.table_cell_alignment_baseline,
      cached.table_cell_alignment_baseline,
    );

    !space.is_table_cell
      || Alignment::of_table_cell_content(&render_node.context.style).is_some()
      || baseline == cached_baseline
      || (cached_baseline.is_none() && baseline.is_some() && baseline == result.first_baseline)
  }

  /// Blink's `DetermineAlgorithmAndRun`.
  fn run_algorithm(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> LayoutResult {
    if let Some(table_part) = &space.table_part {
      return table_part.lay_out(self, space, input);
    }

    match self.algorithm(node) {
      Algorithm::Hidden => LayoutResult::new(LogicalSize::default()),
      Algorithm::Table => TableLayoutAlgorithm::lay_out(self, node, space, input),
      Algorithm::Flex => FlexLayoutAlgorithm::lay_out(self, node, space, input),
      Algorithm::Grid => GridLayoutAlgorithm::lay_out(self, node, space, input),
      Algorithm::Replaced => self.lay_out_replaced(node, space),
      Algorithm::Block => BlockLayoutAlgorithm::lay_out(self, node, space, input),
    }
  }

  /// Whether laying `node` out again rereads its ended `child`, a flex or grid item or caption.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn relays_out_ended_child(&self, node: BoxId, child: BoxId) -> bool {
    match self.algorithm(node) {
      Algorithm::Flex | Algorithm::Grid => true,
      Algorithm::Table => self.layout_style(child).display == Display::TableCaption,
      Algorithm::Hidden | Algorithm::Replaced | Algorithm::Block => false,
    }
  }

  /// Whether laying `node` out again also rereads the content of an ended item: a single-line
  /// column flexbox resumes each item from its break token, while a row flexbox or a grid lays the
  /// items of a line or track out again together.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn relays_out_ended_descendants(&self, node: BoxId) -> bool {
    let style = self.layout_style(node);

    match self.algorithm(node) {
      Algorithm::Flex => {
        !matches!(
          style.flex_direction,
          FlexDirection::Column | FlexDirection::ColumnReverse
        ) || style.flex_wrap != FlexWrap::NoWrap
      }
      Algorithm::Grid => true,
      Algorithm::Table | Algorithm::Hidden | Algorithm::Replaced | Algorithm::Block => false,
    }
  }

  fn algorithm(&self, node: BoxId) -> Algorithm {
    let style = self.layout_style(node);

    match style.display {
      Display::None => Algorithm::Hidden,
      display if display.is_table() => Algorithm::Table,
      // An inline replaced box among blocks lays out in the anonymous block CSS 2.2 §9.2.1.1 wraps
      // it in.
      _ if self.has_inline_children(node) => Algorithm::Block,
      _ if style.is_replaced => Algorithm::Replaced,
      display if display.is_flex() => Algorithm::Flex,
      display if display.is_grid() => Algorithm::Grid,
      _ => Algorithm::Block,
    }
  }

  /// Blink's `BlockNode::ComputeMinMaxSizes`: the min-content and max-content border-box inline
  /// sizes of `node`'s content in `space`.
  pub(crate) fn min_max_sizes(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    size_type: SizeType,
  ) -> MinMaxSizesResult {
    if !self.begin_layout_call() {
      return MinMaxSizesResult::default();
    }
    let key = (MinMaxKey::of(space), size_type);

    if let Some(sizes) = self.node_state_mut(node).cache.min_max_sizes(&key) {
      return sizes;
    }

    let sizes = self.compute_min_max_sizes(node, space, size_type);

    self
      .node_state_mut(node)
      .cache
      .store_min_max_sizes(key, sizes);
    #[cfg(feature = "fragmentation")]
    {
      self.note_measured(node);
      self.release_unplaced_batch();
    }
    sizes
  }

  pub(super) fn compute_min_max_sizes(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    size_type: SizeType,
  ) -> MinMaxSizesResult {
    let algorithm = self.algorithm(node);
    let style = self.layout_style(node);
    let resolver = LengthResolver::new(space, style);
    let depends_on_block_constraints = style
      .block_lengths()
      .into_iter()
      .any(LayoutLength::has_percent_or_stretch)
      || (style.size.height.is_auto() && space.is_block_auto_behavior_stretch());

    let border_padding = resolver.border_padding.inline_sum();

    if matches!(algorithm, Algorithm::Hidden) {
      return MinMaxSizesResult::default();
    }
    if matches!(algorithm, Algorithm::Replaced) {
      // Size containment treats a replaced element as having no natural size.
      let inline_size = if style.contains_inline_size() {
        border_padding
      } else {
        let space = ConstraintSpace {
          available_inline_size: None,
          ..space.clone()
        };

        LengthResolver::new(&space, style)
          .replaced_size(
            self.natural_size(node),
            ReplacedSizeMode::IgnoreInlineLengths,
          )
          .inline_size
      };

      return MinMaxSizesResult::new(MinMaxSizes::both(inline_size), depends_on_block_constraints);
    }

    // An aspect ratio and a definite block size give the inline size.
    let initial_block_size = resolver.initial_block_size_for_fragment(None, None);

    if let (Some(aspect_ratio), Some(block_size), SizeType::Content) =
      (resolver.aspect_ratio(), initial_block_size, size_type)
    {
      let inline_size = aspect_ratio.inline_size(block_size);

      return MinMaxSizesResult {
        sizes: MinMaxSizes::both(inline_size),
        depends_on_block_constraints,
        applied_aspect_ratio: true,
      };
    }

    let render_node = self.layout_box(node);

    // Blink's `CalculateMinMaxSizesIgnoringChildren`: a text control takes the size its attributes
    // give, and an inline-size-contained box no inline size from its content. A grid sizes its
    // explicit columns without its items in its own algorithm.
    let own_size = if let Some(size) = default_checkable_size(&render_node.context) {
      Some((size, false))
    } else if let Some(TextControlBox::Host(control)) = render_node.text_control {
      Some((control.default_inline_size(&render_node.context), false))
    } else if style.contains_inline_size() && !matches!(algorithm, Algorithm::Grid) {
      Some((LayoutUnit::ZERO, depends_on_block_constraints))
    } else {
      None
    };

    if let Some((size, depends_on_block_constraints)) = own_size {
      return MinMaxSizesResult::new(
        MinMaxSizes::both(size + border_padding),
        depends_on_block_constraints,
      );
    }

    let input = FragmentationLayoutInput::default();
    #[cfg(target_family = "wasm")]
    {
      if self.at_depth_limit() {
        return MinMaxSizesResult::default();
      }
      self.sizing_depth += 1;
    }
    let mut result = match algorithm {
      Algorithm::Flex => {
        FlexLayoutAlgorithm::new(LayoutFrame::new(self, node, space, &input), true)
          .compute_min_max_sizes(size_type == SizeType::MinIntrinsic)
      }
      Algorithm::Grid => {
        GridLayoutAlgorithm::new(LayoutFrame::new(self, node, space, &input), None)
          .compute_min_max_sizes(size_type == SizeType::MinIntrinsic)
      }
      Algorithm::Table => TableLayoutAlgorithm::new(LayoutFrame::new(self, node, space, &input))
        .map(TableLayoutAlgorithm::compute_min_max_sizes)
        .unwrap_or_default(),
      _ if self.has_inline_children(node) => {
        let items_data = self.inline_node_data(node);
        let content_block_size = initial_block_size.map(|block_size| {
          (block_size - resolver.border_padding.block_sum()).clamp_negative_to_zero()
        });
        let available_height = content_block_size
          .or(
            space
              .percentage_resolution_block_size
              .filter(|_| self.is_anonymous(node)),
          )
          .map_or(AvailableSpace::MaxContent, |height| {
            AvailableSpace::Definite(height.to_float())
          });
        let mut atomic_inline = BoxAtomicInline::new(
          self,
          Size {
            width: AvailableSpace::MaxContent,
            height: available_height,
          },
        );
        let sizes =
          InlineNode::new(render_node).compute_min_max_sizes(&items_data, &mut atomic_inline);

        MinMaxSizesResult::new(sizes + border_padding, false)
      }
      _ => block_min_max_sizes(self, node, space),
    };
    #[cfg(target_family = "wasm")]
    {
      self.sizing_depth -= 1;
    }

    // Blink's `MenuListIntrinsicInlineSize` sizes a drop-down box ignoring its children, its
    // min-content as wide as its max-content.
    if render_node.node.as_ref().is_some_and(is_drop_down_select) {
      result.sizes.min_size = result.sizes.max_size;
    }

    // A block size the aspect ratio gives keeps to the min and max block sizes.
    // https://drafts.csswg.org/css-sizing-4/#aspect-ratio
    if initial_block_size.is_none()
      && let Some(min_max) = resolver.min_max_inline_sizes_from_aspect_ratio()
    {
      result.sizes.min_size = min_max.clamp_size_to_min_and_max(result.sizes.min_size);
      result.sizes.max_size = min_max.clamp_size_to_min_and_max(result.sizes.max_size);
    }

    // The sizes depend on the percentage block size the box resolves against or passes through.
    result.depends_on_block_constraints = (depends_on_block_constraints || self.is_anonymous(node))
      && (result.depends_on_block_constraints || style.aspect_ratio.is_some());
    result
  }

  /// Blink's `ComputeMinAndMaxContentContribution`: `node`'s border-box inline size at min-content
  /// and max-content, its own sizes applied.
  pub(crate) fn min_and_max_content_contribution(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
  ) -> MinMaxSizesResult {
    let style = self.layout_style(node);
    let resolver = LengthResolver::new(space, style);

    if matches!(self.algorithm(node), Algorithm::Replaced) {
      return resolver.min_and_max_content_contribution_for_replaced(self.natural_size(node));
    }

    resolver
      .min_and_max_content_contribution(&mut |size_type| self.min_max_sizes(node, space, size_type))
  }

  /// The replaced content `node` lays out, sized in device pixels.
  pub(crate) fn natural_size(&self, node: BoxId) -> NaturalSize {
    let render_node = self.layout_box(node);
    let natural = render_node
      .node
      .as_ref()
      .map(|source| source.natural_size(&render_node.context))
      .unwrap_or_default();
    let style = self.layout_style(node);

    NaturalSize {
      aspect_ratio: if style.aspect_ratio_auto {
        natural.aspect_ratio.or(style.aspect_ratio)
      } else {
        style.aspect_ratio.or(natural.aspect_ratio)
      },
      default_size: default_natural_size(render_node.context.zoom()),
      ..natural
    }
  }

  /// Blink's `LayoutReplaced` sizing a replaced box in `space`.
  #[inline(never)]
  fn lay_out_replaced(&mut self, node: BoxId, space: &ConstraintSpace) -> LayoutResult {
    let style = self.layout_style(node);
    let size = LengthResolver::new(space, style)
      .replaced_size(self.natural_size(node), ReplacedSizeMode::Normal);

    LayoutResult {
      bfc_line_offset: space.bfc_offset.line_offset,
      bfc_block_offset: Some(space.bfc_offset.block_offset),
      ..LayoutResult::of_box(size, style, space)
    }
  }

  /// Blink's `IsReplaced`: whether `node` lays out as replaced content.
  pub(crate) fn is_replaced(&self, node: BoxId) -> bool {
    matches!(self.algorithm(node), Algorithm::Replaced)
  }

  /// Blink's `CreatesNewFormattingContext`.
  pub(crate) fn creates_new_formatting_context(&self, node: BoxId) -> bool {
    let style = self.layout_style(node);

    self.is_table(node)
      || self.layout_box(node).flags.contains(BoxFlags::ROOT_ELEMENT)
      || style.is_replaced
      || style.is_floating()
      || style.is_out_of_flow()
      || style.is_scroll_container()
      || style.applies_layout_containment()
      || style.container_type != ContainerType::Normal
      || self.layout_box(node).context.style.line_clamp().is_some()
      // https://drafts.csswg.org/css-align/#distribution-block
      || style.align_content != JustifyContent::Normal
      || !matches!(
        style.display,
        Display::Block | Display::ListItem | Display::Inline
      )
  }

  /// What setting up `node`'s space for fragmentation reads off it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn fragmentation_child(&self, node: BoxId) -> FragmentationChild<'_> {
    FragmentationChild {
      is_monolithic: self.is_monolithic(node),
      page_name: Some(&self.layout_style(node).breaks.page),
    }
  }

  /// Blink's `LayoutBox::IsMonolithic` when printing.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn is_monolithic(&self, node: BoxId) -> bool {
    let layout_box = self.layout_box(node);
    let style = layout_box.layout_style();

    style.is_replaced
      || (layout_box.flags.contains(BoxFlags::ATOMIC_INLINE)
        && style.display.is_inline_level()
        && !style.is_floating())
      || layout_box.context.style.line_clamp().is_some()
  }

  /// Blink's `BlockNode::HasNonVisibleBlockOverflow` in a horizontal writing mode. The root
  /// element's overflow applies to the viewport, as Blink's `RespectsCSSOverflow` has it.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn has_non_visible_block_overflow(&self, node: BoxId) -> bool {
    self.layout_style(node).overflow.y != Overflow::Visible
      && !self.layout_box(node).flags.contains(BoxFlags::ROOT_ELEMENT)
  }

  /// Whether `node` lays inline content out: its children form an inline formatting context, or
  /// it is a childless text or inline box laid out as a block.
  pub(crate) fn has_inline_children(&self, node: BoxId) -> bool {
    let layout_box = self.layout_box(node);

    // A replaced atomic inline lays out as itself, not as the block wrapping one.
    layout_box.should_create_inline_layout()
      || (layout_box.layout_children().is_empty()
        && !(self.layout_style(node).is_replaced
          && (layout_box.flags.contains(BoxFlags::ATOMIC_INLINE) || node == BoxId::ROOT))
        && layout_box.measures_as_inline_content())
  }

  /// Whether `node` is an anonymous box, which passes its parent's percentage block size through.
  pub(crate) fn is_anonymous(&self, node: BoxId) -> bool {
    self.layout_box(node).origin == NodeOrigin::Anonymous
  }

  pub(crate) fn is_table(&self, node: BoxId) -> bool {
    self.layout_style(node).display.is_table()
  }

  /// Commits a page or root and the descendants its layout selected.
  pub(crate) fn place_child(
    &mut self,
    node: BoxId,
    fragment_index: usize,
    container_fragment_index: usize,
    location: Point<LayoutUnit>,
    result: &LayoutResult,
  ) {
    self.commit_fragment(
      node,
      fragment_index,
      container_fragment_index,
      location,
      result,
      result.is_repeated(),
    );
  }

  pub(crate) fn commit_fragment(
    &mut self,
    node: BoxId,
    fragment_index: usize,
    #[cfg_attr(not(feature = "fragmentation"), allow(unused_variables))]
    container_fragment_index: usize,
    location: Point<LayoutUnit>,
    result: &LayoutResult,
    repeated: bool,
  ) {
    let display = self.layout_style(node).display;
    if display == Display::None {
      self.hide(node);
      return;
    }
    if display.is_flex() || display.is_grid() {
      for &child in self.child_nodes(node) {
        if self.layout_style(child).display == Display::None {
          self.hide(child);
        }
      }
    }
    if matches!(result.content, Some(FragmentContent::Table(_)))
      && let Some(structure) = self.table_structure(node)
    {
      for &column in &structure.columns {
        self.hide(column);
      }
    }
    self.set_fragment(
      node,
      fragment_index,
      BoxFragment {
        content: match &result.content {
          Some(FragmentContent::Row(_)) => None,
          other => other.clone(),
        },
        layout: result.computed_layout(location),
        is_line_clamp_clipped_float: result.is_line_clamp_clipped_float,
        is_hidden_due_to_layout: result.is_hidden_due_to_layout,
        #[cfg(feature = "fragmentation")]
        container_fragment_index,
        #[cfg(feature = "fragmentation")]
        break_token: result
          .break_info
          .break_token
          .as_deref()
          .map(FragmentBreak::from),
        is_repeated: repeated && !self.running.is_empty(),
      },
    );
    self.running.push(node);
    if let Some(FragmentContent::Row(lines)) = &result.content {
      for placement in &lines.cells {
        let cell = match placement {
          CellPlacement::Line(line) => line,
          CellPlacement::Boxes(child) => {
            self.commit_child(node, fragment_index, repeated, child);
            continue;
          }
        };
        let index = if repeated {
          self.output(cell.node).fragments.len()
        } else {
          0
        };
        self.set_fragment(
          cell.node,
          index,
          BoxFragment {
            layout: lines.layout(self, cell),
            content: cell.items.clone().map(FragmentContent::Inline),
            is_line_clamp_clipped_float: false,
            is_hidden_due_to_layout: false,
            #[cfg(feature = "fragmentation")]
            container_fragment_index: fragment_index,
            #[cfg(feature = "fragmentation")]
            break_token: None,
            is_repeated: repeated,
          },
        );
        #[cfg(feature = "fragmentation")]
        {
          if !repeated {
            self.note_end(cell.node, true);
          }
          if cell.items.is_some() {
            self.log_items(cell.node, index);
          }
        }
      }
    }
    for child in &result.children {
      self.commit_child(node, fragment_index, repeated, child);
    }
    self.running.pop();
    #[cfg(feature = "fragmentation")]
    {
      let ends = result.break_info.break_token.is_none();

      if !repeated || result.is_repeated() {
        self.note_end(node, ends);
      }
      if matches!(result.content, Some(FragmentContent::Inline(_))) {
        self.log_items(node, fragment_index);
      }
    }
  }

  fn commit_child(
    &mut self,
    node: BoxId,
    fragment_index: usize,
    repeated: bool,
    child: &PlacedChild,
  ) {
    let index = if repeated {
      self.output(child.node).fragments.len()
    } else {
      child.fragment_index
    };
    #[cfg(feature = "fragmentation")]
    if child
      .result
      .break_info
      .break_token
      .as_ref()
      .is_some_and(|token| token.is_repeated)
      && !child.result.is_repeated()
    {
      self
        .repeated_roots
        .insert(child.node, Rc::clone(&child.result));
    }
    self.commit_fragment(
      child.node,
      index,
      fragment_index,
      child.location,
      &child.result,
      repeated || child.result.is_repeated(),
    );
    if self.layout_style(child.node).is_out_of_flow() {
      self.add_hoisted_child(node, child.node, index);
    }
  }

  /// Blink's `LayoutRepeatableRoot`.
  #[cfg(feature = "fragmentation")]
  pub(crate) fn lay_out_repeatable_root(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    token: Option<&BlockBreakToken>,
  ) -> Rc<LayoutResult> {
    let is_first = token.is_none_or(|token| !token.is_repeated);
    let first = if is_first {
      None
    } else {
      self.repeated_roots.get(&node).cloned()
    };
    let mut result = match first {
      Some(first) => {
        let mut result = (*first).clone();

        result.break_info.is_first_for_node = false;
        result.break_info.is_repeated = true;
        result.out_of_flow.clear();
        result
      }
      None => (*self.layout(node, space)).clone(),
    };

    result.break_info.break_token = space.should_repeat.then(|| {
      Rc::new(BlockBreakToken::repeated(
        node,
        fragment_index(token) as u32,
      ))
    });
    Rc::new(result)
  }

  /// Records that `container` laid out the out-of-flow `node` as its containing block.
  pub(crate) fn add_hoisted_child(&mut self, container: BoxId, node: BoxId, fragment: usize) {
    #[cfg(feature = "fragmentation")]
    let container_index = self.output(node).fragments[fragment].container_fragment_index;
    #[cfg(not(feature = "fragmentation"))]
    let container_index = 0;

    self
      .results
      .hoisted_children
      .entry((container, container_index))
      .or_default()
      .push(node);
    if fragment != 0 {
      return;
    }
    if let Some(parent) = self
      .layout_box(node)
      .layout_parent()
      .map(|parent| parent.id)
      && parent != container
    {
      self.results.node_mut(node).hoisted_cb = Some(container);

      #[cfg(feature = "fragmentation")]
      {
        let containers = self.results.child_containers.entry(parent).or_default();

        if !containers.contains(&container) {
          containers.push(container);
        }
      }
    }
  }

  /// Lays `node` and every box under it out empty, as `display: none` leaves them.
  pub(crate) fn hide(&mut self, node: BoxId) {
    let mut stack = vec![node];

    while let Some(node) = stack.pop() {
      stack.extend(self.child_nodes(node));
      if self.output(node).fragments.is_empty() {
        self.set_fragment(node, 0, BoxFragment::default());
      }
    }
  }

  pub(crate) fn inline_content(
    &mut self,
    node: BoxId,
    space: &ConstraintSpace,
    layout: ComputedLayout,
    lines: (&InlineNodeData<'r>, &[LineBoxFragment<'_, 'r>]),
    available_space: Size<AvailableSpace>,
  ) -> InlineContent<'r> {
    let render_node = self.layout_box(node);
    let boxes = self.child_nodes(node);
    let containers = self.inline_containers_of(boxes);
    let paints = space.cache_slot == CacheSlot::Layout && render_node.has_own_inline_content();
    let mut atomic_inline = BoxAtomicInline::new(self, available_space);

    atomic_inline.cache_slot = space.cache_slot;

    render_node.inline_content(lines, layout, &containers, paints, &mut atomic_inline)
  }

  /// Places `node`'s inline boxes, lays out the out-of-flow boxes they contain as
  /// `OutOfFlowLayoutPart` does, and returns the rest.
  pub(crate) fn finish_inline_content(
    &mut self,
    node: BoxId,
    inline_content: InlineContent<'r>,
    (fragment_index, holds_every_line): (usize, bool),
    result: &mut LayoutResult,
    space: &ConstraintSpace,
    #[cfg(feature = "fragmentation")] mut builder: Option<&mut BoxFragmentBuilder<'_>>,
  ) -> Vec<OutOfFlowCandidate> {
    let boxes = self.child_nodes(node);
    let layout = result.computed_layout(Point::default());

    if let Some(items) = inline_content.fragment_items {
      result.content = Some(FragmentContent::Inline(Rc::new(
        items.in_content_box_of(layout),
      )));
    }

    let containers = self.inline_containers_of(boxes);
    let mut geometry = inline_content.geometry;
    let mut atomic_inline = BoxAtomicInline::new(self, inline_content.available_space);

    atomic_inline.cache_slot = space.cache_slot;

    let content = layout.content_box_offset();
    // The out-of-flow boxes inside an inline content box that it does not contain go on to the
    // containing blocks around this one.
    let mut candidates = Vec::new();

    if space.cache_slot == CacheSlot::Layout && !geometry.inline_content_boxes.is_empty() {
      for inline_content_box in take(&mut geometry.inline_content_boxes) {
        let child_render_node = inline_content_box.node;
        let offset = inline_content_box.offset;
        let (child, child_result) = atomic_inline
          .lay_out_inline_content_box(child_render_node, inline_content_box.line_result);
        let location = Point::new(
          LayoutUnit::from_float(content.x + offset.x),
          LayoutUnit::from_float(content.y + offset.y),
        );
        candidates.extend(child_result.out_of_flow_moved_by(location));
        result.children.push(PlacedChild {
          node: child,
          fragment_index: child_result.fragment_index(),
          location,
          result: child_result,
        });
      }
    }

    for (&child, &position) in boxes.iter().zip(&geometry.out_of_flow) {
      // A box on the lines of another fragment is that fragment's to place; one on no line goes
      // where the content starts.
      let Some(position) = position.or(holds_every_line.then(StaticPosition::default)) else {
        continue;
      };
      let candidate = OutOfFlowCandidate::new(
        child,
        StaticPosition {
          offset: Point::new(
            LayoutUnit::from_float(content.x + position.offset.x.to_float()),
            LayoutUnit::from_float(content.y + position.offset.y.to_float()),
          ),
          ..position
        },
      );
      let container = self
        .layout_box(child)
        .inline_container()
        .and_then(|container| {
          let index = containers
            .binary_search_by_key(&container.id, |known| known.id)
            .ok()?;

          Some((container, geometry.containing_block(index, layout)))
        });
      let Some((container, padding_box)) = container else {
        candidates.push(candidate);
        continue;
      };
      let containing_block = ContainingBlock {
        origin: padding_box.origin.map(LayoutUnit::from_float),
        size: padding_box.size.map(LayoutUnit::from_float),
      };
      let claims = ContainingBlockClaims {
        absolute: container.contains_absolute_as_inline(),
        fixed: container.contains_fixed_as_inline(),
      };

      let part = OutOfFlowLayoutPart::new((node, fragment_index), claims, containing_block, space);

      // The box joins the block's fragments, as Blink's `FragmentedOofInCb` lays it out.
      #[cfg(feature = "fragmentation")]
      let part = match builder.as_deref_mut() {
        Some(builder) => part.in_fragments(builder, StitchedSize::ConfinedToFragment),
        None => part,
      };

      candidates.extend(self.lay_out_out_of_flow(part, vec![candidate], Some(result)));
    }

    candidates
  }

  /// The space the root lays out in, `available_space` its initial containing block: a block-level
  /// box filling its definite width, in a new formatting context.
  pub(crate) fn root_space(&self, available_space: Size<AvailableSpace>) -> ConstraintSpace {
    let style = self.layout_style(BoxId::ROOT);
    let available_inline_size = match available_space.width {
      AvailableSpace::Definite(width) => LayoutUnit::from_float(width),
      AvailableSpace::MinContent => LayoutUnit::ZERO,
      AvailableSpace::MaxContent => LayoutUnit::MAX,
    };
    let fits_content = self.is_table(BoxId::ROOT)
      || style.is_replaced
      || !matches!(available_space.width, AvailableSpace::Definite(_));

    ConstraintSpace {
      available_block_size: available_space.height.definite(),
      percentage_resolution_inline_size: available_space.width.definite(),
      percentage_resolution_block_size: available_space.height.definite(),
      inline_auto_behavior: if fits_content {
        AutoSizeBehavior::FitContent
      } else {
        AutoSizeBehavior::StretchImplicit
      },
      is_new_formatting_context: true,
      ..ConstraintSpace::new(Some(available_inline_size), style.direction)
    }
  }
}

#[cfg(all(test, feature = "fragmentation"))]
mod tests {
  use crate::{
    layout::{
      constraint_space::ConstraintSpace,
      inline::testing::render_tree,
      node::Node,
      tree::{BoxId, LayoutTree},
    },
    layout_unit::LayoutUnit,
    style::Direction,
  };

  #[test]
  fn a_parent_can_choose_an_earlier_layout_without_relaying_out_its_children() {
    let root = render_tree(
      [
        Node::container([Node::text("one two three four five")]).with_class_name("container"),
        Node::container([]).with_class_name("absolute"),
      ],
      ".container { position: relative } .absolute { position: absolute; right: 0; width: 5px; height: 10px }",
    );
    let mut tree = LayoutTree::new(&root);
    let layout = |tree: &mut LayoutTree<'_>, width| {
      let mut space = ConstraintSpace::new(Some(LayoutUnit::from_int(width)), Direction::Ltr);
      space.is_new_formatting_context = true;
      tree.layout(BoxId::ROOT, &space)
    };
    let narrow = layout(&mut tree, 60);
    let wide = layout(&mut tree, 240);
    let text = &narrow.children[0];
    let positioned = &narrow.children[1];

    assert_ne!(text.result.size, wide.children[0].result.size);
    assert_ne!(positioned.location, wide.children[1].location);
    assert!(tree.results.hoisted_children((BoxId::ROOT, 0)).is_empty());
    assert!(tree.output(text.node).fragments.is_empty());
    tree.place_child(BoxId::ROOT, 0, 0, Default::default(), &narrow);
    let fragment = &tree.output(text.node).fragments[0];
    assert_eq!(fragment.layout, text.result.computed_layout(text.location));
    assert!(matches!(
      fragment.content,
      Some(super::FragmentContent::Inline(_))
    ));
    assert_eq!(
      tree.results.hoisted_children((BoxId::ROOT, 0)),
      [positioned.node]
    );
    assert_eq!(
      tree.output(positioned.node).fragments[0].layout,
      positioned.result.computed_layout(positioned.location)
    );
  }
}

#[cfg(test)]
mod hoisting_tests {
  use crate::layout::{
    inline::testing::render_tree,
    node::Node,
    tree::{BoxFragment, BoxId, LayoutTree},
  };

  #[test]
  #[cfg(feature = "fragmentation")]
  fn each_fragment_of_a_containing_block_lists_the_boxes_it_positioned_in_order() {
    let child = || Node::container([]).with_class_name("container");
    let root = render_tree([child(), child(), child()], "");
    let mut tree = LayoutTree::new(&root);

    let [a, b, c] = [1, 2, 3].map(BoxId::new);

    for (child, index) in [(b, 0), (a, 0), (b, 1), (c, 0), (a, 1), (c, 1)] {
      let fragment = BoxFragment {
        container_fragment_index: index,
        ..BoxFragment::default()
      };

      tree.set_fragment(child, index, fragment);
      tree.add_hoisted_child(BoxId::ROOT, child, index);
    }
    for index in 0..2 {
      assert_eq!(
        tree.results.hoisted_children((BoxId::ROOT, index)),
        [b, a, c]
      );
    }
  }

  #[test]
  fn the_first_fragment_records_the_containing_block_on_the_box_child() {
    let root = render_tree(
      [
        Node::container([Node::container([]).with_class_name("absolute")])
          .with_class_name("parent"),
      ],
      ".parent { display:block } .absolute { position:absolute }",
    );
    let mut tree = LayoutTree::new(&root);
    let child = BoxId::new(2);
    tree.set_fragment(child, 0, BoxFragment::default());
    tree.add_hoisted_child(BoxId::ROOT, child, 0);
    assert_eq!(tree.output(child).hoisted_cb, Some(BoxId::ROOT));
  }
}

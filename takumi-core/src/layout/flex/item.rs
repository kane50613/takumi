//! Flex items and their main sizes, as Blink's
//! [`FlexItem`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/flex/flex_item.h)
//! and `ConstructAndAppendFlexItems` have them.

use std::rc::Rc;

use crate::{
  geometry::NodeId,
  layout::{
    constraint_space::{AutoSizeBehavior, CacheSlot, ConstraintSpace},
    flex::{
      alignment::{FlexSides, ItemPosition},
      layout::FlexLayoutAlgorithm,
    },
    layout_result::LayoutResult,
    layout_style::{LayoutLength, LayoutStyle},
    length_utils::{
      FitContentMode, LengthResolver, ReplacedSizeMode, block_size_from_aspect_ratio, margins_for,
      transferred_min_max_block_sizes,
    },
    min_max_sizes::{MinMaxSizes, SizeType},
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
  style::{AlignItems, BoxSizing, Display},
};

/// An in-flow child of a flex container. Its main sizes are those of its content box.
#[derive(Debug)]
pub(super) struct FlexItem {
  pub(super) node: NodeId,
  pub(super) flex_grow: f32,
  pub(super) flex_shrink: f32,
  pub(super) base_size: LayoutUnit,
  pub(super) hypothetical_size: LayoutUnit,
  pub(super) flexed_size: LayoutUnit,
  pub(super) min_max_sizes: MinMaxSizes,
  pub(super) main_border_padding: LayoutUnit,
  /// The inline size of an item in a column container that sizes itself by its items.
  pub(super) max_content_contribution: Option<LayoutUnit>,
  /// The margins, an `auto` one zero.
  pub(super) margins: FlexSides<LayoutUnit>,
  pub(super) auto_margins: FlexSides<bool>,
  pub(super) position: ItemPosition,
  pub(super) is_initial_block_size_indefinite: bool,
  pub(super) is_basis_indefinite: bool,
  pub(super) free_space_fraction: f64,
  pub(super) is_frozen: bool,
  /// How far its min and max sizes moved its flexed size.
  pub(super) violation: LayoutUnit,
}

impl FlexItem {
  fn outer_size(&self, content_size: LayoutUnit) -> LayoutUnit {
    content_size + self.main_border_padding + self.margins.main_start + self.margins.main_end
  }

  pub(super) fn hypothetical_margin_box_size(&self) -> LayoutUnit {
    self.outer_size(self.hypothetical_size)
  }

  pub(super) fn base_margin_box_size(&self) -> LayoutUnit {
    self.outer_size(self.base_size)
  }

  pub(super) fn flexed_margin_box_size(&self) -> LayoutUnit {
    self.outer_size(self.flexed_size)
  }

  pub(super) fn flexed_border_box_size(&self) -> LayoutUnit {
    self.flexed_size + self.main_border_padding
  }

  pub(super) fn main_auto_margin_count(&self) -> usize {
    usize::from(self.auto_margins.main_start) + usize::from(self.auto_margins.main_end)
  }
}

/// The sizes a flex container gives an item for a layout, none where it has yet to find them.
#[derive(Default)]
pub(super) struct GivenSizes {
  /// The inline size of an item in a column container that sizes itself by its items.
  pub(super) inline: Option<LayoutUnit>,
  pub(super) main: Option<LayoutUnit>,
  pub(super) line_cross: Option<LayoutUnit>,
}

/// Resolves the main-axis lengths of one item.
struct ItemSizer<'a> {
  child: NodeId,
  style: &'a LayoutStyle,
  is_column: bool,
  is_replaced: bool,
  /// The space its content is measured in.
  space: &'a ConstraintSpace,
  /// Resolves its lengths, against the container.
  resolver: LengthResolver<'a>,
  /// The layout that measured it, once one did.
  measured: Option<Rc<LayoutResult>>,
  /// Whether a length so far took its content's size.
  reads_content: bool,
}

impl ItemSizer<'_> {
  /// Blink's `BlockSizeFunc`: the block size of the item's content.
  fn content_block_size(
    &mut self,
    tree: &mut LayoutTree<'_>,
    size_type: SizeType,
  ) -> Option<LayoutUnit> {
    if self.is_replaced {
      return Some(
        LengthResolver::new(self.space, self.style)
          .replaced_size(
            tree.natural_size(self.child),
            ReplacedSizeMode::IgnoreBlockLengths,
          )
          .block_size,
      );
    }

    let aspect_ratio = self.style.aspect_ratio;

    if let (Some(aspect_ratio), SizeType::Content) = (aspect_ratio, size_type) {
      return Some(block_size_from_aspect_ratio(
        self.resolver.border_padding,
        aspect_ratio,
        self.style.box_sizing_for_aspect_ratio(),
        tree.item_inline_size(self.child, self.space),
      ));
    }

    let intrinsic_size = self
      .measured
      .get_or_insert_with(|| tree.layout(self.child, self.space))
      .intrinsic_block_size;

    Some(match aspect_ratio {
      None => intrinsic_size,
      // The transferred min and max sizes hold the intrinsic size.
      Some(aspect_ratio) => {
        let inline_sizes = self.resolver.min_max_inline_sizes(
          None,
          &mut |size_type| tree.min_max_sizes(self.child, self.space, size_type),
          false,
          FitContentMode::Normal,
          None,
        );

        transferred_min_max_block_sizes(
          aspect_ratio,
          inline_sizes,
          self.resolver.border_padding,
          self.style.box_sizing_for_aspect_ratio(),
        )
        .clamp_size_to_min_and_max(intrinsic_size)
      }
    })
  }

  /// The border-box main size `length` gives, `auto_length` in place of `auto`.
  fn resolve(
    &mut self,
    tree: &mut LayoutTree<'_>,
    length: &LayoutLength,
    auto_length: Option<&LayoutLength>,
  ) -> Option<LayoutUnit> {
    let mut reads_content = false;
    let size = if self.is_column {
      let resolver = self.resolver;

      resolver.resolve_main_block_length(
        length,
        auto_length,
        &mut |size_type| {
          reads_content = true;
          self.content_block_size(tree, size_type)
        },
        None,
      )
    } else {
      self.resolver.resolve_main_inline_length(
        &mut |size_type| {
          reads_content = true;
          tree.min_max_sizes(self.child, self.space, size_type)
        },
        length,
        auto_length,
        None,
      )
    };

    self.reads_content |= reads_content;
    size
  }

  /// Blink's `resolve_main_length`, where a length that does not resolve takes the content's size.
  fn resolve_basis(
    &mut self,
    tree: &mut LayoutTree<'_>,
    length: &LayoutLength,
    auto_length: Option<&LayoutLength>,
  ) -> LayoutUnit {
    if let Some(size) = self.resolve(tree, length, auto_length) {
      return size;
    }
    if self.is_column {
      return self.resolver.border_padding.block_sum();
    }
    self.reads_content = true;
    tree
      .min_max_sizes(self.child, self.space, SizeType::Content)
      .sizes
      .max_size
  }

  /// The least main size the item's content takes.
  fn min_content_size(&mut self, tree: &mut LayoutTree<'_>) -> LayoutUnit {
    // An aspect ratio's size encompasses the min-intrinsic size.
    let encompasses_intrinsic = !self.is_replaced && self.style.aspect_ratio.is_some();
    let mut size = |size_type| {
      if self.is_column {
        self
          .content_block_size(tree, size_type)
          .unwrap_or(LayoutUnit::ZERO)
      } else {
        tree
          .min_max_sizes(self.child, self.space, size_type)
          .sizes
          .min_size
      }
    };
    let content_size = size(SizeType::Content);

    if encompasses_intrinsic {
      content_size.max(size(SizeType::Intrinsic))
    } else {
      content_size
    }
  }

  fn min_max_sizes(
    &mut self,
    tree: &mut LayoutTree<'_>,
    auto_min_length: Option<&LayoutLength>,
  ) -> MinMaxSizes {
    let resolver = self.resolver;

    if self.is_column {
      resolver.min_max_block_sizes(
        auto_min_length,
        &mut |size_type| self.content_block_size(tree, size_type),
        None,
      )
    } else {
      resolver.min_max_inline_sizes(
        auto_min_length,
        &mut |size_type| tree.min_max_sizes(self.child, self.space, size_type),
        false,
        FitContentMode::Normal,
        None,
      )
    }
  }
}

impl LayoutTree<'_> {
  /// Blink's `InlineSizeFunc`: the border-box inline size the item `node` takes in `space`.
  pub(super) fn item_inline_size(&mut self, node: NodeId, space: &ConstraintSpace) -> LayoutUnit {
    let resolver = LengthResolver::new(space, self.layout_style(node));

    if self.is_replaced(node) {
      return resolver
        .replaced_size(self.natural_size(node), ReplacedSizeMode::Normal)
        .inline_size;
    }
    resolver.inline_size_for_fragment(&mut |size_type| self.min_max_sizes(node, space, size_type))
  }
}

/// The in-flow children of a flex container as its items, with what sizing them found.
#[derive(Default)]
pub(super) struct FlexItems {
  pub(super) items: Vec<FlexItem>,
  pub(super) out_of_flow: Vec<NodeId>,
  /// The widest min-content contribution, for a column container that sizes itself by its items.
  pub(super) widest_min_content: LayoutUnit,
}

impl<'r> FlexLayoutAlgorithm<'_, 'r> {
  /// Blink's `BuildSpaceForIntrinsicInlineSize`.
  pub(super) fn space_for_contribution(
    &self,
    style: &LayoutStyle,
    position: ItemPosition,
  ) -> ConstraintSpace {
    let mut space = self.space_for_lengths(style);

    space.available_inline_size = None;
    space.percentage_resolution_inline_size = None;
    if !self.is_column && !self.is_multi_line && position == ItemPosition::Stretch {
      space.block_auto_behavior = AutoSizeBehavior::StretchExplicit;
    }
    space
  }

  /// Blink's `BuildSpaceForFlexBasis`: a space only for resolving lengths.
  fn space_for_lengths(&self, style: &LayoutStyle) -> ConstraintSpace {
    let mut space = ConstraintSpace::new(self.available_size.inline_size, style.direction);

    space.available_block_size = self.available_size.block_size;
    space.percentage_resolution_inline_size = self.percentage_size.inline_size;
    space.percentage_resolution_block_size = self.percentage_size.block_size;
    space.is_new_formatting_context = true;
    space.cache_slot = CacheSlot::Measure;
    space.skip_measure_baselines = true;
    space
  }

  /// Blink's `BuildSpaceForLayout`.
  pub(super) fn space_for_layout(
    &self,
    style: &LayoutStyle,
    position: ItemPosition,
    is_initial_block_size_indefinite: bool,
    sizes: GivenSizes,
  ) -> ConstraintSpace {
    let parent = self.frame.space;
    let mut available_size = self.available_size;
    let mut percentage_size = self.percentage_size;
    let mut space = ConstraintSpace::for_child(parent, None, style.direction);

    space.is_new_formatting_context = true;
    // Until the line has a cross size every layout is a measure.
    space.cache_slot = if sizes.line_cross.is_some() {
      parent.cache_slot
    } else {
      CacheSlot::Measure
    };
    space.skip_measure_baselines = space.cache_slot == CacheSlot::Measure
      && position != ItemPosition::Baseline
      && !parent.should_propagate_child_break_values;

    // Balancing into a minimum line count divides a definite cross size among the lines.
    if let Some(line_count) = self.balance_min_line_count {
      let gaps = self.gap_between_lines * (line_count as i32 - 1);
      let cross_size = if self.is_column {
        &mut available_size.inline_size
      } else {
        &mut available_size.block_size
      };

      *cross_size = cross_size.map(|size| (size - gaps) / line_count as i32);
    }

    let stretches = position == ItemPosition::Stretch
      && (sizes.line_cross.is_some() || (!self.is_multi_line && self.is_cross_size_definite()));

    if self.is_column {
      available_size.inline_size = sizes
        .inline
        .or(sizes.line_cross)
        .or(available_size.inline_size);
      available_size.block_size = sizes.main.or(available_size.block_size);
      space.is_fixed_inline_size = sizes.inline.is_some();
      space.is_fixed_block_size = sizes.main.is_some();
      if stretches {
        space.inline_auto_behavior = AutoSizeBehavior::StretchExplicit;
      }
    } else {
      available_size.inline_size = sizes.main.or(available_size.inline_size);
      available_size.block_size = sizes.line_cross.or(available_size.block_size);
      space.is_fixed_inline_size = sizes.main.is_some();
      if stretches {
        space.block_auto_behavior = AutoSizeBehavior::StretchExplicit;
      }
    }

    if is_initial_block_size_indefinite {
      space.is_initial_block_size_indefinite = true;
      // A measure for a column takes no block constraints, which keeps the measure cache small.
      if sizes.main.is_none() {
        available_size.block_size = None;
        percentage_size.block_size = None;
      }
    }
    space.available_inline_size = available_size.inline_size;
    space.available_block_size = available_size.block_size;
    space.percentage_resolution_inline_size = percentage_size.inline_size;
    space.percentage_resolution_block_size = percentage_size.block_size;
    space
  }

  /// The children that show, in `order`.
  pub(super) fn shown_children(&self) -> Vec<(NodeId, &'r LayoutStyle)> {
    let tree = &self.frame.tree;

    tree
      .child_nodes(self.frame.node)
      .iter()
      .map(|&child| (child, tree.layout_style(child)))
      .filter(|(_, style)| style.display != Display::None)
      .collect()
  }

  /// Blink's `ShouldApplyAutoMinSize`.
  pub(super) fn should_apply_auto_min_size(&self, style: &LayoutStyle) -> bool {
    let (overflow, min) = if self.is_column {
      (style.overflow.y, &style.min_size.height)
    } else {
      (style.overflow.x, &style.min_size.width)
    };

    !self.is_webkit_box && overflow.is_clip_or_visible() && min.is_auto()
  }

  /// Blink's `ConstructAndAppendFlexItems`: the items with their flex base and hypothetical main
  /// sizes, and the out-of-flow children.
  pub(super) fn collect_items(&mut self) -> FlexItems {
    let children = self.shown_children();
    let mut found = FlexItems::default();

    found.items.reserve_exact(children.len());
    for &(child, style) in &children {
      if style.is_out_of_flow() {
        found.out_of_flow.push(child);
        continue;
      }

      let auto_margins = self.auto_margins(style);
      let position = self.in_flow_position(style, auto_margins);
      let mut max_content_contribution = None;

      if self.is_column && self.inline_size.is_none() {
        let space = self.space_for_contribution(style, position);
        let sizes = self
          .frame
          .tree
          .min_and_max_content_contribution(child, &space)
          .sizes;
        let margins = margins_for(style, None, self.frame.space.direction);

        max_content_contribution = Some(sizes.max_size);
        found.widest_min_content = found
          .widest_min_content
          .max(sizes.min_size + margins.inline_sum());
      }

      let item = self.size_item(
        (child, style),
        (position, auto_margins),
        max_content_contribution,
        children.len() == 1,
      );

      found.items.push(item);
    }
    found
  }

  fn size_item(
    &mut self,
    (child, style): (NodeId, &'r LayoutStyle),
    (position, auto_margins): (ItemPosition, FlexSides<bool>),
    max_content_contribution: Option<LayoutUnit>,
    is_only_child: bool,
  ) -> FlexItem {
    let is_column = self.is_column;
    let lengths_space = self.space_for_lengths(style);
    let space = self.space_for_layout(
      style,
      position,
      is_column,
      GivenSizes {
        inline: max_content_contribution,
        ..GivenSizes::default()
      },
    );
    let margins = style
      .margin
      .as_ref()
      .map(|margin| margin.resolve_or_zero(self.percentage_size.inline_size));
    let margins = self.sides(margins.top, margins.right, margins.bottom, margins.left);
    let main_margins = margins.main_start + margins.main_end;
    let resolver = LengthResolver::new(&lengths_space, style);
    let main_border_padding = if is_column {
      resolver.border_padding.block_sum()
    } else {
      resolver.border_padding.inline_sum()
    };
    let main_length = if is_column {
      &style.size.height
    } else {
      &style.size.width
    };
    // The length whose border box is `size` tall or wide.
    let length_of = |size: LayoutUnit| {
      LayoutLength::Fixed(
        if style.box_sizing == BoxSizing::ContentBox {
          size - main_border_padding
        } else {
          size
        }
        .to_float(),
      )
    };
    let tree = &mut *self.frame.tree;
    let is_replaced = tree.is_replaced(child);
    let mut sizer = ItemSizer {
      child,
      style,
      is_column,
      is_replaced,
      space: &space,
      resolver,
      measured: None,
      reads_content: false,
    };

    // An `auto` flex basis takes the main size, an `auto` one of which is its max-content size, or
    // fit-content in a `-webkit-box` that is horizontal or does not stretch.
    let auto_basis = style.flex_basis.is_auto().then(|| {
      let stretches = is_column
        && matches!(
          self.frame.style.align_items,
          AlignItems::Stretch | AlignItems::Normal
        );
      let auto_length = if self.is_webkit_box && !stretches {
        LayoutLength::FitContent
      } else {
        LayoutLength::MaxContent
      };

      length_of(sizer.resolve_basis(tree, main_length, Some(&auto_length)))
    });
    let base_border_size = sizer.resolve_basis(tree, &style.flex_basis, auto_basis.as_ref());
    let base_size = base_border_size - main_border_padding;
    let is_basis_indefinite = sizer.reads_content;
    let auto_min_length = self.should_apply_auto_min_size(style).then(|| {
      let tree = &mut *self.frame.tree;
      let specified_size = if main_length.is_auto() {
        LayoutUnit::MAX
      } else {
        sizer
          .resolve(tree, main_length, None)
          .unwrap_or(LayoutUnit::MAX)
      };
      // The automatic minimum only matters when the item shrinks, which it never does here.
      let never_shrinks = specified_size <= base_border_size
        && (style.flex_shrink == 0.0 || {
          let main_size = self.main_size(None);

          main_size != LayoutUnit::MAX
            && specified_size + main_margins <= main_size
            && (self.is_multi_line || is_only_child)
        });

      length_of(if never_shrinks {
        specified_size
      } else {
        specified_size.min(sizer.min_content_size(self.frame.tree))
      })
    });
    let mut min_max_sizes = sizer.min_max_sizes(self.frame.tree, auto_min_length.as_ref());

    min_max_sizes -= main_border_padding;

    let hypothetical_size = min_max_sizes.clamp_size_to_min_and_max(base_size);

    FlexItem {
      node: child,
      flex_grow: style.flex_grow,
      flex_shrink: style.flex_shrink,
      base_size,
      hypothetical_size,
      flexed_size: hypothetical_size,
      min_max_sizes,
      main_border_padding,
      max_content_contribution,
      margins,
      auto_margins,
      position,
      // A column item's initial block size is indefinite when its container's main size and its
      // flex basis are, and no aspect ratio gives it.
      // https://drafts.csswg.org/css-flexbox/#definite-sizes
      is_initial_block_size_indefinite: is_column
        && self.available_size.block_size.is_none()
        && is_basis_indefinite
        && (is_replaced || style.aspect_ratio.is_none()),
      is_basis_indefinite,
      free_space_fraction: 0.0,
      is_frozen: false,
      violation: LayoutUnit::ZERO,
    }
  }
}

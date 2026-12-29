//! The intrinsic inline sizes of a block container.

use crate::{
  geometry::NodeId,
  layout::{
    constraint_space::{CacheSlot, ConstraintSpace},
    floats_utils::{Clear, Float},
    length_utils::{LengthResolver, child_available_size, child_percentage_size, margins_for},
    logical_rect::AvailableLogicalSize,
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult},
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
};

/// Blink's `BlockLayoutAlgorithm::ComputeMinMaxSizes`: the min-content and max-content sizes of a
/// block container with block-level children, floats beside each other on their "line".
pub(crate) fn block_min_max_sizes(
  tree: &mut LayoutTree<'_>,
  node: NodeId,
  space: &ConstraintSpace,
) -> MinMaxSizesResult {
  let style = tree.layout_style(node);
  let direction = style.direction;
  let resolver = LengthResolver::new(space, style);
  // Blink's intrinsic fragment geometry: an indefinite inline size, and the block size the style
  // gives without content.
  let available_size = child_available_size(
    AvailableLogicalSize {
      inline_size: None,
      block_size: resolver.initial_block_size_for_fragment(None, None),
    },
    resolver.border_padding,
  );
  let percentage_size = child_percentage_size(space, tree.is_anonymous(node), available_size);
  let mut sizes = MinMaxSizes::default();
  let mut depends_on_block_constraints = false;
  let mut floats_left = LayoutUnit::ZERO;
  let mut floats_right = LayoutUnit::ZERO;

  for &child in tree.child_nodes(node).iter() {
    let style = tree.layout_style(child);

    if style.is_out_of_flow() {
      continue;
    }

    let is_new_formatting_context = tree.creates_new_formatting_context(child);
    let is_floating = style.is_floating();

    // A float or new formatting context with clearance starts a new "line".
    if (is_floating || is_new_formatting_context) && style.clear != Clear::None {
      sizes.max_size = sizes.max_size.max(floats_left + floats_right);
      if style.clear != Clear::Right {
        floats_left = LayoutUnit::ZERO;
      }
      if style.clear != Clear::Left {
        floats_right = LayoutUnit::ZERO;
      }
    }

    let mut child_space = ConstraintSpace::new(None, style.direction);

    child_space.available_block_size = available_size.block_size;
    child_space.percentage_resolution_block_size = percentage_size.block_size;
    child_space.is_new_formatting_context = is_new_formatting_context;
    child_space.cache_slot = CacheSlot::Measure;

    let child_result = tree.min_and_max_content_contribution(child, &child_space);
    let child_sizes = child_result.sizes;
    let margins = margins_for(style, None, direction);
    let max_size = if is_floating {
      // A float that negative margins move outside the content box takes no room.
      let size = (child_sizes.max_size + margins.inline_sum()).clamp_negative_to_zero();

      if style.float == Float::Left {
        floats_left += size;
      } else {
        floats_right += size;
      }
      floats_left + floats_right
    } else if is_new_formatting_context {
      child_sizes.max_size
        + (inset_beside(floats_left, margins.line_left(direction))
          + inset_beside(floats_right, margins.line_right(direction)))
    } else {
      child_sizes.max_size + margins.inline_sum()
    };

    sizes.max_size = sizes.max_size.max(max_size);
    sizes.min_size = sizes
      .min_size
      .max(child_sizes.min_size + margins.inline_sum());
    depends_on_block_constraints |= child_result.depends_on_block_constraints;

    // Anything but a float starts a new "line".
    if !is_floating {
      floats_left = LayoutUnit::ZERO;
      floats_right = LayoutUnit::ZERO;
    }
  }

  sizes += resolver.border_padding.inline_sum();
  MinMaxSizesResult::new(sizes, depends_on_block_constraints)
}

/// How far `margin` keeps a box from the edge that `floats` take up, a negative one reaching over
/// them.
fn inset_beside(floats: LayoutUnit, margin: LayoutUnit) -> LayoutUnit {
  if margin > LayoutUnit::ZERO {
    floats.max(margin)
  } else {
    floats + margin
  }
}

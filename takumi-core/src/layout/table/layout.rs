//! Blink's
//! [`TableLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/table_layout_algorithm.cc),
//! which lays its sections out through their own algorithm, under the notice in LICENSE-CHROMIUM.

use std::rc::Rc;

#[cfg(feature = "fragmentation")]
use crate::layout::fragmentation_utils::adjust_margins_for_fragmentation;
use crate::{
  geometry::{Point, Rect},
  layout::{
    constraint_space::{AutoSizeBehavior, CacheSlot, ConstraintSpace},
    fragmentation_layout_input::{ChildBreakToken, FragmentationLayoutInput},
    frame::LayoutFrame,
    layout_result::{FragmentContent, LayoutResult, LayoutStatus, PlacedChild},
    layout_style::{LayoutLength, LayoutStyle},
    length_utils::LengthResolver,
    logical_rect::{LogicalBoxStrut, LogicalSize},
    relative_utils::compute_relative_offset,
    table::{
      ColumnConstraints, TableBreakTokenData,
      break_token_data::CaptionSizes,
      fragment::TableFragment,
      grid::{Grid, TablePart},
      structure::{TableChild, TableStructure},
    },
    tree::{BoxId, BoxRef, LayoutBox, LayoutTree},
  },
  layout_unit::{BoxStrut, LayoutUnit},
  style::{BorderCollapse, Direction, Size as StyleSize, TableLayout as StyleTableLayout},
};

/// Blink's `TableBoxExtent`: where the table box, everything but the captions, starts and ends in
/// the fragment.
#[derive(Clone, Copy)]
struct TableBoxExtent {
  start: LayoutUnit,
  end: LayoutUnit,
}

impl TableBoxExtent {
  /// Blink's `EndTableBoxLayout`: where the table box ends `block_end` past its sections, its grid
  /// at least `minimal_grid_block_size` tall, with how much that grew it.
  fn end_layout(
    &mut self,
    block_end: LayoutUnit,
    minimal_grid_block_size: LayoutUnit,
  ) -> (LayoutUnit, LayoutUnit) {
    let sections_total_size = self.end + block_end - self.start;
    let grid_block_size = sections_total_size.max(minimal_grid_block_size);

    self.end = self.start + grid_block_size;
    (self.end, grid_block_size - sections_total_size)
  }
}

/// A caption laid out at the table's inline size.
struct CaptionResult {
  result: Rc<LayoutResult>,
  margins: BoxStrut,
}

/// Blink's `TableLayoutAlgorithm`, with the `TableNode` methods it calls.
pub(crate) struct TableLayoutAlgorithm<'t, 'r> {
  pub(super) frame: LayoutFrame<'t, 'r>,
  pub(super) structure: &'r Rc<TableStructure>,
  pub(super) border_padding: BoxStrut,
  /// The inline and block `border-spacing`, none when borders collapse.
  pub(super) spacing: (LayoutUnit, LayoutUnit),
  pub(super) is_fixed_layout: bool,
  /// Blink's `is_known_to_be_last_table_box_`: the table box ends in this fragment.
  pub(super) is_known_to_be_last_table_box: bool,
}

/// Sizes and captions shared by the sections of a table fragment.
struct TableGeometry {
  data: Rc<Grid>,
  table_inline_size: LayoutUnit,
  minimal_grid_block_size: LayoutUnit,
  total_table_min_block_size: LayoutUnit,
  caption_sizes: CaptionSizes,
  captions: Vec<CaptionResult>,
}

impl<'t, 'r> TableLayoutAlgorithm<'t, 'r> {
  /// Lays the table `node` out in `space`, resumed as `input` says.
  #[inline(never)]
  pub(crate) fn lay_out(
    tree: &mut LayoutTree<'r>,
    node: BoxId,
    space: &ConstraintSpace,
    input: &FragmentationLayoutInput,
  ) -> LayoutResult {
    let mut is_known_to_be_last_table_box = false;

    LayoutFrame::lay_out(tree, node, space, input, |frame| {
      let Some(mut table) = TableLayoutAlgorithm::new(frame) else {
        return LayoutResult::new(LogicalSize::default());
      };

      table.is_known_to_be_last_table_box = is_known_to_be_last_table_box;
      match table.layout() {
        Ok(result) => result,
        Err(status) => {
          is_known_to_be_last_table_box = Self::ends_table_box(status);
          table.frame.failed(status)
        }
      }
    })
  }

  /// Blink's `ComputeCaptionBlockSize`: the caption space a table wrapper adds
  /// when a flex item's main size resolves to a definite length.
  pub(crate) fn caption_block_size(
    tree: &mut LayoutTree<'r>,
    node: BoxId,
    space: &ConstraintSpace,
  ) -> LayoutUnit {
    let input = FragmentationLayoutInput::default();
    let Some(mut table) = TableLayoutAlgorithm::new(LayoutFrame::new(tree, node, space, &input))
    else {
      return LayoutUnit::ZERO;
    };
    if table
      .structure
      .children
      .iter()
      .all(|(_, part)| matches!(part, TableChild::Section(_)))
    {
      return LayoutUnit::ZERO;
    }

    let columns = table.column_constraints();
    let undistributable =
      columns.undistributable_space(table.inline_border_padding(), table.spacing.0);
    let min_caption = table.min_caption_inline_size();
    let inline_size = table.used_table_inline_size(&columns, undistributable, min_caption);

    table.lay_out_captions(inline_size).1
  }

  /// The algorithm for the table of `frame`, none for a box the tree gathered no table parts for.
  pub(crate) fn new(frame: LayoutFrame<'t, 'r>) -> Option<Self> {
    let structure = frame.tree.table_structure(frame.node)?;
    let render_node = frame.tree.layout_box(frame.node);
    let inherited = &render_node.context.style.inherited_data;
    let spacing = if inherited.border_collapse == BorderCollapse::Collapse {
      (LayoutUnit::ZERO, LayoutUnit::ZERO)
    } else {
      let zoom = render_node.context.zoom();
      let spacing = &inherited.border_spacing.0;

      (
        LayoutUnit::from_float(spacing.x.used_px(zoom, 0.0)),
        LayoutUnit::from_float(spacing.y.used_px(zoom, 0.0)),
      )
    };

    Some(Self {
      structure,
      border_padding: BoxStrut::from(frame.style.border.map(LayoutUnit::from_float))
        + frame
          .tree
          .padding(frame.node, frame.space.percentage_resolution_inline_size),
      spacing,
      is_fixed_layout: render_node.is_fixed_table_layout(),
      is_known_to_be_last_table_box: false,
      frame,
    })
  }

  /// Blink's `Layout`.
  fn layout(&mut self) -> Result<LayoutResult, LayoutStatus> {
    let geometry = self.measure_grid();
    self.generate(&geometry)
  }

  #[inline(never)]
  fn measure_grid(&mut self) -> TableGeometry {
    let columns = self.column_constraints();
    let undistributable =
      columns.undistributable_space(self.inline_border_padding(), self.spacing.0);
    let previous = self.resumed().map(|data| data.captions);
    let percentage_inline = self.frame.space.percentage_resolution_inline_size;
    let percentage_block = self.frame.space.percentage_resolution_block_size;
    let min_caption = previous
      .filter(|sizes| {
        sizes.percentage_inline == percentage_inline && sizes.percentage_block == percentage_block
      })
      .map_or_else(|| self.min_caption_inline_size(), |sizes| sizes.min_inline);
    let table_inline_size = self.used_table_inline_size(&columns, undistributable, min_caption);

    let BoxStrut {
      left,
      right,
      top,
      bottom,
    } = self.border_padding;

    self.frame.begin(
      LogicalBoxStrut::from_physical(
        Rect {
          left,
          right,
          top,
          bottom,
        },
        self.frame.style.direction,
      ),
      table_inline_size,
    );
    #[cfg(feature = "fragmentation")]
    if self.is_known_to_be_last_table_box {
      let builder = &mut self.frame.builder;

      builder.should_clone_box_end_decorations = false;
      builder.should_prevent_break_before_block_end_decorations = true;
    }

    let assignable = self.assignable_inline_size(&columns, undistributable, min_caption);
    let column_sizes = columns.sizes(assignable, self.is_fixed_layout);
    let (mut column_locations, has_collapsed_columns) =
      columns.locations(&column_sizes, self.spacing.0, false);

    let inline_size_before_collapse = if column_locations.is_empty() {
      self.empty_table_inline_size(assignable, undistributable, min_caption)
    } else {
      self.size_from_columns(&column_locations)
    };
    let (captions, captions_block_size) =
      if let Some(sizes) = previous.filter(|sizes| sizes.table_inline == table_inline_size) {
        (Vec::new(), sizes.block)
      } else {
        self.lay_out_captions(table_inline_size)
      };
    let (rows, minimal_grid_block_size, total_table_min_block_size) = self.compute_rows(
      inline_size_before_collapse - self.inline_border_padding(),
      &column_locations,
      captions_block_size,
    );

    if has_collapsed_columns {
      column_locations = columns.locations(&column_sizes, self.spacing.0, true).0;
    }

    if column_locations.is_empty() {
      self.spacing = (LayoutUnit::ZERO, LayoutUnit::ZERO);
    }

    let data = Rc::new(Grid {
      structure: Rc::clone(self.structure),
      rows,
      column_locations,
      inline_size: (table_inline_size - self.inline_border_padding() - self.spacing.0 * 2)
        .clamp_negative_to_zero(),
      spacing: self.spacing,
      is_table_block_size_specified: !self.frame.style.size.height.is_auto(),
      rtl: self.frame.style.direction == Direction::Rtl,
    });

    TableGeometry {
      data,
      table_inline_size,
      minimal_grid_block_size,
      total_table_min_block_size,
      caption_sizes: CaptionSizes {
        percentage_inline,
        percentage_block,
        min_inline: min_caption,
        table_inline: table_inline_size,
        block: captions_block_size,
      },
      captions,
    }
  }

  fn used_table_inline_size(
    &self,
    columns: &ColumnConstraints,
    undistributable: LayoutUnit,
    min_caption: LayoutUnit,
  ) -> LayoutUnit {
    if self.frame.space.is_fixed_inline_size {
      self.frame.space.inline_size()
    } else {
      self.table_inline_size(columns, undistributable, min_caption)
    }
  }

  /// Lays every caption out at the table's inline size, Blink's `ComputeCaptionFragments`.
  fn lay_out_captions(
    &mut self,
    table_inline_size: LayoutUnit,
  ) -> (Vec<CaptionResult>, LayoutUnit) {
    let structure = self.structure;
    let captions: Vec<_> = structure
      .children
      .iter()
      .filter(|(_, child)| !matches!(child, TableChild::Section(_)))
      .map(|&(node, _)| {
        self.lay_out_caption(node, table_inline_size, ChildBreakToken::default(), None)
      })
      .collect();
    let block_size = captions.iter().fold(LayoutUnit::ZERO, |total, caption| {
      total + caption.result.size.block_size + caption.margins.top + caption.margins.bottom
    });

    (captions, block_size)
  }

  /// Blink's `LayoutCaption` for the caption `node` resumed at `token`, laid out where a page may
  /// break it when `block_offset` places its margin box.
  fn lay_out_caption(
    &mut self,
    node: BoxId,
    table_inline_size: LayoutUnit,
    token: ChildBreakToken<'_>,
    block_offset: Option<LayoutUnit>,
  ) -> CaptionResult {
    let style = self.frame.tree.layout_style(node);
    let mut margins = self.frame.tree.margins(node, Some(table_inline_size));

    // Blink's `ComputeCaptionMargins`.
    #[cfg(feature = "fragmentation")]
    {
      let mut logical = LogicalBoxStrut {
        block_start: margins.top,
        block_end: margins.bottom,
        ..LogicalBoxStrut::default()
      };

      adjust_margins_for_fragmentation(token.map(Rc::as_ref), false, &mut logical);
      (margins.top, margins.bottom) = (logical.block_start, logical.block_end);
    }

    // Blink's `CreateCaptionConstraintSpace`.
    let mut space = ConstraintSpace::new(Some(table_inline_size), style.direction);

    space.is_new_formatting_context = true;
    space.inline_auto_behavior = AutoSizeBehavior::StretchImplicit;
    space.cache_slot = self.frame.space.cache_slot;
    if let Some(block_offset) = block_offset {
      self
        .frame
        .set_up_child_space(node, block_offset + margins.top, &mut space);
    } else if self.frame.involved_in_block_fragmentation() {
      space.cache_slot = CacheSlot::Measure;
    }

    #[cfg(all(test, feature = "fragmentation"))]
    if block_offset.is_none() {
      self.frame.tree.caption_measures += 1;
    }
    let result = self.frame.lay_out_child(node, &space, token);
    // Blink's `ResolveInlineAutoMargins`.
    let free = table_inline_size - result.size.inline_size - margins.left - margins.right;

    match (style.margin.left.is_auto(), style.margin.right.is_auto()) {
      (true, true) => {
        margins.left = (free / 2).clamp_negative_to_zero();
        margins.right = (free - margins.left).clamp_negative_to_zero();
      }
      (true, false) => margins.left = free.clamp_negative_to_zero(),
      (false, true) => margins.right = free.clamp_negative_to_zero(),
      (false, false) => {}
    }

    CaptionResult { result, margins }
  }

  /// How far a relatively positioned section or caption moves within the table.
  fn relative_offset(
    &self,
    node: BoxId,
    inline_basis: LayoutUnit,
    block_basis: Option<LayoutUnit>,
  ) -> Point<LayoutUnit> {
    compute_relative_offset(
      self.frame.tree.layout_box(node),
      self.frame.space.direction,
      Some(inline_basis.to_float()),
      block_basis.map(LayoutUnit::to_float),
    )
    .map(LayoutUnit::from_float)
  }

  /// Blink's `TableLayoutAlgorithm::GenerateFragment`: the table's captions and sections stacked in
  /// this fragment, resumed where the last one broke.
  fn generate(&mut self, geometry: &TableGeometry) -> Result<LayoutResult, LayoutStatus> {
    let data = &geometry.data;
    let table_inline_size = geometry.table_inline_size;
    let resolver = LengthResolver::new(self.frame.space, self.frame.style);
    let part_inline_basis =
      (table_inline_size - self.inline_border_padding()).clamp_negative_to_zero();
    let part_block_basis = resolver
      .initial_block_size_for_fragment(None, Some(table_inline_size))
      .map(|size| (size - resolver.border_padding.block_sum()).clamp_negative_to_zero());
    let mut minimal_grid_block_size = geometry.minimal_grid_block_size;
    let total_table_min_block_size = geometry.total_table_min_block_size;
    let mut captions = geometry.captions.iter();
    let structure = self.structure;
    let border_padding = self.border_padding;
    let block_spacing = self.spacing.1;
    let is_fragmented = self.frame.involved_in_block_fragmentation();
    let space_left = self.frame.fragmentainer_space_left();
    let resumed = self.resumed();
    let had_entered_table_box = resumed.is_some_and(|resumed| resumed.has_entered_table_box);
    let mut is_past_table_box = resumed.is_some_and(|resumed| resumed.is_past_table_box);
    let mut consumed_table_box_block_size = resumed.map_or(LayoutUnit::ZERO, |resumed| {
      resumed.consumed_table_box_block_size
    });
    // The block-start border is in an earlier fragment, unless a cloned box repeats it.
    let mut includes_block_start =
      !had_entered_table_box || (self.clones_box_decorations() && !is_past_table_box);
    let mut includes_block_end = !is_past_table_box;
    let block_start = if includes_block_start {
      border_padding.top
    } else {
      LayoutUnit::ZERO
    };
    let mut offset = LayoutUnit::ZERO;
    let mut first_baseline = None;
    let mut spacing_after_last_section = LayoutUnit::ZERO;
    let mut has_container_separation = false;
    let mut table_box: Option<TableBoxExtent> = None;
    let mut grid_block_size_inflation = LayoutUnit::ZERO;
    let mut broke_inside = false;
    let mut has_ended_table_box_layout = false;
    let mut sections = Vec::new();

    minimal_grid_block_size -= consumed_table_box_block_size;

    let mut entries = self.frame.entries(&structure.children, |&(node, _)| node);
    let repeated = self.repeated_sections(&entries, data, had_entered_table_box);
    let repeated_footer_block_size = repeated.footer.unwrap_or(LayoutUnit::ZERO);
    let mut has_pending_repeated_footer = repeated.footer.is_some();
    let monolithic_overflow = self.monolithic_overflow();
    // Only content past a non-repeated section overflows a page monolithically.
    let mut has_entered_non_repeated_section = monolithic_overflow > LayoutUnit::ZERO;
    let mut repeated_header_block_size = LayoutUnit::ZERO;

    for (index, token) in entries.by_ref() {
      let (node, child) = structure.children[index];
      let is_header = structure.is_header(child);
      let is_footer = structure.is_footer(child);

      if self.frame.breaks_early_before(node) {
        broke_inside = true;
        has_pending_repeated_footer &= !is_footer;
        break;
      }

      let is_repeated =
        (is_header && repeated.header) || (is_footer && has_pending_repeated_footer);
      let mut new_table_box = None;
      let mut offset_before_repeated_header = offset;
      let mut margins = BoxStrut::default();
      let inline_offset;
      let result;

      if let TableChild::Section(section_index) = child {
        let mut spacing_before = block_spacing;

        if table_box.is_none() {
          // The table box starts at its first section in this fragment.
          new_table_box = Some(TableBoxExtent {
            start: offset,
            end: offset + block_start,
          });
          offset += block_start;
          if had_entered_table_box {
            spacing_before = LayoutUnit::ZERO;
          }
        }

        let offset_for_childless_section = offset;
        let mut space = data.space(self.frame.space, TablePart::Section(section_index));

        if is_repeated {
          offset_before_repeated_header = offset;
          if is_header && monolithic_overflow > LayoutUnit::ZERO {
            // The header goes at the page start, over the monolithic content an earlier page pushed
            // down.
            offset = -monolithic_overflow;
          }
          if is_header && structure.borders.is_collapsed && !includes_block_start {
            // A repeated header draws the collapsed border it shares with the table's start.
            offset += border_padding.top;
          }
          has_pending_repeated_footer &= !is_footer;
          offset += spacing_before;

          // A header repeats again unless this fragment is known to end the table box.
          let may_repeat_again =
            !self.is_known_to_be_last_table_box && (is_header || repeated.header);

          result = self.lay_out_repeated_section(node, &mut space, token, may_repeat_again);
        } else {
          offset += spacing_before;
          // A repeated header takes no part in breaking, so the content after it starts the page as
          // far as breaking goes.
          self
            .frame
            .set_up_child_space(node, offset - repeated_header_block_size, &mut space);
          Self::reserve_space_in_fragmentainer(
            &mut space,
            repeated_header_block_size + repeated_footer_block_size,
          );
          result = self.frame.lay_out_child(node, &space, token);
        }
        inline_offset = border_padding.left + self.spacing.0;
        spacing_after_last_section = block_spacing;
        if structure.sections[section_index].rows.is_empty() {
          // An empty section takes no border spacing before it.
          offset = offset_for_childless_section;
        } else if LayoutFrame::is_child_at_block_end(token) {
          spacing_after_last_section = LayoutUnit::ZERO;
        }
      } else {
        if child == TableChild::BottomCaption && !is_past_table_box {
          // The first bottom caption ends the sections, so the grid's size places it.
          let extent = table_box.get_or_insert(TableBoxExtent {
            start: offset,
            end: offset + block_start,
          });

          (offset, grid_block_size_inflation) = extent.end_layout(
            border_padding.bottom + spacing_after_last_section,
            minimal_grid_block_size,
          );
          has_ended_table_box_layout = true;
          is_past_table_box = space_left.is_none_or(|space_left| extent.end <= space_left);
        }

        // The captions laid out to size the grid serve, unless pages break them.
        let relaid;
        let caption = if is_fragmented {
          relaid = self.lay_out_caption(node, table_inline_size, token, Some(offset));
          &relaid
        } else if let Some(caption) = captions.next() {
          caption
        } else {
          continue;
        };

        margins = caption.margins;
        inline_offset = margins.left;
        result = Rc::clone(&caption.result);
      }

      if !(is_repeated && Self::is_repeated(token))
        && self.frame.break_before_child_if_needed(
          node,
          &result,
          margins.top + offset - repeated_header_block_size,
          has_container_separation,
        )?
      {
        broke_inside = true;
        break;
      }
      offset += margins.top;

      let location = Point::new(inline_offset, offset);
      let relative_offset = self.relative_offset(node, part_inline_basis, part_block_basis);

      offset += result.size.block_size + margins.bottom;
      if let TableChild::Section(_) = child {
        if first_baseline.is_none() {
          first_baseline = result.first_baseline.map(|baseline| location.y + baseline);
        }
        has_entered_non_repeated_section |= !is_repeated;
        if is_repeated && is_header {
          repeated_header_block_size = offset - offset_before_repeated_header + block_spacing;
          if monolithic_overflow > LayoutUnit::ZERO {
            offset = offset.max(offset_before_repeated_header);
          }
        }
        table_box = table_box.or(new_table_box);
        if let Some(extent) = table_box.as_mut() {
          extent.end = offset;
        }
        if self.frame.places_children() {
          sections.push(PlacedChild {
            node,
            fragment_index: 0,
            location: location + relative_offset,
            result: Rc::clone(&result),
          });
        }
      } else {
        is_past_table_box |= child == TableChild::BottomCaption;
      }
      self
        .frame
        .place_moved(node, token, location, relative_offset, result);
      has_container_separation |= !is_repeated;
      if self.frame.has_inflow_child_break_inside() {
        broke_inside = true;
        break;
      }
    }

    if table_box.is_none() && !is_past_table_box && !broke_inside {
      table_box = Some(TableBoxExtent {
        start: offset,
        end: offset + block_start,
      });
    }
    let pending_footer = structure
      .children
      .iter()
      .find(|(_, child)| structure.is_footer(*child))
      .filter(|_| has_pending_repeated_footer && table_box.is_some())
      .map(|&(node, _)| {
        (
          Point::new(border_padding.left + self.spacing.0, offset),
          self.relative_offset(node, part_inline_basis, part_block_basis),
          repeated_footer_block_size,
        )
      });

    if self.finish_children(
      data,
      entries,
      pending_footer,
      has_entered_non_repeated_section,
    ) {
      self.frame.see_all_children();
    }
    if let Some(extent) = table_box.as_mut()
      && !is_past_table_box
    {
      if broke_inside {
        // A break inside fills the page, and the border spacing after the sections goes.
        extent.end = space_left.map_or(extent.end, |space_left| extent.end.max(space_left));
        spacing_after_last_section = LayoutUnit::ZERO;
      } else if let Some(space_left) = space_left {
        // The border spacing after the sections stops at the page end.
        spacing_after_last_section = spacing_after_last_section
          .min(space_left - offset - border_padding.bottom)
          .clamp_negative_to_zero();
      }
      if !has_ended_table_box_layout {
        (offset, grid_block_size_inflation) = extent.end_layout(
          border_padding.bottom + spacing_after_last_section,
          minimal_grid_block_size,
        );
        has_ended_table_box_layout = true;
        is_past_table_box =
          !broke_inside && space_left.is_none_or(|space_left| extent.end <= space_left);
      }
    }
    includes_block_start &= table_box.is_some();
    includes_block_end &= is_past_table_box || (self.clones_box_end() && table_box.is_some());

    let mut block_size = offset.clamp_negative_to_zero();
    let mut intrinsic_block_size = block_size - grid_block_size_inflation;

    if !has_ended_table_box_layout && !is_past_table_box {
      // The block-end border, padding, and spacing count, so finishing decides whether they fit.
      let block_end = border_padding.bottom + spacing_after_last_section;

      intrinsic_block_size += block_end;
      block_size += block_end;
    }

    let previously_consumed_block_size = self.frame.previously_consumed_block_size();
    let space = self.frame.space;

    block_size += previously_consumed_block_size;
    if space.is_fixed_block_size {
      block_size = space.available_block_size.unwrap_or_default();
      if space.min_block_size_should_encompass_intrinsic_size() {
        block_size = block_size.max(previously_consumed_block_size + intrinsic_block_size);
      }
    }
    (block_size, intrinsic_block_size) = self
      .frame
      .finish_fragmentation(block_size, intrinsic_block_size)?;
    if is_fragmented && let Some(extent) = table_box.as_mut() {
      // Finishing may have shrunk the fragment, and the grid with it.
      extent.end = extent.end.min(block_size);
    }

    let grid_rect = table_box.map_or((LayoutUnit::ZERO, LayoutUnit::ZERO), |extent| {
      (extent.start, extent.end - extent.start)
    });
    let has_entered_table_box = had_entered_table_box || table_box.is_some();

    consumed_table_box_block_size += grid_rect.1;

    let table_box_continues = table_box.is_some() && !is_past_table_box && broke_inside;

    self.keep_for_next_fragment(
      TableBreakTokenData {
        captions: geometry.caption_sizes,
        rows: Rc::clone(&data.rows),
        total_table_min_block_size,
        consumed_table_box_block_size,
        has_entered_table_box,
        is_past_table_box,
      },
      !table_box_continues,
      repeated.header,
      (includes_block_start, includes_block_end),
    )?;

    let size = LogicalSize::new(table_inline_size, block_size);
    let mut result = LayoutResult::of_box(size, self.frame.style, space);

    if self.frame.places_children() {
      result.content = Some(FragmentContent::Table(Rc::new(TableFragment::new(
        self.frame.tree.layout_box(self.frame.node),
        data,
        &sections,
        grid_rect,
      ))));
    }
    self.frame.lay_out_out_of_flow(&mut result);
    result.intrinsic_block_size = intrinsic_block_size;
    result.bfc_line_offset = space.bfc_offset.line_offset;
    result.bfc_block_offset = Some(space.bfc_offset.block_offset);
    result.first_baseline = first_baseline;
    Ok(self.frame.finish(result))
  }
}

impl LayoutTree<'_> {
  pub(super) fn padding(&self, node: BoxId, basis: Option<LayoutUnit>) -> BoxStrut {
    self.layout_style(node).resolved_padding(basis).into()
  }

  pub(super) fn margins(&self, node: BoxId, basis: Option<LayoutUnit>) -> BoxStrut {
    self
      .layout_style(node)
      .margin
      .as_ref()
      .map(|margin| margin.resolve_or_zero(basis))
      .into()
  }
}

impl ConstraintSpace {
  /// Blink's `SetupTableCellConstraintSpaceBuilder`: a space fixing a cell's inline size, and its
  /// block size when there is one.
  pub(super) fn for_table_cell(
    cell_style: &LayoutStyle,
    is_table_block_size_specified: bool,
    inline_size: LayoutUnit,
    block_size: Option<LayoutUnit>,
    is_initial_block_size_indefinite: bool,
    percentage_inline_size: LayoutUnit,
    cache_slot: CacheSlot,
  ) -> Self {
    let mut space = Self::new(Some(inline_size), cell_style.direction);

    space.is_new_formatting_context = true;
    space.is_table_cell = true;
    space.is_restricted_block_size_table_cell =
      is_table_block_size_specified || matches!(cell_style.size.height, LayoutLength::Fixed(_));
    space.is_fixed_inline_size = true;
    space.available_block_size = block_size;
    space.is_fixed_block_size = block_size.is_some();
    space.is_initial_block_size_indefinite = is_initial_block_size_indefinite;
    space.percentage_resolution_inline_size = Some(percentage_inline_size);
    space.cache_slot = cache_slot;
    space
  }
}

impl LayoutBox {
  /// Blink's `ComputedStyle::IsFixedTableLayout`: `table-layout: fixed` with a `width` that is
  /// neither `auto` nor `max-content`.
  pub(crate) fn is_fixed_table_layout(&self) -> bool {
    let style = &self.context.style;

    style.base_data.table_layout == StyleTableLayout::Fixed
      && !style.box_data.width.is_auto()
      && style.box_data.width != StyleSize::MaxContent
  }
}

impl BoxRef<'_> {
  /// Whether a cell holds in-flow content, as Blink's `FinalizeTableCellLayout` asks of the
  /// fragments it built.
  pub(crate) fn has_table_cell_content(self) -> bool {
    self.has_own_inline_content() || self.children().any(|child| !child.is_out_of_flow())
  }
}

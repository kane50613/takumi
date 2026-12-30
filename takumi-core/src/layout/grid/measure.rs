//! How large the tracks of a grid and of its subgrids are, from what their items contribute.
//!
//! Follows Blink's [`GridLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/grid_layout_algorithm.cc)
//! under the notice in LICENSE-CHROMIUM.

use std::{mem::take, rc::Rc};

use super::{
  Axis, GridLayoutAlgorithm,
  baselines::column_baseline,
  item::GridItem,
  sizing::{Contribution, SizingConstraint, TrackSizing, align_tracks},
  subgrid::{GridSizingTree, GridSubtree},
  tracks::{GridTracks, TrackBaselines, TrackProperties},
};
use crate::{
  layout::{
    constraint_space::ConstraintSpace,
    fragmentation_layout_input::FragmentationLayoutInput,
    frame::LayoutFrame,
    layout_style::LayoutLength,
    length_utils::{LengthResolver, margins_for},
    min_max_sizes::{MinMaxSizes, MinMaxSizesResult},
    tree::LayoutTree,
  },
  layout_unit::LayoutUnit,
};

/// When items align their baselines: in one axis before it is sized, once every track is sized,
/// first for the nested subgrids the first pass had to leave out.
#[derive(Clone, Copy)]
enum BaselinePass<'a> {
  Measure(&'a [Rc<GridSubtree>], Axis),
  Deferred,
  Layout(&'a [Rc<GridSubtree>]),
}

/// Drops the intrinsic sizes kept for subgrids whose inherited tracks changed, and with them those
/// of every subgrid around one.
fn refresh_sizes(
  tree: &mut LayoutTree<'_>,
  grids: &GridSizingTree,
  index: usize,
  axis: Axis,
) -> bool {
  let mut is_stale = false;

  for child in grids.children(index) {
    is_stale |= refresh_sizes(tree, grids, child, axis);
  }

  let grid = &grids.grids[index];

  if grid.data.is_standalone_in(axis)
    && let Some(cache) = &mut tree.node_state_mut(grid.node).layout_grid
  {
    is_stale = cache.refresh_subgrid_sizes(&grid.data, is_stale);
  }
  is_stale
}

impl<'r> GridLayoutAlgorithm<'_, 'r> {
  /// The intrinsic sizes in `axis` of subgrid `index`, which its parent grid sizes in the other.
  /// Rows have one.
  pub(super) fn subgrid_sizes(
    tree: &mut LayoutTree<'r>,
    grids: &mut GridSizingTree,
    index: usize,
    space: &ConstraintSpace,
    axis: Axis,
  ) -> MinMaxSizes {
    let node = grids.grids[index].node;

    if let Some(sizes) = tree
      .node_state(node)
      .layout_grid
      .as_ref()
      .and_then(|cache| cache.subgrid_sizes())
    {
      return sizes;
    }

    let input = FragmentationLayoutInput::default();
    let mut grid = GridLayoutAlgorithm::new(LayoutFrame::new(tree, node, space, &input), None);
    let mut measure = |constraint| {
      grid.size_own_tracks(grids, index, axis, constraint);
      axis.sum(grid.border_padding) + grids.grids[index].data[axis].tracks.total_size()
    };
    let sizes = match axis {
      Axis::Rows => MinMaxSizes::both(measure(SizingConstraint::MaxContent)),
      Axis::Columns => MinMaxSizes {
        min_size: measure(SizingConstraint::MinContent),
        max_size: measure(SizingConstraint::MaxContent),
      },
    };

    tree
      .node_state_mut(node)
      .layout_grid
      .get_or_insert_default()
      .keep_subgrid_sizes(sizes, &grids.grids[index].data);
    sizes
  }

  /// Blink's `ForEachSubgrid`: runs `each` with every subgrid of grid `index`, its inline size
  /// resolved from its own columns when it `measures` them.
  fn for_each_subgrid(
    &mut self,
    grids: &mut GridSizingTree,
    index: usize,
    measures: bool,
    each: &mut dyn FnMut(&mut GridLayoutAlgorithm<'_, 'r>, &mut GridSizingTree, usize),
  ) {
    let input = FragmentationLayoutInput::default();
    let mut child = index + 1;

    while child < grids.grids[index].end
      && let Some(place) = grids.grids[child].parent
    {
      let (item, data) = grids.item(place);
      let (space, _) = self.item_space(item, data, None, None);
      let (node, is_measured) = (item.node, measures && !item[Axis::Columns].is_subgridded);

      each(
        &mut GridLayoutAlgorithm::for_subgrid(
          self.frame.tree,
          node,
          &space,
          &input,
          is_measured.then_some((&mut *grids, child)),
        ),
        grids,
        child,
      );
      child = grids.grids[child].end;
    }
  }

  /// Blink's `InitializeTrackSizes`: the sets of grid `index` and its subgrids before sizing, in one
  /// axis or in both.
  fn initialize_sizes(&mut self, grids: &mut GridSizingTree, index: usize, only: Option<Axis>) {
    let parent = grids.grids[index].parent;
    let mut data = take(&mut grids.grids[index].data);

    for axis in Axis::BOTH {
      if only.is_some_and(|only| only != axis) {
        continue;
      }
      self.build_sets(grids, parent, axis, &mut data);

      let items = &mut grids.grids[index].items;
      let tracks = &mut data[axis].tracks;

      if !tracks.is_own {
        for item in items.own_mut() {
          item[axis].locate_in(tracks);
        }
        continue;
      }
      items.locate_in(tracks, axis);
      if tracks.has(TrackProperties::NON_DEFINITE) {
        grids.has_indefinite_subgrid |= parent.is_some();
        tracks.place_sets(axis.edges(self.border_padding).0, |set| set.growth_limit);
      } else {
        self.finish_tracks(tracks, axis);
      }

      let set_count = data[axis].tracks.set_count();

      if let Some(baselines) = &mut data[axis].baselines {
        *baselines = TrackBaselines::new(set_count);
      }
    }
    grids.grids[index].data = data;
    self.for_each_subgrid(grids, index, false, &mut |grid, grids, child| {
      grid.initialize_sizes(grids, child, only);
    });
  }

  /// Blink's `FinalizeSetsGeometry`.
  fn finish_tracks(&self, tracks: &mut GridTracks, axis: Axis) {
    let (start, gutter) = align_tracks(tracks, self.alignment(axis), self.available[axis].size);

    tracks.gutter = gutter;
    tracks.place_sets(axis.edges(self.border_padding).0 + start, |set| {
      Some(set.base_size)
    });
  }

  /// Blink's `ContributionSizeForGridItem`: the outer size of `item` that `contribution` asks for. An
  /// item of a subgrid is measured in it and contributes to the tracks of grid `index`.
  fn contribution(
    &mut self,
    grids: &mut GridSizingTree,
    index: usize,
    contribution: Contribution,
    axis: Axis,
    item: &mut GridItem,
  ) -> LayoutUnit {
    let node = item.node;
    let style = self.frame.tree.layout_style(node);
    let direction = self.direction();
    let (local, data) = grids.local_item(index, item);
    let (mut space, _) = self.item_space(local, data, Some(axis), None);
    let margins = margins_for(style, space.percentage_resolution_inline_size, direction);
    let tracks = &data[axis].tracks;
    let extra = tracks.extra_margins(local[axis].sets);
    let outside = axis.sum(margins) + extra.0 + extra.1;

    if contribution == Contribution::FreeSpace {
      return outside.clamp_negative_to_zero();
    }

    let span_size = tracks.span_size(local[axis].sets);
    let shared_baseline = if item[axis].aligns_baseline() {
      grids.grids[index].data.baseline(axis, item)
    } else {
      None
    };
    let start = axis.edges(margins).0 + extra.0;
    // How far aligning `baseline` pushes the item down in its tracks.
    let shim = |baseline: LayoutUnit| {
      shared_baseline.map_or(LayoutUnit::ZERO, |shared| shared - baseline - start)
    };
    let subgrid = item.is_subgrid().then_some(item.subgrid_index);
    let (size, min_size, overflow) = match axis {
      Axis::Columns => (&style.size.width, &style.min_size.width, style.overflow.x),
      Axis::Rows => (&style.size.height, &style.min_size.height, style.overflow.y),
    };
    let mut is_max_content = matches!(
      contribution,
      Contribution::MaxContentMinimums | Contribution::MaxContentMaximums
    );
    let mut limit = None;

    if contribution == Contribution::IntrinsicMinimums {
      match size {
        LayoutLength::MaxContent => is_max_content = true,
        LayoutLength::MinContent | LayoutLength::MinIntrinsic | LayoutLength::Fixed(_) => {}
        // CSS Grid §6.6. An automatic minimum can use content only on an auto track, and a
        // multi-track span must not cross a flexible track.
        _ if min_size.is_auto()
          && overflow.is_clip_or_visible()
          && item[axis].spans(TrackProperties::AUTO_MINIMUM)
          && (item[axis].span.size() == 1 || !item[axis].spans(TrackProperties::FLEXIBLE)) =>
        {
          let padding = axis.sum(LengthResolver::new(&space, style).border_padding);

          limit = span_size.map(|size| (size, padding));
        }
        _ => {
          let resolver = LengthResolver::new(&space, style);
          let size = if axis == Axis::Rows {
            resolver.resolve_initial_min_block_length(min_size)
          } else {
            let sizes = subgrid.map(|subgrid| {
              let is_standalone = grids.grids[subgrid].data.is_standalone_in(Axis::Columns);
              let sizes = is_standalone.then(|| {
                Self::subgrid_sizes(self.frame.tree, grids, subgrid, &space, Axis::Columns)
              });

              MinMaxSizesResult::new(sizes.unwrap_or_default(), false)
            });

            resolver.resolve_min_inline_length(
              &mut |ty| sizes.unwrap_or_else(|| self.frame.tree.min_max_sizes(node, &space, ty)),
              min_size,
            )
          };

          return (size + outside).clamp_negative_to_zero();
        }
      }
    }

    let mut size = LayoutUnit::ZERO;
    let mut shift = LayoutUnit::ZERO;

    // A row measured in an indefinite column first fixes the item's width to its max-content.
    if axis == Axis::Columns || (subgrid.is_none() && space.available_inline_size.is_none()) {
      let sizes = if let Some(subgrid) = subgrid {
        let sizes = Self::subgrid_sizes(self.frame.tree, grids, subgrid, &space, Axis::Columns);

        LengthResolver::new(&space, style)
          .min_and_max_content_contribution(&mut |_| MinMaxSizesResult::new(sizes, false))
      } else {
        self
          .frame
          .tree
          .min_and_max_content_contribution(node, &space)
      };

      item.depends_on_block_size |= sizes.depends_on_block_constraints;
      grids.has_block_size_dependent_item |= sizes.depends_on_block_constraints;
      size = if is_max_content || axis == Axis::Rows {
        sizes.sizes.max_size
      } else {
        sizes.sizes.min_size
      };
      shift = shim(match axis {
        Axis::Columns => column_baseline(direction, size),
        Axis::Rows => size,
      });
    }
    if axis == Axis::Rows {
      if let Some(subgrid) = subgrid {
        let height =
          Self::subgrid_sizes(self.frame.tree, grids, subgrid, &space, Axis::Rows).max_size;

        size = LengthResolver::new(&space, style)
          .block_size_for_fragment(Some(height), space.available_inline_size)
          .unwrap_or(height);
      } else {
        if space.available_inline_size.is_none() {
          space.available_inline_size = Some(size + shift);
          space.is_fixed_inline_size = true;
        }

        if shared_baseline.is_none()
          && let Some(height) = self.frame.tree.definite_item_block_size(node, &space)
        {
          size = height;
        } else {
          space.skip_measure_baselines = shared_baseline.is_none();
          let result = self.frame.tree.layout(node, &space);
          size = result.size.block_size;
          shift = shim(item.baseline(axis, direction, &result));
        }
      }
    }

    let mut total = size + shift + outside;

    if let Some((limit, padding)) = limit {
      total = total.min(limit.max(outside + shift + padding));
    }
    total.clamp_negative_to_zero()
  }

  /// Blink's `AccommodateSubgridExtraMargins`: the sets at the edges of a subgrid in `tracks` grow to
  /// its margin, border, and padding, which no item on its edge may carry.
  fn fit_subgrid_margins(
    grids: &GridSizingTree,
    index: usize,
    axis: Axis,
    tracks: &mut GridTracks,
  ) {
    for item in &grids.grids[index].items.all {
      if !item[axis].sizes_items || !item[axis].spans(TrackProperties::INTRINSIC) {
        continue;
      }

      let subgrid = &grids.grids[item.subgrid_index].data[axis].tracks;
      let (mut start, mut end) = subgrid.extra_margins((0, subgrid.set_count()));
      let (first, last) = (item[axis].sets.0, item[axis].sets.1 - 1);

      if item.runs_against(axis) {
        (start, end) = (end, start);
      }
      if first >= last {
        (start, end) = (start + end, LayoutUnit::ZERO);
      }
      for (set, margin) in [(first, start), (last, end)] {
        let set = &mut tracks.sets[set];

        if set.size.min.is_intrinsic() && set.base_size < margin {
          set.set_base_size(margin);
        }
      }
    }
  }

  /// Blink's `ComputeUsedTrackSizes` for grid `index`.
  fn size_own_tracks(
    &mut self,
    grids: &mut GridSizingTree,
    index: usize,
    axis: Axis,
    constraint: SizingConstraint,
  ) {
    let available = &self.available[axis];
    let sizing = TrackSizing {
      axis,
      available: available.size,
      min_available: available.min,
      constraint,
      alignment: self.alignment(axis),
    };

    grids.grids[index].data[axis].tracks.build_sets(
      &self.style.axes[axis],
      available.size,
      self.gutter(axis, LayoutUnit::ZERO),
    );

    // The contributions read the offsets the tracks had before sizing.
    let mut tracks = grids.grids[index].data[axis].tracks.clone();

    Self::fit_subgrid_margins(grids, index, axis, &mut tracks);

    let mut items = take(&mut grids.grids[index].items);

    sizing.run(&mut tracks, &mut items.all, |contribution, item| {
      self.contribution(grids, index, contribution, axis, item)
    });
    grids.grids[index].items = items;
    grids.grids[index].data[axis].tracks = tracks;
  }

  /// Blink's `CompleteTrackSizingAlgorithm`: sizes the tracks of grid `index`, then those of its
  /// subgrids in them. Whether, when it `watches_rows`, the rows of an item whose inline size depends
  /// on them changed.
  fn size_subtree(
    &mut self,
    grids: &mut GridSizingTree,
    index: usize,
    axis: Axis,
    constraint: SizingConstraint,
    watches_rows: bool,
  ) -> bool {
    let mut is_changed = false;
    let tracks = &grids.grids[index].data[axis].tracks;

    if tracks.has(TrackProperties::NON_DEFINITE) {
      if tracks.is_own {
        self.size_own_tracks(grids, index, axis, constraint);

        let grid = &mut grids.grids[index];
        let watched: Vec<_> = grid
          .items
          .own()
          .iter()
          .filter(|item| watches_rows && item.depends_on_block_size)
          .map(|item| item[Axis::Rows].sets)
          .map(|sets| (sets, grid.data.rows.tracks.span_size(sets)))
          .collect();

        self.finish_tracks(&mut grid.data[axis].tracks, axis);
        is_changed = watched
          .into_iter()
          .any(|(sets, size)| grid.data.rows.tracks.span_size(sets) != size);
      } else {
        let mut data = take(&mut grids.grids[index].data);

        self.build_sets(grids, grids.grids[index].parent, axis, &mut data);
        grids.grids[index].data = data;
      }
    }
    self.for_each_subgrid(grids, index, true, &mut |grid, grids, child| {
      is_changed |= grid.size_subtree(grids, child, axis, constraint, watches_rows && !is_changed);
    });
    is_changed
  }

  fn size_axis(
    &mut self,
    grids: &mut GridSizingTree,
    axis: Axis,
    constraint: SizingConstraint,
    watches_rows: bool,
  ) -> bool {
    refresh_sizes(self.frame.tree, grids, 0, axis);
    if grids.has_baselines {
      let finished = grids.finish(0);

      self.align_baselines(grids, 0, BaselinePass::Measure(&finished, axis));
    }
    self.size_subtree(grids, 0, axis, constraint, watches_rows)
  }

  /// CSS Grid §11.1. Intrinsic widths need rows only when an item's width depends on its height. A
  /// layout also resolves the grid's height, and returns its intrinsic one.
  pub(super) fn size_grid(
    &mut self,
    grids: &mut GridSizingTree,
    constraint: SizingConstraint,
  ) -> LayoutUnit {
    let is_layout = constraint == SizingConstraint::Layout;
    let mut intrinsic_block_size = LayoutUnit::ZERO;

    self.initialize_sizes(grids, 0, None);
    self.size_axis(grids, Axis::Columns, constraint, false);

    let is_dependent = grids.has_block_size_dependent_item;

    if is_layout || is_dependent {
      let mut repeats = self.size_axis(grids, Axis::Rows, constraint, true);

      if is_layout {
        let rows = &mut grids.grids[0].data.rows.tracks;
        let style = self.frame.style;

        intrinsic_block_size = self.intrinsic_block_size(rows);
        // The second track pass positions the items. The grid keeps the first pass's height.
        if self.measures_size_only() {
          return intrinsic_block_size;
        }
        if self.available.rows.size.is_none()
          || (style.aspect_ratio.is_some()
            && style.overflow.y.is_clip_or_visible()
            && style.min_size.height.is_auto())
        {
          let size = self.block_size(intrinsic_block_size, self.border_padding)
            - self.border_padding.block_sum();
          let size = size.clamp_negative_to_zero();

          self.available.rows.size = Some(size);
          self.available.rows.min = size;
          self.available.rows.max = size;
          repeats |= self.depends_on_block_size(rows);
          if !repeats && style.align_content != Default::default() {
            self.finish_tracks(rows, Axis::Rows);
          }
        }
      }
      if repeats || (is_dependent && grids.has_indefinite_subgrid) {
        self.initialize_sizes(grids, 0, Some(Axis::Columns));
        self.size_axis(grids, Axis::Columns, constraint, false);
      }
      if is_layout && repeats {
        self.initialize_sizes(grids, 0, Some(Axis::Rows));
        self.size_axis(grids, Axis::Rows, constraint, false);
      }
    }
    intrinsic_block_size
  }

  /// Blink's `NeedsAdditionalLayoutPass`: whether `rows` come out otherwise in the block size they
  /// gave the grid.
  fn depends_on_block_size(&self, rows: &GridTracks) -> bool {
    let (space, style) = (self.frame.space, self.frame.style);

    style.row_gap.has_percent()
      || rows.has(TrackProperties::DEPENDS_ON_AVAILABLE_SIZE)
      || (space.is_initial_block_size_indefinite
        && LengthResolver::new(space, style)
          .block_size_for_fragment(None, self.inline_size)
          .is_some())
  }

  /// Blink's `ComputeIntrinsicBlockSizeIgnoringChildren` without the border and padding.
  pub(super) fn rows_size_ignoring_children(&mut self) -> LayoutUnit {
    let mut grids = self.build_tree(true).0;

    self.initialize_sizes(&mut grids, 0, Some(Axis::Rows));
    self.size_axis(&mut grids, Axis::Rows, SizingConstraint::Layout, false);
    grids.grids[0]
      .data
      .rows
      .tracks
      .total_span_size()
      .unwrap_or_default()
  }

  /// Blink's `CompleteFinalBaselineAlignment`: the baselines items align to in the finished tracks.
  pub(super) fn align_final_baselines(&mut self, grids: &mut GridSizingTree) {
    if grids.has_deferred_baseline {
      self.align_baselines(grids, 0, BaselinePass::Deferred);
    }
    if grids.has_baselines {
      let finished = grids.finish(0);

      self.align_baselines(grids, 0, BaselinePass::Layout(&finished));
    }
  }

  /// Blink's `ComputeGridItemBaselines` for grid `index` and its subgrids. Those unresolved come
  /// first. Otherwise a subgrid takes the baselines its parent aligned.
  fn align_baselines(&mut self, grids: &mut GridSizingTree, index: usize, pass: BaselinePass<'_>) {
    let mut visit = |grid: &mut GridLayoutAlgorithm<'_, 'r>, grids: &mut GridSizingTree, child| {
      grid.align_baselines(grids, child, pass);
    };
    let deferred;
    let (finished, root, only) = match pass {
      BaselinePass::Measure(finished, axis) => (finished, 0, Some(axis)),
      BaselinePass::Layout(finished) => (finished, 0, None),
      BaselinePass::Deferred => {
        self.for_each_subgrid(grids, index, true, &mut visit);

        let data = &grids.grids[index].data;

        if !Axis::BOTH
          .into_iter()
          .any(|axis| data[axis].tracks.is_own && data[axis].baselines.is_some())
        {
          return;
        }
        deferred = grids.finish(index);
        (&deferred[..], index, None)
      }
    };
    let is_deferred = matches!(pass, BaselinePass::Deferred);

    for axis in Axis::BOTH {
      if only.is_some_and(|only| only != axis) {
        continue;
      }

      let grid = &grids.grids[index];

      if grid.data[axis].tracks.is_own {
        if grid.data[axis].baselines.is_some() {
          self.align_items(grids, index, axis, (finished, root), pass);
        }
      } else if !is_deferred && let Some(place) = grid.parent {
        let (item, outer) = grids.item(place);
        let Some(baselines) = &outer[axis].baselines else {
          continue;
        };
        let tracks = &outer[axis].tracks;
        let baselines = baselines.for_subgrid(tracks, &self.subgrid_edges(item, tracks, axis));

        grids.grids[index].data[axis].baselines = Some(baselines);
      }
    }
    if !is_deferred {
      self.for_each_subgrid(grids, index, true, &mut visit);
    }
  }

  /// Grows the baselines of grid `index` in `axis` to those of its items, subgrids laid out in the
  /// tracks in `finished`, which starts at grid `root`.
  fn align_items(
    &mut self,
    grids: &mut GridSizingTree,
    index: usize,
    axis: Axis,
    (finished, root): (&[Rc<GridSubtree>], usize),
    pass: BaselinePass<'_>,
  ) {
    let is_deferred = matches!(pass, BaselinePass::Deferred);
    let measured = matches!(pass, BaselinePass::Measure(..)).then_some(axis);
    let direction = self.direction();
    let data = &mut grids.grids[index].data[axis];

    // The deferred pass adds the subgrids' baselines to those track sizing found.
    if !is_deferred {
      data.baselines = Some(TrackBaselines::new(data.tracks.set_count()));
    }
    for item_index in 0..grids.grids[index].items.all.len() {
      let item = &grids.grids[index].items.all[item_index];

      if !item[axis].asks_for_baseline()
        || !item[axis].is_sized
        || (is_deferred && !item.is_subgrid())
      {
        continue;
      }

      let subtree = item
        .is_subgrid()
        .then(|| &finished[item.subgrid_index - root]);

      // A nested subgrid lays out in resolved tracks alone.
      if subtree.is_some_and(|subtree| subtree.is_unresolved) {
        grids.has_deferred_baseline = true;
        continue;
      }

      let node = item.node;
      let style = self.frame.tree.layout_style(node);
      let (local, data) = grids.local_item(index, item);
      let (space, _) = self.item_space(
        local,
        data,
        measured,
        subtree.filter(|_| measured.is_none()).cloned(),
      );
      let margins = margins_for(style, space.percentage_resolution_inline_size, direction);
      let start = axis.edges(margins).0 + data[axis].tracks.extra_margins(local[axis].sets).0;
      let result = self.frame.tree.layout(node, &space);
      let grid = &mut grids.grids[index];
      let item = &mut grid.items.all[item_index];

      item.set_alignment_fallback(
        axis,
        style,
        axis == Axis::Columns || result.first_baseline.is_none(),
      );
      if item[axis].aligns_baseline()
        && let Some(baselines) = &mut grid.data[axis].baselines
      {
        baselines.grow(
          item[axis].sets.0,
          start + item.baseline(axis, direction, &result),
        );
      }
    }
  }
}

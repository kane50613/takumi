//! The scenes of a paged layout: which root fragments paint on each page.

use std::collections::hash_map::Entry;

use rustc_hash::{FxHashMap, FxHashSet};

use super::BuildTrace;
use super::stacking_context::StackingContextNode;
use super::{RootFragment, Scene, SceneLayers, SceneView, build_layers};
use crate::{
  error::Result,
  geometry::{Point, Size, transformed_rect_extents},
  layout::tree::{BoxId, Boxes, LayoutResults},
  paint_chunk::PaintChunk,
  paint_property::PropertyTrees,
};
use crate::{
  layout::page_sizes::{PageSizer, PageSizes},
  paint_chunk::ChunkPart,
};

/// The scene of every page stacked, which the windows of [`SceneRef`] are checked against.
pub struct PagedScene {
  pub(super) scene: Scene,
  page_count: usize,
}

impl PagedScene {
  /// Lays `boxes` out on at most `max_pages` pages sized as `sizer` says and builds the scene of
  /// them all.
  pub fn lay_out(
    boxes: Boxes,
    sizer: PageSizer,
    max_pages: usize,
    paint_bounds: bool,
  ) -> Result<Self> {
    let (results, sizes) = LayoutResults::compute_pages(&boxes, sizer, max_pages)?;
    let page_count = sizes.len();
    // A page the root starts after holds none of it.
    let roots = page_roots(&results, &sizes, &(0..page_count).collect::<Vec<_>>());
    let layers = build_layers(&boxes, &results, paint_bounds, &roots, None)?;
    let scene = Scene::new(boxes, results, layers, sizes.size(0));

    Ok(Self { scene, page_count })
  }

  /// The number of pages.
  pub fn page_count(&self) -> usize {
    self.page_count
  }

  /// The scene of every page stacked.
  pub fn into_scene(self) -> Scene {
    self.scene
  }
}

/// The scene of some of a paged layout's root fragments, built from the layout so far. It borrows
/// the tree and the layout instead of owning them, so painting one page does not keep the rest.
pub struct SceneRef<'a> {
  /// The boxes.
  pub boxes: &'a Boxes,
  /// The layout.
  pub results: &'a LayoutResults,
  /// Its stacking contexts; the first is the synthetic root.
  pub contexts: Vec<StackingContextNode>,
  /// The clips and effects its boxes paint under.
  pub properties: PropertyTrees,
}

impl<'a> SceneRef<'a> {
  /// The scene of the root's fragments on `pages`, which stack as in [`PagedScene`], provided
  /// `pages` holds every page [`PageWindows`] names for it.
  pub fn window(
    boxes: &'a Boxes,
    layout: &'a LayoutResults,
    sizes: &PageSizes,
    pages: &[usize],
    paint_bounds: bool,
  ) -> Result<Self> {
    let layers = build_layers(
      boxes,
      layout,
      paint_bounds,
      &page_roots(layout, sizes, pages),
      None,
    )?;

    Ok(Self::of_layers(boxes, layout, layers))
  }

  /// The scene `layers` stacks.
  pub(crate) fn of_layers(
    boxes: &'a Boxes,
    layout: &'a LayoutResults,
    layers: SceneLayers,
  ) -> Self {
    let SceneLayers {
      contexts,
      properties,
    } = layers;

    Self {
      boxes,
      results: layout,
      contexts,
      properties,
    }
  }

  /// The scene as the painters read it.
  pub fn view(&self) -> SceneView<'_> {
    SceneView {
      boxes: self.boxes,
      results: self.results,
      contexts: &self.contexts,
      properties: &self.properties,
    }
  }
}

/// Blink's `BlockEndScrollableOverflow` of page `page`'s root fragment, which the paginated root
/// adds pages for: how far down its boxes' border boxes reach once transformed, leaving out the
/// boxes inside one that clips its overflow, and their line boxes with them. `None` when the page
/// holds no root fragment.
pub(crate) fn scrollable_block_end(
  boxes: &Boxes,
  layout: &LayoutResults,
  sizes: &PageSizes,
  page: usize,
) -> Result<Option<f32>> {
  let roots = page_roots(layout, sizes, &[page]);

  if roots.is_empty() {
    return Ok(None);
  }

  let layers = build_layers(boxes, layout, false, &roots, None)?;
  let mut seen = FxHashSet::default();
  let mut end = None::<f32>;

  for chunk in PaintChunk::in_paint_order(&layers.contexts) {
    let node = chunk.node;

    if !seen.insert((node.node_id, node.fragment_index)) {
      continue;
    }

    let mut clip = node.properties.border_box.clip;
    let mut clipped = false;

    while let Some(id) = clip {
      let clip_node = layers.properties.clip(id);

      clipped |= clip_node.clips_block_end();
      clip = clip_node.parent;
    }
    if clipped {
      continue;
    }

    let fragment = layout.fragment_layout(node.node_id, node.fragment_index)?;
    let content = fragment.content_box_offset();
    let lines = layout
      .fragment_items(node.node_id, node.fragment_index)
      .and_then(|items| {
        let (first, last) = (items.line_boxes().first()?.0, items.line_boxes().last()?.1);

        Some((
          Point::new(content.x, content.y + first),
          Size {
            width: fragment.content_box_width(),
            height: last - first,
          },
        ))
      });
    let reaches = [(Point::ZERO, fragment.size)]
      .into_iter()
      .chain(lines)
      .filter_map(|(origin, size)| transformed_rect_extents(origin, size, node.transform))
      .map(|(_, _, _, bottom)| bottom);

    for bottom in reaches {
      if node.in_bleed && bottom <= sizes.top(page + 1) + sizes.bleed(page) {
        continue;
      }
      end = Some(end.map_or(bottom, |end| end.max(bottom)));
    }
  }

  Ok(end)
}

fn page_roots(layout: &LayoutResults, sizes: &PageSizes, pages: &[usize]) -> Vec<RootFragment> {
  pages
    .iter()
    .filter_map(|&page| {
      layout
        .fragment_in(BoxId::ROOT, page)
        .map(|fragment_index| RootFragment {
          bleed_end: (sizes.bleed(page) > 0.0).then(|| sizes.top(page + 1) + sizes.bleed(page)),
          fragment_index,
          paint_offset: sizes.origin(page),
          container_size: sizes.size(page).map(Some),
        })
    })
    .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageReach {
  Empty,
  /// It paints between two heights.
  Span {
    top: i32,
    bottom: i32,
  },
  /// A chunk's bounds are unknown, so it may paint on any page.
  Unbounded,
}

impl PageReach {
  /// A point on a page boundary must reach both pages until the page window assigns it.
  pub(super) fn marker(y: f32) -> Self {
    Self::Span {
      top: (y.floor() as i32).saturating_sub(1),
      bottom: (y.ceil() as i32).saturating_add(1),
    }
  }

  pub(super) fn union(self, other: Self) -> Self {
    match (self, other) {
      (Self::Empty, reach) | (reach, Self::Empty) => reach,
      (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
      (
        Self::Span { top, bottom },
        Self::Span {
          top: other_top,
          bottom: other_bottom,
        },
      ) => Self::Span {
        top: top.min(other_top),
        bottom: bottom.max(other_bottom),
      },
    }
  }

  fn intersects(self, top: f32, bottom: f32) -> bool {
    match self {
      Self::Empty => false,
      Self::Span {
        top: reach_top,
        bottom: reach_bottom,
      } => (reach_top as f32) < bottom && (reach_bottom as f32) > top,
      Self::Unbounded => true,
    }
  }
}

impl SceneLayers {
  /// How far down the scene paints. A chunk under a filter paints as far as the filter spreads it,
  /// which the bounds of the effects around it hold.
  pub(super) fn reach(&self, markers: Option<(&Boxes, &LayoutResults)>) -> PageReach {
    let mut reach = PageReach::Empty;

    PaintChunk::visit(&self.contexts, &mut |chunk| {
      if let Some((boxes, layout)) = markers
        && chunk.part == ChunkPart::Content
      {
        let scene = SceneView {
          boxes,
          results: layout,
          contexts: &self.contexts,
          properties: &self.properties,
        };

        chunk.node.for_each_named_rect(scene, |_, origin, size, _| {
          if !size.has_area() {
            let (_, y) = chunk.node.transform.transform_point(origin.x, origin.y);
            reach = reach.union(PageReach::marker(y));
          }
        });
      }

      let effects = self
        .properties
        .effect_chain(chunk.state().effect)
        .map(|id| self.properties.effect(id).bounds);
      for bounds in std::iter::once(chunk.node.paint_bounds).chain(effects) {
        let Some(bounds) = bounds else {
          reach = PageReach::Unbounded;
          return;
        };
        if !bounds.is_empty() {
          reach = reach.union(PageReach::Span {
            top: bounds.top,
            bottom: bounds.bottom,
          });
        }
      }
    });
    reach
  }
}

/// Which root fragments paint on each page of a paged layout, kept up to date by [`Self::refresh`].
#[derive(Default)]
pub struct PageWindows {
  /// Whether a page also reaches the pages its named boxes without area land on.
  pub(super) markers: bool,
  /// How far each page's root fragment paints.
  pub(super) reaches: Vec<PageReach>,
  /// The pages each page's scene needs to paint the boxes they defer to its containing blocks.
  pub(super) needs: Vec<Vec<usize>>,
  /// The boxes with out-of-flow children each page visited, until those ended.
  pub(super) sources: Vec<Vec<BoxId>>,
  /// By such a box, the pages that visited it and its out-of-flow children still to end.
  pub(super) parents: FxHashMap<BoxId, (Vec<usize>, Vec<BoxId>)>,
  /// How many of the first pages were added once their fragments could no longer change.
  pub(super) stable: usize,
  /// The layers that measured the last two pages, which the scene painting one of them is built
  /// from instead of stacking the same boxes again.
  pub(super) measured: Vec<(usize, SceneLayers)>,
}

impl PageWindows {
  /// Whether to keep a page for the named boxes without area that a transform moves to another,
  /// which only a caller that reports where they are needs.
  pub fn with_markers(mut self, markers: bool) -> Self {
    self.markers = markers;
    self
  }

  /// Brings the pages up to the `sizes` laid out in `layout`, measuring again those added before
  /// their fragments were final.
  pub fn refresh(
    &mut self,
    boxes: &Boxes,
    layout: &LayoutResults,
    sizes: &PageSizes,
    final_pages: usize,
  ) -> Result<()> {
    let laid = sizes.len();
    let stable = self.stable.min(self.reaches.len());

    self.reaches.truncate(stable);
    self.needs.truncate(stable);
    self.measured.retain(|(page, _)| *page < stable);
    for parent in self.sources.drain(stable..).flatten() {
      if let Entry::Occupied(mut held) = self.parents.entry(parent) {
        let pages = &mut held.get_mut().0;

        pages.truncate(pages.partition_point(|&page| page < stable));
        if pages.is_empty() {
          held.remove();
        }
      }
    }
    while self.reaches.len() < laid {
      self.add_page(boxes, layout, sizes)?;
    }
    self.stable = final_pages.min(laid);
    Ok(())
  }

  /// How many pages are added.
  pub fn page_count(&self) -> usize {
    self.reaches.len()
  }

  /// Measures how far the next page's root fragment paints.
  fn add_page(&mut self, boxes: &Boxes, layout: &LayoutResults, sizes: &PageSizes) -> Result<()> {
    let page = self.reaches.len();
    let mut trace = BuildTrace::default();
    let layers = build_layers(
      boxes,
      layout,
      true,
      &page_roots(layout, sizes, &[page]),
      Some(&mut trace),
    )?;
    let markers = self.markers.then_some((boxes, layout));
    let mut reach = layers.reach(markers);
    // Every fragment of a parent visits the boxes it hoists, so this page reaches those of the
    // parents it visits itself.
    let reached: FxHashSet<BoxId> = trace.parents.iter().copied().collect();
    // A box an earlier page's parent of it hoisted to a fragment of its containing block this page
    // visited paints with this page, wherever the parent is.
    let unreached: FxHashSet<BoxId> = trace
      .containing_blocks
      .iter()
      .flat_map(|&(container, fragment_index)| {
        layout
          .hoisted_children((container, fragment_index))
          .iter()
          .filter(move |&&child| layout.fragment_in(child, fragment_index).is_some())
          .filter_map(|&child| boxes.get(child).layout_parent())
          .map(|parent| parent.id)
          .filter(move |&parent| parent != container)
      })
      .filter(|parent| !reached.contains(parent))
      .collect();
    let mut needs: Vec<usize> = unreached
      .iter()
      .filter_map(|parent| self.parents.get(parent))
      .flat_map(|(pages, _)| pages)
      .copied()
      .collect();

    for &parent in &reached {
      let (pages, _) = self.parents.entry(parent).or_insert_with(|| {
        let children = boxes
          .get(parent)
          .laid_out_children()
          .filter(|child| child.is_out_of_flow())
          .map(|child| child.id)
          .collect();

        (Vec::new(), children)
      });

      pages.push(page);
    }
    self.sources.push(reached.into_iter().collect());
    needs.sort_unstable();
    needs.dedup();
    self.needs.push(needs);

    if !self.needs[page].is_empty() {
      let pages = self.pages_of(page);

      reach = reach.union(
        build_layers(
          boxes,
          layout,
          true,
          &page_roots(layout, sizes, &pages),
          None,
        )?
        .reach(markers),
      );
    } else {
      let measured = &mut self.measured;

      if measured.len() == 2 {
        measured.remove(0);
      }
      measured.push((page, layers));
    }
    self.reaches.push(reach);
    Ok(())
  }

  /// Hands over the layers that measured the only page of `pages`, when they are still held.
  pub(crate) fn take_measured(&mut self, pages: &[usize]) -> Option<SceneLayers> {
    let &[page] = pages else {
      return None;
    };
    let measured = &mut self.measured;
    let at = measured.iter().position(|&(held, _)| held == page)?;

    Some(measured.remove(at).1)
  }

  /// The pages, in order, whose root fragments a scene needs to paint page `page` as the scene of
  /// every page would. A page not laid out yet has none.
  pub fn pages_reaching(&self, sizes: &PageSizes, page: usize) -> Vec<usize> {
    if page >= sizes.len() {
      return Vec::new();
    }

    let top = sizes.top(page);
    let bottom = top + sizes.size(page).height;
    let reaching = self
      .reaches
      .iter()
      .enumerate()
      .filter(|(index, reach)| {
        (*index == page && sizes.bleed(page) > 0.0) || reach.intersects(top, bottom)
      })
      .map(|(page, _)| page);

    self.with_needs(reaching)
  }

  /// How many of the first `drawn` pages no later scene paints from.
  pub fn releasable_pages(
    &mut self,
    sizes: &PageSizes,
    released: usize,
    drawn: usize,
    is_complete: impl Fn(BoxId) -> bool,
  ) -> usize {
    let below = sizes.top(drawn.min(sizes.len()));
    // [`Self::refresh`] measures the pages from `stable` on again.
    let drawn = drawn.min(self.stable).min(self.reaches.len());
    let mut kept = Vec::new();

    for page in released..self.reaches.len() {
      // A laid-out page can still need an earlier parent after the hoisted box ended.
      if self.reaches[page].intersects(below, f32::INFINITY)
        || self.holds_open_parent(page, &is_complete)
      {
        kept.push(page);
        // No page before it is left to release.
        if page == released {
          break;
        }
      }
    }

    self
      .with_needs(kept)
      .first()
      .map_or(drawn, |&first| first.min(drawn))
  }

  /// Whether page `page` visited a box with an out-of-flow child still to end.
  /// Forgets the boxes and children it finds ended.
  fn holds_open_parent(&mut self, page: usize, is_complete: &impl Fn(BoxId) -> bool) -> bool {
    let Some(parents) = self.sources.get_mut(page) else {
      return false;
    };

    while let Some(parent) = parents.last() {
      if let Some((_, children)) = self.parents.get_mut(parent) {
        while children.pop_if(|&mut child| is_complete(child)).is_some() {}
        if !children.is_empty() {
          return true;
        }
        self.parents.remove(parent);
      }
      parents.pop();
    }
    false
  }

  /// The pages whose root fragments a scene needs to paint the root fragment of `page`.
  pub fn pages_of(&self, page: usize) -> Vec<usize> {
    self.with_needs([page])
  }

  /// `pages` and every page their scenes need, in order.
  fn with_needs(&self, pages: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut visited = vec![false; self.needs.len()];
    let mut included = Vec::new();
    let mut stack: Vec<usize> = pages.into_iter().collect();

    while let Some(page) = stack.pop() {
      if !visited[page] {
        visited[page] = true;
        included.push(page);
        stack.extend(&self.needs[page]);
      }
    }

    included.sort_unstable();
    included
  }
}

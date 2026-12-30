//! Calls of 2.x that finish a filter's lengths on the way, gone in v3.
#![allow(deprecated)]

use crate::{
  geometry::Point,
  scene::SceneBounds,
  style::{
    Affine, ComputedValue, Filter, MapDirection, SizingContext, expand_filter_bounds_at,
    map_filter_bounds_at, map_filter_bounds_in_layer_at,
  },
};

fn computed(filters: &[Filter], sizing: &SizingContext) -> Vec<Filter> {
  let mut filters = filters.to_vec();

  for filter in &mut filters {
    filter.make_computed(sizing);
  }
  filters
}

impl Filter {
  /// [`Self::map_bounds_at`] of a filter whose lengths `sizing` still has to finish.
  #[deprecated(note = "use `map_bounds_at` on a computed filter")]
  pub fn map_bounds(
    &self,
    bounds: SceneBounds,
    sizing: &SizingContext,
    scale: Point<f32>,
    reference_box: SceneBounds,
    direction: MapDirection,
  ) -> SceneBounds {
    map_filter_bounds_in_layer(
      std::slice::from_ref(self),
      bounds,
      sizing,
      scale,
      reference_box,
      direction,
    )
  }
}

/// [`expand_filter_bounds_at`] of filters whose lengths `sizing` still has to finish.
#[deprecated(
  since = "2.0.0",
  note = "use `expand_filter_bounds_at` on computed filters"
)]
pub fn expand_filter_bounds(
  filters: &[Filter],
  bounds: SceneBounds,
  sizing: &SizingContext,
  transform: Affine,
) -> SceneBounds {
  let zoom = sizing.viewport.effective_dpr();

  expand_filter_bounds_at(&computed(filters, sizing), bounds, zoom, transform)
}

/// [`map_filter_bounds_at`] of filters whose lengths `sizing` still has to finish.
#[deprecated(
  since = "2.0.0",
  note = "use `map_filter_bounds_at` on computed filters"
)]
pub fn map_filter_bounds(
  filters: &[Filter],
  bounds: SceneBounds,
  reference_box: SceneBounds,
  sizing: &SizingContext,
  transform: Affine,
  direction: MapDirection,
) -> SceneBounds {
  let zoom = sizing.viewport.effective_dpr();
  let filters = computed(filters, sizing);

  map_filter_bounds_at(&filters, bounds, reference_box, zoom, transform, direction)
}

/// [`map_filter_bounds_in_layer_at`] of filters whose lengths `sizing` still has to finish.
#[deprecated(
  since = "2.0.0",
  note = "use `map_filter_bounds_in_layer_at` on computed filters"
)]
pub fn map_filter_bounds_in_layer(
  filters: &[Filter],
  bounds: SceneBounds,
  sizing: &SizingContext,
  scale: Point<f32>,
  reference_box: SceneBounds,
  direction: MapDirection,
) -> SceneBounds {
  let zoom = sizing.viewport.effective_dpr();
  let filters = computed(filters, sizing);

  map_filter_bounds_in_layer_at(&filters, bounds, zoom, scale, reference_box, direction)
}

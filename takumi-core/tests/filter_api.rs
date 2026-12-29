//! Calls supported by takumi 2.x.
use takumi_core::{
  geometry::Point,
  scene::SceneBounds,
  style::{
    Affine, Filter, MapDirection, SizingContext, expand_filter_bounds, map_filter_bounds,
    map_filter_bounds_in_layer,
  },
  viewport::Viewport,
};
#[cfg(feature = "svg-raster")]
use takumi_core::{resources::image::parse_svg_filter, style::FilterReference};

#[test]
fn filter_bounds_take_sizing() {
  let sizing = SizingContext::builder()
    .viewport(Viewport::new((100, 100)))
    .build();
  let bounds = SceneBounds {
    left: 0,
    top: 0,
    right: 100,
    bottom: 100,
  };
  let scale = Point::new(1.0, 1.0);
  let direction = MapDirection::Forward;
  let filters = [Filter::Grayscale(Default::default())];
  assert_eq!(
    expand_filter_bounds(&filters, bounds, &sizing, Affine::IDENTITY),
    bounds
  );
  assert_eq!(
    map_filter_bounds(
      &filters,
      bounds,
      bounds,
      &sizing,
      Affine::IDENTITY,
      direction
    ),
    bounds
  );
  assert_eq!(
    map_filter_bounds_in_layer(&filters, bounds, &sizing, scale, bounds, direction),
    bounds
  );
  assert_eq!(
    filters[0].map_bounds(bounds, &sizing, scale, bounds, direction),
    bounds
  );
  #[cfg(feature = "svg-raster")]
  {
    let markup = r#"<filter id="takumi-filter"><feFlood/></filter>"#;
    let reference = FilterReference {
      markup: markup.into(),
    };
    assert!(reference.filter(bounds).unwrap().is_some());
    assert!(
      parse_svg_filter(markup, FilterReference::ID, 100, 100)
        .unwrap()
        .is_some()
    );
  }
}

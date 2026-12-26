//! The color functions of CSS `filter` as a matrix folded into every color the subtree paints.

use takumi_core::{
  filter::{ColorMatrix, ColorMatrixChain},
  style::{Color, Filter, SizingContext, ToCss},
};

/// The filter list as written, applied in order. CSS clamps each function's
/// result before handing it to the next.
#[derive(Clone, Debug, Default)]
pub(crate) struct ColorFilter {
  functions: ColorMatrixChain,
}

/// The first filter that stops the render, written back as CSS. A `url()` to a fragment names no
/// filter outside an SVG document, so it is skipped.
pub(crate) fn unsupported_filter(filters: &[Filter]) -> Option<String> {
  filters
    .iter()
    .find(|filter| {
      !matches!(
        filter,
        Filter::Url(_) | Filter::Blur(_) | Filter::DropShadow(_)
      ) && ColorMatrix::from_filter(filter).is_none()
    })
    .map(ToCss::to_css_string)
}

/// The `blur()` and `drop-shadow()` functions that would change the page, which it is drawn
/// without, written back as CSS.
pub(crate) fn omitted_filters<'a>(
  filters: &'a [Filter],
  sizing: &'a SizingContext,
) -> impl Iterator<Item = String> + 'a {
  filters
    .iter()
    .filter(|filter| match filter {
      Filter::Blur(radius) => radius.to_px(sizing, 1.0) > 0.0,
      Filter::DropShadow(_) => true,
      _ => false,
    })
    .map(ToCss::to_css_string)
}

/// A color as `filter` leaves it, or as it is when nothing filters it.
pub(crate) fn filtered(filter: Option<&ColorFilter>, color: Color) -> [u8; 4] {
  filter.map_or(color.0, |filter| filter.apply(color.0))
}

impl ColorFilter {
  /// The filter's coefficients, which identify what it does to a pixel.
  #[cfg(feature = "images")]
  pub(crate) fn key(&self) -> Vec<u32> {
    self.functions.coefficient_bits().collect()
  }

  /// Prepends a filter list to the ancestors', `None` when nothing changes color.
  pub(crate) fn compose(outer: Option<&Self>, filters: &[Filter]) -> Option<Self> {
    let mut functions = ColorMatrixChain::default();
    let outer = outer
      .into_iter()
      .flat_map(|outer| outer.functions.0.iter().copied());

    for matrix in filters
      .iter()
      .filter_map(ColorMatrix::from_filter)
      .chain(outer)
    {
      functions.push(matrix);
    }
    (!functions.0.is_empty()).then_some(Self { functions })
  }

  /// Applies every filter in order to an 8-bit colour.
  pub(crate) fn apply(&self, rgba: [u8; 4]) -> [u8; 4] {
    self.functions.apply_rgba8(rgba)
  }

  /// Applies the filter to a color value.
  pub(crate) fn apply_color(&self, color: Color) -> Color {
    Color(self.apply(color.0))
  }
}

#[cfg(test)]
mod tests {
  use takumi_core::style::{Angle, Filter, PercentageNumber};

  use super::ColorFilter;

  #[test]
  fn each_function_clamps_before_the_next_one_runs() {
    // brightness(200%) drives #cc3333 past white on the red channel; CSS clamps
    // it to #ff6666 before grayscale sees it, which lands on #878787.
    let filters = [
      Filter::Brightness(PercentageNumber(2.0)),
      Filter::Grayscale(PercentageNumber(1.0)),
    ];
    let filter = ColorFilter::compose(None, &filters).expect("a filter");
    let [red, green, blue, _] = filter.apply([0xcc, 0x33, 0x33, 255]);

    assert_eq!([red, green, blue], [0x87, 0x87, 0x87]);
  }

  #[test]
  fn an_ancestor_filter_runs_after_the_element_own() {
    // CSS renders the child, filters it, then filters the parent's group.
    let own = ColorFilter::compose(None, &[Filter::Contrast(PercentageNumber(2.0))]);
    let composed = ColorFilter::compose(
      ColorFilter::compose(None, &[Filter::Brightness(PercentageNumber(0.5))]).as_ref(),
      &[Filter::Contrast(PercentageNumber(2.0))],
    )
    .expect("a filter");

    assert!(own.is_some());
    assert_eq!(
      composed.apply([0x80, 0x80, 0x80, 255]),
      [0x40, 0x40, 0x40, 255]
    );
  }

  #[test]
  fn hue_rotate_reads_its_angle_in_degrees() {
    let filter =
      ColorFilter::compose(None, &[Filter::HueRotate(Angle::new(180.0))]).expect("filter");

    assert_eq!(filter.apply([225, 29, 72, 255]), [0, 119, 76, 255]);
  }

  #[test]
  fn invert_clamps_its_amount() {
    let filter =
      ColorFilter::compose(None, &[Filter::Invert(PercentageNumber(2.0))]).expect("a filter");

    assert_eq!(
      filter.apply([0x40, 0x40, 0x40, 255]),
      [0xbf, 0xbf, 0xbf, 255]
    );
  }
}

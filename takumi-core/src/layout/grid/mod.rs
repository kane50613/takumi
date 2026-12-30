//! Blink's [grid layout](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/grid/),
//! in a horizontal writing mode, without `grid-lanes`, gap decorations, `reading-flow`, or
//! `last baseline`. Whatever a grid has for its columns it has for its rows, so both live in an
//! [`Axes`] and each step takes the [`Axis`] it works in.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

mod axis;
mod baselines;
mod build;
#[cfg(feature = "fragmentation")]
mod fragmentation;
mod geometry;
mod item;
mod layout;
mod line_names;
mod lines;
mod measure;
mod placement;
mod sizing;
mod style;
mod subgrid;
mod tracks;

use axis::{Axes, Axis};
#[cfg(feature = "fragmentation")]
pub(crate) use fragmentation::GridBreakTokenData;
pub(crate) use geometry::GridGeometry;
pub(crate) use layout::GridLayoutAlgorithm;
pub(crate) use style::{GridPosition, GridStyle};
pub(crate) use subgrid::{GridCache, GridSubtree};

#[cfg(all(test, feature = "html"))]
mod tests {
  use crate::{
    geometry::{AvailableSpace, Size},
    html::{FromHtmlOptions, from_html},
    layout::{inline::testing::render_tree, tree::LayoutResults},
  };

  /// A subgrid lies in the tracks of the grid around it, wherever it was placed in the meantime.
  #[test]
  fn a_baseline_aligned_subgrid_keeps_its_items_in_its_parents_tracks() {
    let html = r#"<div style="display:grid"><div style="display:grid;align-self:baseline;grid-template-columns:subgrid;grid-template-rows:repeat(auto-fill,16px)"><div style="grid-column:span 2 / 1"></div></div></div>"#;

    let tree = render_tree([from_html(html, FromHtmlOptions::default()).unwrap()], "");

    LayoutResults::compute_document(&tree, Size::all(AvailableSpace::Definite(128.0)));
  }

  #[test]
  fn a_grid_that_contains_no_out_of_flow_box_keeps_no_tracks() {
    let html =
      r#"<div style="display:grid"></div><div style="display:grid;position:relative"></div>"#;
    let tree = render_tree([from_html(html, FromHtmlOptions::default()).unwrap()], "");
    let results =
      LayoutResults::compute_document(&tree, Size::all(AvailableSpace::Definite(128.0)));
    let root = tree.root().children().next().expect("the wrapper");
    let kept: Vec<_> = root
      .children()
      .map(|grid| results.content(grid.id, 0).is_some())
      .collect();

    assert_eq!(kept, [false, true]);
  }
}

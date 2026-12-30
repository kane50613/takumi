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

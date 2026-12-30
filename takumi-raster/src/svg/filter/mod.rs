//! Runs an SVG's filter primitives. Most primitives port Skia's and Blink's filter code, and
//! [`apply`] keeps the structure of resvg's `filter/mod.rs`.

use crate::color_filter::BYTE_TO_FLOAT;
use takumi_core::svg_filter::*;

mod apply;
mod composite;
mod convolve_matrix;
mod displacement_map;
mod lighting;
mod morphology;
mod turbulence;

#[cfg(test)]
use apply::apply_to_layer;
pub(crate) use apply::{apply, apply_reference};

#[cfg(test)]
mod tests;

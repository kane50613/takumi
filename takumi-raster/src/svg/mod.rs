//! Draws an SVG's flattened ops onto pixels and runs its filters.

mod budget;
mod drawing;
mod filter;

pub(crate) use filter::apply_to_layer;

pub use drawing::SvgPixmapRasterizer;

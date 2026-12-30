//! Draws an SVG's flattened ops onto pixels and runs its filters.

mod drawing;
mod filter;

pub(crate) use filter::apply_reference;

pub use drawing::SvgPixmapRasterizer;

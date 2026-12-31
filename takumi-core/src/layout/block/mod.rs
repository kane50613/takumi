//! Block layout, as Blink's
//! [`BlockLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/block_layout_algorithm.cc)
//! does it, without columns, height clamping, `text-box-trim`, `margin-trim`, ruby, or quirks mode.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

mod child;
#[cfg(feature = "fragmentation")]
mod fragmentation;
pub(super) mod inline_content;
mod layout;
mod line_clamp;
mod min_max_sizes;
mod out_of_line;

pub(crate) use layout::BlockLayoutAlgorithm;
pub(crate) use min_max_sizes::block_min_max_sizes;

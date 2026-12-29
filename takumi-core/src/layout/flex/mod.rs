//! Flexbox layout, as Blink's
//! [`FlexLayoutAlgorithm`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/flex/flex_layout_algorithm.cc)
//! does it, in a horizontal writing mode, without gap decorations, `reading-flow`, scrollbars,
//! `calc-size()`, or `box-flex` and `box-ordinal-group` for a `-webkit-box`. Every item's baseline
//! is alphabetic, and a column container synthesizes its items' baselines.
//!
//! Follows Blink under the notice in LICENSE-CHROMIUM.

mod alignment;
#[cfg(feature = "fragmentation")]
mod fragmentation;
mod item;
mod layout;
mod line;

#[cfg(feature = "fragmentation")]
pub(crate) use fragmentation::FlexBreakTokenData;
pub(crate) use layout::FlexLayoutAlgorithm;

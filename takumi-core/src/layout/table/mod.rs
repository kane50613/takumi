//! CSS tables, laid out by a port of Blink's
//! [table layout](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/)
//! under the notice in LICENSE-CHROMIUM.

mod borders;
mod break_token_data;
mod columns;
mod fragment;
mod fragmentation;
mod grid;
mod inline_sizes;
mod layout;
mod measure_rows;
mod parts;
mod rows;
mod slices;
mod structure;

pub(crate) use self::break_token_data::TableBreakTokenData;
pub(crate) use self::{
  borders::{TableBorders, style_rank},
  columns::ColumnConstraints,
  grid::TablePartSpace,
  layout::TableLayoutAlgorithm,
  parts::TABLE_CELL_TAGS,
  slices::{RowSlice, Slice},
  structure::TableStructure,
};
pub use self::{fragment::TableFragment, parts::TableSectionKind};

#[cfg(test)]
mod tests;

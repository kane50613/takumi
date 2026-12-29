//! CSS tables, laid out by a port of Blink's
//! [table layout](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/table/)
//! under the notice in LICENSE-CHROMIUM.

mod borders;
mod break_token_data;
mod columns;
mod constraint_space_data;
mod fragment;
mod fragmentation;
mod inline_sizes;
mod layout;
mod measure_rows;
mod parts;
mod row_layout_algorithm;
mod rows;
mod section_layout_algorithm;
mod structure;

pub(crate) use self::break_token_data::TableBreakTokenData;
pub(crate) use self::{
  borders::{TableBorders, style_rank},
  columns::ColumnConstraints,
  constraint_space_data::TablePartSpace,
  layout::TableLayoutAlgorithm,
  parts::TABLE_CELL_TAGS,
  structure::TableStructure,
};
pub use self::{fragment::TableFragment, parts::TableSectionKind};

#[cfg(test)]
mod tests;

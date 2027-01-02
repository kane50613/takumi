#[cfg(feature = "animation")]
use crate::style::discrete;
use crate::style::impl_css_enum;

/// This enum determines the layout algorithm used for the children of a node.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum Display {
  /// The element is not displayed
  None,
  /// The element generates a flex container and its children follow the flexbox layout algorithm
  Flex,
  /// The element generates an inline-level flex container
  InlineFlex,
  /// The element generates a grid container and its children follow the CSS Grid layout algorithm
  Grid,
  /// The element generates an inline-level grid container
  InlineGrid,
  /// The element generates an inline container and its children follow the inline layout algorithm
  #[default]
  Inline,
  /// The element creates a block container and its children follow the block layout algorithm
  Block,
  /// The element generates an inline-level block container
  InlineBlock,
  /// The element creates a block container that establishes a new block formatting context
  FlowRoot,
  /// The element creates a block container that also generates a list marker
  ListItem,
  /// The element generates a table wrapper box
  Table,
  /// The element generates an inline-level table wrapper box
  InlineTable,
  /// The element groups rows rendered before every other row group
  TableHeaderGroup,
  /// The element groups rows in source order
  TableRowGroup,
  /// The element groups rows rendered after every other row group
  TableFooterGroup,
  /// The element generates a table row
  TableRow,
  /// The element generates a table cell
  TableCell,
  /// The element generates a table caption
  TableCaption,
  /// The element groups table columns
  TableColumnGroup,
  /// The element describes a table column
  TableColumn,
  /// The element generates no box, and its children and pseudo-elements take its place
  Contents,
  /// The legacy `-webkit-box`: a flex container whose axis `-webkit-box-orient` sets
  WebkitBox,
  /// The legacy `-webkit-inline-box`: an inline-level `-webkit-box`
  WebkitInlineBox,
}

impl_css_enum!(
  Display,
  "none" => Display::None,
  "flex" | "-webkit-flex" => Display::Flex,
  "inline-flex" | "-webkit-inline-flex" => Display::InlineFlex,
  "-webkit-box" => Display::WebkitBox,
  "-webkit-inline-box" => Display::WebkitInlineBox,
  "grid" => Display::Grid,
  "inline-grid" => Display::InlineGrid,
  "inline" => Display::Inline,
  "block" => Display::Block,
  "inline-block" => Display::InlineBlock,
  "flow-root" => Display::FlowRoot,
  "contents" => Display::Contents,
  "list-item" => Display::ListItem,
  "table" => Display::Table,
  "inline-table" => Display::InlineTable,
  "table-header-group" => Display::TableHeaderGroup,
  "table-row-group" => Display::TableRowGroup,
  "table-footer-group" => Display::TableFooterGroup,
  "table-row" => Display::TableRow,
  "table-cell" => Display::TableCell,
  "table-caption" => Display::TableCaption,
  "table-column-group" => Display::TableColumnGroup,
  "table-column" => Display::TableColumn
);

impl Display {
  /// CSS Display 4 §2.9 / CSS Transitions 2: between `none` and a visible value, the visible
  /// value holds for the entire open interval `0 < p < 1`; two visible values flip at 50%.
  #[cfg(feature = "animation")]
  pub(crate) fn interpolate(self, to: Self, progress: f32) -> Self {
    match (self, to) {
      (Self::None, _) if progress > 0.0 => to,
      (_, Self::None) if progress < 1.0 => self,
      (Self::None, _) | (_, Self::None) => Self::None,
      _ => discrete(&self, &to, progress),
    }
  }

  /// Returns true if the display creates an inline formatting context.
  pub(crate) fn is_inline(&self) -> bool {
    *self == Display::Inline
  }

  /// Returns true if the display participates in the inline flow as an atomic box.
  pub(crate) fn is_inline_level(&self) -> bool {
    matches!(
      self,
      Display::Inline
        | Display::InlineBlock
        | Display::InlineFlex
        | Display::InlineGrid
        | Display::InlineTable
        | Display::WebkitInlineBox
    )
  }

  /// Whether the box is a table wrapper box, block-level or inline-level.
  pub fn is_table(self) -> bool {
    matches!(self, Display::Table | Display::InlineTable)
  }

  /// Blink's `IsTableSection`: a header, footer, or body row group.
  pub(crate) fn is_table_section(self) -> bool {
    matches!(
      self,
      Display::TableHeaderGroup | Display::TableRowGroup | Display::TableFooterGroup
    )
  }

  /// Blink's `IsLayoutTableCol`: a column or column group.
  pub(crate) fn is_table_column(self) -> bool {
    matches!(self, Display::TableColumn | Display::TableColumnGroup)
  }

  /// Whether the box is a flex container, the legacy `-webkit-box` included.
  pub(crate) fn is_flex(self) -> bool {
    matches!(
      self,
      Display::Flex | Display::InlineFlex | Display::WebkitBox | Display::WebkitInlineBox
    )
  }

  pub(crate) fn is_grid(self) -> bool {
    matches!(self, Display::Grid | Display::InlineGrid)
  }

  /// Blink's `IsDeprecatedWebkitBox`.
  pub(crate) fn is_deprecated_webkit_box(self) -> bool {
    matches!(self, Display::WebkitBox | Display::WebkitInlineBox)
  }

  /// Blink's `IsTablePart`: a row group, row, cell, caption, column, or column group.
  pub(crate) fn is_table_part(self) -> bool {
    matches!(
      self,
      Display::TableRow
        | Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableCell
        | Display::TableCaption
        | Display::TableColumn
        | Display::TableColumnGroup
    )
  }

  /// Returns true if the display makes the children blockified (e.g., flex or grid).
  pub(crate) fn should_blockify_children(&self) -> bool {
    self.is_flex() || matches!(self, Display::Grid | Display::InlineGrid)
  }

  /// The display [blockified](https://drafts.csswg.org/css-display/#blockify), as Blink's
  /// `EquivalentBlockDisplay`.
  pub(crate) fn as_blockified(self) -> Self {
    match self {
      Display::Contents
      | Display::Inline
      | Display::InlineBlock
      | Display::TableRowGroup
      | Display::TableHeaderGroup
      | Display::TableFooterGroup
      | Display::TableRow
      | Display::TableColumnGroup
      | Display::TableColumn
      | Display::TableCell
      | Display::TableCaption => Display::Block,
      Display::InlineTable => Display::Table,
      Display::InlineFlex => Display::Flex,
      Display::WebkitInlineBox => Display::WebkitBox,
      Display::InlineGrid => Display::Grid,
      _ => self,
    }
  }

  /// Mutate the display to be block level.
  pub(crate) fn blockify(&mut self) {
    *self = self.as_blockified();
  }
}

#[cfg(test)]
mod tests {
  use crate::style::{Display, FromCssStr};

  #[test]
  fn legacy_webkit_values_map_to_flex_layout() {
    let webkit_box = Display::from_css_str("-webkit-box").unwrap();
    let webkit_inline_box = Display::from_css_str("-webkit-inline-box").unwrap();

    assert_eq!(webkit_box, Display::WebkitBox);
    assert_eq!(webkit_inline_box.as_blockified(), Display::WebkitBox);
    assert!(webkit_inline_box.is_inline_level() && webkit_inline_box.is_flex());
    assert_eq!(Display::from_css_str("-webkit-flex"), Ok(Display::Flex));
    assert_eq!(
      Display::from_css_str("-webkit-inline-flex"),
      Ok(Display::InlineFlex)
    );
  }

  #[test]
  fn flow_root_is_a_block_level_box() {
    let flow_root = Display::from_css_str("flow-root").unwrap();

    assert_eq!(flow_root, Display::FlowRoot);
    assert_eq!(flow_root.as_blockified(), Display::FlowRoot);
    assert!(!flow_root.is_inline_level());
  }
}

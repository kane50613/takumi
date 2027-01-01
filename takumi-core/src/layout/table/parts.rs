//! The table box tree: Blink's anonymous table wrappers, spans, and `TableGroupedChildren`.

use std::{mem::take, rc::Rc};

use crate::{
  context::{BoxStyle, ResolvedStyle},
  layout::{
    node::{HtmlTag, html_integer::parse_clamped_non_negative_integer},
    table::borders::TableBorders,
    tree::{BoxBuilder, BoxId, BoxRef, DraftId, LayoutBox, NodeOrigin},
  },
  style::{BorderCollapse, ComputedStyle, Display, PropertyMask},
};

/// The tags of Blink's `HTMLTableCellElement`.
pub(crate) const TABLE_CELL_TAGS: [HtmlTag; 2] = [HtmlTag::Td, HtmlTag::Th];

/// Blink's `kMaxColSpan` (`core/html/table_constants.h`).
const MAX_COLSPAN: u32 = 1000;

/// Blink's `kMaxRowSpan`.
pub(super) const MAX_ROWSPAN: u32 = 65534;

/// The part of a table a box with some `display` plays, as Blink sorts its layout objects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableRole {
  Table,
  Section,
  Row,
  ColumnGroup,
  Column,
}

impl TableRole {
  fn of(display: Display) -> Option<Self> {
    match display {
      Display::Table | Display::InlineTable => Some(Self::Table),
      Display::TableHeaderGroup | Display::TableRowGroup | Display::TableFooterGroup => {
        Some(Self::Section)
      }
      Display::TableRow => Some(Self::Row),
      Display::TableColumnGroup => Some(Self::ColumnGroup),
      Display::TableColumn => Some(Self::Column),
      _ => None,
    }
  }

  /// Blink's `CanBeDirectChild` of `LayoutTable`, `LayoutTableSection`, and `LayoutTableRow`, and
  /// `LayoutTableColumn::IsChildAllowed`.
  fn accepts(self, display: Display) -> bool {
    match self {
      Self::Table => {
        display == Display::TableCaption || display.is_table_column() || display.is_table_section()
      }
      Self::Section => display == Display::TableRow,
      Self::Row => display == Display::TableCell,
      Self::ColumnGroup => display == Display::TableColumn,
      Self::Column => false,
    }
  }

  /// The anonymous box Blink's `CreateAnonymousChild` wraps children this role does not accept
  /// in, or `None` when it drops them instead.
  fn wrapper(self) -> Option<Display> {
    match self {
      Self::Table => Some(Display::TableRowGroup),
      Self::Section => Some(Display::TableRow),
      Self::Row => Some(Display::TableCell),
      Self::ColumnGroup | Self::Column => None,
    }
  }
}

impl LayoutBox {
  /// Whether a box `context` styles places its children as table parts: a table, row group, row,
  /// column group, or column.
  pub(in crate::layout) fn holds_table_parts(context: &ResolvedStyle) -> bool {
    TableRole::of(context.style.base_data.display).is_some()
  }
}

impl BoxBuilder {
  /// `children` of a table part, each in a parent that accepts it, as Blink's
  /// `LayoutBlock::AddChild` wraps them, and as they are for any other display.
  pub(in crate::layout) fn fix_up_table_children(
    &mut self,
    context: &mut BoxStyle,
    children: Vec<DraftId>,
  ) -> Vec<DraftId> {
    let Some(role) = TableRole::of(context.style.base_data.display) else {
      return children;
    };
    let mut fixed = Vec::with_capacity(children.len());
    let mut run = Vec::new();

    for child in children {
      // Blink's `CanHaveWhitespaceChildren`: white space a table part holds renders only after
      // text, approximated as inside a run already wrapped, or when it preserves its spaces.
      if self[child].is_collapsible_whitespace_only_text_node() && run.is_empty() {
        continue;
      }

      if role.accepts(self[child].context.style.base_data.display) {
        self.flush_wrapped_run(context, role, &mut run, &mut fixed);
        fixed.push(child);
      } else if role.wrapper().is_some() {
        run.push(child);
      }
    }

    self.flush_wrapped_run(context, role, &mut run, &mut fixed);

    if role == TableRole::Table
      && context.style.inherited_data.border_collapse == BorderCollapse::Collapse
    {
      for &section in &fixed {
        if !self[section]
          .context
          .style
          .base_data
          .display
          .is_table_section()
        {
          continue;
        }
        for row in self.children(section).to_vec() {
          for index in 0..self.children(row).len() {
            let cell = self.children(row)[index];

            self[cell].context.collapsed_borders = true;
          }
        }
      }
      context.collapsed_borders = true;
    }

    fixed
  }

  fn flush_wrapped_run(
    &mut self,
    context: &BoxStyle,
    role: TableRole,
    run: &mut Vec<DraftId>,
    fixed: &mut Vec<DraftId>,
  ) {
    let Some(display) = role.wrapper().filter(|_| {
      run
        .iter()
        .any(|&child| !self[child].is_collapsible_whitespace_only_text_node())
    }) else {
      run.clear();
      return;
    };
    fixed.push(self.push_table_box(context, display, take(run)));
  }

  /// Wraps each run of table parts outside a table in an anonymous table, as Blink's
  /// `LayoutObject::AddChild` does.
  pub(in crate::layout) fn wrap_orphan_table_parts(
    &mut self,
    parent: &BoxStyle,
    children: Vec<DraftId>,
  ) -> Vec<DraftId> {
    let is_part = |builder: &Self, child: DraftId| {
      builder[child]
        .context
        .style
        .base_data
        .display
        .is_table_part()
    };

    if TableRole::of(parent.style.base_data.display).is_some()
      || !children.iter().any(|&child| is_part(self, child))
    {
      return children;
    }

    let display = if parent.style.base_data.display.is_inline() {
      Display::InlineTable
    } else {
      Display::Table
    };
    let mut wrapped = Vec::with_capacity(children.len());
    let mut run = Vec::new();
    // Collapsible white space between two parts belongs to neither, and goes.
    let mut gap = Vec::new();
    let flush = |builder: &mut Self, run: &mut Vec<DraftId>, wrapped: &mut Vec<DraftId>| {
      if !run.is_empty() {
        wrapped.push(builder.push_table_box(parent, display, take(run)));
      }
    };

    for child in children {
      if is_part(self, child) {
        gap.clear();
        run.push(child);
      } else if !run.is_empty() && self[child].is_collapsible_whitespace_only_text_node() {
        gap.push(child);
      } else {
        flush(self, &mut run, &mut wrapped);
        wrapped.append(&mut gap);
        wrapped.push(child);
      }
    }

    flush(self, &mut run, &mut wrapped);
    wrapped.append(&mut gap);

    wrapped
  }

  /// A `display` box generated inside `parent` around `children`, styled only by what it
  /// inherits, as Blink's `CreateAnonymousStyleBuilderWithDisplay` styles it.
  fn push_table_box(
    &mut self,
    parent: &BoxStyle,
    display: Display,
    children: Vec<DraftId>,
  ) -> DraftId {
    let mut resolved = ResolvedStyle::clone(parent);

    resolved.style = ComputedStyle::from_parent(&parent.style);
    resolved.style.base_data_mut().display = display;
    resolved
      .style
      .make_computed(parent.cascade_sizing(), &PropertyMask::new());

    let mut context = BoxStyle::from_resolved(parent, Rc::new(resolved));
    let children = self.normalize_children(&mut context, children, false);

    self.push(
      LayoutBox::new(context, NodeOrigin::Anonymous, None),
      children,
    )
  }
}

impl<'r> BoxRef<'r> {
  /// The first column of its cell `cell`.
  pub(crate) fn table_cell_column(self, cell: BoxId) -> Option<usize> {
    let table = self.table()?;
    let cell = self.boxes().get(cell);
    let row = cell.parent()?;
    let section = row.parent()?;
    let index = *table.section_indices.get(section.position as usize)?;
    let part = table.sections.get(index)?.rows.get(row.position as usize)?;
    let slot = part.cells.get(cell.position as usize)?;
    (part.instance(slot).node == cell.id).then_some(slot.column)
  }

  pub(crate) fn table_borders(self) -> Option<&'r TableBorders> {
    Some(&self.table()?.borders)
  }

  /// The row groups in layout order.
  pub fn table_sections(self) -> impl Iterator<Item = (Self, TableSectionKind)> {
    self
      .table()
      .into_iter()
      .flat_map(|table| &table.sections)
      .map(move |section| (self.boxes().get(section.node), section.kind))
  }
}

impl LayoutBox {
  /// Blink's `LayoutTableCell::ColSpan`: a `td` or `th` element's `colspan` attribute, from 1 to
  /// 1000.
  pub fn table_cell_colspan(&self) -> usize {
    self
      .span_attribute(&TABLE_CELL_TAGS, "colspan", 1, MAX_COLSPAN)
      .map_or(1, |span| span as usize)
  }

  /// Blink's `LayoutTableCell::ComputedRowSpan`: a `td` or `th` element's `rowspan` attribute up
  /// to 65534, a zero spanning every row left.
  pub fn table_cell_rowspan(&self) -> usize {
    match self.span_attribute(&TABLE_CELL_TAGS, "rowspan", 0, MAX_ROWSPAN) {
      Some(0) => MAX_ROWSPAN as usize,
      Some(span) => span as usize,
      None => 1,
    }
  }

  /// Blink's `LayoutTableColumn::Span`: a `col` or `colgroup` element's `span` attribute, from 1
  /// to 1000.
  pub(crate) fn table_column_span(&self) -> usize {
    self
      .span_attribute(&[HtmlTag::Col, HtmlTag::Colgroup], "span", 1, MAX_COLSPAN)
      .map_or(1, |span| span as usize)
  }

  /// The attribute `name` of an element tagged one of `tags`, parsed by HTML's rules for clamped
  /// non-negative integers, or `None` when it is missing or holds no number.
  fn span_attribute(&self, tags: &[HtmlTag], name: &str, min: u32, max: u32) -> Option<u32> {
    let node = self.node.as_ref()?;

    if !tags.contains(&node.html_tag()?) {
      return None;
    }

    parse_clamped_non_negative_integer(node.attribute(name)?, min, max)
  }
}

/// The role a row group plays in its table's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableSectionKind {
  /// The first `table-header-group`, which a paged table may repeat atop each page.
  Header,
  /// A `table-row-group`, or a header or footer group after the first.
  Body,
  /// The first `table-footer-group`, which a paged table may repeat below each page.
  Footer,
}

/// A table's children by role, as Blink's `TableGroupedChildren` sorts them.
pub(super) struct TableGroupedChildren {
  pub(super) captions: Vec<BoxId>,
  pub(super) columns: Vec<BoxId>,
  /// The row groups in layout order.
  pub(super) sections: Vec<(BoxId, TableSectionKind)>,
}

impl TableGroupedChildren {
  pub(super) fn of(table: BoxRef<'_>) -> Self {
    let mut grouped = Self {
      captions: Vec::new(),
      columns: Vec::new(),
      sections: Vec::new(),
    };
    let mut header = None;
    let mut footer = None;

    for child in table.children() {
      match child.context.style.base_data.display {
        Display::TableCaption => grouped.captions.push(child.id),
        Display::TableColumn | Display::TableColumnGroup => grouped.columns.push(child.id),
        Display::TableHeaderGroup if header.is_none() => header = Some(child.id),
        Display::TableFooterGroup if footer.is_none() => footer = Some(child.id),
        _ => grouped.sections.push((child.id, TableSectionKind::Body)),
      }
    }
    if let Some(header) = header {
      grouped
        .sections
        .insert(0, (header, TableSectionKind::Header));
    }
    if let Some(footer) = footer {
      grouped.sections.push((footer, TableSectionKind::Footer));
    }

    grouped
  }
}

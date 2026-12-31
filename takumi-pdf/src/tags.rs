//! A tagged-PDF structure tree from the node tree's semantic HTML tags.

use std::{
  mem,
  num::{NonZeroU16, NonZeroU32},
  rc::Rc,
};

use pdf_writer::{
  Ref,
  types::{ListNumbering, StructRole, StructRole2, TableHeaderScope},
};
use rustc_hash::FxHashMap;
use takumi_core::{
  layout::{
    node::NodeKind,
    tree::{BoxId, BoxRef},
  },
  style::{CaptionSide, Display, FlexDirection, ListStyleType},
};

use crate::writer::tagging::{
  Identifier, IdentifierInner, Reference, TagId, TagRole, TagSink, TagSpec,
};

/// Marked-content identifiers recorded during emission, by the source node's box, in the order
/// they were recorded.
#[derive(Default)]
pub(crate) struct TagCollector {
  records: Vec<Record>,
  /// The alternative texts already read, by the address of the string their boxes share. Holding
  /// the string keeps its address from being given to another.
  read: FxHashMap<usize, Rc<str>>,
}

/// One identifier a source node recorded, `None` once the structure tree took it.
struct Record {
  node: BoxId,
  kind: RecordKind,
  identifier: Option<Identifier>,
}

#[derive(Clone, Copy)]
enum RecordKind {
  Content,
  /// A generated list label, for a list item.
  Label,
  /// A link annotation, joined into the node's `Link` element (or wrapped in one) so
  /// annotations sit inside the tree.
  Annotation,
}

/// What one source node recorded.
#[derive(Default)]
struct Recorded {
  identifiers: Vec<Identifier>,
  labels: Vec<Identifier>,
  annotations: Vec<Identifier>,
}

impl TagCollector {
  /// What a box of generated content reads as where it draws now: `alternative` the first time
  /// any box sharing it draws, on any page, and nothing after.
  pub(crate) fn read<'a>(&mut self, alternative: &'a Rc<str>) -> &'a str {
    let address = Rc::as_ptr(alternative).cast::<u8>().addr();

    if self.read.insert(address, Rc::clone(alternative)).is_none() {
      alternative
    } else {
      ""
    }
  }

  pub(crate) fn record(&mut self, node: BoxId, identifier: Identifier) {
    self.push(node, RecordKind::Content, identifier);
  }

  pub(crate) fn record_label(&mut self, node: BoxId, identifier: Identifier) {
    self.push(node, RecordKind::Label, identifier);
  }

  pub(crate) fn record_annotation(&mut self, node: BoxId, identifier: Identifier) {
    self.push(node, RecordKind::Annotation, identifier);
  }

  fn push(&mut self, node: BoxId, kind: RecordKind, identifier: Identifier) {
    self.records.push(Record {
      node,
      kind,
      identifier: Some(identifier),
    });
  }

  /// Whether `node` drew content, with the records sorted by node.
  fn has_content(&self, node: BoxId) -> bool {
    self.records[self.first_of(node)..]
      .iter()
      .take_while(|record| record.node == node)
      .any(|record| matches!(record.kind, RecordKind::Content))
  }

  /// Where the records of `node` start, with the records sorted by node.
  fn first_of(&self, node: BoxId) -> usize {
    self.records.partition_point(|record| record.node < node)
  }

  /// What `node` recorded and the tree has not taken yet, with the records sorted by node.
  fn take(&mut self, node: BoxId) -> Recorded {
    let start = self.first_of(node);
    let mut recorded = Recorded::default();

    for record in self.records[start..]
      .iter_mut()
      .take_while(|record| record.node == node)
    {
      let Some(identifier) = record.identifier.take() else {
        continue;
      };

      match record.kind {
        RecordKind::Content => recorded.identifiers.push(identifier),
        RecordKind::Label => recorded.labels.push(identifier),
        RecordKind::Annotation => recorded.annotations.push(identifier),
      }
    }
    recorded
  }

  /// Walks the source tree in logical order and writes structure elements directly into `sink`.
  pub(crate) fn emit_tree(
    &mut self,
    root: BoxRef<'_>,
    lang: Option<&str>,
    targets: &FxHashMap<BoxId, TagId>,
    sink: &mut TagSink<'_, '_>,
    struct_tree_root: Ref,
  ) -> Ref {
    // Stable, so each node's identifiers keep the order they were drawn in.
    self.records.sort_by_key(|record| record.node);

    let root_ref = sink.sc.new_ref();
    let mut top = Vec::new();
    let mut pending = Vec::new();
    let mut walk = Walk {
      collector: self,
      headings: Vec::new(),
      targets,
      sink,
    };

    walk.emit_node(root, root_ref, &mut top, &mut pending, Nesting::default());
    walk.flush_paragraph(&mut pending, root_ref, &mut top);
    walk
      .sink
      .write_document(root_ref, struct_tree_root, lang, &top)
  }
}

/// The id a destination uses to name the structure element built from `path`.
pub(crate) fn tag_id(path: &[usize]) -> TagId {
  let mut bytes = Vec::with_capacity(path.len() * 3 + 1);

  bytes.push(b'n');
  for index in path {
    bytes.push(b'.');
    bytes.extend_from_slice(index.to_string().as_bytes());
  }
  TagId::from(bytes)
}

fn push_ids(out: &mut Vec<Reference>, ids: impl IntoIterator<Item = Identifier>) {
  for id in ids {
    if let IdentifierInner::Real(rci) = id.0 {
      out.push(Reference::ContentIdentifier(rci));
    }
  }
}

/// State carried across the walk: recorded identifiers, open heading depth, destination targets,
/// and the direct PDF structure sink.
struct Walk<'c, 's, 'a, 'w> {
  collector: &'c mut TagCollector,
  headings: Vec<u8>,
  /// Paths a destination points at, whose structure elements need an id.
  targets: &'c FxHashMap<BoxId, TagId>,
  sink: &'s mut TagSink<'a, 'w>,
}

#[derive(Default, Clone, Copy)]
struct Nesting {
  /// Inside a row-direction flex container, whose items read as one line.
  in_row: bool,
  /// Inside an `L`, so a list item already has the parent it requires.
  in_list: bool,
  /// Inside a `Figure`, which already encloses the image's content.
  in_figure: bool,
}

impl Walk<'_, '_, '_, '_> {
  fn target_id(&self, node: BoxRef<'_>) -> Option<TagId> {
    self.targets.get(&node.id).cloned()
  }

  /// Heading levels by nesting depth, which PDF/UA accepts where HTML's may skip.
  fn heading_level(&mut self, source: u8) -> NonZeroU16 {
    while self.headings.last().is_some_and(|open| *open >= source) {
      self.headings.pop();
    }
    self.headings.push(source);
    NonZeroU16::new(self.headings.len().min(6) as u16).unwrap_or(NonZeroU16::MIN)
  }

  /// Drains a run of bare content into one `P`.
  fn flush_paragraph(
    &mut self,
    pending: &mut Vec<Identifier>,
    parent_ref: Ref,
    parent: &mut Vec<Reference>,
  ) {
    if pending.is_empty() {
      return;
    }
    let mut children = Vec::new();
    push_ids(&mut children, pending.drain(..));
    parent.push(
      self
        .sink
        .write_simple(parent_ref, StructRole2::P, &children),
    );
  }

  /// Wraps loose link-annotation identifiers in `Link` elements of their own.
  fn emit_link_wrappers(
    &mut self,
    annotations: Vec<Identifier>,
    parent_ref: Ref,
    parent: &mut Vec<Reference>,
  ) {
    for annotation in annotations {
      let mut children = Vec::new();
      push_ids(&mut children, [annotation]);
      parent.push(
        self
          .sink
          .write_simple(parent_ref, StructRole2::Link, &children),
      );
    }
  }

  fn emit_node(
    &mut self,
    node: BoxRef<'_>,
    parent_ref: Ref,
    parent: &mut Vec<Reference>,
    pending: &mut Vec<Identifier>,
    nesting: Nesting,
  ) {
    if node.context.style.base_data.display.is_table() {
      self.flush_paragraph(pending, parent_ref, parent);
      return self.emit_table(node, parent_ref, parent, nesting);
    }
    let mut spec = self.role(node, nesting);

    if spec.is_none() && self.targets.contains_key(&node.id) {
      // A link target keeps its structure element, as PDF/UA-2 asks.
      spec = Some(TagSpec::plain(StructRole2::P));
    }

    match spec {
      Some(spec) => {
        self.flush_paragraph(pending, parent_ref, parent);

        // An `LI` outside a list is invalid on its own, so it brings a list
        // of its own along.
        if spec.role == TagRole::Pdf2(StructRole2::LI) && !nesting.in_list {
          let saved = self.sink.sc.cur_ref;
          let list_ref = self.sink.sc.new_ref();
          if let Some(li) = self.emit_element(node, list_ref, spec, nesting, false, Vec::new()) {
            let mut list_spec = TagSpec::plain(StructRole2::L);
            list_spec.numbering = Some(ListNumbering::None);
            parent.push(
              self
                .sink
                .write_element(list_ref, parent_ref, list_spec, &[li]),
            );
          } else {
            self.sink.sc.cur_ref = saved;
          }
        } else if let Some(elem) =
          self.emit_element(node, parent_ref, spec, nesting, false, Vec::new())
        {
          parent.push(elem);
        }
      }
      None => {
        let Recorded {
          identifiers,
          labels,
          annotations,
        } = self.collector.take(node.id);
        // Items of a row-direction flex container read as one visual line, so
        // their block boundaries do not split the paragraph run.
        let block = is_block(node) && !nesting.in_row;

        if block {
          self.flush_paragraph(pending, parent_ref, parent);
        }
        pending.extend(labels.into_iter().chain(identifiers));
        self.emit_children(node, parent_ref, parent, pending, nesting);
        if block {
          self.flush_paragraph(pending, parent_ref, parent);
        }
        // The content a link annotation decorates sits in the run collected so
        // far; flush it first so the `Link` element follows it in reading order.
        if !annotations.is_empty() {
          self.flush_paragraph(pending, parent_ref, parent);
          self.emit_link_wrappers(annotations, parent_ref, parent);
        }
      }
    }
  }

  /// One structure element of `spec`, `None` when empty unless named or `keep_empty`.
  fn emit_element(
    &mut self,
    node: BoxRef<'_>,
    parent_ref: Ref,
    mut spec: TagSpec,
    nesting: Nesting,
    keep_empty: bool,
    extra_links: Vec<Identifier>,
  ) -> Option<Reference> {
    let Recorded {
      identifiers,
      labels,
      mut annotations,
    } = self.collector.take(node.id);
    let is_link = spec.role == TagRole::Pdf2(StructRole2::Link);
    let is_list_item = spec.role == TagRole::Pdf2(StructRole2::LI);
    let is_list = spec.role == TagRole::Pdf2(StructRole2::L);
    let is_figure = spec.role == TagRole::Pdf2(StructRole2::Figure);
    spec.id = self.target_id(node);
    let is_target = spec.id.is_some();

    let saved_ref = self.sink.sc.cur_ref;
    let elem_ref = self.sink.sc.new_ref();
    let mut elem_children = Vec::new();
    let mut child_pending = Vec::new();
    let mut has_content = !identifiers.is_empty() || !labels.is_empty();
    let child_nesting = Nesting {
      in_list: is_list,
      in_figure: nesting.in_figure || is_figure,
      ..nesting
    };

    if is_list_item {
      // `LI` only admits `Lbl`/`LBody` children, so the marker label and the
      // item's whole subtree wrap in one of each.
      if !labels.is_empty() {
        let mut lbl = Vec::new();
        push_ids(&mut lbl, labels);
        elem_children.push(self.sink.write_simple(elem_ref, StructRole2::Lbl, &lbl));
      }
      let saved_lbody = self.sink.sc.cur_ref;
      let lbody_ref = self.sink.sc.new_ref();
      let mut lbody_children = Vec::new();
      child_pending.extend(identifiers);
      self.emit_children(
        node,
        lbody_ref,
        &mut lbody_children,
        &mut child_pending,
        child_nesting,
      );
      self.flush_paragraph(&mut child_pending, lbody_ref, &mut lbody_children);
      self.emit_link_wrappers(mem::take(&mut annotations), lbody_ref, &mut lbody_children);
      has_content |= !lbody_children.is_empty();
      if !lbody_children.is_empty() {
        elem_children.push(self.sink.write_element(
          lbody_ref,
          elem_ref,
          TagSpec::plain(StructRole2::LBody),
          &lbody_children,
        ));
      } else {
        self.sink.sc.cur_ref = saved_lbody;
      }
    } else {
      // A marker paints at the line's start, so its label reads first.
      push_ids(&mut elem_children, labels.into_iter().chain(identifiers));
      let before = elem_children.len();
      self.emit_children(
        node,
        elem_ref,
        &mut elem_children,
        &mut child_pending,
        child_nesting,
      );
      self.flush_paragraph(&mut child_pending, elem_ref, &mut elem_children);
      // Wrapped annotations join the element's own children so they read
      // after the content they decorate, not before the element.
      if !is_link {
        self.emit_link_wrappers(mem::take(&mut annotations), elem_ref, &mut elem_children);
      }
      has_content |= elem_children.len() > before;
      if is_link {
        has_content |= !annotations.is_empty();
        push_ids(&mut elem_children, annotations);
      }
      if !extra_links.is_empty() {
        has_content = true;
        self.emit_link_wrappers(extra_links, elem_ref, &mut elem_children);
      }
    }

    // An empty element goes unless a destination names it.
    if !has_content && !is_target && !keep_empty {
      self.sink.sc.cur_ref = saved_ref;
      return None;
    }
    Some(
      self
        .sink
        .write_element(elem_ref, parent_ref, spec, &elem_children),
    )
  }

  fn emit_captions(
    &mut self,
    node: BoxRef<'_>,
    side: CaptionSide,
    table_ref: Ref,
    groups: &mut Vec<Reference>,
    nesting: Nesting,
  ) {
    for child in node.children() {
      if child.context.style.base_data.display == Display::TableCaption
        && child.context.style.inherited_data.caption_side == side
        && let Some(cap) = self.emit_element(
          child,
          table_ref,
          TagSpec::plain(StructRole2::Caption),
          nesting,
          false,
          Vec::new(),
        )
      {
        groups.push(cap);
      }
    }
  }

  /// A table's structure, one `Table` across pages as ISO 14289-2:2024 §8.2.2 requires.
  fn emit_table(
    &mut self,
    node: BoxRef<'_>,
    parent_ref: Ref,
    parent: &mut Vec<Reference>,
    nesting: Nesting,
  ) {
    let Recorded {
      identifiers,
      mut annotations,
      ..
    } = self.collector.take(node.id);
    let target_id = self.target_id(node);
    let is_target = target_id.is_some();
    let saved_table = self.sink.sc.cur_ref;
    let table_ref = self.sink.sc.new_ref();
    let mut groups = Vec::new();
    // A list or flex row outside the table does not reach into its cells; an
    // enclosing `Figure` does.
    let nesting = Nesting {
      in_row: false,
      in_list: false,
      in_figure: nesting.in_figure,
    };

    self.emit_captions(node, CaptionSide::Top, table_ref, &mut groups, nesting);

    // The table box itself has no content slot in the model, so anything
    // recorded against it rides in a row of its own.
    if !identifiers.is_empty() {
      let tr_ref = self.sink.sc.new_ref();
      let td_ref = self.sink.sc.new_ref();
      let mut own_content = identifiers;
      let mut wrap = Vec::new();

      self.flush_paragraph(&mut own_content, td_ref, &mut wrap);
      let td = self
        .sink
        .write_element(td_ref, tr_ref, TagSpec::plain(StructRole2::TD), &wrap);
      groups.push(self.sink.write_element(
        tr_ref,
        table_ref,
        TagSpec::plain(StructRole2::TR),
        &[td],
      ));
    }

    for (section, _) in node.table_sections() {
      let display = section.context.style.base_data.display;
      let in_header = display == Display::TableHeaderGroup;
      let row_count = section.children().count();
      let mut section_links = self.collector.take(section.id).annotations;
      let last_non_empty = section
        .children()
        .enumerate()
        .filter_map(|(idx, row)| row.has_children().then_some(idx))
        .last();

      let Some(last_row_idx) = last_non_empty else {
        for row in section.children() {
          annotations.extend(self.collector.take(row.id).annotations);
        }
        annotations.extend(section_links);
        continue;
      };

      let sec_ref = self.sink.sc.new_ref();
      let mut rows = Vec::new();

      for (row_index, row) in section.children().enumerate() {
        let mut row_links = self.collector.take(row.id).annotations;
        let cell_count = row.children().count();
        if cell_count == 0 {
          annotations.extend(row_links);
          continue;
        }
        if row_index == last_row_idx {
          row_links.append(&mut section_links);
        }
        let tr_ref = self.sink.sc.new_ref();
        let mut cells = Vec::new();

        for (cell_index, cell) in row.children().enumerate() {
          let extra = if cell_index + 1 == cell_count {
            mem::take(&mut row_links)
          } else {
            Vec::new()
          };
          // An empty cell still holds its place in the row, so the row keeps
          // the cell count the spec's regularity asks for.
          if let Some(cell_ref) = self.emit_element(
            cell,
            tr_ref,
            cell_spec(cell, in_header, row_count - row_index),
            nesting,
            true,
            extra,
          ) {
            cells.push(cell_ref);
          }
        }
        rows.push(self.sink.write_element(
          tr_ref,
          sec_ref,
          TagSpec::plain(StructRole2::TR),
          &cells,
        ));
      }

      let sec_role = match display {
        Display::TableHeaderGroup => StructRole2::THead,
        Display::TableFooterGroup => StructRole2::TFoot,
        _ => StructRole2::TBody,
      };
      groups.push(
        self
          .sink
          .write_element(sec_ref, table_ref, TagSpec::plain(sec_role), &rows),
      );
    }

    self.emit_captions(node, CaptionSide::Bottom, table_ref, &mut groups, nesting);

    if !groups.is_empty() || is_target {
      let mut spec = TagSpec::plain(StructRole2::Table);
      spec.id = target_id;
      parent.push(
        self
          .sink
          .write_element(table_ref, parent_ref, spec, &groups),
      );
    } else {
      self.sink.sc.cur_ref = saved_table;
    }
    self.emit_link_wrappers(annotations, parent_ref, parent);
  }

  fn emit_children(
    &mut self,
    node: BoxRef<'_>,
    parent_ref: Ref,
    parent: &mut Vec<Reference>,
    pending: &mut Vec<Identifier>,
    nesting: Nesting,
  ) {
    let nesting = Nesting {
      in_row: is_row_flex(node),
      ..nesting
    };

    for child in node.children() {
      self.emit_node(child, parent_ref, parent, pending, nesting);
    }
  }

  fn role(&mut self, node: BoxRef<'_>, nesting: Nesting) -> Option<TagSpec> {
    let source = node.node.as_ref()?;

    // `alt=""` marks a decorative image: emitted as an artifact, no element.
    if is_image(node) {
      let alt = image_alt(node);

      return (!nesting.in_figure && alt != Some("")).then(|| TagSpec {
        alt_text: alt.map(str::to_string),
        ..TagSpec::plain(StructRole2::Figure)
      });
    }

    let tag_name = source.tag_name()?;

    match tag_name {
      "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
        let title = Some(text_content(node)).filter(|title| !title.is_empty());

        // A heading with nothing in it is dropped further down, and numbering it
        // would still shift every heading that follows.
        if title.is_none() && !node.has_children() {
          return None;
        }
        let level = self.heading_level(tag_name.as_bytes()[1] - b'0');

        Some(TagSpec {
          title,
          ..TagSpec::plain(StructRole2::Heading(level))
        })
      }
      "p" => Some(TagSpec::plain(StructRole2::P)),
      // A `Figure` encloses the illustration, and only with alternate text, as PDF/UA requires.
      "figure" => Some(TagSpec {
        alt_text: Some(figure_alt(node, self.collector)?),
        ..TagSpec::plain(StructRole2::Figure)
      }),
      "a" if source.href().is_some() => Some(TagSpec::plain(StructRole2::Link)),
      "blockquote" => Some(TagSpec::pdf17(StructRole::BlockQuote)),
      "section" => Some(TagSpec::plain(StructRole2::Sect)),
      "article" => Some(TagSpec::pdf17(StructRole::Art)),
      "ul" | "ol" => Some(TagSpec {
        numbering: Some(list_numbering(node)),
        ..TagSpec::plain(StructRole2::L)
      }),
      "li" => Some(TagSpec::plain(StructRole2::LI)),
      "strong" | "b" => Some(TagSpec::plain(StructRole2::Strong)),
      "em" | "i" => Some(TagSpec::plain(StructRole2::Em)),
      "code" => Some(TagSpec::pdf17(StructRole::Code)),
      "figcaption" => Some(TagSpec::plain(StructRole2::Caption)),
      _ => None,
    }
  }
}

/// The span a cell carries along one axis, when it spans more than one.
fn span(span: usize) -> Option<NonZeroU32> {
  NonZeroU32::new(u32::try_from(span).ok()?).filter(|span| span.get() > 1)
}

/// `TH` or `TD` for a cell, a `TH` scoped per ISO 32000-2 §14.8.4.8.3.
fn cell_spec(cell: BoxRef<'_>, in_header: bool, rows_left: usize) -> TagSpec {
  let source = cell.node.as_ref();
  let tag_name = source.and_then(|node| node.tag_name());
  let row_span = span(cell.table_cell_rowspan().min(rows_left));
  let col_span = span(cell.table_cell_colspan());
  let is_header = match tag_name {
    Some("th") => true,
    Some("td") => false,
    _ => in_header,
  };

  if !is_header {
    return TagSpec {
      row_span,
      col_span,
      ..TagSpec::plain(StructRole2::TD)
    };
  }
  let scope = source
    .and_then(|node| node.scope())
    .and_then(|scope| match scope.trim() {
      value if value.eq_ignore_ascii_case("row") || value.eq_ignore_ascii_case("rowgroup") => {
        Some(TableHeaderScope::Row)
      }
      value if value.eq_ignore_ascii_case("col") || value.eq_ignore_ascii_case("colgroup") => {
        Some(TableHeaderScope::Column)
      }
      _ => None,
    })
    .unwrap_or(if in_header {
      TableHeaderScope::Column
    } else {
      TableHeaderScope::Row
    });

  TagSpec {
    scope: Some(scope),
    row_span,
    col_span,
    ..TagSpec::plain(StructRole2::TH)
  }
}

/// Whether the node is an `<img>`, or an image in `content` that has alternative text, a gradient
/// included. The text of `content` has no source node.
pub(crate) fn is_image(node: BoxRef<'_>) -> bool {
  node
    .node
    .as_ref()
    .is_some_and(|source| source.tag_name() == Some("img") || node.alternative_text.is_some())
}

/// The alternate text of an image, `None` when it has none or the node is no image.
pub(crate) fn image_alt(node: BoxRef<'_>) -> Option<&str> {
  if !is_image(node) {
    return None;
  }

  let layout_box = node.get();

  layout_box
    .alternative_text
    .as_deref()
    .or_else(|| layout_box.node.as_ref()?.alt())
}

/// The alternate description a `<figure>` takes from the first image it draws.
fn figure_alt(node: BoxRef<'_>, collector: &TagCollector) -> Option<String> {
  if is_image(node) {
    return image_alt(node)
      .filter(|alt| !alt.is_empty() && collector.has_content(node.id))
      .map(str::to_string);
  }
  node
    .children()
    .find_map(|child| figure_alt(child, collector))
}

/// Whether the node opens a block-level container, i.e. a paragraph boundary
/// for bare text runs.
fn is_block(node: BoxRef<'_>) -> bool {
  !matches!(
    node.context.style.base_data.display,
    Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
  )
}

/// Whether the node lays its children out on one horizontal line.
fn is_row_flex(node: BoxRef<'_>) -> bool {
  matches!(
    node.context.style.base_data.display,
    Display::Flex | Display::InlineFlex
  ) && matches!(
    node.context.style.misc_data.flex_direction,
    FlexDirection::Row | FlexDirection::RowReverse
  )
}

/// The numbering the list's counter style advertises; per-item overrides and
/// marker images are not consulted.
fn list_numbering(node: BoxRef<'_>) -> ListNumbering {
  match &node.context.style.misc_inherited1_data.list_style_type {
    ListStyleType::None | ListStyleType::String(_) => ListNumbering::None,
    ListStyleType::Disc => ListNumbering::Disc,
    ListStyleType::Circle => ListNumbering::Circle,
    ListStyleType::Square => ListNumbering::Square,
    ListStyleType::Decimal | ListStyleType::DecimalLeadingZero => ListNumbering::Decimal,
    ListStyleType::LowerAlpha => ListNumbering::LowerAlpha,
    ListStyleType::UpperAlpha => ListNumbering::UpperAlpha,
    ListStyleType::LowerRoman => ListNumbering::LowerRoman,
    ListStyleType::UpperRoman => ListNumbering::UpperRoman,
    _ => ListNumbering::None,
  }
}

/// The text a node contributes, including the anonymous runs the layout
/// merges inline children into.
pub(crate) fn text_content(node: BoxRef<'_>) -> String {
  let mut out = String::new();

  collect_text(node, &mut out, &mut None);
  out.trim().to_string()
}

fn collect_text<'a>(node: BoxRef<'a>, out: &mut String, read: &mut Option<&'a Rc<str>>) {
  // The boxes sharing an alternative are neighbours, so the last one read is enough to know it.
  if let Some(alternative) = &node.get().alternative_text {
    if !read
      .replace(alternative)
      .is_some_and(|read| Rc::ptr_eq(read, alternative))
    {
      out.push_str(alternative);
    }
    return;
  }
  if let Some(NodeKind::Text(text)) = node.node.as_ref().map(|source| &source.kind) {
    out.push_str(&text.text);
  }
  if let Some(anonymous) = node.anonymous_text_content.as_deref() {
    out.push_str(anonymous);
  }
  for child in node.children() {
    collect_text(child, out, read);
  }
}

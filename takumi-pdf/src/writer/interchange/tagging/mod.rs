//! Tagged PDF: the tag tree that gives page content its logical structure.
//!
//! Every [`Identifier`] a surface or an annotation hands out needs exactly one parent in
//! the [`TagTree`], or export fails.

use std::{
  cell::LazyCell,
  cmp::PartialEq,
  collections::{BTreeMap, btree_map::Entry},
};

use pdf_writer::{
  Chunk, Finish, Name, Ref, Str, TextStr,
  types::{RoleMapOpts, StructRole, StructRole2},
  writers::{PropertyList, StructElement},
};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::writer::{
  chunk_container::ChunkContainer,
  configure::{PdfVersion, ValidationError},
  error::{WriterError, WriterResult},
  serialize::SerializeContext,
};

pub use tag::*;

mod tag;

/// A content tag associated with the content it wraps.
#[derive(Clone, Copy, Debug)]
pub enum ContentTag<'a> {
  /// Artifacts represent pieces of content that are not really part of the logical structure
  /// of a document and should be excluded in the logical tree. These include for example headers,
  /// footers, page background and similar.
  Artifact,
  /// A content tag that wraps some text with specific properties.
  ///
  /// Spans should not be too long. At most, they should contain a single line of text, but they
  /// can obviously be shorter, if text within a single line contains text with different styles
  /// or different languages.
  Span(&'a str),
  /// Use this tag for anything else that does not semantically fit into `Span` or `Artifact`.
  /// This includes for example arbitrary paths, images or a mix of different content that cannot
  /// be split up more.
  Other,
}

impl ContentTag<'_> {
  pub(crate) fn name(&self) -> Name<'static> {
    match self {
      ContentTag::Artifact => Name(b"Artifact"),
      ContentTag::Span(_) => Name(b"Span"),
      ContentTag::Other => Name(b"P"),
    }
  }

  pub(crate) fn write_properties(&self, mut properties: PropertyList) {
    match self {
      ContentTag::Span(lang) => {
        properties.pair(Name(b"Lang"), TextStr(lang));
      }
      ContentTag::Artifact | ContentTag::Other => {}
    }
  }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PageTagIdentifier {
  pub(crate) page_index: usize,
  pub(crate) mcid: i32,
}

impl From<PageTagIdentifier> for IdentifierType {
  fn from(value: PageTagIdentifier) -> Self {
    IdentifierType::PageIdentifier(value)
  }
}

impl From<PageTagIdentifier> for Identifier {
  fn from(value: PageTagIdentifier) -> Self {
    Identifier(IdentifierInner::Real(value.into()))
  }
}

impl PageTagIdentifier {
  pub(crate) fn new(page_index: usize, mcid: i32) -> Self {
    Self { page_index, mcid }
  }

  pub(crate) fn bump(&mut self) -> PageTagIdentifier {
    let old = *self;

    self.mcid = self.mcid.saturating_add(1);

    old
  }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct AnnotationIdentifier {
  pub(crate) page_index: usize,
  pub(crate) annot_index: usize,
}

impl From<AnnotationIdentifier> for IdentifierType {
  fn from(value: AnnotationIdentifier) -> Self {
    IdentifierType::AnnotationIdentifier(value)
  }
}

impl From<AnnotationIdentifier> for Identifier {
  fn from(value: AnnotationIdentifier) -> Self {
    Identifier(IdentifierInner::Real(value.into()))
  }
}

impl AnnotationIdentifier {
  pub fn new(page_index: usize, annot_index: usize) -> Self {
    Self {
      page_index,
      annot_index,
    }
  }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum IdentifierType {
  PageIdentifier(PageTagIdentifier),
  AnnotationIdentifier(AnnotationIdentifier),
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum IdentifierInner {
  Real(IdentifierType),
  Dummy,
}

/// An identifier for an annotation or certain parts of page content.
///
/// Need to be used as a leaf node in a tag tree.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Identifier(pub(crate) IdentifierInner);

impl Identifier {
  pub(crate) fn new_annotation(page_index: usize, annot_index: usize) -> Self {
    AnnotationIdentifier::new(page_index, annot_index).into()
  }

  pub(crate) fn dummy() -> Self {
    Self(IdentifierInner::Dummy)
  }
}

impl Tag {
  fn write_kind(&self, struct_elem: &mut StructElement, sc: &mut SerializeContext) {
    let pdf_version = sc.serialize_settings().pdf_version();

    match &self.kind {
      TagKind::Article => write_kind_1_7(struct_elem, StructRole::Art),
      TagKind::Section => write_kind_compat(sc, struct_elem, StructRole2::Sect),
      TagKind::BlockQuote => write_kind_1_7(struct_elem, StructRole::BlockQuote),
      TagKind::Caption => write_kind_compat(sc, struct_elem, StructRole2::Caption),
      TagKind::P => write_kind_compat(sc, struct_elem, StructRole2::P),
      TagKind::L => write_kind_compat(sc, struct_elem, StructRole2::L),
      TagKind::LI => write_kind_compat(sc, struct_elem, StructRole2::LI),
      TagKind::Lbl => write_kind_compat(sc, struct_elem, StructRole2::Lbl),
      TagKind::LBody => write_kind_compat(sc, struct_elem, StructRole2::LBody),
      TagKind::Table => write_kind_compat(sc, struct_elem, StructRole2::Table),
      TagKind::TR => write_kind_compat(sc, struct_elem, StructRole2::TR),
      TagKind::TH => write_kind_compat(sc, struct_elem, StructRole2::TH),
      TagKind::TD => write_kind_compat(sc, struct_elem, StructRole2::TD),
      TagKind::THead => write_kind_compat(sc, struct_elem, StructRole2::THead),
      TagKind::TBody => write_kind_compat(sc, struct_elem, StructRole2::TBody),
      TagKind::TFoot => write_kind_compat(sc, struct_elem, StructRole2::TFoot),
      TagKind::Code => write_kind_1_7(struct_elem, StructRole::Code),
      TagKind::Link => write_kind_compat(sc, struct_elem, StructRole2::Link),
      TagKind::Figure => write_kind_compat(sc, struct_elem, StructRole2::Figure),
      // PDF 2.0 structure roles that are conditionally registered.
      TagKind::Hn { level } => {
        let role2 = StructRole2::Heading(*level);
        if pdf_version < PdfVersion::Pdf20 {
          // Dynamically register custom headings `Hn` if the level
          // (`n >= 7`) isn't supported by PDF 1.7 and below.
          let compat = role2.compatibility_1_7(RoleMapOpts::default());
          if compat.into_pdf_1_7().is_none() {
            sc.global_objects.custom_heading_roles.insert(*level);
          }
          struct_elem.custom_kind(role2.to_name(&mut [0; 6]));
        } else {
          struct_elem.kind_2(role2, sc.ssn_ref);
        }
      }
      TagKind::Strong => {
        if pdf_version < PdfVersion::Pdf20 {
          struct_elem.custom_kind(Name(b"Strong"));
        } else {
          struct_elem.kind_2(StructRole2::Strong, sc.ssn_ref);
        }
      }
      TagKind::Em => {
        if pdf_version < PdfVersion::Pdf20 {
          struct_elem.custom_kind(Name(b"Em"));
        } else {
          struct_elem.kind_2(StructRole2::Em, sc.ssn_ref);
        }
      }
    };
  }

  fn should_have_alt(&self) -> bool {
    matches!(self.kind, TagKind::Figure)
  }

  fn can_have_title(&self) -> bool {
    matches!(self.kind, TagKind::Hn { .. })
  }
}

fn write_kind_1_7(struct_elem: &mut StructElement, role: StructRole) {
  struct_elem.kind(role);
}

/// If serializing a PDF 2.0 document, write a PDF 2.0 structure role, otherwise
/// fall back to the compatible PDF 1.7 role.
fn write_kind_compat(
  sc: &mut SerializeContext,
  struct_elem: &mut StructElement,
  role: StructRole2,
) {
  if sc.serialize_settings().pdf_version() < PdfVersion::Pdf20 {
    let compat = role.compatibility_1_7(RoleMapOpts::default());
    struct_elem.kind(compat.role());
  } else {
    struct_elem.kind_2(role, sc.ssn_ref);
  }
}

/// A node in a tag tree.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
  /// A group node.
  Group(TagGroup),
  /// A leaf node.
  Leaf(Identifier),
}

impl Node {
  pub(crate) fn serialize(
    &self,
    sc: &mut SerializeContext,
    parent_tree_map: &mut FxHashMap<IdentifierType, Ref>,
    id_tree: &mut BTreeMap<TagId, Ref>,
    parent: Ref,
    struct_elems: &mut Chunk,
  ) -> WriterResult<Option<Reference>> {
    match self {
      Node::Group(g) => Ok(Some(g.serialize(
        sc,
        parent_tree_map,
        id_tree,
        parent,
        struct_elems,
      )?)),
      Node::Leaf(ci) => match ci.0 {
        IdentifierInner::Real(rci) => Ok(Some(Reference::ContentIdentifier(rci))),
        IdentifierInner::Dummy => Ok(None),
      },
    }
  }
}

impl From<TagGroup> for Node {
  fn from(value: TagGroup) -> Self {
    Node::Group(value)
  }
}

impl From<Identifier> for Node {
  fn from(value: Identifier) -> Self {
    Node::Leaf(value)
  }
}

#[derive(Clone, Copy)]
pub(crate) enum Reference {
  Ref(Ref),
  ContentIdentifier(IdentifierType),
}

/// A tag group.
#[derive(Debug, Clone, PartialEq)]
pub struct TagGroup {
  /// The tag of the tag group.
  pub tag: Tag,
  /// The children of the tag group.
  pub children: Vec<Node>,
}

impl TagGroup {
  /// Create a new tag group with a specific tag.
  pub fn new(tag: Tag) -> Self {
    Self {
      tag,
      children: vec![],
    }
  }

  /// Create a new tag group with a specific tag and a list of children.
  pub fn with_children(tag: Tag, children: Vec<Node>) -> Self {
    Self { tag, children }
  }

  /// Append a new child to the tag group.
  pub fn push(&mut self, child: impl Into<Node>) {
    self.children.push(child.into())
  }

  pub(crate) fn serialize(
    &self,
    sc: &mut SerializeContext,
    parent_tree_map: &mut FxHashMap<IdentifierType, Ref>,
    id_tree: &mut BTreeMap<TagId, Ref>,
    parent_ref: Ref,
    struct_elems: &mut Chunk,
  ) -> WriterResult<Reference> {
    let elem_ref = sc.new_ref();
    let mut children_refs: SmallVec<[Reference; 4]> = SmallVec::with_capacity(self.children.len());

    for child in &self.children {
      let serialized = child.serialize(sc, parent_tree_map, id_tree, elem_ref, struct_elems)?;
      if let Some(ref_) = serialized {
        children_refs.push(ref_);
      }
    }

    let mut struct_elem = struct_elems.struct_element(elem_ref);
    self.tag.write_kind(&mut struct_elem, sc);
    struct_elem.parent(parent_ref);

    if let Some(id) = &self.tag.id {
      match id_tree.entry(id.clone()) {
        Entry::Vacant(vacant) => {
          struct_elem.id(Str(id.as_bytes()));
          vacant.insert(elem_ref);
        }
        Entry::Occupied(_) => {
          return Err(WriterError::DuplicateTagId(id.clone(), self.tag.location));
        }
      }
    }

    if self.tag.can_have_title() && self.tag.title.as_deref().is_none_or(str::is_empty) {
      sc.register_validation_error(ValidationError::MissingHeadingTitle);
    }

    if self.tag.should_have_alt() && self.tag.alt_text.as_deref().is_none_or(str::is_empty) {
      sc.register_validation_error(ValidationError::MissingAltText(self.tag.location));
    }

    // TODO: Once we have a generalized mechanism for validating tag trees,
    // validate TH-outside-THead structure for PDF < 1.5.

    if let Some(alt) = &self.tag.alt_text {
      struct_elem.alt(TextStr(alt));
    }

    if let Some(title) = &self.tag.title {
      struct_elem.title(TextStr(title));
    }

    let mut attributes = LazyCell::new(|| struct_elem.attributes());

    // Lazily initialize the list attributes to avoid an empty array.
    let mut list_attributes = LazyCell::new(|| attributes.push().list());

    if let Some(numbering) = self.tag.numbering {
      list_attributes.list_numbering(numbering.to_pdf());
    }

    list_attributes.finish();

    // Lazily initialize the table attributes to avoid an empty array.
    let mut table_attributes = LazyCell::new(|| attributes.push().table());

    if let Some(scope) = self.tag.scope {
      table_attributes.scope(scope.to_pdf());
    }

    if let Some(n) = self.tag.row_span {
      table_attributes.row_span(n.get() as i32);
    }

    if let Some(n) = self.tag.col_span {
      table_attributes.col_span(n.get() as i32);
    }

    table_attributes.finish();

    attributes.finish();

    serialize_children(
      sc,
      elem_ref,
      &children_refs,
      parent_tree_map,
      &mut struct_elem,
    )?;
    struct_elem.finish();

    Ok(Reference::Ref(elem_ref))
  }
}

/// A tag tree.
#[derive(Default)]
pub struct TagTree {
  /// The children of the tag tree.
  pub children: Vec<Node>,
  /// Language attribute for the auto-generated Document root structure element.
  pub lang: Option<String>,
}

impl From<Vec<Node>> for TagTree {
  fn from(children: Vec<Node>) -> Self {
    Self {
      children,
      lang: None,
    }
  }
}

impl TagTree {
  /// Create a new tag tree.
  pub fn new() -> Self {
    Self {
      children: vec![],
      lang: None,
    }
  }

  /// Set the language attribute on the Document root structure element.
  ///
  /// This sets `/Lang` on the auto-generated Document structure element,
  /// which is distinct from the catalog-level `/Lang` set via
  /// [`Metadata::language`](crate::writer::metadata::Metadata::language).
  pub fn with_lang(mut self, lang: Option<String>) -> Self {
    self.lang = lang;
    self
  }

  /// Append a new child to the tag tree.
  pub fn push(&mut self, child: impl Into<Node>) {
    self.children.push(child.into())
  }

  pub(crate) fn serialize(
    &self,
    sc: &mut SerializeContext,
    chunk_container: &mut ChunkContainer,
    parent_tree_map: &mut FxHashMap<IdentifierType, Ref>,
    id_tree_map: &mut BTreeMap<TagId, Ref>,
    struct_tree_ref: Ref,
  ) -> WriterResult<Ref> {
    let root_ref = sc.new_ref();
    let mut struct_elems = sc.new_chunk();

    let mut children_refs = Vec::with_capacity(self.children.len());

    for child in &self.children {
      let serialized = child.serialize(
        sc,
        parent_tree_map,
        id_tree_map,
        root_ref,
        &mut struct_elems,
      )?;

      if let Some(ref_) = serialized {
        children_refs.push(ref_);
      }
    }

    let mut struct_elem = struct_elems.indirect(root_ref).start::<StructElement>();
    write_kind_compat(sc, &mut struct_elem, StructRole2::Document);
    struct_elem.parent(struct_tree_ref);
    if let Some(lang) = &self.lang {
      struct_elem.lang(TextStr(lang));
    }
    serialize_children(
      sc,
      root_ref,
      &children_refs,
      parent_tree_map,
      &mut struct_elem,
    )?;

    struct_elem.finish();
    chunk_container.non_stream.struct_elements = Some(struct_elems);

    Ok(root_ref)
  }
}

fn serialize_children(
  sc: &mut SerializeContext,
  parent_ref: Ref,
  children_refs: &[Reference],
  parent_tree_map: &mut FxHashMap<IdentifierType, Ref>,
  struct_elem: &mut StructElement,
) -> WriterResult<()> {
  // We can define a /Pg element on the struct element. If a marked content reference
  // is part of the same page as that entry, we can just write the mcid, otherwise, we
  // need to write a full marked content reference.
  // In our case, we just use the first marked content reference we can find as the
  // entry in the /Pg dict.
  let mut struct_page_ref = None;
  let mut struct_children = struct_elem.children();

  for &child in children_refs {
    match child {
      Reference::Ref(r) => {
        struct_children.struct_element(r);
      }
      Reference::ContentIdentifier(it) => match it {
        IdentifierType::PageIdentifier(pi) => {
          let page_ref = sc
            .page_infos()
            .get(pi.page_index)
            .ok_or_else(|| {
              WriterError::TagTree(format!(
                "tag tree contains identifier from page {}, but document only has {} pages",
                pi.page_index + 1,
                sc.page_infos().len()
              ))
            })?
            .ref_();

          if struct_page_ref.is_none() {
            struct_page_ref = Some(page_ref);
          }

          if parent_tree_map.insert(pi.into(), parent_ref).is_some() {
            return Err(WriterError::TagTree(format!(
              "the identifier (page {}, mcid {}) appears twice in the tag tree",
              pi.page_index + 1,
              pi.mcid
            )));
          }

          if struct_page_ref == Some(page_ref) {
            struct_children.marked_content_id(pi.mcid);
          } else {
            struct_children
              .marked_content_ref()
              .marked_content_id(pi.mcid)
              .page(page_ref);
          }
        }
        IdentifierType::AnnotationIdentifier(ai) => {
          let page_count = sc.page_infos().len();
          let Some(page_info) = sc.page_infos_mut().get_mut(ai.page_index) else {
            return Err(WriterError::TagTree(format!(
              "tag tree contains identifier from page {}, but document only has {page_count} pages",
              ai.page_index + 1,
            )));
          };

          let page_ref = page_info.ref_();
          let annotation_count = page_info.annotations().len();
          let Some((annotation_ref, struct_parent)) =
            page_info.annotations_mut().get_mut(ai.annot_index)
          else {
            return Err(WriterError::TagTree(format!(
              "tag tree contains identifier from annotation {} on page {}, but page only has {annotation_count} annotations",
              ai.annot_index + 1,
              ai.page_index + 1,
            )));
          };

          if parent_tree_map.insert(ai.into(), *annotation_ref).is_some() {
            return Err(WriterError::TagTree(format!(
              "identifier (page {}, annotation {}) appears twice in the tag tree",
              ai.page_index + 1,
              ai.annot_index + 1
            )));
          }

          // The duplicate check above keeps each annotation to one parent.
          let _ = struct_parent.set(parent_ref);

          struct_children
            .object_ref()
            .page(page_ref)
            .object(*annotation_ref);
        }
      },
    }
  }
  struct_children.finish();

  if let Some(spr) = struct_page_ref {
    struct_elem.page(spr);
  }

  Ok(())
}

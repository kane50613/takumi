//! Tagged PDF: content tags, identifiers, and direct structure-element writing.

use std::{
  collections::{BTreeMap, btree_map::Entry},
  num::NonZeroU32,
};

use pdf_writer::{
  Finish, Name, Ref, Str, TextStr,
  types::{ListNumbering, RoleMapOpts, StructRole, StructRole2, TableHeaderScope},
  writers::{PropertyList, StructElement},
};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::writer::{
  configure::{PdfVersion, ValidationError},
  error::WriterError,
  object_stream::ObjectStream,
  serialize::SerializeContext,
};

/// A content tag associated with the content it wraps.
#[derive(Clone, Copy, Debug)]
pub enum ContentTag<'a> {
  /// Artifacts excluded from the logical structure tree.
  Artifact,
  /// A content tag wrapping text with a language attribute.
  Span(&'a str),
  /// Any other marked content.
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
    if let ContentTag::Span(lang) = self {
      properties.pair(Name(b"Lang"), TextStr(lang));
    }
  }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ContentId {
  Page { page_index: usize, mcid: i32 },
  Annotation { page_index: usize, reference: Ref },
}

impl ContentId {
  pub(crate) fn page_index(self) -> usize {
    match self {
      Self::Page { page_index, .. } | Self::Annotation { page_index, .. } => page_index,
    }
  }
}

/// An identifier for an annotation or marked page content, or `None` for artifacts/untagged streams.
pub(crate) type Identifier = Option<ContentId>;

/// Identifier of a structure element in the PDF ID tree.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct TagId(pub(crate) SmallVec<[u8; 16]>);

impl<I: IntoIterator<Item = u8>> From<I> for TagId {
  fn from(value: I) -> Self {
    Self(std::iter::once(b'U').chain(value).collect())
  }
}

impl TagId {
  pub(crate) fn as_bytes(&self) -> &[u8] {
    self.0.as_slice()
  }
}

#[derive(Clone, Copy)]
pub(crate) enum Reference {
  Ref(Ref),
  Content(ContentId),
}

/// Role of one PDF structure element: either a PDF 1.7 role written directly, or a PDF 2.0 role.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagRole {
  Pdf17(StructRole),
  Pdf2(StructRole2),
}

/// Role and optional attributes for one PDF structure element.
pub(crate) struct TagSpec {
  pub(crate) role: TagRole,
  pub(crate) id: Option<TagId>,
  pub(crate) alt_text: Option<String>,
  pub(crate) title: Option<String>,
  pub(crate) numbering: Option<ListNumbering>,
  pub(crate) scope: Option<TableHeaderScope>,
  pub(crate) row_span: Option<NonZeroU32>,
  pub(crate) col_span: Option<NonZeroU32>,
}

impl TagSpec {
  pub(crate) fn plain(role: StructRole2) -> Self {
    Self::with_role(TagRole::Pdf2(role))
  }

  pub(crate) fn pdf17(role: StructRole) -> Self {
    Self::with_role(TagRole::Pdf17(role))
  }

  fn with_role(role: TagRole) -> Self {
    Self {
      role,
      id: None,
      alt_text: None,
      title: None,
      numbering: None,
      scope: None,
      row_span: None,
      col_span: None,
    }
  }
}

/// Closure that writes the document structure tree directly into a [`TagSink`] and frees its inputs.
pub(crate) type TagWriter<'w> = Box<dyn FnOnce(&mut TagSink<'_, 'w>, Ref) -> Ref>;

/// Direct writer for PDF structure elements into an [`ObjectStream`].
pub(crate) struct TagSink<'a, 'w> {
  pub(crate) sc: &'a mut SerializeContext<'w>,
  pub(crate) struct_elems: &'a mut ObjectStream,
  pub(crate) parent_tree_map: &'a mut FxHashMap<ContentId, Ref>,
  pub(crate) id_tree: &'a mut BTreeMap<TagId, Ref>,
  pub(crate) error: Option<WriterError>,
}

impl TagSink<'_, '_> {
  pub(crate) fn write_document(
    &mut self,
    root_ref: Ref,
    struct_tree_ref: Ref,
    lang: Option<&str>,
    children: &[Reference],
  ) -> Ref {
    let mut struct_elem = self
      .struct_elems
      .indirect(root_ref)
      .start::<StructElement>();
    write_role(
      TagRole::Pdf2(StructRole2::Document),
      &mut struct_elem,
      self.sc,
    );
    struct_elem.parent(struct_tree_ref);
    if let Some(lang) = lang {
      struct_elem.lang(TextStr(lang));
    }
    write_children(
      self.sc,
      self.parent_tree_map,
      &mut self.error,
      root_ref,
      children,
      &mut struct_elem,
    );
    struct_elem.finish();
    root_ref
  }

  #[inline(never)]
  pub(crate) fn write_simple(
    &mut self,
    parent_ref: Ref,
    role: StructRole2,
    children: &[Reference],
  ) -> Reference {
    let elem_ref = self.sc.new_ref();
    self.write_element(elem_ref, parent_ref, TagSpec::plain(role), children)
  }

  #[inline(never)]
  pub(crate) fn write_element(
    &mut self,
    elem_ref: Ref,
    parent_ref: Ref,
    mut spec: TagSpec,
    children: &[Reference],
  ) -> Reference {
    if self.error.is_some() {
      return Reference::Ref(elem_ref);
    }
    let mut struct_elem = self
      .struct_elems
      .indirect(elem_ref)
      .start::<StructElement>();
    write_role(spec.role, &mut struct_elem, self.sc);
    struct_elem.parent(parent_ref);

    if let Some(id) = spec.id.take() {
      match self.id_tree.entry(id) {
        Entry::Vacant(vacant) => {
          struct_elem.id(Str(vacant.key().as_bytes()));
          vacant.insert(elem_ref);
        }
        Entry::Occupied(entry) => {
          self.error = Some(WriterError::DuplicateTagId(entry.remove_entry().0));
          return Reference::Ref(elem_ref);
        }
      }
    }

    if matches!(spec.role, TagRole::Pdf2(StructRole2::Heading(_)))
      && spec.title.as_deref().is_none_or(str::is_empty)
    {
      self
        .sc
        .register_validation_error(ValidationError::MissingHeadingTitle);
    }
    if spec.role == TagRole::Pdf2(StructRole2::Figure)
      && spec.alt_text.as_deref().is_none_or(str::is_empty)
    {
      self
        .sc
        .register_validation_error(ValidationError::MissingAltText);
    }
    if let Some(alt) = spec.alt_text.as_deref() {
      struct_elem.alt(TextStr(alt));
    }
    if let Some(title) = spec.title.as_deref() {
      struct_elem.title(TextStr(title));
    }

    let table = spec.scope.is_some() || spec.row_span.is_some() || spec.col_span.is_some();
    if spec.numbering.is_some() || table {
      let mut attributes = struct_elem.attributes();
      if let Some(numbering) = spec.numbering {
        attributes.push().list().list_numbering(numbering);
      }
      if table {
        let mut table_attrs = attributes.push().table();
        if let Some(scope) = spec.scope {
          table_attrs.scope(scope);
        }
        if let Some(n) = spec.row_span {
          table_attrs.row_span(n.get() as i32);
        }
        if let Some(n) = spec.col_span {
          table_attrs.col_span(n.get() as i32);
        }
      }
    }

    write_children(
      self.sc,
      self.parent_tree_map,
      &mut self.error,
      elem_ref,
      children,
      &mut struct_elem,
    );
    struct_elem.finish();
    Reference::Ref(elem_ref)
  }
}

fn write_children(
  sc: &SerializeContext,
  parent_tree_map: &mut FxHashMap<ContentId, Ref>,
  error: &mut Option<WriterError>,
  parent_ref: Ref,
  children_refs: &[Reference],
  struct_elem: &mut StructElement,
) {
  let mut struct_page_ref = None;
  let mut struct_children = struct_elem.children();
  let page_infos = sc.page_infos();

  for &child in children_refs {
    match child {
      Reference::Ref(r) => {
        struct_children.struct_element(r);
      }
      Reference::Content(id) => {
        let page_index = id.page_index();
        let Some(page_info) = page_infos.get(page_index) else {
          error.get_or_insert_with(|| {
            WriterError::TagTree(format!(
              "tag tree contains identifier from page {}, but document only has {} pages",
              page_index + 1,
              page_infos.len()
            ))
          });
          return;
        };
        if parent_tree_map.insert(id, parent_ref).is_some() {
          error.get_or_insert_with(|| {
            WriterError::TagTree(match id {
              ContentId::Page { mcid, .. } => format!(
                "the identifier (page {}, mcid {mcid}) appears twice in the tag tree",
                page_index + 1,
              ),
              ContentId::Annotation { reference, .. } => format!(
                "identifier (page {}, object {}) appears twice in the tag tree",
                page_index + 1,
                reference.get()
              ),
            })
          });
          return;
        }
        match id {
          ContentId::Page { mcid, .. } => {
            let page_ref = page_info.reference;
            let page_slot = *struct_page_ref.get_or_insert(page_ref);
            if page_slot == page_ref {
              struct_children.marked_content_id(mcid);
            } else {
              struct_children
                .marked_content_ref()
                .marked_content_id(mcid)
                .page(page_ref);
            }
          }
          ContentId::Annotation { reference, .. } => {
            struct_children
              .object_ref()
              .page(page_info.reference)
              .object(reference);
          }
        }
      }
    }
  }
  struct_children.finish();

  if let Some(spr) = struct_page_ref {
    struct_elem.page(spr);
  }
}

fn write_role(role: TagRole, struct_elem: &mut StructElement, sc: &mut SerializeContext) {
  let pdf_version = sc.serialize_settings().pdf_version();
  match role {
    TagRole::Pdf17(role) => {
      struct_elem.kind(role);
    }
    TagRole::Pdf2(role @ StructRole2::Heading(level)) if pdf_version < PdfVersion::Pdf20 => {
      if role
        .compatibility_1_7(RoleMapOpts::default())
        .into_pdf_1_7()
        .is_none()
      {
        sc.global_objects.custom_heading_roles.insert(level);
      }
      struct_elem.custom_kind(role.to_name(&mut [0; 6]));
    }
    TagRole::Pdf2(StructRole2::Strong) if pdf_version < PdfVersion::Pdf20 => {
      struct_elem.custom_kind(Name(b"Strong"));
    }
    TagRole::Pdf2(StructRole2::Em) if pdf_version < PdfVersion::Pdf20 => {
      struct_elem.custom_kind(Name(b"Em"));
    }
    TagRole::Pdf2(role) if pdf_version < PdfVersion::Pdf20 => {
      struct_elem.kind(role.compatibility_1_7(RoleMapOpts::default()).role());
    }
    TagRole::Pdf2(role) => {
      struct_elem.kind_2(role, sc.namespace());
    }
  }
}

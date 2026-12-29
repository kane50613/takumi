use std::{
  collections::{BTreeMap, BTreeSet, HashSet},
  io::Write,
  num::NonZeroU16,
};

use indexmap::IndexMap;
use pdf_writer::{
  Chunk, Content, Finish, Limits, Name, Obj, Ref, Settings, Str, TextStr,
  types::{StructRole, StructRole2},
  writers::{Namespace, OutputIntent, StructTreeRoot},
};
use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::PdfError;
use crate::writer::{
  color::{CieBasedColorSpace, DeviceColorSpace},
  configure::{
    Configuration, PdfVersion, ValidationError, Validators,
    version::{GREY_ICC, SRGB_ICC},
  },
  error::{WriterError, WriterResult},
  graphics::{
    color::{ColorSpace, DEVICE_CMYK, DEVICE_GRAY, DEVICE_RGB},
    icc::ICCBasedColorSpace,
  },
  interactive::destination::XyzDestination,
  interchange::{
    embed::EmbeddedFile,
    metadata::Metadata,
    outline::Outline,
    tagging::{AnnotationIdentifier, PageTagIdentifier, TagId, TagTree},
  },
  object_stream::ObjectStream,
  output::Output,
  page::{Page, PageSettings},
  stream::Compressor,
  surface::Location,
  text::{Font, FontContainer},
  util::{NameExt, SipHashable},
};

pub(super) const COMPACT: Settings = Settings { pretty: false };
const STR_LEN: usize = 32767;
const NAME_LEN: usize = 127;

/// Settings that should be applied when creating a PDF document.
#[derive(Clone, Debug)]
pub struct SerializeSettings {
  /// The standards to check and the PDF version. A broken rule fails the export.
  pub configuration: Configuration,
  /// Written as `/Producer` and `pdf:Producer`, whether or not the document
  /// carries metadata.
  pub producer: String,
}

impl SerializeSettings {
  pub(crate) fn pdf_version(&self) -> PdfVersion {
    self.configuration.version()
  }

  pub(crate) fn validators(&self) -> Validators {
    self.configuration.validators()
  }

  /// Whether colors are written through ICC profiles, as every PDF/A level requires.
  pub(crate) fn no_device_cs(&self) -> bool {
    self.validators().archival().is_some()
  }

  /// Whether the `/AF` key is supported, accounting for the PDF version and active standards.
  pub(crate) fn supports_associated_files(&self) -> bool {
    self.configuration.version().specifies_associated_files()
      || self.configuration.validators().specifies_associated_files()
  }
}

impl Default for SerializeSettings {
  fn default() -> Self {
    Self {
      configuration: Configuration::default(),
      producer: crate::PRODUCER.to_string(),
    }
  }
}

pub(crate) struct PageInfo {
  pub(crate) reference: Ref,
  pub(crate) height: f32,
}

enum StructParentElement {
  /// The index of the page and the number of marked content IDs present on that page.
  Page(usize, i32),
  /// The index of the page where the annotation is present, as well as the index of the
  /// annotation within that one page.
  Annotation(AnnotationIdentifier),
}

#[derive(Debug)]
pub(crate) enum MaybeDeviceColorSpace {
  DeviceRgb,
  DeviceGray,
  DeviceCMYK,
  ColorSpace(Ref),
}

impl MaybeDeviceColorSpace {
  pub(crate) fn write(self, target: Obj<'_>) {
    match self {
      Self::DeviceRgb => target.primitive(DEVICE_RGB.to_pdf_name()),
      Self::DeviceGray => target.primitive(DEVICE_GRAY.to_pdf_name()),
      Self::DeviceCMYK => target.primitive(DEVICE_CMYK.to_pdf_name()),
      Self::ColorSpace(cs) => target.primitive(cs),
    }
  }
}

/// One document owns object numbers, resources and the destination for its bytes.
pub(crate) struct SerializeContext<'w> {
  pub(crate) output: Output<'w>,
  pub(super) compressor: Option<Compressor>,
  pub(super) shared: ObjectStream,
  /// The ref of the page tree.
  page_tree_ref: Ref,
  /// The PDF 2.0 standard structure namespace (`http://iso.org/pdf2/ssn`).
  ssn_ref: Option<Ref>,
  pub(crate) image_error: Option<WriterError>,
  /// All global objects, such as PDF fonts, that are populated over time.
  pub(crate) global_objects: GlobalObjects,
  /// Information for each page written so far, index by the page index.
  page_infos: Vec<PageInfo>,
  /// Keep track of object hashes and their corresponding reference. This is used for
  /// caching, so that for example same images will not be embedded twice in the document.
  cached_mappings: FxHashMap<u128, Ref>,
  /// The current ref in use. All serializers should use the `new_ref` method (which indirectly
  /// is based on this field) to generate a new Ref, instead of creating one manually with
  /// `Ref::new`.
  pub(super) cur_ref: Ref,
  /// The ref of every structure element that carries a [`TagId`], filled in
  /// once the tag tree is serialized. Structure destinations resolve through
  /// it, so they can only be written afterwards.
  tag_refs: BTreeMap<TagId, Ref>,
  /// All validation errors that are collected as part of the export process
  /// alongside the validators that raised the error.
  validation_errors: Vec<(ValidationError, Validators)>,
  /// Settings used for serialization.
  serialize_settings: SerializeSettings,

  /// The current location, if set.
  pub(crate) location: Option<Location>,
}

impl<'w> SerializeContext<'w> {
  pub(crate) fn new(
    serialize_settings: SerializeSettings,
    writer: &'w mut dyn Write,
  ) -> Result<Self, PdfError> {
    let mut cur_ref = Ref::new(1);
    let page_tree_ref = cur_ref.bump();

    let mut output = Output::new(&serialize_settings, writer);
    output.check().map_err(PdfError::Io)?;
    Ok(Self {
      output,
      compressor: None,
      shared: ObjectStream::default(),
      cached_mappings: FxHashMap::default(),
      ssn_ref: None,
      image_error: None,
      global_objects: GlobalObjects::default(),
      cur_ref,
      page_tree_ref,
      page_infos: vec![],
      location: None,
      tag_refs: BTreeMap::new(),
      validation_errors: vec![],
      serialize_settings,
    })
  }

  pub(crate) fn start_page_with(&mut self, settings: PageSettings) -> Page<'_, 'w> {
    let index = self.page_count();
    Page::new(self, index, settings)
  }

  pub(crate) fn set_metadata(&mut self, metadata: Metadata) {
    self.output.metadata = Some(metadata);
  }

  pub(crate) fn page_count(&self) -> usize {
    self.page_infos.len()
  }

  pub(crate) fn page_infos(&self) -> &[PageInfo] {
    &self.page_infos
  }

  /// The structure element `id` names, once the tag tree has been serialized.
  pub(crate) fn tag_ref(&self, id: &TagId) -> Option<Ref> {
    self.tag_refs.get(id).copied()
  }

  pub(crate) fn set_outline(&mut self, outline: Outline) {
    // Only set it if it's not empty or if the current validator requires an
    // outline.
    if !outline.is_empty()
      || self
        .serialize_settings
        .validators()
        .prohibits(&ValidationError::MissingDocumentOutline)
        .is_some()
    {
      self.global_objects.outline = Some(outline);
    }
  }

  pub(crate) fn embed_file(&mut self, file: EmbeddedFile) -> Option<()> {
    let name = file.path.clone();
    let ref_ = self.register_cacheable(file);
    if self
      .global_objects
      .embedded_files
      .insert(name, ref_)
      .is_some()
    {
      None
    } else {
      Some(())
    }
  }

  pub(crate) fn set_tag_tree(&mut self, root: TagTree) {
    self.global_objects.tag_tree = Some(root);
  }

  pub(crate) fn namespace(&mut self) -> Ref {
    *self.ssn_ref.get_or_insert_with(|| self.cur_ref.bump())
  }

  pub(crate) fn new_ref(&mut self) -> Ref {
    self.cur_ref.bump()
  }

  pub(crate) fn serialize_settings(&self) -> &SerializeSettings {
    &self.serialize_settings
  }

  pub(crate) fn new_chunk(&self) -> Chunk {
    Chunk::with_settings_and_capacity(COMPACT, 0)
  }

  pub(crate) fn new_content(&self) -> Content {
    Content::with_settings(COMPACT)
  }

  pub(crate) fn page_tree_ref(&mut self) -> Ref {
    self.page_tree_ref
  }

  pub(crate) fn font(&mut self, font: &Font) -> (&mut FontContainer, &mut Ref) {
    let fonts = &mut self.global_objects.font_map;
    let index = fonts.get_index_of(font).unwrap_or_else(|| {
      fonts
        .insert_full(font.clone(), FontContainer::new(font.clone()))
        .0
    });
    let container = &mut fonts[index];

    (container, &mut self.cur_ref)
  }

  pub(crate) fn finish(mut self) -> Result<(), PdfError> {
    if self.page_infos.is_empty() {
      self.start_page_with(PageSettings::default()).finish()?;
    }
    let result = self.finish_objects();
    self.output.check().map_err(PdfError::Io)?;
    result.map_err(PdfError::Writer)
  }

  fn finish_objects(&mut self) -> WriterResult<()> {
    self.serialize_destination_profiles();
    self.serialize_outline();
    self.serialize_fonts()?;
    if let Some(error) = self.image_error.take() {
      return Err(error);
    }
    self.serialize_page_tree();
    // Destinations follow the tags, because a structure destination names the
    // structure element the tag tree just assigned a ref to.
    self.serialize_tag_tree()?;
    self.serialize_xyz_destinations();

    self.write_catalog();

    self.check_validator_limits();

    if !self.validation_errors.is_empty() {
      // Deduplicate errors, while still preserving order.
      let mut errors = vec![];
      let mut seen = HashSet::new();

      for error in std::mem::take(&mut self.validation_errors) {
        if !seen.contains(&error) {
          seen.insert(error.clone());
          errors.push(error);
        }
      }

      return Err(WriterError::Validation(errors));
    }

    Ok(())
  }
}

/// Various registration methods.
impl SerializeContext<'_> {
  pub(crate) fn register_validation_error(&mut self, error: ValidationError) {
    if let Some(validators) = self.serialize_settings().validators().prohibits(&error) {
      self.validation_errors.push((error, validators))
    }
  }

  pub(crate) fn register_limits(&mut self, limits: &Limits) {
    self.output.limits.merge(limits);
  }

  pub(crate) fn register_page_struct_parent(
    &mut self,
    page_index: usize,
    num_mcids: i32,
  ) -> Option<i32> {
    (num_mcids != 0)
      .then(|| self.push_struct_parent(StructParentElement::Page(page_index, num_mcids)))
  }

  /// Register the struct parent integer in the parent tree.
  pub(crate) fn register_annotation_parent(&mut self, ai: AnnotationIdentifier) -> i32 {
    self.push_struct_parent(StructParentElement::Annotation(ai))
  }

  fn push_struct_parent(&mut self, element: StructParentElement) -> i32 {
    let id = self.global_objects.struct_parents.len();
    self.global_objects.struct_parents.push(element);
    i32::try_from(id).unwrap_or(i32::MAX)
  }

  pub(crate) fn register_page(&mut self, height: f32) -> Ref {
    let reference = self.new_ref();
    self.page_infos.push(PageInfo { reference, height });
    reference
  }

  fn register_cached<T: SipHashable>(
    &mut self,
    item: T,
    mut func: impl FnMut(&mut Self, T, Ref),
  ) -> Ref {
    let hash = item.sip_hash();
    if let Some(_ref) = self.cached_mappings.get(&hash) {
      *_ref
    } else {
      let root_ref = self.new_ref();
      func(self, item, root_ref);
      self.cached_mappings.insert(hash, root_ref);
      root_ref
    }
  }

  pub(crate) fn register_cacheable<T>(&mut self, object: T) -> Ref
  where
    T: Cacheable,
  {
    self.register_cached(object, |sc, object, root_ref| {
      object.serialize(sc, root_ref);
    })
  }

  pub(crate) fn register_xyz_destination(&mut self, dest: XyzDestination) -> Ref {
    self.register_cached(dest, |sc, dest, root_ref| {
      sc.global_objects.xyz_destinations.push((root_ref, dest));
    })
  }

  pub(crate) fn register_colorspace(&mut self, cs: ColorSpace) -> MaybeDeviceColorSpace {
    match cs {
      ColorSpace::CieBased(CieBasedColorSpace::Srgb) => MaybeDeviceColorSpace::ColorSpace(
        self.register_cacheable(ICCBasedColorSpace(SRGB_ICC.clone())),
      ),
      ColorSpace::CieBased(CieBasedColorSpace::Luma) => MaybeDeviceColorSpace::ColorSpace(
        self.register_cacheable(ICCBasedColorSpace(GREY_ICC.clone())),
      ),
      ColorSpace::Device(DeviceColorSpace::Gray) => MaybeDeviceColorSpace::DeviceGray,
      ColorSpace::Device(DeviceColorSpace::Rgb) => MaybeDeviceColorSpace::DeviceRgb,
      ColorSpace::Device(DeviceColorSpace::Cmyk) => MaybeDeviceColorSpace::DeviceCMYK,
    }
  }
}

/// Various serialization methods.
/// All methods are supposed to only be called once in `SerializeContext::finish`!
impl SerializeContext<'_> {
  fn serialize_destination_profiles(&mut self) {
    let validators = self.serialize_settings.validators();
    self.output.destination_profiles = validators.output_intent().map(|subtype| {
      let root_ref = self.new_ref();
      let mut chunk = self.new_chunk();

      let oi_ref = self.new_ref();
      let mut oi = chunk.indirect(oi_ref).start::<OutputIntent>();
      let icc_profile = &*SRGB_ICC;

      oi.dest_output_profile(self.register_cacheable(icc_profile.clone()))
        .subtype(subtype)
        .output_condition_identifier(TextStr("Custom"))
        .output_condition(TextStr("sRGB"))
        .registry_name(TextStr(""))
        .info(TextStr(
          format!(
            "sRGB v{}.{}",
            icc_profile.metadata().major,
            icc_profile.metadata().minor
          )
          .as_str(),
        ));
      oi.finish();
      self.output.object(chunk);
      let mut chunk = self.new_chunk();

      let mut array = chunk.indirect(root_ref).array();
      array.item(oi_ref);
      array.finish();

      self.output.object(chunk);
      root_ref
    });
  }

  fn serialize_outline(&mut self) {
    let outline = self.global_objects.outline.take();
    if let Some(outline) = &outline {
      let outline_ref = self.new_ref();
      outline.serialize(self, outline_ref);
      self.output.outline = Some(outline_ref);
    } else {
      self.register_validation_error(ValidationError::MissingDocumentOutline);
    }
  }

  fn serialize_fonts(&mut self) -> WriterResult<()> {
    let fonts = std::mem::take(&mut self.global_objects.font_map);
    for font in fonts.into_values() {
      for t3 in font.type3_mapper().fonts() {
        if let Some(id) = t3.reference {
          t3.serialize(self, id);
        }
      }
      if let Some(id) = font.cid_font().reference {
        font.cid_font().serialize(self, id)?;
      }
    }

    Ok(())
  }

  fn serialize_page_tree(&mut self) {
    let mut page_tree_chunk = self.new_chunk();
    page_tree_chunk
      .pages(self.page_tree_ref)
      .count(self.page_infos.len() as i32)
      .kids(self.page_infos.iter().map(|i| i.reference));
    self.output.object(page_tree_chunk);
  }

  fn serialize_xyz_destinations(&mut self) {
    let xyz_destinations = std::mem::take(&mut self.global_objects.xyz_destinations);

    for (ref_, dest) in &xyz_destinations {
      dest.serialize(self, *ref_);
    }
  }

  fn serialize_tag_tree(&mut self) -> WriterResult<()> {
    let tag_tree = self.global_objects.tag_tree.take();
    let struct_parents = std::mem::take(&mut self.global_objects.struct_parents);
    let mut chunk = std::mem::take(&mut self.shared);
    if let Some(root) = tag_tree {
      let mut sub_chunk = ObjectStream::default();
      let mut parent_tree_map = FxHashMap::default();
      let mut id_tree_map = BTreeMap::new();
      let struct_tree_root_ref = self.new_ref();

      let document_ref = root.serialize(
        self,
        &mut chunk,
        &mut parent_tree_map,
        &mut id_tree_map,
        struct_tree_root_ref,
      )?;

      let mut tree = chunk
        .indirect(struct_tree_root_ref)
        .start::<StructTreeRoot>();

      if self.serialize_settings.pdf_version() < PdfVersion::Pdf20 {
        let mut role_map = tree.role_map();
        // PDF 2.0 exclusive structure elements.
        role_map.insert(Name(b"Strong"), StructRole::Span);
        role_map.insert(Name(b"Em"), StructRole::Span);
        for level in self.global_objects.custom_heading_roles.iter() {
          let role2 = StructRole2::Heading(*level);
          role_map.insert(role2.to_name(&mut [0; 6]), StructRole::P);
        }
      } else {
        let mut namespaces = tree.namespaces();

        // PDF 2.0 standard structure namespace
        let namespace = self.namespace();
        namespaces.item(namespace);
        sub_chunk
          .indirect(namespace)
          .start::<Namespace>()
          .pdf_2_ns();
      }
      tree.children().item(document_ref);

      if !struct_parents.is_empty() {
        let mut parent_tree = tree.parent_tree();
        let mut tree_nums = parent_tree.nums();

        for (index, struct_parent) in struct_parents.iter().enumerate() {
          match *struct_parent {
            StructParentElement::Page(page_index, num_mcids) => {
              let list_ref = self.new_ref();

              let mut refs = sub_chunk.indirect(list_ref).array();

              for mcid in 0..num_mcids {
                let rci = PageTagIdentifier::new(page_index, mcid);
                refs.item(parent_tree_map.get(&rci.into()).ok_or_else(|| {
                  WriterError::TagTree(format!(
                    "page tag identifier (page {}, mcid {}) doesn't appear in the tag tree",
                    rci.page_index + 1,
                    rci.mcid
                  ))
                })?);
              }

              refs.finish();

              tree_nums.insert(index as i32, list_ref);
            }
            StructParentElement::Annotation(ai) => {
              // Write a reference to the parent structure element.
              // From the PDF 1.7 spec (14.7.5.4 Finding structure elements from content items):
              // > For an object identified as a content item by means of an object reference
              // > (see 14.7.5.3, "PDF objects as content items"), the value shall be an
              // > indirect reference to the parent structure element.
              let parent_ref = *parent_tree_map.get(&ai.into()).ok_or_else(|| {
                WriterError::TagTree(format!(
                  "annotation identifier (page {}, object {}) doesn't appear in the tag tree",
                  ai.page_index + 1,
                  ai.reference.get()
                ))
              })?;
              tree_nums.insert(index as i32, parent_ref);
            }
          }
        }

        tree_nums.finish();
        parent_tree.finish();
      }

      if !id_tree_map.is_empty() {
        let mut id_tree = tree.id_tree();
        let mut names = id_tree.names();

        for (name, ref_) in &id_tree_map {
          names.insert(Str(name.as_bytes()), *ref_);
        }
      }

      if !struct_parents.is_empty() {
        tree.parent_tree_next_key(struct_parents.len() as i32);
      }
      tree.finish();
      drop(parent_tree_map);
      drop(struct_parents);

      self.tag_refs = id_tree_map;

      chunk.write(sub_chunk, self);
      self.output.struct_tree_root = Some(struct_tree_root_ref);
    } else {
      chunk.unpacked(self);
      self.register_validation_error(ValidationError::MissingTagging);
    }

    Ok(())
  }

  fn check_validator_limits(&mut self) {
    if self.cur_ref > Ref::new(8388607) {
      self.register_validation_error(ValidationError::TooManyIndirectObjects)
    }

    if self.output.limits.str_len() > STR_LEN {
      self.register_validation_error(ValidationError::TooLongString);
    }

    if self.output.limits.name_len() > NAME_LEN {
      self.register_validation_error(ValidationError::TooLongName);
    }
  }
}

#[derive(Default)]
pub(crate) struct GlobalObjects {
  /// A map from fonts to font container.
  font_map: IndexMap<Font, FontContainer, FxBuildHasher>,
  /// All XYZ destinations used in the document. The reason we need to store them
  /// separately is that we can only serialize them in the very end, once all pages
  /// have been written, so that we know the Ref of the page they belong to.
  xyz_destinations: Vec<(Ref, XyzDestination)>,

  /// Stores the struct parent elements.
  struct_parents: Vec<StructParentElement>,
  /// Stores the document outline.
  outline: Option<Outline>,
  /// Stores the tag tree.
  tag_tree: Option<TagTree>,
  /// Stores the association of the names of embedded files to their refs,
  /// for the catalog dictionary.
  pub(crate) embedded_files: BTreeMap<String, Ref>,
  /// A list of custom headings numbers used in the document.
  pub(crate) custom_heading_roles: BTreeSet<NonZeroU16>,
}

pub(crate) trait Cacheable: SipHashable {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref);
}

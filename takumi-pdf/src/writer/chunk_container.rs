use std::{
  ops::DerefMut,
  sync::{Arc, OnceLock},
};

use pdf_writer::{Chunk, Finish, Name, Pdf, Ref, Str, TextStr};
use rustc_hash::FxHashMap;
use xmp_writer::{RenditionClass, XmpWriter};

use crate::writer::{
  SerializeSettings,
  configure::{PdfVersion, ValidationError},
  error::WriterResult,
  interchange::metadata::{Metadata, write_custom_properties},
  object_stream::{self, ObjectStreams},
  serialize::SerializeContext,
  stream::FilterStreamBuilder,
  util::{Deferred, stable_hash_base64},
};

/// A page content stream chunk whose deflate compression can be deferred and run in parallel
/// across pages during [`ChunkContainer::finish`].
pub(crate) enum PageStreamChunk {
  Pending {
    stream_ref: Ref,
    content: Vec<u8>,
    serialize_settings: Arc<SerializeSettings>,
    chunk: Chunk,
  },
  Ready(Chunk),
}

impl PageStreamChunk {
  pub(crate) fn pending(
    stream_ref: Ref,
    content: Vec<u8>,
    serialize_settings: Arc<SerializeSettings>,
    chunk: Chunk,
  ) -> Self {
    Self::Pending {
      stream_ref,
      content,
      serialize_settings,
      chunk,
    }
  }

  #[cfg(not(target_arch = "wasm32"))]
  fn pending_bytes(&self) -> usize {
    match self {
      Self::Pending { content, .. } => content.len(),
      Self::Ready(_) => 0,
    }
  }

  fn materialize(&mut self) {
    let Self::Pending {
      stream_ref,
      content,
      serialize_settings,
      chunk,
    } = self
    else {
      return;
    };

    let page_stream = FilterStreamBuilder::new_from_content_stream(content, serialize_settings)
      .finish(serialize_settings);
    let mut stream = chunk.stream(*stream_ref, page_stream.encoded_data());
    page_stream.write_filters(stream.deref_mut());
    stream.finish();

    let finished = std::mem::replace(chunk, Chunk::new());
    *self = Self::Ready(finished);
  }
}

/// Flat array mapping old object [`Ref`] numbers to remapped [`Ref`] numbers, avoiding hash
/// lookups during chunk renumbering.
struct RefRemapper {
  slots: Vec<Option<Ref>>,
}

impl RefRemapper {
  fn with_capacity(max_ref: i32) -> Self {
    let len = usize::try_from(max_ref).unwrap_or(0).saturating_add(1);
    Self {
      slots: vec![None; len],
    }
  }

  #[inline]
  fn insert(&mut self, old: Ref, new: Ref) -> Option<Ref> {
    let idx = old.get() as usize;
    if idx >= self.slots.len() {
      self.slots.resize(idx + 1, None);
    }
    self.slots[idx].replace(new)
  }

  #[inline]
  fn get(&self, old: Ref) -> Ref {
    self
      .slots
      .get(old.get() as usize)
      .copied()
      .flatten()
      .unwrap_or(old)
  }
}

/// Collects all chunks that we create while building
/// the PDF and then writes them out in an orderly manner.
pub(crate) struct ChunkContainer {
  pub(crate) streams: StreamChunks,
  pub(crate) mixed: MixedChunks,
  pub(crate) metadata: Option<Metadata>,
  pub(crate) non_stream: NonStreamChunks,
}

pub(crate) struct StreamChunks {
  pub(crate) fonts: Vec<Chunk>,
  pub(crate) shading_functions: Vec<Chunk>,
  pub(crate) patterns: Vec<Chunk>,
  pub(crate) pages: Vec<PageStreamChunk>,
  pub(crate) embedded_files: Vec<Chunk>,
  pub(crate) icc_profiles: Vec<Chunk>,
  pub(crate) x_objects: Vec<Chunk>,
  pub(crate) images: Vec<Deferred<WriterResult<Chunk>>>,
}

pub(crate) struct MixedChunks {
  pub(crate) embedded_pdfs: Vec<Deferred<WriterResult<EmbeddedPdfChunk>>>,
}

pub(crate) struct NonStreamChunks {
  pub(crate) page_tree: Option<(Ref, Chunk)>,
  pub(crate) outline: Option<(Ref, Chunk)>,
  pub(crate) destination_profiles: Option<(Ref, Chunk)>,
  pub(crate) struct_tree_root: Option<(Ref, Chunk)>,
  pub(crate) struct_elements: Option<Chunk>,
  pub(crate) annotations: Chunk,
  pub(crate) color_spaces: Chunk,
  pub(crate) destinations: Chunk,
  pub(crate) ext_g_states: Chunk,
  pub(crate) resource_dictionaries: Chunk,
  pub(crate) masks: Chunk,
  pub(crate) fonts: Chunk,
  pub(crate) shading_functions: Chunk,
  pub(crate) patterns: Chunk,
  pub(crate) pages: Chunk,
  pub(crate) embedded_files: Chunk,
}

impl ChunkContainer {
  pub(crate) fn new(sc: &SerializeContext) -> Self {
    Self {
      streams: StreamChunks {
        fonts: vec![],
        shading_functions: vec![],
        patterns: vec![],
        pages: vec![],
        embedded_files: vec![],
        icc_profiles: vec![],
        x_objects: vec![],
        images: vec![],
      },
      mixed: MixedChunks {
        embedded_pdfs: vec![],
      },
      metadata: None,
      non_stream: NonStreamChunks {
        page_tree: None,
        outline: None,
        destination_profiles: None,
        struct_tree_root: None,
        struct_elements: None,
        annotations: sc.new_chunk(),
        color_spaces: sc.new_chunk(),
        destinations: sc.new_chunk(),
        ext_g_states: sc.new_chunk(),
        resource_dictionaries: sc.new_chunk(),
        masks: sc.new_chunk(),
        fonts: sc.new_chunk(),
        shading_functions: sc.new_chunk(),
        patterns: sc.new_chunk(),
        pages: sc.new_chunk(),
        embedded_files: sc.new_chunk(),
      },
    }
  }

  pub(crate) fn finish(
    mut self,
    sc: &mut SerializeContext,
  ) -> WriterResult<(Pdf, Ref, Option<ObjectStreams>)> {
    materialize_page_streams(&mut self.streams.pages);

    let mut remapped_ref = Ref::new(1);
    let mut remapper = RefRemapper::with_capacity(sc.cur_ref.get());

    // Allows us to estimate the capacity we will need for the new PDF.
    let mut chunks_byte_len = 0;

    // This traverses the chunks in the order that we will write them to the PDF and assigns new
    // references as we go. This gives us the advantage that the PDF will be numbered with
    // monotonically increasing numbers, which, while it is not a strict requirement for a valid
    // PDF, makes it a lot cleaner and might make implementing features like object streams
    // easier down the road.
    //
    // It also allows us to estimate the capacity we will need for the new PDF.
    self.visit(sc, &mut |chunk| {
      for object_ref in chunk.refs() {
        let existing = remapper.insert(object_ref, remapped_ref.bump());
        debug_assert!(existing.is_none());
      }
      chunks_byte_len += chunk.len();
    })?;

    // Chunk length is not an exact number because the length might change as we renumber,
    // so we add a bit of a padding by multiplying with 1.1. The 200 is additional padding
    // for the document catalog. This hopefully allows us to avoid re-alloactions in the general
    // case, and thus give us better performance.
    let capacity = (chunks_byte_len as f32 * 1.1 + 200.0) as usize;
    let mut pdf = sc.new_pdf_with_capacity(capacity);
    sc.serialize_settings().pdf_version().set_version(&mut pdf);

    if sc.serialize_settings().ascii_compatible
      && !sc
        .serialize_settings()
        .validators()
        .requires_binary_header()
    {
      pdf.set_binary_marker(b"AAAA")
    }

    // The structure tree's dictionaries compress well together and are the
    // bulk of a tagged document, so they move into object streams, which
    // exist from PDF 1.5 onwards like the cross-reference stream that has to
    // point at them.
    let object_stream = if sc.serialize_settings().pdf_version() >= PdfVersion::Pdf15 {
      self.non_stream.struct_elements.take().and_then(|chunk| {
        let renumbered = chunk.renumber(|old| remapper.get(old));
        let packed = object_stream::pack(&renumbered, &mut remapped_ref, &mut pdf);

        // Put the chunk back for the visit below to write as it stands.
        if packed.is_none() {
          self.non_stream.struct_elements = Some(chunk);
        }

        packed
      })
    } else {
      None
    };

    // Write the chunks in all the fields.
    self.visit(sc, &mut |chunk| {
      chunk.renumber_into(&mut pdf, |old| remapper.get(old));
    })?;

    let missing_title = self.metadata.as_ref().is_none_or(|m| m.title.is_none());

    if missing_title {
      sc.register_validation_error(ValidationError::NoDocumentTitle);
    }

    // Write the PDF document info metadata.
    let producer = sc.serialize_settings().producer.clone();

    Metadata::serialize_document_info(
      self.metadata.as_ref(),
      &producer,
      &mut remapped_ref,
      &mut pdf,
      sc.serialize_settings().configuration,
    );

    let instance_id = stable_hash_base64(pdf.as_bytes());

    let document_id = match &self.metadata {
      Some(metadata) if metadata.title.is_some() && metadata.authors.is_some() => {
        stable_hash_base64(&(
          sc.serialize_settings().pdf_version().as_str(),
          &metadata.title,
          &metadata.authors,
        ))
      }
      _ => instance_id.clone(),
    };

    let mut xmp = XmpWriter::new();
    if let Some(metadata) = &self.metadata {
      metadata.serialize_xmp_metadata(&mut xmp, sc, &instance_id);
    }

    let custom_schemas = self
      .metadata
      .as_ref()
      .map(|metadata| metadata.custom_schemas.as_slice())
      .unwrap_or_default();
    let settings = sc.serialize_settings();
    let validators = settings.validators();
    validators.write_xmp(&mut xmp, custom_schemas);

    write_custom_properties(&mut xmp, custom_schemas);

    xmp.producer(&producer);
    xmp.num_pages(sc.page_infos().len() as u32);
    xmp.format("application/pdf");
    xmp.instance_id(&instance_id);
    xmp.document_id(&document_id);
    pdf.set_file_id((
      document_id.as_bytes().to_vec(),
      instance_id.as_bytes().to_vec(),
    ));

    xmp.rendition_class(RenditionClass::Proof);
    sc.serialize_settings().pdf_version().write_xmp(&mut xmp);

    let embedded_files = std::mem::take(&mut sc.global_objects.embedded_files);

    // We only write a catalog if a page tree exists. Every valid PDF must have one
    // and the writer ensures that there always is one, but for snapshot tests, it can be
    // useful to not write a document catalog if we don't actually need it for the test.
    if self.non_stream.page_tree.is_some()
      || self.non_stream.outline.is_some()
      || self.non_stream.destination_profiles.is_some()
      || self.non_stream.struct_tree_root.is_some()
    {
      let meta_ref = if sc.serialize_settings().xmp_metadata {
        let meta_ref = remapped_ref.bump();
        let xmp_buf = xmp.finish(None);
        pdf
          .stream(meta_ref, xmp_buf.as_bytes())
          .pair(Name(b"Type"), Name(b"Metadata"))
          .pair(Name(b"Subtype"), Name(b"XML"));
        Some(meta_ref)
      } else {
        None
      };

      let catalog_ref = remapped_ref.bump();

      let mut catalog = pdf.catalog(catalog_ref);

      if let Some(pt) = &self.non_stream.page_tree {
        catalog.pages(remapper.get(pt.0));
      }

      if let Some(meta_ref) = meta_ref {
        catalog.metadata(meta_ref);
      }

      if let Some(oi) = &self.non_stream.destination_profiles {
        catalog.pair(Name(b"OutputIntents"), remapper.get(oi.0));
      }

      if let Some(lang) = self.metadata.as_ref().and_then(|m| m.language.as_ref()) {
        catalog.lang(TextStr(lang));
      } else {
        sc.register_validation_error(ValidationError::NoDocumentLanguage);
      }

      if let Some(st) = &self.non_stream.struct_tree_root {
        catalog.pair(Name(b"StructTreeRoot"), remapper.get(st.0));
        let mut mark_info = catalog.mark_info();
        mark_info.marked(true);
        if sc.serialize_settings().pdf_version() >= PdfVersion::Pdf16
          && sc.serialize_settings().pdf_version() < PdfVersion::Pdf20
        {
          // We always set suspects to false because it's required by PDF/UA.
          mark_info.suspects(false);
        }
        mark_info.finish();
      }

      let write_doc_title = sc
        .serialize_settings()
        .validators()
        .requires_display_doc_title();

      if write_doc_title {
        catalog.viewer_preferences().display_doc_title(true);
      }

      if let Some(ol) = &self.non_stream.outline {
        catalog.outlines(remapper.get(ol.0));
      }

      let settings = sc.serialize_settings();
      let validators = settings.validators();
      let write_embedded_files = self.non_stream.embedded_files.len() != 0
        || validators.requires_embedded_files_when_empty();

      if write_embedded_files {
        let mut names = catalog.names();
        let mut embedded_files_name_tree = names.embedded_files();
        let mut embedded_name_entries = embedded_files_name_tree.names();

        for (name, _ref) in &embedded_files {
          embedded_name_entries.insert(Str(name.as_bytes()), remapper.get(*_ref));
        }
      }

      if !embedded_files.is_empty() && settings.supports_associated_files() {
        let mut associated_files = catalog.insert(Name(b"AF")).array().typed();
        for _ref in embedded_files.values() {
          associated_files.item(remapper.get(*_ref)).finish();
        }
      }

      catalog.finish();
    }

    Ok((pdf, remapped_ref.bump(), object_stream))
  }
}

pub(crate) struct EmbeddedPdfChunk {
  pub(crate) original_chunk: Chunk,
  pub(crate) root_ref_mappings: FxHashMap<Ref, Ref>,
  pub(crate) new_chunk: OnceLock<Chunk>,
}

/// Visits all chunks in a type.
trait Visit {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()>;
}

impl Visit for EmbeddedPdfChunk {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    // Now, we have a chunk that contains everything we need to fully embed the PDF, including
    // the pages we wanted to extract into, as well as all their dependencies. The
    // problem is: during the document creation, we already assigned references to the
    // pages (stored in `SerializerContex::page_infos`), but `hayro_write` created new references
    // for those (stored in `result.root_refs`).

    // Because of this, embedded PDF chunks will be renumbered twice: First, we preprocess the
    // chunk such that page/XObjects are reassigned their original references from the serialize
    // context, and all other objects are assigned new, unique references provided by the
    // serialize context. Then, we renumber them once again by treating them like any other chunk.

    // Since we are calling `visit` twice, we also cache the renumbered chunk.

    let renumbered = self.new_chunk.get_or_init(|| {
      let mut remapper = self.root_ref_mappings.clone();

      self
        .original_chunk
        .renumber(|old| *remapper.entry(old).or_insert_with(|| sc.new_ref()))
    });

    renumbered.visit(sc, f)
  }
}

impl Visit for ChunkContainer {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    self.non_stream.visit(sc, f)?;
    self.mixed.visit(sc, f)?;
    self.streams.visit(sc, f)?;
    Ok(())
  }
}

impl Visit for StreamChunks {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    self.fonts.visit(sc, f)?;
    self.shading_functions.visit(sc, f)?;
    self.patterns.visit(sc, f)?;
    self.pages.visit(sc, f)?;
    self.embedded_files.visit(sc, f)?;
    self.icc_profiles.visit(sc, f)?;
    self.x_objects.visit(sc, f)?;
    self.images.visit(sc, f)?;

    Ok(())
  }
}

impl Visit for MixedChunks {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    self.embedded_pdfs.visit(sc, f)?;

    Ok(())
  }
}

impl Visit for NonStreamChunks {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    self.page_tree.visit(sc, f)?;
    self.outline.visit(sc, f)?;
    self.destination_profiles.visit(sc, f)?;
    self.struct_tree_root.visit(sc, f)?;
    self.struct_elements.visit(sc, f)?;
    self.annotations.visit(sc, f)?;
    self.color_spaces.visit(sc, f)?;
    self.destinations.visit(sc, f)?;
    self.ext_g_states.visit(sc, f)?;
    self.resource_dictionaries.visit(sc, f)?;
    self.masks.visit(sc, f)?;
    self.fonts.visit(sc, f)?;
    self.shading_functions.visit(sc, f)?;
    self.patterns.visit(sc, f)?;
    self.pages.visit(sc, f)?;
    self.embedded_files.visit(sc, f)?;

    Ok(())
  }
}

impl Visit for PageStreamChunk {
  fn visit(&self, _: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    debug_assert!(matches!(self, Self::Ready(_)));
    if let Self::Ready(chunk) = self {
      f(chunk);
    }
    Ok(())
  }
}

fn materialize_page_streams(pages: &mut [PageStreamChunk]) {
  #[cfg(not(target_arch = "wasm32"))]
  {
    const MIN_PARALLEL_BYTES: usize = 16 * 1024;
    let total_bytes: usize = pages.iter().map(PageStreamChunk::pending_bytes).sum();
    let threads = std::thread::available_parallelism()
      .map_or(1, std::num::NonZeroUsize::get)
      .min(pages.len());

    if pages.len() >= 2 && total_bytes >= MIN_PARALLEL_BYTES && threads > 1 {
      let chunk_size = pages.len().div_ceil(threads);
      std::thread::scope(|scope| {
        for slice in pages.chunks_mut(chunk_size) {
          scope.spawn(move || {
            for page in slice {
              page.materialize();
            }
          });
        }
      });
      return;
    }
  }

  for page in pages {
    page.materialize();
  }
}

impl Visit for Chunk {
  fn visit(&self, _: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    f(self);
    Ok(())
  }
}

impl Visit for Option<Chunk> {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    if let Some(chunk) = self {
      chunk.visit(sc, f)?;
    }
    Ok(())
  }
}

impl Visit for Option<(Ref, Chunk)> {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    if let Some((_, chunk)) = self {
      chunk.visit(sc, f)?;
    }
    Ok(())
  }
}

impl<T: Visit + Send + Sync + 'static> Visit for Deferred<T> {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    self.wait().visit(sc, f)
  }
}

impl<T: Visit> Visit for WriterResult<T> {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    self.as_ref().map_err(|e| e.clone())?.visit(sc, f)
  }
}

impl<T: Visit> Visit for Vec<T> {
  fn visit(&self, sc: &mut SerializeContext, f: &mut impl FnMut(&Chunk)) -> WriterResult<()> {
    for field in self {
      field.visit(sc, f)?;
    }
    Ok(())
  }
}

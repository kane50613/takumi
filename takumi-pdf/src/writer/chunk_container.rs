use std::{borrow::Cow, collections::BTreeMap, mem::take, sync::Arc};

use pdf_writer::{Chunk, Filter, Finish, Name, Pdf, Ref, Settings, Str, TextStr, XRefFilter};
use takumi_core::resources::deflate::Deflating;

#[cfg(feature = "zlib")]
use crate::writer::stream::deflate_encode;
use xmp_writer::{RenditionClass, XmpWriter};

use crate::writer::{
  SerializeSettings,
  configure::{PdfVersion, ValidationError},
  error::WriterResult,
  interchange::metadata::{Metadata, write_custom_properties},
  object_stream::{self, ObjectStreams},
  serialize::{SerializeContext, Validation},
  stream::deflated,
  util::stable_hash_hex,
};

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
  pub(crate) metadata: Option<Metadata>,
  pub(crate) non_stream: NonStreamChunks,
}

/// A chunk that writes streams, once their data deflates, with the objects it writes.
pub(crate) struct StreamChunk {
  refs: Vec<Ref>,
  chunk: Deflating<Chunk>,
}

impl StreamChunk {
  /// A chunk `write` writes once `data` deflates, holding the objects `refs` number.
  pub(crate) fn write<T: Send + 'static>(
    sc: &SerializeContext,
    refs: Vec<Ref>,
    data: Deflating<T>,
    write: impl FnOnce(&mut Chunk, T) + Send + 'static,
  ) -> Self {
    let settings = sc.chunk_settings();
    #[cfg(debug_assertions)]
    let written = refs.clone();

    Self {
      refs,
      chunk: data.map(move |data| {
        let mut chunk = Chunk::with_settings(settings);

        write(&mut chunk, data);
        #[cfg(debug_assertions)]
        debug_assert_eq!(chunk.refs().collect::<Vec<_>>(), written);
        chunk
      }),
    }
  }
}

pub(crate) struct StreamChunks {
  pub(crate) fonts: Vec<StreamChunk>,
  pub(crate) shading_functions: Vec<StreamChunk>,
  pub(crate) patterns: Vec<StreamChunk>,
  pub(crate) pages: Vec<StreamChunk>,
  pub(crate) embedded_files: Vec<StreamChunk>,
  pub(crate) icc_profiles: Vec<StreamChunk>,
  pub(crate) x_objects: Vec<StreamChunk>,
  pub(crate) images: Vec<WriterResult<StreamChunk>>,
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

  /// Numbers every object in the order the document writes them, packs the structure elements
  /// into object streams, and registers what the document lacks, leaving the bytes to the
  /// [`Assembly`] the deflated streams finish.
  pub(crate) fn finish(self, sc: &mut SerializeContext) -> WriterResult<Deflating<Assembly>> {
    let Self {
      streams,
      metadata,
      mut non_stream,
    } = self;
    let streams = streams.into_ordered()?;
    let mut remapped_ref = Ref::new(1);
    let mut remapper = RefRemapper::with_capacity(sc.cur_ref.get());
    let mut number = |object_ref: Ref| {
      let existing = remapper.insert(object_ref, remapped_ref.bump());
      debug_assert!(existing.is_none());
    };

    // This traverses the objects in the order that we will write them to the PDF and assigns new
    // references as we go, so the PDF is numbered with monotonically increasing numbers.
    non_stream.visit(&mut |chunk| chunk.refs().for_each(&mut number));
    streams
      .iter()
      .for_each(|stream| stream.refs.iter().copied().for_each(&mut number));

    // The structure tree's dictionaries compress well together and are the
    // bulk of a tagged document, so they move into object streams.
    let mut object_streams = None;
    let mut packed = Vec::new();

    if let Some(chunk) = non_stream.struct_elements.take() {
      match object_stream::pack(&chunk.renumber(|old| remapper.get(old)), &mut remapped_ref) {
        Some((streams, entries)) => {
          packed = streams;
          object_streams = Some(entries);
        }
        // The assembly writes the chunk as it stands.
        None => non_stream.struct_elements = Some(chunk),
      }
    }

    if metadata.as_ref().is_none_or(|m| m.title.is_none()) {
      sc.register_validation_error(ValidationError::NoDocumentTitle);
    }

    if let Some(metadata) = &metadata {
      metadata.validate(sc);
    }

    // We only write a catalog if a page tree exists. Every valid PDF must have one
    // and the writer ensures that there always is one, but for snapshot tests, it can be
    // useful to not write a document catalog if we don't actually need it for the test.
    let writes_catalog = non_stream.page_tree.is_some()
      || non_stream.outline.is_some()
      || non_stream.destination_profiles.is_some()
      || non_stream.struct_tree_root.is_some();

    if writes_catalog
      && metadata
        .as_ref()
        .and_then(|m| m.language.as_ref())
        .is_none()
    {
      sc.register_validation_error(ValidationError::NoDocumentLanguage);
    }

    let chunk_settings = sc.chunk_settings();
    let object_stream_count = packed.len();
    let packed = packed.into_iter().map(|mut stream| {
      deflated(Cow::Owned(stream.take_data())).map(move |data| {
        let mut chunk = Chunk::with_settings(chunk_settings);

        stream.write(&data, &mut chunk);
        chunk
      })
    });
    let tail = Tail {
      settings: sc.serialize_settings(),
      chunk_settings,
      page_count: sc.page_infos().len(),
      embedded_files: take(&mut sc.global_objects.embedded_files),
      writes_catalog,
      validation: sc.validation(),
    };

    Ok(
      Deflating::all(packed.chain(streams.into_iter().map(|stream| stream.chunk))).map(
        move |mut chunks| {
          let streams = chunks.split_off(object_stream_count);

          Assembly {
            object_stream_chunks: chunks,
            non_stream,
            streams,
            metadata,
            remapper,
            remapped_ref,
            object_streams,
            tail,
          }
        },
      ),
    )
  }
}

/// The cross-reference stream's filter.
const XREF_FILTER: XRefFilter = XRefFilter::Single(Filter::FlateDecode);

/// What the assembly takes from the serializer, which it no longer holds.
struct Tail {
  settings: Arc<SerializeSettings>,
  chunk_settings: Settings,
  page_count: usize,
  embedded_files: BTreeMap<String, Ref>,
  writes_catalog: bool,
  validation: Validation,
}

/// A document's chunks with their streams deflated, numbered for the PDF they write.
pub(crate) struct Assembly {
  object_stream_chunks: Vec<Chunk>,
  non_stream: NonStreamChunks,
  streams: Vec<Chunk>,
  metadata: Option<Metadata>,
  remapper: RefRemapper,
  remapped_ref: Ref,
  object_streams: Option<ObjectStreams>,
  tail: Tail,
}

impl Assembly {
  /// The PDF, once its cross-reference stream deflates, or the validation errors the document
  /// gave.
  pub(crate) fn finish(self) -> WriterResult<Deflating<Vec<u8>>> {
    let (pdf, xref_ref) = self.write();

    self.tail.validation.check(pdf.limits())?;

    #[cfg(feature = "zlib")]
    return Ok(Deflating::ready(
      pdf.finish_with_xref_stream_and_filter(xref_ref, |rows| {
        (deflate_encode(&self.xref_rows(rows, xref_ref)), XREF_FILTER)
      }),
    ));

    // pdf-writer lays out the rows as it finishes, so the rows of a finish that writes no stream
    // are what the host deflates, and the PDF writes again with their stream.
    #[cfg(not(feature = "zlib"))]
    {
      let mut rows = Vec::new();

      pdf.finish_with_xref_stream_and_filter(xref_ref, |data| {
        rows = self.xref_rows(data, xref_ref);
        (Vec::new(), XREF_FILTER)
      });

      Ok(deflated(Cow::Owned(rows)).map(move |stream| {
        let (pdf, xref_ref) = self.write();

        pdf.finish_with_xref_stream_and_filter(xref_ref, |_| (stream, XREF_FILTER))
      }))
    }
  }

  /// The cross-reference stream's rows, `data` with the packed objects pointing at their object
  /// streams.
  fn xref_rows(&self, data: &[u8], xref_ref: Ref) -> Vec<u8> {
    let mut rows = data.to_vec();

    if let Some(object_streams) = &self.object_streams {
      // The xref stream is the last object, so its number is the row count.
      object_streams.patch_xref(&mut rows, xref_ref.get() as usize + 1);
    }

    rows
  }

  /// The PDF up to its cross-reference stream, and that stream's number.
  fn write(&self) -> (Pdf, Ref) {
    let Tail {
      settings,
      chunk_settings,
      page_count,
      embedded_files,
      writes_catalog,
      ..
    } = &self.tail;
    let remapper = &self.remapper;
    let mut remapped_ref = self.remapped_ref;
    let mut chunks_byte_len = self.streams.iter().map(Chunk::len).sum::<usize>();

    self
      .non_stream
      .visit(&mut |chunk| chunks_byte_len += chunk.len());

    // Chunk length is not an exact number because the length might change as we renumber,
    // so we add a bit of a padding by multiplying with 1.1. The 200 is additional padding
    // for the document catalog.
    let capacity = (chunks_byte_len as f32 * 1.1 + 200.0) as usize;
    let mut pdf = Pdf::with_settings_and_capacity(*chunk_settings, capacity);

    settings.pdf_version().set_version(&mut pdf);

    for chunk in &self.object_stream_chunks {
      pdf.extend(chunk);
    }

    self.non_stream.visit(&mut |chunk| {
      chunk.renumber_into(&mut pdf, |old| remapper.get(old));
    });

    for chunk in &self.streams {
      chunk.renumber_into(&mut pdf, |old| remapper.get(old));
    }

    // Write the PDF document info metadata.
    let producer = &settings.producer;

    Metadata::serialize_document_info(
      self.metadata.as_ref(),
      producer,
      &mut remapped_ref,
      &mut pdf,
      settings.configuration,
    );

    let instance_id = stable_hash_hex(pdf.as_bytes());

    let document_id = match &self.metadata {
      Some(metadata) if metadata.title.is_some() && metadata.authors.is_some() => {
        stable_hash_hex(&(
          settings.pdf_version().as_str(),
          &metadata.title,
          &metadata.authors,
        ))
      }
      _ => instance_id.clone(),
    };

    let mut xmp = XmpWriter::new();
    if let Some(metadata) = &self.metadata {
      metadata.serialize_xmp_metadata(&mut xmp, settings, &instance_id);
    }

    let custom_schemas = self
      .metadata
      .as_ref()
      .map(|metadata| metadata.custom_schemas.as_slice())
      .unwrap_or_default();
    let validators = settings.validators();
    validators.write_xmp(&mut xmp, custom_schemas);

    write_custom_properties(&mut xmp, custom_schemas);

    xmp.producer(producer);
    xmp.num_pages(*page_count as u32);
    xmp.format("application/pdf");
    xmp.instance_id(&instance_id);
    xmp.document_id(&document_id);
    pdf.set_file_id((
      document_id.as_bytes().to_vec(),
      instance_id.as_bytes().to_vec(),
    ));

    xmp.rendition_class(RenditionClass::Proof);
    settings.pdf_version().write_xmp(&mut xmp);

    if *writes_catalog {
      let meta_ref = remapped_ref.bump();
      let xmp_buf = xmp.finish(None);
      pdf
        .stream(meta_ref, xmp_buf.as_bytes())
        .pair(Name(b"Type"), Name(b"Metadata"))
        .pair(Name(b"Subtype"), Name(b"XML"));

      let catalog_ref = remapped_ref.bump();

      let mut catalog = pdf.catalog(catalog_ref);

      if let Some(pt) = &self.non_stream.page_tree {
        catalog.pages(remapper.get(pt.0));
      }

      catalog.metadata(meta_ref);

      if let Some(oi) = &self.non_stream.destination_profiles {
        catalog.pair(Name(b"OutputIntents"), remapper.get(oi.0));
      }

      if let Some(lang) = self.metadata.as_ref().and_then(|m| m.language.as_ref()) {
        catalog.lang(TextStr(lang));
      }

      if let Some(st) = &self.non_stream.struct_tree_root {
        catalog.pair(Name(b"StructTreeRoot"), remapper.get(st.0));
        let mut mark_info = catalog.mark_info();
        mark_info.marked(true);
        if settings.pdf_version() == PdfVersion::Pdf17 {
          // We always set suspects to false because it's required by PDF/UA.
          mark_info.suspects(false);
        }
        mark_info.finish();
      }

      if validators.requires_display_doc_title() {
        catalog.viewer_preferences().display_doc_title(true);
      }

      if let Some(ol) = &self.non_stream.outline {
        catalog.outlines(remapper.get(ol.0));
      }

      let write_embedded_files = self.non_stream.embedded_files.len() != 0
        || validators.requires_embedded_files_when_empty();

      if write_embedded_files {
        let mut names = catalog.names();
        let mut embedded_files_name_tree = names.embedded_files();
        let mut embedded_name_entries = embedded_files_name_tree.names();

        for (name, _ref) in embedded_files {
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

    (pdf, remapped_ref.bump())
  }
}

impl StreamChunks {
  /// Every stream chunk in the order the document writes them, or the error of an image that
  /// failed to encode.
  fn into_ordered(self) -> WriterResult<Vec<StreamChunk>> {
    let Self {
      fonts,
      shading_functions,
      patterns,
      pages,
      embedded_files,
      icc_profiles,
      x_objects,
      images,
    } = self;
    let images = images.into_iter().collect::<WriterResult<Vec<_>>>()?;

    Ok(
      [
        fonts,
        shading_functions,
        patterns,
        pages,
        embedded_files,
        icc_profiles,
        x_objects,
        images,
      ]
      .into_iter()
      .flatten()
      .collect(),
    )
  }
}

impl NonStreamChunks {
  /// Calls `f` with every chunk in the order the document writes them.
  fn visit(&self, f: &mut impl FnMut(&Chunk)) {
    [
      &self.page_tree,
      &self.outline,
      &self.destination_profiles,
      &self.struct_tree_root,
    ]
    .into_iter()
    .flatten()
    .for_each(|(_, chunk)| f(chunk));

    if let Some(chunk) = &self.struct_elements {
      f(chunk);
    }

    [
      &self.annotations,
      &self.color_spaces,
      &self.destinations,
      &self.ext_g_states,
      &self.resource_dictionaries,
      &self.masks,
      &self.fonts,
      &self.shading_functions,
      &self.patterns,
      &self.pages,
      &self.embedded_files,
    ]
    .into_iter()
    .for_each(f);
  }
}

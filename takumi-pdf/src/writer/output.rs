//! One forward-only PDF file, including its object offsets and running instance ID.

use std::{
  fmt::NumBuffer,
  hash::Hasher,
  io::{self, Write},
  iter::once,
  mem::take,
};

use crate::options::PdfMetadata;
use pdf_writer::{Chunk, Finish, Limits, Name, Ref, Str, TextStr, writers::Catalog};
use siphasher::sip128::{Hasher128, SipHasher13};
use xmp_writer::{RenditionClass, XmpWriter};

#[cfg(feature = "rayon")]
use crate::writer::stream::Waiting;
use crate::writer::{
  configure::{PdfVersion, ValidationError},
  interchange::metadata::write_custom_properties,
  serialize::SerializeContext,
  util::stable_hash_hex,
  xref::Xref,
};

pub(crate) struct Output<'a> {
  writer: &'a mut dyn Write,
  hash: SipHasher13,
  pub(super) position: u64,
  pub(super) xref: Xref,
  error: Option<io::Error>,
  #[cfg(feature = "rayon")]
  waiting: Waiting,
  pub(super) limits: Limits,
  pub(super) metadata: Option<PdfMetadata>,
  pub(super) language: Option<takumi_core::style::Lang>,
  pub(super) outline: Option<Ref>,
  pub(super) destination_profiles: Option<Ref>,
  pub(super) struct_tree_root: Option<Ref>,
}

impl Output<'_> {
  pub(crate) fn stream(&mut self, header: Chunk, data: &[u8]) {
    self.parts(header, data.len(), &mut once(data));
  }

  pub(crate) fn check(&mut self) -> io::Result<()> {
    match self.error.take() {
      Some(error) => Err(error),
      None => Ok(()),
    }
  }

  pub(crate) fn object(&mut self, object: Chunk) {
    #[cfg(feature = "rayon")]
    if !self.waiting.is_empty() {
      return self.waiting.object(object);
    }
    self.objects(object, &[0]);
  }

  /// Deflates `content` on another thread. What is written next waits behind it.
  #[cfg(feature = "rayon")]
  pub(super) fn wait_for(&mut self, header: Chunk, content: Vec<u8>) {
    self.waiting.stream(header, content);
    while self.waiting.is_due() {
      self.write_waiting();
    }
  }

  #[cfg(feature = "rayon")]
  fn write_waiting(&mut self) -> bool {
    let Some((object, data)) = self.waiting.next() else {
      return false;
    };
    match data {
      Some(data) => self.write_parts(object, data.len(), &mut once(data.as_slice())),
      None => self.write_objects(object, &[0]),
    }
    true
  }

  /// Writes everything that waits, so that the position and the hash are those of the file.
  pub(super) fn settle(&mut self) {
    #[cfg(feature = "rayon")]
    while self.write_waiting() {}
  }

  pub(super) fn objects(&mut self, object: Chunk, offsets: &[usize]) {
    self.settle();
    self.write_objects(object, offsets);
  }

  fn write_objects(&mut self, object: Chunk, offsets: &[usize]) {
    self.record(&object, offsets);
    self.bytes(object.as_bytes());
  }

  pub(crate) fn parts(&mut self, header: Chunk, len: usize, data: &mut dyn Iterator<Item = &[u8]>) {
    self.settle();
    self.write_parts(header, len, data);
  }

  fn write_parts(&mut self, header: Chunk, len: usize, data: &mut dyn Iterator<Item = &[u8]>) {
    self.record(&header, &[0]);
    // The typed stream writers always start with /Length and append the payload on drop.
    // Give them an empty slice so the payload goes straight to the sink.
    let bytes = header.as_bytes();
    const LENGTH: &[u8] = b"/Length 0";
    const SUFFIX: &[u8] = b"\nendstream\nendobj\n";
    let Some((prefix, dict)) = bytes.strip_suffix(SUFFIX).and_then(|header| {
      let start = header
        .windows(LENGTH.len())
        .position(|field| field == LENGTH)?;
      Some(header.split_at(start + LENGTH.len()))
    }) else {
      self.error.get_or_insert_with(|| {
        io::Error::new(io::ErrorKind::InvalidData, "invalid PDF stream header")
      });
      return;
    };
    self.bytes(&prefix[..prefix.len() - 1]);
    self.bytes(len.format_into(&mut NumBuffer::new()).as_bytes());
    self.bytes(dict);
    for part in data {
      self.bytes(part);
    }
    self.bytes(SUFFIX);
  }
}

impl<'a> Output<'a> {
  pub(super) fn new(
    settings: &crate::writer::serialize::SerializeSettings,
    writer: &'a mut dyn Write,
  ) -> Self {
    let mut output = Self {
      writer,
      hash: SipHasher13::new(),
      position: 0,
      xref: Xref::default(),
      error: None,
      #[cfg(feature = "rayon")]
      waiting: Waiting::default(),
      limits: Limits::new(),
      metadata: None,
      language: None,
      outline: None,
      destination_profiles: None,
      struct_tree_root: None,
    };
    output.bytes(match settings.pdf_version() {
      PdfVersion::Pdf17 => b"%PDF-1.7\n",
      PdfVersion::Pdf20 => b"%PDF-2.0\n",
    });
    output.bytes(b"%\x80\x80\x80\x80\n");
    output
  }

  fn record(&mut self, object: &Chunk, offsets: &[usize]) {
    debug_assert_eq!(object.refs().len(), offsets.len());
    for (id, &start) in object.refs().zip(offsets) {
      self.xref.offset(id, self.position + start as u64);
    }
    self.limits.merge(object.limits());
  }

  pub(super) fn bytes(&mut self, bytes: &[u8]) {
    if self.error.is_none() {
      if let Err(error) = self.writer.write_all(bytes) {
        self.error = Some(error);
        return;
      }
      self.position += bytes.len() as u64;
      self.hash.write(bytes);
    }
  }
}
impl SerializeContext<'_> {
  pub(super) fn write_catalog(&mut self) {
    self.output.settle();
    let metadata = self.output.metadata.take();
    let missing_title = metadata.as_ref().is_none_or(|m| m.title.is_none());

    if missing_title {
      self.register_validation_error(ValidationError::NoDocumentTitle);
    }

    // Write the PDF document info metadata.
    let info = PdfMetadata::serialize_document_info(metadata.as_ref(), self);
    let instance_id = format!("{:032x}", self.output.hash.finish128().as_u128());

    let stable_id;
    let document_id = match &metadata {
      Some(metadata) if metadata.title.is_some() && !metadata.authors.is_empty() => {
        stable_id = stable_hash_hex(&(
          self.serialize_settings().pdf_version().as_str(),
          &metadata.title,
          Some(&metadata.authors),
        ));
        &stable_id
      }
      _ => &instance_id,
    };

    let mut xmp = XmpWriter::new();
    if let Some(metadata) = &metadata {
      metadata.serialize_xmp_metadata(&mut xmp, self, &instance_id);
    }

    let custom_schemas = metadata
      .as_ref()
      .map(|metadata| metadata.xmp.as_slice())
      .unwrap_or_default();
    let settings = self.serialize_settings();
    let validators = settings.validators();
    validators.write_xmp(&mut xmp, custom_schemas);

    write_custom_properties(&mut xmp, custom_schemas);

    xmp.producer(&settings.producer);
    xmp.num_pages(self.page_infos().len() as u32);
    xmp.format("application/pdf");
    xmp.instance_id(&instance_id);
    xmp.document_id(document_id);

    xmp.rendition_class(RenditionClass::Proof);
    self.serialize_settings().pdf_version().write_xmp(&mut xmp);

    let embedded_files = take(&mut self.global_objects.embedded_files);

    let meta_ref = self.new_ref();
    let xmp_buf = xmp.finish(None);
    let mut chunk = self.new_chunk();
    chunk
      .stream(meta_ref, &[])
      .pair(Name(b"Type"), Name(b"Metadata"))
      .pair(Name(b"Subtype"), Name(b"XML"));

    self.output.stream(chunk, xmp_buf.as_bytes());
    let catalog_ref = self.new_ref();

    let mut chunk = self.new_chunk();
    let mut catalog = chunk.indirect(catalog_ref).start::<Catalog>();
    catalog.pages(self.page_tree_ref());
    catalog.metadata(meta_ref);

    if let Some(oi) = &self.output.destination_profiles {
      catalog.pair(Name(b"OutputIntents"), *oi);
    }

    if let Some(lang) = self.output.language.as_ref() {
      catalog.lang(TextStr(lang.as_str()));
    } else {
      self.register_validation_error(ValidationError::NoDocumentLanguage);
    }

    if let Some(st) = &self.output.struct_tree_root {
      catalog.pair(Name(b"StructTreeRoot"), *st);
      let mut mark_info = catalog.mark_info();
      mark_info.marked(true);
      if self.serialize_settings().pdf_version() < PdfVersion::Pdf20 {
        // We always set suspects to false because it's required by PDF/UA.
        mark_info.suspects(false);
      }
      mark_info.finish();
    }

    let write_doc_title = self
      .serialize_settings()
      .validators()
      .accessibility()
      .is_some();

    if write_doc_title {
      catalog.viewer_preferences().display_doc_title(true);
    }

    if let Some(ol) = &self.output.outline {
      catalog.outlines(*ol);
    }

    let settings = self.serialize_settings();
    let validators = settings.validators();
    let write_embedded_files =
      !embedded_files.is_empty() || validators.requires_embedded_files_when_empty();

    if write_embedded_files {
      let mut names = catalog.names();
      let mut embedded_files_name_tree = names.embedded_files();
      let mut embedded_name_entries = embedded_files_name_tree.names();

      for (name, _ref) in &embedded_files {
        embedded_name_entries.insert(Str(name.as_bytes()), *_ref);
      }
    }

    if !embedded_files.is_empty() && settings.supports_associated_files() {
      let mut associated_files = catalog.insert(Name(b"AF")).array().typed();
      for _ref in embedded_files.values() {
        associated_files.item(*_ref).finish();
      }
    }

    catalog.finish();
    self.output.object(chunk);
    self.trailer(catalog_ref, info, document_id, &instance_id);
  }
}

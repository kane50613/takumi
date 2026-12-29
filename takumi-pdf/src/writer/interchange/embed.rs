//! Embedding attachments to a PDF file.

use pdf_writer::{Filter, Finish, Name, Ref, Str, TextStr};

use crate::writer::{
  configure::ValidationError, interchange::metadata::pdf_date, serialize::SerializeContext,
  util::NameExt,
};

/// An error while embedding the file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EmbedError {
  /// The selected standard does not support embedding files.
  Existence,
  /// The document doesn't contain a modification date, which is required for embedded files
  /// in some export modes.
  MissingDate,
  /// The embedded file is missing a human-readable description.
  MissingDescription,
  /// The mime type of the embedded file is missing.
  MissingMimeType,
}

impl crate::Attachment {
  pub(crate) fn serialize(
    &self,
    sc: &mut SerializeContext,
    root_ref: Ref,
  ) -> Result<(), crate::PdfError> {
    if let Some(mime) = &self.mime_type
      && !valid_mime_type(mime)
    {
      return Err(crate::PdfError::InvalidMimeType(mime.to_owned()));
    }
    sc.register_validation_error(ValidationError::EmbeddedFile(EmbedError::Existence));

    let mut chunk = sc.new_chunk();
    let mut stream_chunk = sc.new_chunk();
    let stream_ref = sc.new_ref();

    let data = &self.data;
    let bytes = sc.compress(data);
    let compressed = (!data.is_empty() && 100 * bytes.len() / data.len() <= 75).then_some(bytes);
    let mut embedded_file_stream = stream_chunk.embedded_file(stream_ref, &[]);
    if compressed.is_some() {
      embedded_file_stream.filter(Filter::FlateDecode);
    }

    if let Some(mime_type) = &self.mime_type {
      embedded_file_stream.subtype(mime_type.to_pdf_name());
    } else {
      sc.register_validation_error(ValidationError::EmbeddedFile(EmbedError::MissingMimeType));
    }

    let mut params = embedded_file_stream.params();
    params.size(data.len() as i32);

    if let Some(date_time) = &self.modification_date {
      let date = pdf_date(*date_time);
      params.modification_date(date);
    } else {
      sc.register_validation_error(ValidationError::EmbeddedFile(EmbedError::MissingDate));
    }

    params.finish();
    embedded_file_stream.finish();
    sc.output
      .stream(stream_chunk, compressed.as_deref().unwrap_or(data));

    let mut file_spec = chunk.file_spec(root_ref);
    file_spec.path(Str(self.name.as_bytes()));
    file_spec.unic_file(TextStr(&self.name));

    let mut ef = file_spec.insert(Name(b"EF")).dict();
    ef.pair(Name(b"F"), stream_ref);
    ef.pair(Name(b"UF"), stream_ref);

    ef.finish();

    if sc.serialize_settings().supports_associated_files() {
      file_spec.association_kind(self.relationship.association_kind());
    }

    if let Some(description) = &self.description {
      file_spec.description(TextStr(description));
    } else {
      sc.register_validation_error(ValidationError::EmbeddedFile(
        EmbedError::MissingDescription,
      ));
    }

    file_spec.finish();
    sc.output.object(chunk);
    Ok(())
  }
}
fn valid_mime_type(mime_type: &str) -> bool {
  let parts: Vec<&str> = mime_type.split('/').collect();
  if parts.len() != 2 {
    return false;
  }

  let (type_part, subtype_part) = (parts[0], parts[1]);

  valid_mime_part(type_part) && valid_mime_part(subtype_part)
}

fn valid_mime_part(part: &str) -> bool {
  if part.is_empty() {
    return false;
  }

  part
    .chars()
    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '+' || c == '.')
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn valid_mime_types() {
    assert!(valid_mime_type("text/plain"));
    assert!(valid_mime_type("application/pdf"));
    assert!(valid_mime_type("image/jpeg"));
    assert!(valid_mime_type("application/octet-stream"));
    assert!(valid_mime_type("text/html"));
    assert!(valid_mime_type("application/json"));
    assert!(valid_mime_type("image/png"));
    assert!(valid_mime_type("video/mp4"));
    assert!(valid_mime_type("audio/mpeg"));
    assert!(valid_mime_type("application/vnd.ms-excel"));
    assert!(valid_mime_type("text/css"));
    assert!(valid_mime_type("application/x-www-form-urlencoded"));
    assert!(valid_mime_type("multipart/form-data"));
    assert!(valid_mime_type("application/xml+svg"));
    assert!(valid_mime_type("text/plain+charset"));
  }

  #[test]
  fn invalid_mime_types() {
    assert!(!valid_mime_type("source"));
    assert!(!valid_mime_type("text/"));
    assert!(!valid_mime_type("/plain"));
    assert!(!valid_mime_type(""));
    assert!(!valid_mime_type("text"));
    assert!(!valid_mime_type("text/plain/extra"));
    assert!(!valid_mime_type("text plain"));
    assert!(!valid_mime_type("text\\plain"));
    assert!(!valid_mime_type("text@plain"));
    assert!(!valid_mime_type("text/plain*"));
  }
}

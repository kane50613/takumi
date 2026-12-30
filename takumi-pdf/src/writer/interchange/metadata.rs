use crate::options::{PdfDate, PdfMetadata};
use pdf_writer::{Finish, Ref, TextStr, writers::DocumentInfo};

use xmp_writer::{
  CustomNamespace, LangId, Namespace, Timezone, XmpWriter, pdfa::PdfAExtSchemasWriter,
};

use crate::options::XmpSchema;

use crate::writer::{
  configure::{PdfVersion, ValidationError},
  serialize::SerializeContext,
};

/// Writes the caller's namespaces as properties. Their schema descriptions are
/// written by the validators, which own the packet's single schema bag.
pub(crate) fn write_custom_properties<'n>(xmp: &mut XmpWriter<'n>, schemas: &'n [XmpSchema]) {
  for schema in schemas {
    // Only a schema description writes the name. The packet compares its namespaces by name first,
    // so the prefix stands in for it.
    let namespace = Namespace::Custom(Box::new(CustomNamespace::new(
      &schema.prefix,
      &schema.prefix,
      &schema.namespace,
    )));

    for property in &schema.properties {
      xmp
        .element(&property.name, namespace.clone())
        .value(property.value.as_str());
    }
  }
}

fn custom_namespace(schema: &XmpSchema) -> Namespace<'_> {
  Namespace::Custom(Box::new(CustomNamespace::new(
    &schema.name,
    &schema.prefix,
    &schema.namespace,
  )))
}

/// Describes the caller's namespaces in the schema bag PDF/A requires them to
/// appear in.
pub(crate) fn write_custom_schemas<'n>(
  extension_schemas: &mut PdfAExtSchemasWriter<'_, 'n>,
  schemas: &'n [XmpSchema],
) {
  for schema in schemas {
    let mut described = extension_schemas.add_schema();

    described.namespace(custom_namespace(schema));

    let mut properties = described.properties();

    for property in &schema.properties {
      properties
        .add_property()
        .name(&property.name)
        .value_type("Text")
        .category(false)
        .description(&property.description);
    }
  }
}

impl PdfMetadata {
  pub(crate) fn serialize_xmp_metadata(
    &self,
    xmp: &mut XmpWriter,
    sc: &mut SerializeContext,
    instance_id: &str,
  ) {
    if let Some(title) = &self.title {
      xmp.title([(None, title.as_str())]);
    }

    if let Some(description) = &self.description {
      xmp.description([(None, description.as_str())]);
    }

    if !self.keywords.is_empty() {
      let joined = self.keywords.join(", ");
      xmp.pdf_keywords(joined.as_str());
    }

    if !self.authors.is_empty() {
      if sc.serialize_settings().pdf_version() >= PdfVersion::Pdf20 {
        xmp.creator(self.authors.iter().map(String::as_str));
      } else {
        // Keep the same author list in XMP and the info dictionary.
        xmp.creator([self.authors.join(", ").as_str()]);
      }
    }
    if let Some(creator) = &self.creator {
      xmp.creator_tool(creator);
    }

    if let Some(lang) = sc.output.language.as_ref() {
      xmp.language([LangId(lang.as_str())]);
    }

    if let Some(date) = self.creation_date.map(xmp_date) {
      xmp.modify_date(date);
      xmp.create_date(date);

      if sc.serialize_settings().validators().archival().is_some() {
        let mut history = xmp.history();
        let mut saved = history.add_event();

        saved
          .action(xmp_writer::ResourceEventAction::Saved)
          .when(date);

        saved.instance_id(&format!("{instance_id}_source"));

        saved.finish();

        let mut converted = history.add_event();

        converted
          .action(xmp_writer::ResourceEventAction::Converted)
          .when(date);

        if let Some(creator) = &self.creator {
          converted.software_agent(creator);
        }

        converted.instance_id(&format!("{instance_id}_source"));
      }
    } else {
      sc.register_validation_error(ValidationError::MissingDocumentDate);
    }
  }

  /// Writes the info dictionary. The producer lands there whether or not the
  /// document carries metadata, so every render names its renderer.
  pub(crate) fn serialize_document_info(
    metadata: Option<&Self>,
    sc: &mut SerializeContext,
  ) -> Option<Ref> {
    let config = sc.serialize_settings().configuration;
    if config.validators().prohibits_info_dict()
      || (config.version() >= PdfVersion::Pdf20 && metadata.and_then(|m| m.creation_date).is_none())
    {
      return None;
    }
    let id = sc.new_ref();
    let mut chunk = sc.new_chunk();
    let mut document_info = chunk.indirect(id).start::<DocumentInfo>();
    let producer = &sc.serialize_settings().producer;
    // All of those are deprecated in PDF 2.0 and will only be written
    // to the XMP metadata.
    if config.version() < PdfVersion::Pdf20 {
      document_info.producer(TextStr(producer));

      if let Some(title) = metadata.and_then(|m| m.title.as_ref()) {
        document_info.title(TextStr(title));
      }

      if let Some(description) = metadata.and_then(|m| m.description.as_ref()) {
        document_info.subject(TextStr(description));
      }

      if let Some(keywords) = metadata.map(|m| &m.keywords).filter(|v| !v.is_empty()) {
        let joined = keywords.join(", ");
        document_info.keywords(TextStr(&joined));
      }

      if let Some(authors) = metadata.map(|m| &m.authors).filter(|v| !v.is_empty()) {
        let joined = authors.join(", ");
        document_info.author(TextStr(&joined));
      }

      if let Some(creator) = metadata.and_then(|m| m.creator.as_ref()) {
        document_info.creator(TextStr(creator));
      }
    }

    if let Some(date_time) = metadata.and_then(|m| m.creation_date) {
      document_info.modified_date(pdf_date(date_time));
      document_info.creation_date(pdf_date(date_time));
    }
    document_info.finish();
    sc.output.object(chunk);
    Some(id)
  }
}
impl PdfDate {
  fn zone(self) -> (i8, u8) {
    (
      ((self.utc_offset_minutes / 60) as i8).clamp(-23, 23),
      (self.utc_offset_minutes % 60).unsigned_abs() as u8,
    )
  }
  fn normalized(self) -> Self {
    Self {
      year: self.year.min(9999),
      month: self.month.clamp(1, 12),
      day: self.day.clamp(1, 31),
      hour: self.hour.min(23),
      minute: self.minute.min(59),
      second: self.second.min(59),
      ..self
    }
  }
}
pub(crate) fn pdf_date(date: PdfDate) -> pdf_writer::Date {
  let d = date.normalized();
  let (hour, minute) = d.zone();
  pdf_writer::Date::new(d.year)
    .month(d.month)
    .day(d.day)
    .hour(d.hour)
    .minute(d.minute)
    .second(d.second)
    .utc_offset_hour(hour)
    .utc_offset_minute(minute)
}
fn xmp_date(date: PdfDate) -> xmp_writer::DateTime {
  let d = date.normalized();
  let (hour, minute) = d.zone();
  xmp_writer::DateTime {
    year: d.year,
    month: Some(d.month),
    day: Some(d.day),
    hour: Some(d.hour),
    minute: Some(d.minute),
    second: Some(d.second),
    timezone: Some(Timezone::Local {
      hour,
      minute: minute as i8,
    }),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::options::XmpProperty;

  #[test]
  fn schemas_of_one_namespace_declare_it_once() {
    let schema = |name: &str, property: &str| XmpSchema {
      name: name.into(),
      prefix: "inv".into(),
      namespace: "urn:invoice".into(),
      properties: vec![XmpProperty {
        name: property.into(),
        value: "1".into(),
        description: String::new(),
      }],
    };
    let schemas = [schema("Invoice", "Number"), schema("Totals", "Sum")];
    let mut xmp = XmpWriter::new();

    write_custom_properties(&mut xmp, &schemas);

    let packet = xmp.finish(None);

    assert_eq!(packet.matches("xmlns:inv=").count(), 1);
    assert!(packet.contains("<inv:Number>1</inv:Number>"));
    assert!(packet.contains("<inv:Sum>1</inv:Sum>"));
  }
}

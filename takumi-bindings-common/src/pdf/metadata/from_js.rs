//! The metadata, attachment, and conformance options read from the JavaScript object a wasm
//! binding receives.

use wasm_bindgen::JsValue;

use super::{
  AccessibilityInput, AttachmentData, AttachmentInput, MetadataInput, RelationshipInput,
  TaggedInput, XmpPropertyInput, XmpSchemaInput,
};
use crate::pdf::{
  InvalidOption,
  js::{JsFields, bytes, expected, string},
};

/// The string field `key` of `fields`, which the option requires.
fn required(fields: &JsFields<'_>, key: &str) -> Result<String, InvalidOption> {
  fields
    .string(key)?
    .ok_or_else(|| expected(&fields.name(key), "a string"))
}

impl AttachmentInput {
  pub(crate) fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, name)?;
    let data = fields
      .get("data")?
      .ok_or_else(|| expected(&fields.name("data"), "a Uint8Array or a string"))?;

    Ok(Self {
      name: required(&fields, "name")?,
      data: match bytes(&data) {
        Some(bytes) => AttachmentData::Bytes(bytes.into()),
        None => AttachmentData::Text(
          data
            .as_string()
            .ok_or_else(|| expected(&fields.name("data"), "a Uint8Array or a string"))?,
        ),
      },
      mime_type: fields.string("mimeType")?,
      description: fields.string("description")?,
      relationship: fields
        .string("relationship")?
        .map(|name| RelationshipInput::try_from(name).map_err(InvalidOption))
        .transpose()?,
      modification_date: fields.string("modificationDate")?,
    })
  }
}

impl TaggedInput {
  pub(crate) fn from_js(value: &JsValue) -> Result<Self, InvalidOption> {
    if let Some(enabled) = value.as_bool() {
      return Ok(Self::Enabled(enabled));
    }

    value
      .as_string()
      .and_then(|name| AccessibilityInput::try_from(name).ok())
      .map(Self::Accessibility)
      .ok_or_else(|| expected("tagged", "a boolean, \"ua1\", or \"ua2\""))
  }
}

impl MetadataInput {
  pub(crate) fn from_js(value: &JsValue) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, "metadata")?;
    let strings = |key: &str| fields.list(key, string);

    Ok(Self {
      title: fields.string("title")?,
      description: fields.string("description")?,
      authors: strings("authors")?,
      keywords: strings("keywords")?,
      creator: fields.string("creator")?,
      creation_date: fields.string("creationDate")?,
      xmp: fields.list("xmp", XmpSchemaInput::from_js)?,
    })
  }
}

impl XmpSchemaInput {
  fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, name)?;

    Ok(Self {
      name: required(&fields, "name")?,
      prefix: required(&fields, "prefix")?,
      namespace: required(&fields, "namespace")?,
      properties: fields
        .list("properties", XmpPropertyInput::from_js)?
        .ok_or_else(|| expected(&fields.name("properties"), "an array"))?,
    })
  }
}

impl XmpPropertyInput {
  fn from_js(value: &JsValue, name: &str) -> Result<Self, InvalidOption> {
    let fields = JsFields::new(value, name)?;

    Ok(Self {
      name: required(&fields, "name")?,
      value: required(&fields, "value")?,
      description: required(&fields, "description")?,
    })
  }
}

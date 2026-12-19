//! The PDF options read field by field from a JavaScript object, which a wasm binding does in
//! place of `serde`'s derived visitors, so the PDF chunk carries a reader per field instead of one
//! per type and deserializer.

use js_sys::{Array, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};

use super::InvalidOption;

/// A JavaScript object's fields, named in errors by the option they belong to.
pub(crate) struct JsFields<'a> {
  object: &'a JsValue,
  path: &'a str,
}

impl<'a> JsFields<'a> {
  /// The fields of `object`, the option `path` names, or an error when it is not a plain object.
  pub(crate) fn new(object: &'a JsValue, path: &'a str) -> Result<Self, InvalidOption> {
    if !object.is_object() || Array::is_array(object) {
      return Err(InvalidOption(format!("`{path}` must be an object")));
    }

    Ok(Self { object, path })
  }

  /// The value at `key`, unless it is missing, `undefined`, or `null`, or an error when reading it
  /// throws, as a getter can.
  pub(crate) fn get(&self, key: &str) -> Result<Option<JsValue>, InvalidOption> {
    let value = Reflect::get(self.object, &JsValue::from_str(key))
      .map_err(|_| InvalidOption(format!("`{}` could not be read", self.name(key))))?;

    Ok(Some(value).filter(|value| !value.is_undefined() && !value.is_null()))
  }

  /// The name of the field `key` in errors.
  pub(crate) fn name(&self, key: &str) -> String {
    if self.path.is_empty() {
      key.to_owned()
    } else {
      format!("{}.{key}", self.path)
    }
  }

  /// The string at `key`.
  pub(crate) fn string(&self, key: &str) -> Result<Option<String>, InvalidOption> {
    self
      .get(key)?
      .map(|value| string(&value, &self.name(key)))
      .transpose()
  }

  /// The boolean at `key`.
  pub(crate) fn bool(&self, key: &str) -> Result<Option<bool>, InvalidOption> {
    self
      .get(key)?
      .map(|value| {
        value
          .as_bool()
          .ok_or_else(|| expected(&self.name(key), "a boolean"))
      })
      .transpose()
  }

  /// The number at `key`.
  pub(crate) fn number(&self, key: &str) -> Result<Option<f64>, InvalidOption> {
    self
      .get(key)?
      .map(|value| number(&value, &self.name(key)))
      .transpose()
  }

  /// The array at `key`, each item read by `read` with its name.
  pub(crate) fn list<T>(
    &self,
    key: &str,
    read: impl Fn(&JsValue, &str) -> Result<T, InvalidOption>,
  ) -> Result<Option<Vec<T>>, InvalidOption> {
    let Some(value) = self.get(key)? else {
      return Ok(None);
    };
    let name = self.name(key);

    if !Array::is_array(&value) {
      return Err(expected(&name, "an array"));
    }

    let array = value.unchecked_into::<Array>();
    // A sparse array's length can be far larger than the items it holds.
    let mut items = Vec::new();

    for index in 0..array.length() {
      items.push(read(&array.get(index), &format!("{name}[{index}]"))?);
    }

    Ok(Some(items))
  }
}

/// `value` as a string, or an error naming the option `name`.
pub(crate) fn string(value: &JsValue, name: &str) -> Result<String, InvalidOption> {
  value.as_string().ok_or_else(|| expected(name, "a string"))
}

/// `value` as a number, or an error naming the option `name`.
pub(crate) fn number(value: &JsValue, name: &str) -> Result<f64, InvalidOption> {
  value.as_f64().ok_or_else(|| expected(name, "a number"))
}

/// `value` as bytes, from a `Uint8Array`, or `None` when it is something else.
pub(crate) fn bytes(value: &JsValue) -> Option<Vec<u8>> {
  value.dyn_ref::<Uint8Array>().map(Uint8Array::to_vec)
}

/// The error of an option `name` that holds something other than `kind`.
pub(crate) fn expected(name: &str, kind: &str) -> InvalidOption {
  InvalidOption(format!("`{name}` must be {kind}"))
}

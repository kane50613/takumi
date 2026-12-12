//! The warnings a call gives, handed to JS with its output.

use js_sys::{Array, Object, Reflect};
use takumi_core::diagnostics::{self, Warning};
use wasm_bindgen::JsValue;

/// `warning` as JS reads it: `{ code, message }`.
fn to_js(warning: &Warning) -> Result<JsValue, JsValue> {
  let entry = Object::new();

  Reflect::set(&entry, &"code".into(), &warning.code().as_str().into())?;
  Reflect::set(&entry, &"message".into(), &warning.to_string().into())?;

  Ok(entry.into())
}

/// Runs `call`, answering `{ output, warnings }` with the warnings it gave.
pub fn reported<T: Into<JsValue>, E: Into<JsValue>>(
  call: impl FnOnce() -> Result<T, E>,
) -> Result<JsValue, JsValue> {
  let (output, warnings) = diagnostics::collect(call);
  let report = Object::new();
  let list = Array::new();

  for warning in &warnings {
    list.push(&to_js(warning)?);
  }

  Reflect::set(
    &report,
    &"output".into(),
    &output.map_err(Into::into)?.into(),
  )?;
  Reflect::set(&report, &"warnings".into(), &list)?;

  Ok(report.into())
}

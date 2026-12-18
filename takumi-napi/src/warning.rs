//! The warnings a call gives, handed to JS with its output.

use napi::{Env, bindgen_prelude::*, sys};
use napi_derive::napi;
use takumi_core::diagnostics::{self, Warning};

use crate::pool::install;

/// A warning a call gave, by its code and the text takumi prints for it.
#[napi(object, js_name = "NativeWarning")]
pub struct TakumiWarning {
  /// The warning's kind, such as `unsupported-css`.
  pub code: String,
  /// What went wrong and what to do about it.
  pub message: String,
}

impl From<Warning> for TakumiWarning {
  fn from(warning: Warning) -> Self {
    Self {
      code: warning.code().as_str().to_owned(),
      message: warning.to_string(),
    }
  }
}

/// A call's output with the warnings it gave, which reaches JS as `{ output, warnings }`.
pub struct Reported<T> {
  output: T,
  warnings: Vec<Warning>,
}

impl<T> Reported<T> {
  /// The same warnings with `output` turned into what JS receives.
  pub(crate) fn map<U>(self, map: impl FnOnce(T) -> U) -> Reported<U> {
    Reported {
      output: map(self.output),
      warnings: self.warnings,
    }
  }
}

impl<T> TypeName for Reported<T> {
  fn type_name() -> &'static str {
    "Reported"
  }

  fn value_type() -> ValueType {
    ValueType::Object
  }
}

impl<T: ToNapiValue> ToNapiValue for Reported<T> {
  unsafe fn to_napi_value(env: sys::napi_env, value: Self) -> Result<sys::napi_value> {
    let env = Env::from_raw(env);
    let mut object = Object::new(&env)?;
    let warnings: Vec<TakumiWarning> = value.warnings.into_iter().map(Into::into).collect();

    object.set_named_property("output", value.output)?;
    object.set_named_property("warnings", warnings)?;

    // SAFETY: `env` is the live environment this conversion was called with.
    unsafe { Object::to_napi_value(env.raw(), object) }
  }
}

/// Runs `op` on the owned pool, collecting the warnings it gives there.
pub(crate) fn reported<T: Send>(op: impl FnOnce() -> Result<T> + Send) -> Result<Reported<T>> {
  let (output, warnings) = install(|| diagnostics::collect(op));

  output.map(|output| Reported { output, warnings })
}

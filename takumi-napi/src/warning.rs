//! The warnings a render gives, handed to JS with its output.

use napi_derive::napi;
use takumi_bindings_common::job::JobWarning;

/// A warning a render gave, by its code and the text takumi prints for it.
#[napi(object, js_name = "NativeWarning")]
pub struct TakumiWarning {
  /// The warning's kind, such as `unsupported-css`.
  pub code: String,
  /// What went wrong and what to do about it.
  pub message: String,
}

impl From<JobWarning> for TakumiWarning {
  fn from(warning: JobWarning) -> Self {
    Self {
      code: warning.code,
      message: warning.message,
    }
  }
}

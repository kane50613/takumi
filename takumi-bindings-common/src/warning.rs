//! Diagnostics returned to the calling JavaScript environment.

#[cfg(feature = "wasm")]
use js_sys::{Function, Reflect};
use takumi_core::diagnostics::{Warning, WarningCode, Warnings};
#[cfg(feature = "wasm")]
use wasm_bindgen::JsCast;
#[cfg(feature = "wasm")]
use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

#[cfg(feature = "wasm")]
#[wasm_bindgen]
extern "C" {
  #[wasm_bindgen(catch, js_namespace = console, js_name = warn)]
  fn console_warn(message: String) -> Result<(), JsValue>;
}

const IMAGE_HINT: &str = " Pass its bytes in `images`, or use a full URL.";

/// A list for this binding call. Only a callback receives a cached warning on every use.
pub fn receiver(has_callback: bool) -> Warnings {
  if has_callback {
    Warnings::capture()
  } else {
    Warnings::console()
  }
}

/// Print on the JS thread that started this call. The binding handles families from RenderNeeds.
pub fn print(warnings: Vec<Warning>, mut log: impl FnMut(String)) {
  report(warnings, |code, message| {
    if code != WarningCode::UnresolvedFontFamily.as_str() {
      log(format!("takumi: {message}"));
    }
  });
}

/// The warning codes and messages a binding passes to JavaScript.
pub fn report(warnings: Vec<Warning>, mut send: impl FnMut(&str, String)) {
  for warning in warnings {
    let code = warning.code().as_str();
    // The JS binding adds its font-loading hint using the same text as RenderNeeds.
    if let Warning::UnresolvedFontFamily { family } = warning {
      send(code, family);
      continue;
    }
    let mut message = warning.to_string();
    if matches!(warning, Warning::MissingImage { .. }) {
      message.push_str(IMAGE_HINT);
    }
    send(code, message);
  }
}

#[cfg(feature = "wasm")]
/// The receiver for a single synchronous binding call.
#[non_exhaustive]
pub struct Reporter(Option<Function>);

#[cfg(feature = "wasm")]
impl Reporter {
  /// Reads the receiver before moving the options into the render.
  pub fn from_options(options: Option<&JsValue>) -> Self {
    Self(options.and_then(|options| {
      Reflect::get(options, &"reportWarning".into())
        .ok()?
        .dyn_into()
        .ok()
    }))
  }

  /// Reports after collection has ended, even when the operation returns an error.
  pub fn run<T>(self, render: impl FnOnce(&Warnings) -> T) -> T {
    let warnings = receiver(self.0.is_some());
    let result = render(&warnings);
    if let Some(callback) = self.0 {
      report(warnings.into_vec(), |code, message| {
        let _ = callback.call2(&JsValue::UNDEFINED, &code.into(), &message.into());
      });
    } else {
      print(warnings.into_vec(), |message| {
        let _ = console_warn(message);
      });
    }
    result
  }
}

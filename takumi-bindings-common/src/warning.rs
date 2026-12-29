//! Diagnostics returned to the calling JavaScript environment.

#[cfg(feature = "wasm")]
use js_sys::{Function, Reflect};
#[cfg(feature = "wasm")]
use takumi_core::diagnostics::Warnings;
use takumi_core::diagnostics::{Warning, WarningCode, WarningKind};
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

/// Print on the JS thread that started this call, a cached parse's warnings only the first time.
/// The binding handles families from RenderNeeds.
pub fn print(mut warnings: Vec<Warning>, mut log: impl FnMut(String)) {
  warnings.retain(Warning::claim_print);
  report(warnings, &mut |code, message| {
    if code != WarningCode::UnresolvedFontFamily.as_str() {
      log(format!("takumi: {message}"));
    }
  });
}

/// The warning codes and messages a binding passes to JavaScript.
pub fn report(warnings: Vec<Warning>, send: &mut dyn FnMut(&str, String)) {
  for warning in warnings {
    let code = warning.code().as_str();
    // The JS binding adds its font-loading hint using the same text as RenderNeeds.
    if let WarningKind::UnresolvedFontFamily { family } = warning.kind() {
      send(code, family.clone());
      continue;
    }
    let mut message = warning.to_string();
    if matches!(warning.kind(), WarningKind::MissingImage { .. }) {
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
    let (result, warnings) = Warnings::collect(render);

    self.deliver(warnings);
    result
  }

  /// Apart from [`Self::run`], which every method of a binding compiles again.
  #[inline(never)]
  fn deliver(self, warnings: Vec<Warning>) {
    if let Some(callback) = self.0 {
      report(warnings, &mut |code, message| {
        let _ = callback.call2(&JsValue::UNDEFINED, &code.into(), &message.into());
      });
    } else {
      print(warnings, |message| {
        let _ = console_warn(message);
      });
    }
  }
}

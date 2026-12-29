//! The warnings takumi logs, handed to a binding's console.

use std::sync::Once;

#[cfg(feature = "wasm")]
use js_sys::{Function, Reflect};
use log::{Level, LevelFilter, Log, Metadata, Record};
#[cfg(feature = "wasm")]
use takumi_core::diagnostics;
use takumi_core::diagnostics::Warning;
use takumi_core::resources::{font::MISSING_FAMILY_LOG_TARGET, image::MISSING_IMAGE_LOG_TARGET};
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
  pub fn run<T>(self, render: impl FnOnce() -> T) -> T {
    let Some(callback) = self.0 else {
      return render();
    };
    let (result, warnings) = diagnostics::collect(render);
    report(warnings, |code, message| {
      let _ = callback.call2(&JsValue::UNDEFINED, &code.into(), &message.into());
    });
    result
  }
}

/// The prefix of every target takumi logs under.
const TARGET_PREFIX: &str = "takumi::";

/// Hands each takumi warning to a binding's sink, on the thread that logs it.
pub struct WarningLog(fn(String));

impl WarningLog {
  /// Sends takumi's warnings to `sink` from now on, unless the process already has a logger.
  pub fn install(sink: fn(String)) {
    static INSTALL: Once = Once::new();

    INSTALL.call_once(|| {
      if log::set_logger(Box::leak(Box::new(Self(sink)))).is_ok() {
        log::set_max_level(LevelFilter::Warn);
      }
    });
  }

  /// Prints takumi's warnings with `console.warn` from now on, in a single-threaded wasm module.
  #[cfg(feature = "wasm")]
  pub fn print_to_console() {
    // A `console.warn` that throws must not fail the render that logged the warning.
    Self::install(|message| {
      let _ = console_warn(message);
    });
  }
}

impl Log for WarningLog {
  fn enabled(&self, metadata: &Metadata<'_>) -> bool {
    // A binding warns of unresolved families itself, from `RenderNeeds`.
    metadata.level() <= Level::Warn
      && metadata.target().starts_with(TARGET_PREFIX)
      && metadata.target() != MISSING_FAMILY_LOG_TARGET
  }

  fn log(&self, record: &Record<'_>) {
    if self.enabled(record.metadata()) {
      // Only a binding has the `images` option.
      let hint = if record.target() == MISSING_IMAGE_LOG_TARGET {
        IMAGE_HINT
      } else {
        ""
      };

      (self.0)(format!("takumi: {}{hint}", record.args()));
    }
  }

  fn flush(&self) {}
}

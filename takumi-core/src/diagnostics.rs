//! The warnings a render gives when it goes on without something its source asks for, collected
//! for the render that gave them.

use rustc_hash::FxHashSet;
use std::{
  cell::RefCell,
  fmt,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
};

use crate::resources::{font::MISSING_FAMILY_LOG_TARGET, image::MISSING_IMAGE_LOG_TARGET};

/// Something a render could not draw as its source asks, and went on without.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Warning {
  /// A class that did not resolve to a utility.
  UnknownUtility {
    /// The class and its element.
    message: String,
  },
  /// An image the tree uses but no input supplies.
  MissingImage {
    /// The image and its element.
    message: String,
  },
  /// An image whose `src` is empty.
  EmptyImageSource {
    /// The element.
    message: String,
  },
  /// A dropped value without a fallback.
  DroppedValue {
    /// The value and its location.
    message: String,
  },
  /// A declaration of a property takumi does not support, which could change the render.
  UnsupportedProperty {
    /// The property as written.
    property: String,
    /// The zero-based line of its style sheet or `style` attribute.
    line: u32,
    /// The column on that line.
    column: u32,
  },
  /// An unsupported part of a property that the output format leaves out.
  UnsupportedValue {
    /// The value and its element.
    message: String,
  },
  /// A declaration of a supported property whose value does not parse.
  InvalidCss {
    /// What the parser reports of the declaration.
    message: String,
  },
  /// A `font-family` whose first family no loaded face provides.
  UnresolvedFontFamily {
    /// The family as written.
    family: String,
  },
  /// An image whose bytes, or one frame of them, do not decode.
  ImageDecodeFailed {
    /// The image's `src`, when the render knows it.
    src: Option<String>,
    /// The animation frame that failed, `None` for the whole image.
    frame: Option<usize>,
    /// The decoder's error.
    error: String,
  },
}

/// The kind of a [`Warning`], shared with the bindings' warning codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WarningCode {
  /// [`Warning::UnknownUtility`].
  UnknownUtility,
  /// [`Warning::MissingImage`] or [`Warning::EmptyImageSource`].
  MissingImage,
  /// [`Warning::UnsupportedProperty`] or [`Warning::UnsupportedValue`].
  UnsupportedCss,
  /// [`Warning::InvalidCss`].
  InvalidCss,
  /// [`Warning::UnresolvedFontFamily`].
  UnresolvedFontFamily,
  /// [`Warning::ImageDecodeFailed`].
  ImageDecodeFailed,
}

impl WarningCode {
  /// The code in kebab case, such as `unsupported-css`.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::UnknownUtility => "unknown-utility",
      Self::MissingImage => "missing-image",
      Self::UnsupportedCss => "unsupported-css",
      Self::InvalidCss => "invalid-css",
      Self::UnresolvedFontFamily => "unresolved-font-family",
      Self::ImageDecodeFailed => "image-decode-failed",
    }
  }

  /// The `log` target a warning of this kind is logged under without a collector.
  fn log_target(self) -> &'static str {
    match self {
      Self::MissingImage => MISSING_IMAGE_LOG_TARGET,
      Self::UnknownUtility | Self::UnsupportedCss | Self::InvalidCss => "takumi::style",
      Self::UnresolvedFontFamily => MISSING_FAMILY_LOG_TARGET,
      Self::ImageDecodeFailed => "takumi::image",
    }
  }
}

impl Warning {
  /// The warning's kind.
  pub fn code(&self) -> WarningCode {
    match self {
      Self::UnsupportedProperty { .. } | Self::UnsupportedValue { .. } => {
        WarningCode::UnsupportedCss
      }
      Self::UnknownUtility { .. } => WarningCode::UnknownUtility,
      Self::MissingImage { .. } | Self::EmptyImageSource { .. } => WarningCode::MissingImage,
      Self::DroppedValue { .. } | Self::InvalidCss { .. } => WarningCode::InvalidCss,
      Self::UnresolvedFontFamily { .. } => WarningCode::UnresolvedFontFamily,
      Self::ImageDecodeFailed { .. } => WarningCode::ImageDecodeFailed,
    }
  }

  /// The `log` target it goes to without a collector. Loggers leave out [`MISSING_IMAGE_LOG_TARGET`]
  /// where they say the same themselves, which an empty `src` is not part of.
  fn log_target(&self) -> &'static str {
    match self {
      Self::EmptyImageSource { .. } => "takumi::image",
      _ => self.code().log_target(),
    }
  }
}

impl fmt::Display for Warning {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::UnsupportedProperty {
        property,
        line,
        column,
      } => write!(
        f,
        "ignored the property `{property}` at line {}, column {column} of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
        line + 1
      ),
      Self::UnknownUtility { message }
      | Self::MissingImage { message }
      | Self::EmptyImageSource { message }
      | Self::UnsupportedValue { message }
      | Self::DroppedValue { message } => f.write_str(message),
      Self::InvalidCss { message } => write!(f, "ignoring {message}"),
      Self::UnresolvedFontFamily { family } => write!(
        f,
        "no face is loaded for font-family \"{}\", so text falls back to the next family that has one. Load the font, or check the name in font-family.",
        family.escape_debug()
      ),
      Self::ImageDecodeFailed {
        src: Some(src),
        error,
        ..
      } => write!(
        f,
        "Failed to decode the image {src}, so it is left out: {error}"
      ),
      Self::ImageDecodeFailed {
        src: None,
        frame: Some(frame),
        error,
      } => write!(
        f,
        "Failed to decode frame {frame} of an animated image: {error}"
      ),
      Self::ImageDecodeFailed {
        src: None,
        frame: None,
        ..
      } => f.write_str("Failed to decode any frame of an animated image, drawing nothing."),
    }
  }
}

#[derive(Default)]
struct Collection {
  warnings: Vec<Warning>,
  held: FxHashSet<String>,
}

thread_local! {
  /// The warnings of the render running on this thread, when its caller collects them.
  static COLLECTED: RefCell<Option<Collection>> = const { RefCell::new(None) };
}

/// Puts back the collection a [`collect`] call replaced, even when the render panics.
struct Restore(Option<Collection>);

impl Drop for Restore {
  fn drop(&mut self) {
    COLLECTED.with(|collected| collected.replace(self.0.take()));
  }
}

/// Runs `render`, returning its output with the warnings it gave instead of logging them.
///
/// A render gives its warnings on the thread that calls it, so a caller collects each render's
/// own, whatever renders run on other threads.
pub fn collect<T>(render: impl FnOnce() -> T) -> (T, Vec<Warning>) {
  let restore = Restore(COLLECTED.with(|collected| collected.replace(Some(Collection::default()))));
  let output = render();
  let collection = COLLECTED.with(RefCell::take).unwrap_or_default();

  drop(restore);

  (output, collection.warnings)
}

/// Runs `render` with its warnings going to the logger, even on a thread that collects another
/// render's: a thread waiting for its own parallel work can take up a whole other render.
pub fn logged<T>(render: impl FnOnce() -> T) -> T {
  let _restore = Restore(COLLECTED.with(RefCell::take));

  render()
}

/// Whether to report a matched declaration to this collection, or once to the logger.
pub(crate) fn first_use(message: &str, logged: &AtomicBool) -> bool {
  COLLECTED.with(|slot| {
    if let Some(collection) = slot.borrow_mut().as_mut() {
      if collection.held.contains(message) {
        return false;
      }
      collection.held.insert(message.to_owned());
      true
    } else {
      !logged.swap(true, Ordering::Relaxed)
    }
  })
}

/// The warnings retained with a cached parse, shared by all its readers.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct ParseWarnings(Option<Arc<Recorded>>);

struct Recorded {
  warnings: Vec<Warning>,
  logged: AtomicBool,
}

impl ParseWarnings {
  /// Records a parse's warnings for replay, including when the parse fails.
  pub fn record<T>(parse: impl FnOnce() -> T) -> (T, Self) {
    let (value, warnings) = collect(parse);
    let recorded = if warnings.is_empty() {
      None
    } else {
      Some(Arc::new(Recorded {
        warnings,
        logged: AtomicBool::new(false),
      }))
    };
    (value, Self(recorded))
  }

  /// Gives every collector its own copy while logging at most once.
  pub fn report(&self) {
    if let Some(recorded) = &self.0
      && (COLLECTED.with(|slot| slot.borrow().is_some())
        || !recorded.logged.swap(true, Ordering::Relaxed))
    {
      recorded.warnings.iter().cloned().for_each(warn);
    }
  }
}

/// Whether a warning of kind `code` reaches anyone: a render collecting on this thread, or a logger
/// that takes its target. A caller checks it before working out a warning that costs time to find.
pub(crate) fn wanted(code: WarningCode) -> bool {
  COLLECTED.with(|collected| collected.borrow().is_some())
    || log::log_enabled!(target: code.log_target(), log::Level::Warn)
}

/// Gives `warning` to the render collecting on this thread, or logs it under `takumi::` when none
/// is.
pub fn warn(warning: Warning) {
  let unclaimed = COLLECTED.with(|collected| match collected.borrow_mut().as_mut() {
    Some(collection) => {
      collection.warnings.push(warning);
      None
    }
    None => Some(warning),
  });

  if let Some(warning) = unclaimed {
    log::warn!(target: warning.log_target(), "{warning}");
  }
}

#[cfg(test)]
mod tests {
  use std::panic::catch_unwind;

  use super::*;

  #[test]
  fn a_logged_render_inside_a_collection_leaves_it_alone() {
    let ((), warnings) = collect(|| {
      logged(|| warn(decode_failure(1)));
      warn(decode_failure(2));
    });

    assert_eq!(warnings, [decode_failure(2)]);
  }

  #[test]
  fn collectors_do_not_consume_the_loggers_first_use() {
    let logged = AtomicBool::new(false);
    for _ in 0..2 {
      collect(|| {
        assert!(first_use("red", &logged));
        assert!(!first_use("red", &logged));
      });
    }
    assert!(first_use("red", &logged));
    assert!(!first_use("red", &logged));
    collect(|| assert!(first_use("red", &logged)));
  }

  #[test]
  fn a_parse_replays_to_each_collector_after_logging() {
    let ((), parsed) = ParseWarnings::record(|| warn(decode_failure(1)));
    parsed.report();
    for _ in 0..2 {
      let ((), warnings) = collect(|| parsed.report());
      assert_eq!(warnings, [decode_failure(1)]);
    }
  }

  fn decode_failure(frame: usize) -> Warning {
    Warning::ImageDecodeFailed {
      src: None,
      frame: Some(frame),
      error: "bad".into(),
    }
  }

  #[test]
  fn collects_the_warnings_of_the_render_it_runs() {
    let ((), warnings) = collect(|| warn(decode_failure(1)));

    assert_eq!(warnings, [decode_failure(1)]);
  }

  #[test]
  fn a_nested_render_keeps_its_own_warnings() {
    let ((), outer) = collect(|| {
      warn(decode_failure(1));

      let ((), inner) = collect(|| warn(decode_failure(2)));

      assert_eq!(inner, [decode_failure(2)]);
      warn(decode_failure(3));
    });

    assert_eq!(outer, [decode_failure(1), decode_failure(3)]);
  }

  #[test]
  fn a_panicking_render_puts_the_outer_collection_back() {
    let ((), outer) = collect(|| {
      let panicked = catch_unwind(|| collect(|| panic!("render failed")));

      assert!(panicked.is_err());
      warn(decode_failure(1));
    });

    assert_eq!(outer, [decode_failure(1)]);
  }

  #[test]
  fn an_empty_source_is_logged_apart_from_a_missing_image() {
    let message = String::new;
    let empty = Warning::EmptyImageSource { message: message() };
    let missing = Warning::MissingImage { message: message() };

    assert_eq!(empty.code(), missing.code());
    assert_eq!(missing.log_target(), MISSING_IMAGE_LOG_TARGET);
    assert_ne!(empty.log_target(), missing.log_target());
  }

  #[test]
  fn codes_are_kebab_case() {
    assert_eq!(WarningCode::UnsupportedCss.as_str(), "unsupported-css");
    assert_eq!(decode_failure(0).code().as_str(), "image-decode-failed");
  }
}

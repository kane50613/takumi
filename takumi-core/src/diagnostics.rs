//! The warnings a render gives when it goes on without something its source asks for, collected
//! for the render that gave them.

use std::{
  cell::RefCell,
  fmt,
  mem::{size_of_val, take},
  rc::Rc,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
};

use rustc_hash::FxHashSet;

use crate::{
  resources::{font::MISSING_FAMILY_LOG_TARGET, image::MISSING_IMAGE_LOG_TARGET},
  style::HeldWarning,
};

/// Something a render could not draw as its source asks, and went on without.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

#[derive(Debug)]
enum Entry {
  Immediate(Warning),
  Matched(Arc<HeldWarning>),
}

impl Entry {
  fn into_warning(self) -> Warning {
    match self {
      Self::Immediate(warning) => warning,
      Self::Matched(held) => Warning::DroppedValue {
        message: held.message.clone(),
      },
    }
  }
}

#[derive(Default)]
struct Collection {
  entries: Vec<Entry>,
  held: FxHashSet<String>,
  console: bool,
  bounded: bool,
  omitted: usize,
}

impl Collection {
  fn push(&mut self, entry: Entry) {
    if self.bounded && self.entries.len() >= PARSE_LIMIT {
      self.omitted += 1;
      return;
    }
    if let Entry::Matched(held) = &entry
      && !self.held.insert(held.message.clone())
    {
      return;
    }
    self.entries.push(entry);
  }
}

/// A single call's receiver. Copies within the call share the same list.
/// The default sends warnings to the logger as they occur.
#[derive(Clone, Default)]
pub struct Warnings(Option<Rc<RefCell<Collection>>>);

impl Warnings {
  /// Start an independent list for a call with a receiver.
  pub fn capture() -> Self {
    Self(Some(Rc::default()))
  }

  /// Collect for the calling environment's console, preserving print-once diagnostics.
  pub fn console() -> Self {
    Self(Some(Rc::new(RefCell::new(Collection {
      console: true,
      ..Collection::default()
    }))))
  }

  fn include(&self, printed: &AtomicBool) -> bool {
    self.0.as_ref().is_some_and(|list| !list.borrow().console)
      || !printed.swap(true, Ordering::Relaxed)
  }

  /// Whether the call collects warnings or the logger handles this code.
  pub(crate) fn wanted(&self, code: WarningCode) -> bool {
    self.0.is_some() || log::log_enabled!(target: code.log_target(), log::Level::Warn)
  }

  /// Give this call one warning.
  pub fn push(&self, warning: Warning) {
    if let Some(list) = &self.0 {
      list.borrow_mut().push(Entry::Immediate(warning));
    } else {
      log::warn!(target: warning.log_target(), "{warning}");
    }
  }

  pub(crate) fn matched(&self, held: &Arc<HeldWarning>) {
    if !self.include(&held.said) {
      return;
    }
    if let Some(list) = &self.0 {
      list.borrow_mut().push(Entry::Matched(Arc::clone(held)));
    } else {
      self.push(Warning::DroppedValue {
        message: held.message.clone(),
      });
    }
  }

  fn finish(self) -> Vec<Entry> {
    self
      .0
      .map(|list| take(&mut list.borrow_mut().entries))
      .unwrap_or_default()
  }

  /// Finish the call and give its warnings to the binding.
  pub fn into_vec(self) -> Vec<Warning> {
    self.finish().into_iter().map(Entry::into_warning).collect()
  }
}

/// The result of a frame can cross threads even though its live receiver cannot.
pub struct FrameWarnings(Vec<Entry>);

impl FrameWarnings {
  /// Run a frame on its worker, keeping its warnings even when it fails.
  pub fn render<T>(render: impl FnOnce(&Warnings) -> T) -> (T, Self) {
    let warnings = Warnings::capture();
    let output = render(&warnings);
    (output, Self(warnings.finish()))
  }
}

/// Replays frames in timeline order, once per distinct warning across the whole animation.
pub struct AnimationWarnings<'a> {
  output: &'a Warnings,
  seen: FxHashSet<Warning>,
}

impl<'a> AnimationWarnings<'a> {
  /// Start the animation's ordered join.
  pub fn new(output: &'a Warnings) -> Self {
    Self {
      output,
      seen: FxHashSet::default(),
    }
  }

  /// Append the next frame's warnings, independent of the worker that rendered it.
  pub fn append(&mut self, frame: FrameWarnings) {
    for entry in frame.0 {
      if let Entry::Matched(held) = &entry
        && !self.output.include(&held.said)
      {
        continue;
      }
      let warning = entry.into_warning();
      if self.seen.insert(warning.clone()) {
        self.output.push(warning);
      }
    }
  }
}

// Leave the last slot for the number omitted if more declarations fail.
const PARSE_LIMIT: usize = 64;

/// Diagnostics kept with a cached parse.
#[derive(Debug, Clone, Default)]
pub struct ParseWarnings(Option<Arc<Recorded>>);

#[derive(Debug)]
struct Recorded {
  warnings: Box<[Entry]>,
  printed: AtomicBool,
}

impl ParseWarnings {
  /// Collect at most 64 diagnostics, including a final summary on overflow.
  pub fn record<T>(parse: impl FnOnce(&Warnings) -> T) -> (T, Self) {
    let list = Warnings(Some(Rc::new(RefCell::new(Collection {
      bounded: true,
      ..Collection::default()
    }))));
    let value = parse(&list);
    let omitted = list.0.as_ref().map_or(0, |inner| inner.borrow().omitted);
    let mut warnings = list.finish();
    if omitted != 0 {
      warnings.pop();
      warnings.push(Entry::Immediate(Warning::UnsupportedValue { message: format!(
        "showing the first {} parse warnings (limit {PARSE_LIMIT} including this notice). Omitted {} more.",
        PARSE_LIMIT - 1, omitted + 1
      ) }));
    }
    let recorded = (!warnings.is_empty()).then(|| {
      Arc::new(Recorded {
        warnings: warnings.into_boxed_slice(),
        printed: AtomicBool::new(false),
      })
    });
    (value, Self(recorded))
  }

  /// Bytes held by the shared record, list and owned text.
  pub(crate) fn heap_bytes(&self) -> usize {
    self.0.as_deref().map_or(0, |record| {
      2 * size_of::<usize>()
        + size_of_val(record)
        + size_of_val(record.warnings.as_ref())
        + record
          .warnings
          .iter()
          .map(|entry| match entry {
            Entry::Matched(held) => {
              size_of::<HeldWarning>() + 2 * size_of::<usize>() + held.message.capacity()
            }
            Entry::Immediate(warning) => match warning {
              Warning::UnsupportedProperty { property, .. } => property.capacity(),
              Warning::UnresolvedFontFamily { family } => family.capacity(),
              Warning::ImageDecodeFailed { src, error, .. } => {
                src.as_ref().map_or(0, String::capacity) + error.capacity()
              }
              Warning::UnknownUtility { message }
              | Warning::MissingImage { message }
              | Warning::EmptyImageSource { message }
              | Warning::DroppedValue { message }
              | Warning::UnsupportedValue { message }
              | Warning::InvalidCss { message } => message.capacity(),
            },
          })
          .sum::<usize>()
    })
  }

  /// Replay into the current call, printing a shared parse at most once.
  pub fn report(&self, output: &Warnings) {
    if let Some(recorded) = &self.0
      && output.include(&recorded.printed)
    {
      for entry in &recorded.warnings {
        match entry {
          Entry::Immediate(warning) => output.push(warning.clone()),
          Entry::Matched(held) => output.matched(held),
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_parse_replays_to_each_collector_after_logging() {
    let ((), parsed) = ParseWarnings::record(|warnings| warnings.push(decode_failure(1)));
    parsed.report(&Warnings::default());
    for _ in 0..2 {
      let warnings = Warnings::capture();
      parsed.report(&warnings);
      assert_eq!(warnings.into_vec(), [decode_failure(1)]);
    }
  }

  #[test]
  fn joining_frames_preserves_order_and_prints_held_values_only_once() {
    let held = Arc::new(HeldWarning {
      message: "dropped".into(),
      said: AtomicBool::new(false),
    });
    let render = |output: Warnings| {
      let mut animation = AnimationWarnings::new(&output);
      for index in [2, 1, 2] {
        let (_, frame) = FrameWarnings::render(|warnings| {
          warnings.push(decode_failure(index));
          warnings.matched(&held);
        });
        animation.append(frame);
      }
      output.into_vec()
    };
    let expected = [
      decode_failure(2),
      Warning::DroppedValue {
        message: "dropped".into(),
      },
      decode_failure(1),
    ];
    assert_eq!(render(Warnings::capture()), expected);
    assert_eq!(render(Warnings::console()), expected);
    assert_eq!(
      render(Warnings::console()),
      [decode_failure(2), decode_failure(1)]
    );
    assert_eq!(render(Warnings::capture()), expected);
  }

  #[test]
  fn a_large_sheet_keeps_only_the_first_warnings_and_a_count() {
    let cache = crate::Cache::default();
    let css = format!("div {{ {} }}", "unknown: 1;".repeat(100_000));
    for _ in 0..2 {
      let warnings = Warnings::capture();
      cache.parse_stylesheet_with_warnings(vec![css.clone()], &warnings);
      let warnings = warnings.into_vec();
      assert_eq!(warnings.len(), PARSE_LIMIT);
      assert!(warnings.last().unwrap().to_string().contains("99937"));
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

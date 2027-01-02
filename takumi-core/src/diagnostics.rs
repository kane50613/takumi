//! The warnings a render gives when it goes on without something its source asks for, collected
//! for the render that gave them.

use std::{
  fmt,
  hash::{BuildHasher, Hash},
  ops::Deref,
  sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
  },
};

use cssparser::serialize_string;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use crate::layout::omissions::{element, excerpt, shortened};
use crate::resources::cache::Allocation;
use crate::style::{GenericFamilyType, UnsupportedKind, classify_unsupported_property};

/// Something a render could not draw as its source asks, and went on without. Its text is written
/// when it is displayed. Clones are the same warning.
#[derive(Debug, Clone)]
pub struct Warning {
  fact: Arc<Fact>,
  /// What a render says once however often it finds it, none for a warning that counts each time.
  subject: Option<u64>,
}

#[derive(Debug)]
struct Fact {
  kind: WarningKind,
  printed: AtomicBool,
}

/// What a [`Warning`] is about.
#[doc(hidden)]
#[derive(Debug, PartialEq, Hash)]
#[non_exhaustive]
pub enum WarningKind {
  /// A class that did not resolve to a utility.
  UnknownUtility {
    /// The `tw` attribute.
    tw: Arc<str>,
    /// The class's place among the classes of `tw`.
    index: usize,
    /// The element's tag.
    tag: Option<Box<str>>,
  },
  /// An image the tree uses but no input supplies.
  MissingImage {
    /// The image's URL.
    src: Box<str>,
    /// The property that names it, none for an element's own image.
    property: Option<&'static str>,
    /// The element's tag.
    tag: Option<Box<str>>,
  },
  /// An image whose `src` is empty.
  EmptyImageSource {
    /// The element's tag.
    tag: Option<Box<str>>,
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
  /// [`WarningKind::UnknownUtility`].
  UnknownUtility,
  /// [`WarningKind::MissingImage`] or [`WarningKind::EmptyImageSource`].
  MissingImage,
  /// [`WarningKind::UnsupportedProperty`] or [`WarningKind::UnsupportedValue`].
  UnsupportedCss,
  /// [`WarningKind::InvalidCss`].
  InvalidCss,
  /// [`WarningKind::UnresolvedFontFamily`].
  UnresolvedFontFamily,
  /// [`WarningKind::ImageDecodeFailed`].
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
      Self::MissingImage => "takumi::image::missing",
      Self::UnknownUtility | Self::UnsupportedCss | Self::InvalidCss => "takumi::style",
      Self::UnresolvedFontFamily => "takumi::font::missing",
      Self::ImageDecodeFailed => "takumi::image",
    }
  }
}

impl WarningKind {
  fn code(&self) -> WarningCode {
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

  fn log_target(&self) -> &'static str {
    match self {
      Self::EmptyImageSource { .. } => "takumi::image",
      _ => self.code().log_target(),
    }
  }

  /// The bytes its text retains.
  fn text_bytes(&self) -> usize {
    match self {
      Self::UnsupportedProperty { property: text, .. }
      | Self::UnresolvedFontFamily { family: text }
      | Self::ImageDecodeFailed { error: text, .. }
      | Self::DroppedValue { message: text }
      | Self::UnsupportedValue { message: text }
      | Self::InvalidCss { message: text } => text.capacity(),
      Self::MissingImage { src, .. } => src.len(),
      // The tree shares the attribute.
      Self::UnknownUtility { .. } | Self::EmptyImageSource { .. } => 0,
    }
  }
}

impl Warning {
  fn about(subject: Option<u64>, kind: WarningKind) -> Self {
    Self {
      fact: Arc::new(Fact {
        kind,
        printed: AtomicBool::new(false),
      }),
      subject,
    }
  }

  /// A parse warning belongs to its document even when a frame replays it later.
  #[cfg(feature = "svg")]
  pub(crate) fn identify(&mut self, source: impl Hash, index: usize) {
    self.subject = Some(FxBuildHasher.hash_one(("svg", source, index)));
  }

  /// The warning's kind.
  pub fn code(&self) -> WarningCode {
    self.fact.kind.code()
  }

  /// What the warning is about.
  #[doc(hidden)]
  pub fn kind(&self) -> &WarningKind {
    &self.fact.kind
  }

  /// Marks it printed, true for the first caller, who prints it. A cached parse gives the same
  /// warnings to every render, and prints them once.
  #[doc(hidden)]
  pub fn claim_print(&self) -> bool {
    !self.fact.printed.swap(true, Ordering::Relaxed)
  }

  /// The collection owns its slots. Each warning also retains an Arc and its text.
  pub(crate) fn list_bytes(list: &(impl Allocation + Deref<Target = [Self]>)) -> usize {
    list.iter().fold(list.allocated_bytes(), |bytes, warning| {
      bytes
        .saturating_add(2 * size_of::<usize>() + size_of::<Fact>() + warning.fact.kind.text_bytes())
    })
  }
}

impl From<WarningKind> for Warning {
  fn from(kind: WarningKind) -> Self {
    Self::about(None, kind)
  }
}

impl PartialEq for Warning {
  fn eq(&self, other: &Self) -> bool {
    self.fact.kind == other.fact.kind
  }
}

impl fmt::Display for Warning {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    self.fact.kind.fmt(f)
  }
}

impl fmt::Display for WarningKind {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::UnsupportedProperty {
        property,
        line,
        column,
      } => write!(
        f,
        "ignored the property `{property}` at line {}, column {column} of its style sheet or `style` attribute, since takumi does not support it.{}",
        line + 1,
        if classify_unsupported_property(property) == UnsupportedKind::Known {
          ""
        } else {
          " Check its spelling."
        }
      ),
      Self::UnknownUtility { tw, index, tag } => write!(
        f,
        "ignored the class `{}` in `tw=\"{}\"` of {}, since takumi does not know it. Check its spelling.",
        shortened(tw.split_whitespace().nth(*index).unwrap_or_default()),
        excerpt(tw, *index),
        element(tag.as_deref()),
      ),
      Self::MissingImage { src, property, tag } => {
        write!(f, "left out the image \"{}\" of ", shortened(src))?;

        if let Some(property) = property {
          write!(f, "the `{property}` of ")?;
        }
        write!(
          f,
          "{}, since nothing provides it and it is not a full URL.",
          element(tag.as_deref())
        )
      }
      Self::EmptyImageSource { tag } => write!(
        f,
        "left out the image of {}, since its `src` is empty.",
        element(tag.as_deref())
      ),
      Self::UnsupportedValue { message } | Self::DroppedValue { message } => f.write_str(message),
      Self::InvalidCss { message } => write!(f, "ignoring {message}"),
      Self::UnresolvedFontFamily { family } if family == "monospace" => f.write_str(
        "no monospaced font is loaded for font-family \"monospace\", so text falls back to a proportional font. Load a monospaced font.",
      ),
      Self::UnresolvedFontFamily { family } => {
        f.write_str("no face is loaded for font-family ")?;
        serialize_string(family, f)?;
        f.write_str(", so text falls back to the next family that has one.")?;
        if GenericFamilyType::parse(family).is_none() {
          f.write_str(" Load the font, or check the name in font-family.")?;
        }
        Ok(())
      }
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
        error,
      } if !error.is_empty() => write!(f, "Failed to decode the image, so it is left out: {error}"),
      Self::ImageDecodeFailed {
        src: None,
        frame: None,
        ..
      } => f.write_str("Failed to decode any frame of an animated image, drawing nothing."),
    }
  }
}

/// The warnings of one call. Clones share the same ordered list, across threads too.
#[derive(Clone, Debug, Default)]
pub struct Warnings(Arc<Mutex<Collection>>);

#[derive(Debug, Default)]
struct Collection {
  list: Vec<Warning>,
  seen: FxHashSet<u64>,
}

impl Warnings {
  /// Start a new list for one call.
  pub fn empty() -> Self {
    Self::default()
  }

  fn collection(&self) -> MutexGuard<'_, Collection> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Return the output and the warnings raised before the call finished.
  pub fn collect<T>(call: impl FnOnce(&Self) -> T) -> (T, Vec<Warning>) {
    let warnings = Self::empty();
    let output = call(&warnings);
    let list = warnings.take();
    (output, list)
  }

  /// Take all warnings collected so far, starting a fresh list for the next call.
  pub fn take(&self) -> Vec<Warning> {
    std::mem::take(&mut *self.collection()).list
  }

  /// Forward the warnings of a Rust entry point to its logger.
  pub fn logged<T>(call: impl FnOnce(&Self) -> T) -> T {
    let warnings = Self::default();
    let result = call(&warnings);

    warnings.log();
    result
  }

  /// Hands all warnings collected so far to the logger, starting a fresh list.
  pub fn log(&self) {
    for warning in self.take() {
      let target = warning.fact.kind.log_target();
      if log::log_enabled!(target: target, log::Level::Warn) && warning.claim_print() {
        log::warn!(target: target, "{warning}");
      }
    }
  }

  /// Append a warning.
  pub fn push(&self, kind: WarningKind) {
    self.collection().list.push(kind.into());
  }

  /// Build the warning only on the first occurrence of its subject.
  pub fn push_once(&self, subject: impl Hash, kind: impl FnOnce() -> WarningKind) {
    let subject = FxBuildHasher.hash_one(subject);
    if self.collection().seen.insert(subject) {
      let warning = Warning::about(Some(subject), kind());
      self.collection().list.push(warning);
    }
  }

  /// Keep the positions of the diagnostics of a shared style attribute.
  #[cfg(feature = "html")]
  pub(crate) fn record<T>(&self, parse: impl FnOnce() -> T) -> (T, std::ops::Range<usize>) {
    let start = self.collection().list.len();
    let parsed = parse();
    (parsed, start..self.collection().list.len())
  }

  /// A different element with the same attribute is a new occurrence for callbacks.
  /// The console still prints once per parse, through the shared fact.
  #[cfg(feature = "html")]
  pub(crate) fn repeat(&self, positions: std::ops::Range<usize>) {
    if positions.is_empty() {
      return;
    }
    self.collection().list.extend_from_within(positions);
  }

  /// Append the warnings of a parse once per call, however often its source is parsed. One the parse
  /// gives twice stays twice.
  pub fn replay<'w>(&self, warnings: impl IntoIterator<Item = &'w Warning>) {
    let mut collection = self.collection();
    let mut occurrences = FxHashMap::<u64, usize>::default();

    for warning in warnings {
      let id = warning.subject.unwrap_or_else(|| {
        let kind = FxBuildHasher.hash_one(&warning.fact.kind);
        let occurrence = occurrences.entry(kind).or_default();

        *occurrence += 1;
        FxBuildHasher.hash_one((kind, *occurrence))
      });
      if collection.seen.insert(id) {
        collection.list.push(warning.clone());
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn texts(warnings: &[Warning]) -> Vec<String> {
    warnings.iter().map(Warning::to_string).collect()
  }

  fn decode_failure(frame: usize) -> WarningKind {
    WarningKind::ImageDecodeFailed {
      src: None,
      frame: Some(frame),
      error: "bad".into(),
    }
  }

  #[test]
  fn a_parse_replays_to_each_call_and_prints_once() {
    let ((), parsed) = Warnings::collect(|warnings| {
      warnings.push(WarningKind::DroppedValue {
        message: "color: invalid".into(),
      });
      warnings.push(WarningKind::DroppedValue {
        message: "color: invalid".into(),
      });
    });

    for _ in 0..2 {
      let ((), warnings) = Warnings::collect(|warnings| {
        warnings.replay(&parsed);
        warnings.replay(&parsed);
      });

      assert_eq!(warnings, parsed);
      assert!(Arc::ptr_eq(&warnings[0].fact, &parsed[0].fact));
    }
    assert!(parsed.iter().all(Warning::claim_print));
    assert!(!parsed.iter().any(Warning::claim_print));
  }

  #[test]
  fn a_source_parsed_again_gives_its_warnings_once() {
    let parse = || {
      Warnings::collect(|warnings| {
        for frame in [1, 1, 2] {
          warnings.push(decode_failure(frame));
        }
      })
      .1
    };
    let ((), warnings) = Warnings::collect(|warnings| {
      for _ in 0..3 {
        warnings.replay(&parse());
      }
    });

    assert_eq!(warnings, parse());
  }

  #[test]
  fn a_repeated_subject_builds_its_message_once() {
    let ((), warnings) = Warnings::collect(|warnings| {
      warnings.push_once("same", || decode_failure(1));
      warnings.push_once("same", || panic!("rebuilt a duplicate warning"));
    });
    assert_eq!(warnings.len(), 1);
  }

  #[test]
  fn joined_frames_say_each_subject_once_in_order() {
    let ((), shared) = Warnings::collect(|warnings| warnings.push(decode_failure(9)));
    let ((), joined) = Warnings::collect(|output| {
      for index in [2, 1, 2] {
        let ((), frame) = Warnings::collect(|warnings| {
          warnings.push_once(index, || decode_failure(index));
          warnings.replay(&shared);
        });

        output.replay(&frame);
      }
    });

    assert_eq!(
      texts(&joined),
      [decode_failure(2), decode_failure(9), decode_failure(1)].map(|kind| kind.to_string())
    );
  }

  #[test]
  fn a_large_sheet_keeps_every_warning() {
    let cache = crate::Cache::default();
    let css = format!("div {{ {} }}", "unknown: 1;".repeat(1_000));

    for _ in 0..2 {
      let (_, warnings) = Warnings::collect(|warnings| {
        warnings.replay(cache.stylesheet(vec![css.clone()]).warnings())
      });

      assert_eq!(warnings.len(), 1_000);
      assert!(
        warnings
          .iter()
          .all(|warning| warning.to_string().starts_with("ignored the property"))
      );
    }
  }

  #[test]
  fn an_empty_source_is_logged_apart_from_a_missing_image() {
    let empty = WarningKind::EmptyImageSource { tag: None };
    let missing = WarningKind::MissingImage {
      src: "a.png".into(),
      property: None,
      tag: None,
    };

    assert_eq!(empty.code(), missing.code());
    assert_eq!(missing.log_target(), "takumi::image::missing");
    assert_ne!(empty.log_target(), missing.log_target());
  }

  #[test]
  fn codes_are_kebab_case() {
    assert_eq!(WarningCode::UnsupportedCss.as_str(), "unsupported-css");
    assert_eq!(decode_failure(0).code().as_str(), "image-decode-failed");
  }

  #[test]
  fn generic_and_monospace_font_warnings_do_not_blame_spelling() {
    let mono = WarningKind::UnresolvedFontFamily {
      family: "monospace".into(),
    }
    .to_string();
    assert!(mono.contains("no monospaced font is loaded"));
    assert!(!mono.contains("check the name in font-family"));

    for generic in ["serif", "sans-serif", "system-ui", "ui-monospace"] {
      let text = WarningKind::UnresolvedFontFamily {
        family: generic.into(),
      }
      .to_string();
      assert!(!text.contains("check the name in font-family"), "{text}");
    }

    let custom = WarningKind::UnresolvedFontFamily {
      family: "MissingBrand".into(),
    }
    .to_string();
    assert!(custom.contains("check the name in font-family"));
  }
}

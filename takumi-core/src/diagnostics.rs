//! The warnings a render gives when it goes on without something its source asks for, collected
//! for the render that gave them.

use std::{
  cell::RefCell,
  fmt,
  hash::{BuildHasher, Hash},
  rc::Rc,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
};

use rustc_hash::{FxBuildHasher, FxHashSet};

use crate::{
  layout::omissions::{element, excerpt, shortened},
  resources::{font::MISSING_FAMILY_LOG_TARGET, image::MISSING_IMAGE_LOG_TARGET},
};

/// Something a render could not draw as its source asks, and went on without. Its text is written
/// when it is displayed. Clones are the same warning.
#[derive(Debug, Clone)]
pub struct Warning(Arc<Fact>);

#[derive(Debug)]
struct Fact {
  kind: WarningKind,
  /// What a render says once however often it finds it, none for a warning that counts each time.
  subject: Option<u64>,
  printed: AtomicBool,
}

/// What a [`Warning`] is about.
#[doc(hidden)]
#[derive(Debug, PartialEq)]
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
      Self::MissingImage => MISSING_IMAGE_LOG_TARGET,
      Self::UnknownUtility | Self::UnsupportedCss | Self::InvalidCss => "takumi::style",
      Self::UnresolvedFontFamily => MISSING_FAMILY_LOG_TARGET,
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

  /// The `log` target it goes to without a collector. Loggers leave out [`MISSING_IMAGE_LOG_TARGET`]
  /// where they say the same themselves, which an empty `src` is not part of.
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
    Self(Arc::new(Fact {
      kind,
      subject,
      printed: AtomicBool::new(false),
    }))
  }

  /// The warning's kind.
  pub fn code(&self) -> WarningCode {
    self.0.kind.code()
  }

  /// What the warning is about.
  #[doc(hidden)]
  pub fn kind(&self) -> &WarningKind {
    &self.0.kind
  }

  /// Marks it printed, true for the first caller, who prints it. A cached parse gives the same
  /// warnings to every render, and prints them once.
  #[doc(hidden)]
  pub fn claim_print(&self) -> bool {
    !self.0.printed.swap(true, Ordering::Relaxed)
  }

  /// The bytes a cache holds for it.
  pub(crate) fn heap_bytes(&self) -> usize {
    size_of::<Self>() + 2 * size_of::<usize>() + size_of::<Fact>() + self.0.kind.text_bytes()
  }
}

impl From<WarningKind> for Warning {
  fn from(kind: WarningKind) -> Self {
    Self::about(None, kind)
  }
}

impl PartialEq for Warning {
  fn eq(&self, other: &Self) -> bool {
    self.0.kind == other.0.kind
  }
}

impl fmt::Display for Warning {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    self.0.kind.fmt(f)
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
        "ignored the property `{property}` at line {}, column {column} of its style sheet or `style` attribute, since takumi does not support it. Check its spelling.",
        line + 1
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

/// Where a call's warnings go: a list the caller gets back, or the logger. A parse or a render
/// cannot start without one, and clones within the call share it.
#[derive(Clone, Debug)]
pub struct Warnings(Rc<Receiver>);

#[derive(Debug)]
struct Receiver {
  /// The warnings so far, none where they go to the logger.
  list: Option<RefCell<Vec<Warning>>>,
  /// The subjects and shared warnings already given.
  seen: RefCell<FxHashSet<u64>>,
}

impl Warnings {
  fn new(list: Option<RefCell<Vec<Warning>>>) -> Self {
    Self(Rc::new(Receiver {
      list,
      seen: RefCell::default(),
    }))
  }

  /// Send each warning to the logger as it occurs.
  pub fn log() -> Self {
    Self::new(None)
  }

  /// Run `call`, and give back its output with its warnings, in order.
  pub fn collect<T>(call: impl FnOnce(&Self) -> T) -> (T, Vec<Warning>) {
    let warnings = Self::new(Some(RefCell::default()));
    let output = call(&warnings);

    (output, warnings.take())
  }

  fn take(self) -> Vec<Warning> {
    self.0.list.as_ref().map(RefCell::take).unwrap_or_default()
  }

  /// Whether anyone hears warnings of this code.
  pub(crate) fn wanted(&self, code: WarningCode) -> bool {
    self.0.list.is_some() || log::log_enabled!(target: code.log_target(), log::Level::Warn)
  }

  /// Give this call one warning.
  pub fn push(&self, kind: WarningKind) {
    self.deliver(kind.into());
  }

  /// Give this call the warning `kind` builds, unless it has one about `subject`.
  #[doc(hidden)]
  pub fn push_once(&self, subject: impl Hash, kind: impl FnOnce() -> WarningKind) {
    let subject = FxBuildHasher.hash_one(subject);

    if self.is_new(subject) {
      self.deliver(Warning::about(Some(subject), kind()));
    }
  }

  /// Give this call warnings another call or a cached parse collected, each once.
  pub fn replay<'w>(&self, warnings: impl IntoIterator<Item = &'w Warning>) {
    for warning in warnings {
      let is_new = match warning.0.subject {
        Some(subject) => self.is_new(subject),
        // The list keeps the address taken. The logger prints a shared warning once by itself.
        None => self.0.list.is_none() || self.is_new(Arc::as_ptr(&warning.0).addr() as u64),
      };

      if is_new {
        self.deliver(warning.clone());
      }
    }
  }

  fn is_new(&self, identity: u64) -> bool {
    self.0.seen.borrow_mut().insert(identity)
  }

  fn deliver(&self, warning: Warning) {
    if let Some(list) = &self.0.list {
      list.borrow_mut().push(warning);
      return;
    }

    let target = warning.0.kind.log_target();

    if log::log_enabled!(target: target, log::Level::Warn) && warning.claim_print() {
      log::warn!(target: target, "{warning}");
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
      assert!(Arc::ptr_eq(&warnings[0].0, &parsed[0].0));
    }
    assert!(parsed.iter().all(Warning::claim_print));
    assert!(!parsed.iter().any(Warning::claim_print));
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
        cache.parse_stylesheet_with_warnings(vec![css.clone()], warnings)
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
    assert_eq!(missing.log_target(), MISSING_IMAGE_LOG_TARGET);
    assert_ne!(empty.log_target(), missing.log_target());
  }

  #[test]
  fn codes_are_kebab_case() {
    assert_eq!(WarningCode::UnsupportedCss.as_str(), "unsupported-css");
    assert_eq!(decode_failure(0).code().as_str(), "image-decode-failed");
  }
}

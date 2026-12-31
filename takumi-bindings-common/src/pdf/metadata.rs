//! Document conformance options.

use serde::{Deserialize, Deserializer};
use takumi_pdf::{PdfStandard, Tagging};

use super::choice::{Choice, Shape};

/// `tagged` values accepted from JS.
pub(super) enum TaggedInput {
  Enabled(bool),
  Accessibility(AccessibilityInput),
}

impl<'de> Deserialize<'de> for TaggedInput {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    deserializer.deserialize_any(Choice {
      expected: "a boolean, `ua1` or `ua2`",
      invalid_str: None,
      scalar: Self::Enabled,
      object: Self::Accessibility,
      shape: Shape::Keyword,
    })
  }
}

/// The accessibility standard names accepted from JS.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum AccessibilityInput {
  Ua1,
  Ua2,
}

impl From<TaggedInput> for Tagging {
  fn from(tagged: TaggedInput) -> Self {
    match tagged {
      TaggedInput::Enabled(false) => Tagging::Off,
      TaggedInput::Enabled(true) => Tagging::On,
      TaggedInput::Accessibility(AccessibilityInput::Ua1) => Tagging::Ua1,
      TaggedInput::Accessibility(AccessibilityInput::Ua2) => Tagging::Ua2,
    }
  }
}

/// PDF/A conformance level names accepted from JS.
#[derive(Deserialize, Clone, Copy)]
pub(super) enum PdfaInput {
  #[serde(rename = "2a")]
  A2a,
  #[serde(rename = "3a")]
  A3a,
  #[serde(rename = "2b")]
  A2b,
  #[serde(rename = "2u")]
  A2u,
  #[serde(rename = "3b")]
  A3b,
  #[serde(rename = "3u")]
  A3u,
  #[serde(rename = "4")]
  A4,
  #[serde(rename = "4f")]
  A4f,
}

impl From<PdfaInput> for PdfStandard {
  fn from(pdfa: PdfaInput) -> Self {
    match pdfa {
      PdfaInput::A2a => PdfStandard::A2a,
      PdfaInput::A3a => PdfStandard::A3a,
      PdfaInput::A2b => PdfStandard::A2b,
      PdfaInput::A2u => PdfStandard::A2u,
      PdfaInput::A3b => PdfStandard::A3b,
      PdfaInput::A3u => PdfStandard::A3u,
      PdfaInput::A4 => PdfStandard::A4,
      PdfaInput::A4f => PdfStandard::A4f,
    }
  }
}

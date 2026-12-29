//! Configuring PDF version and export mode.

pub mod validate;
pub(crate) mod version;

pub use validate::{Accessibility, Archival, ValidationError, Validators};
pub use version::PdfVersion;

/// The standards a document is written to, and the PDF version they fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Configuration {
  validators: Validators,
  version: PdfVersion,
}

impl Configuration {
  /// `None` when the two standards are written against different PDF versions.
  pub fn new(archival: Option<Archival>, accessibility: Option<Accessibility>) -> Option<Self> {
    let a = archival.map(Archival::version);
    let ua = accessibility.map(Accessibility::version);

    if a.zip(ua).is_some_and(|(a, ua)| a != ua) {
      return None;
    }

    Some(Self {
      validators: Validators::new(archival, accessibility),
      version: a.or(ua).unwrap_or_default(),
    })
  }

  /// Return the validators of the configuration.
  pub fn validators(self) -> Validators {
    self.validators
  }

  /// Return the PDF version of the configuration.
  pub fn version(self) -> PdfVersion {
    self.version
  }
}

#[cfg(test)]
mod tests {
  use crate::writer::configure::{Accessibility, Archival, Configuration, PdfVersion};

  #[test]
  fn a_standard_of_another_version_is_refused() {
    assert_eq!(
      Configuration::new(Some(Archival::A4), Some(Accessibility::UA1)),
      None
    );
    assert_eq!(
      Configuration::new(Some(Archival::A2_B), Some(Accessibility::UA2)),
      None
    );
  }

  #[test]
  fn standards_of_one_version_share_it() {
    let config = Configuration::new(Some(Archival::A3_B), Some(Accessibility::UA1)).unwrap();

    assert_eq!(config.validators().archival(), Some(Archival::A3_B));
    assert_eq!(
      config.validators().accessibility(),
      Some(Accessibility::UA1)
    );
    assert_eq!(config.version(), PdfVersion::Pdf17);
    assert_eq!(
      Configuration::new(None, None),
      Some(Configuration::default())
    );
  }
}

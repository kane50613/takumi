//! The faces a document's `@font-face` rules add to a render, after Blink's
//! [`FontFaceSetDocument`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/css/font_face_set_document.cc):
//! the host loads each `src` file and hands it over by URL, and each rule makes the face its
//! first usable source gives.

use crate::sort_key::sort_by_key;
use std::{
  hash::{Hash, Hasher},
  sync::Arc,
};

use skrifa::{FontRef, raw::TableProvider};
use xxhash_rust::xxh3::Xxh3Default;

use super::{FontError, FontRegistry, FontSource, Fonts, FontsSnapshot, SharedBytes};
use crate::{
  fonts::{
    font_face::{FaceSource, FontFace, PendingSource},
    typeface::{Typeface, UNITS_PER_EM_RANGE},
  },
  resources::cache::{Allocation, Pool, Weighed},
  style::{
    StyleSheet,
    rules::font_face_rule::{FontFaceRule, FontFaceSrc},
  },
  viewport::Viewport,
};

/// An `@font-face` file the host has loaded, or failed to.
#[derive(Clone)]
pub(super) enum FontFile {
  Loaded(Arc<Typeface>),
  Failed,
}

/// Registries made from local or pending sources. Only the host's file list and active
/// renders hold downloaded faces, so forgetting the last URL releases the file.
pub(crate) type DocumentRegistries = Pool;

/// What a document's faces are made of: the registry they extend, and each face's descriptors,
/// the source it reaches as written, and the id of the file that source loaded.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct DocumentKey {
  base: u64,
  faces: Vec<(u64, u64, Option<u64>)>,
}

fn digest(value: &impl Hash) -> u64 {
  let mut hasher = Xxh3Default::new();

  value.hash(&mut hasher);
  hasher.finish()
}

impl Fonts {
  /// Hands over the file an `@font-face` `src` names, as [`RenderNeeds::font_files`] reports it. A file
  /// that is not a usable font fails, as Blink's OTS sanitizing fails a load, so the host can
  /// record it with [`Self::with_failed_font_files`].
  ///
  /// [`RenderNeeds::font_files`]: crate::layout::needs::RenderNeeds::font_files
  pub fn load_font_file(
    &mut self,
    url: impl Into<Arc<str>>,
    source: FontSource<'_>,
  ) -> Result<(), FontError> {
    let (data, id) = source.into_sfnt_with_id()?;

    if !is_usable_font(&data) {
      return Err(FontError::UnsupportedFormat);
    }

    let face = self
      .font_files
      .values()
      .find_map(|file| match file {
        FontFile::Loaded(face) if face.id == id => Some(Arc::clone(face)),
        _ => None,
      })
      .or_else(|| {
        // A registration of the same bytes shares its face and shaping tables.
        self
          .registry
          .faces
          .faces()
          .filter_map(|face| face.typeface())
          .find(|typeface| typeface.id == id && typeface.index == 0)
          .cloned()
      })
      .or_else(|| Typeface::new(data, id, 0).map(Arc::new))
      .ok_or(FontError::UnsupportedFormat)?;

    Arc::make_mut(&mut self.font_files).insert(url.into(), FontFile::Loaded(face));

    Ok(())
  }

  /// Lets go of the file `url` names, so a rule waits on it again; false when it held none.
  pub fn forget_font_file(&mut self, url: &str) -> bool {
    if !self.font_files.contains_key(url) {
      return false;
    }

    Arc::make_mut(&mut self.font_files).remove(url);

    true
  }

  /// What `@font-face` rules find under each URL, in no order.
  #[cfg(feature = "svg")]
  pub(crate) fn font_files_digest(&self) -> u64 {
    self
      .font_files
      .iter()
      .map(|(url, file)| {
        let id = match file {
          FontFile::Loaded(face) => Some(face.id),
          FontFile::Failed => None,
        };

        digest(&(url, id))
      })
      .fold(0, u64::wrapping_add)
  }

  /// Whether the host loaded any `@font-face` file, or failed to.
  pub(crate) fn has_font_files(&self) -> bool {
    !self.font_files.is_empty()
  }

  /// These fonts with each of `urls` failed to load, as one document's downloads did. The revision
  /// stays, since only `@font-face` rules read the files, and the document cache keys on the
  /// source each rule reaches, so renders of one document with the same failures share its faces.
  pub fn with_failed_font_files(&self, urls: &[String]) -> Self {
    let mut fonts = self.clone();
    let files = Arc::make_mut(&mut fonts.font_files);

    for url in urls {
      files.insert(url.as_str().into(), FontFile::Failed);
    }

    fonts
  }
}

impl FontsSnapshot {
  /// This snapshot with the faces of the `@font-face` rules in force at `viewport` added, in
  /// Blink's cascade order: by layer, unlayered rules last, then in source order.
  pub(crate) fn with_font_faces(
    self,
    stylesheet: &StyleSheet,
    viewport: Viewport,
    registries: &DocumentRegistries,
  ) -> Self {
    let mut rules: Vec<&FontFaceRule> = stylesheet
      .font_faces()
      .iter()
      .filter(|rule| {
        rule
          .media_queries
          .iter()
          .all(|media_query| media_query.matches(viewport))
      })
      .collect();

    if rules.is_empty() {
      return self;
    }

    sort_by_key(&mut rules, |rule| rule.layer_order.unwrap_or(usize::MAX));

    let base = &self.0.registry;
    let sources: Vec<RuleSource> = rules
      .into_iter()
      .filter_map(|rule| self.0.source_of(rule))
      .collect();
    let key = DocumentKey {
      base: base.revision,
      faces: sources
        .iter()
        .map(|source| {
          (
            digest(&source.rule.descriptors),
            digest(source.src),
            source.file_id(),
          )
        })
        .collect(),
    };
    let key_bytes = key.faces.allocated_bytes();
    let revision = digest(&key);
    let uses_file = sources.iter().any(|source| source.file_id().is_some());
    let build = || {
      let mut registry = (**base).clone();

      for source in sources {
        if let Some(font_face) = source.font_face() {
          registry.faces.add(Arc::new(font_face));
        }
      }

      registry.revision = revision;
      Arc::new(registry)
    };
    let registry = if uses_file {
      build()
    } else {
      registries
        .get_or_insert_with(key, || {
          let registry = build();
          let bytes = key_bytes + size_of::<FontRegistry>() + registry.faces.heap_bytes();
          Ok::<_, ()>(Weighed::new(registry, bytes))
        })
        .unwrap_or_else(|()| Arc::clone(base))
    };

    Self(Fonts { registry, ..self.0 })
  }
}

/// A rule and the source Blink's `CSSFontFace::GetFontData` reaches: its first that has not failed.
struct RuleSource<'r> {
  rule: &'r FontFaceRule,
  src: &'r FontFaceSrc,
  data: SourceData<'r>,
}

/// What a reached source draws with.
enum SourceData<'r> {
  /// The file the host loaded for a `url()`.
  File(&'r Arc<Typeface>),
  /// The system or registered face a `local()` names.
  Local(&'r Arc<Typeface>),
  /// A `url()` the host has not loaded yet.
  Pending(&'r Arc<str>),
}

impl FontRegistry {
  /// The face `local()` names, Blink's `LocalFontFaceSource` among takumi's stand-in for platform
  /// fonts: the system fonts, then the faces registered through [`crate::Fonts`].
  fn local_face(&self, name: &str) -> Option<&Arc<Typeface>> {
    self
      .font_faces()
      .filter(|font_face| !font_face.css_connected)
      .filter_map(|font_face| font_face.typeface())
      .find(|typeface| typeface.has_unique_name(name))
  }
}

impl Fonts {
  /// The source `rule` reaches, none when every source has failed or names no face.
  fn source_of<'r>(&'r self, rule: &'r FontFaceRule) -> Option<RuleSource<'r>> {
    rule.sources.iter().find_map(|src| {
      let data = match src {
        FontFaceSrc::Url(url) => match self.font_files.get(url) {
          Some(FontFile::Loaded(face)) => SourceData::File(face),
          Some(FontFile::Failed) => return None,
          None => SourceData::Pending(url),
        },
        FontFaceSrc::Local(name) => SourceData::Local(self.registry.local_face(name)?),
      };

      Some(RuleSource { rule, src, data })
    })
  }
}

impl RuleSource<'_> {
  /// The id of the loaded file the source draws with, none for a face it shares or awaits.
  fn file_id(&self) -> Option<u64> {
    match self.data {
      SourceData::File(face) => Some(face.id),
      SourceData::Local(_) | SourceData::Pending(_) => None,
    }
  }

  /// The face the rule makes, drawing with the source's data or waiting on its URL.
  fn font_face(&self) -> Option<FontFace> {
    let source = match self.data {
      SourceData::File(typeface) | SourceData::Local(typeface) => {
        FaceSource::Loaded(Arc::clone(typeface))
      }
      SourceData::Pending(url) => FaceSource::Pending(PendingSource::Url(Arc::clone(url))),
    };
    let descriptors = self.rule.descriptors.clone();
    let url = match (&self.data, self.src) {
      (SourceData::File(_), FontFaceSrc::Url(url)) => Some(Arc::clone(url)),
      _ => None,
    };

    let mut face = FontFace::new(descriptors.family.clone()?, descriptors, source, true);

    face.url = url;
    Some(face)
  }
}

/// Whether `data` is a font with the tables a face draws from. Approximate: Blink's OTS sanitizer
/// checks every table, where this only requires `head`, with a `unitsPerEm` in OTS's range,
/// `hhea`, `maxp`, and `cmap`.
fn is_usable_font(data: &SharedBytes) -> bool {
  FontRef::from_index((**data).as_ref(), 0).is_ok_and(|font| {
    font
      .head()
      .is_ok_and(|head| UNITS_PER_EM_RANGE.contains(&head.units_per_em()))
      && font.hhea().is_ok()
      && font.maxp().is_ok()
      && font.cmap().is_ok()
  })
}

#[cfg(test)]
mod tests {
  use std::{fs, path::Path, sync::Arc};

  use super::*;

  #[test]
  fn files_with_the_same_bytes_share_one_copy() {
    let bytes = fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts/geist/geist-latin-wght-300-800.ttf"),
    )
    .unwrap();
    let mut fonts = Fonts::default();

    fonts
      .load_font_file("a.ttf", FontSource::from(bytes.clone()))
      .unwrap();
    fonts
      .load_font_file("b.ttf", FontSource::from(bytes))
      .unwrap();

    let data = |url: &str| match &fonts.font_files[url] {
      FontFile::Loaded(face) => Arc::clone(&face.data),
      FontFile::Failed => panic!("{url} failed"),
    };

    assert!(Arc::ptr_eq(&data("a.ttf"), &data("b.ttf")));
  }
}

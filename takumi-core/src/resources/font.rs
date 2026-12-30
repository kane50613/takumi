use std::{
  borrow::Cow,
  cell::OnceCell,
  fmt::{self, Debug, Formatter},
  ops::Deref,
  str::FromStr,
  sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering},
  },
};

#[cfg(feature = "font-face")]
use std::collections::HashMap;
use std::hash::Hash;

use harfrust::font::Variation;
use rustc_hash::{FxHashMap, FxHashSet};
use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  attribute::Style,
  instance::{LocationRef, Size},
  raw::types::{F2Dot14, Tag},
};
use thiserror::Error;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_64, xxh3_128};

#[cfg(feature = "svg")]
use std::iter::once;

#[cfg(feature = "svg")]
use crate::resources::glyph::ResolvedGlyph;
use crate::{
  fonts::{
    css_font_selector::CssFontSelector,
    font_custom_platform_data::{FontCustomPlatformData, FontPlatformData},
    font_description::{FontFallbackKey, FontSelectionDescription},
    font_face::{FaceData, FontFace, FontFaceDescriptors, PendingSource},
    font_face_cache::fold_family_name,
    system_fonts::SystemFonts,
  },
  resources::{
    glyph::{GlyphResolveContext, GlyphTable},
    glyph_cache::GlyphCache,
    unicode_range::UnicodeRangeSet,
  },
  style::{FontFamily, FontFamilyToken, FontStyle as CssFontStyle, GenericFamilyType},
};

/// Errors that can occur during font loading and conversion.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum FontError {
  /// Error occurred during WOFF conversion
  #[cfg(any(feature = "woff", feature = "woff2"))]
  #[error("WOFF conversion failed: {0}")]
  Woff(#[source] Box<dyn std::error::Error + Send + Sync + 'static>),
  /// Unsupported Font Format
  #[error("Unsupported font format")]
  UnsupportedFormat,
  /// A font format this build leaves out, such as WOFF in the WebAssembly bindings
  #[error("This build cannot read {0} fonts. Convert the font to a format it reads, such as TTF")]
  FormatLeftOut(&'static str),
  /// Font index is invalid
  #[error("Font index is invalid")]
  InvalidFontIndex,
  /// The string is not a CSS generic font family keyword
  #[error("Unknown generic font family keyword")]
  UnknownGenericFamily,
}

fn glyph_cache_key_prefix(
  font_id: u64,
  font_index: u32,
  font_size: f32,
  coords: &[F2Dot14],
  embolden: Option<f32>,
  skew: Option<f32>,
) -> u64 {
  let mut h = Xxh3Default::new();
  h.update(&font_id.to_le_bytes());
  h.update(&font_index.to_le_bytes());
  h.update(&font_size.to_le_bytes());
  for c in coords {
    h.update(&c.to_bits().to_le_bytes());
  }
  for synthesis in [embolden, skew] {
    match synthesis {
      Some(value) => {
        h.update(&[1u8]);
        h.update(&value.to_le_bytes());
      }
      None => h.update(&[0u8]),
    }
  }
  h.digest()
}

fn resolved_glyph_cache_key(prefix: u64, glyph_id: u32) -> u64 {
  let mut key = [0; 12];

  key[..8].copy_from_slice(&prefix.to_le_bytes());
  key[8..].copy_from_slice(&glyph_id.to_le_bytes());
  xxh3_64(&key)
}

/// A font family produced by [`Fonts::register`], with the faces it contains.
#[derive(Clone, Debug, serde::Serialize)]
pub struct RegisteredFamily {
  /// Family name as stored by the font system (normalized; reflects any override).
  pub name: String,
  /// Faces registered under this family.
  pub faces: Vec<RegisteredFace>,
}

/// A single face within a [`RegisteredFamily`].
#[derive(Clone, Debug, serde::Serialize)]
pub struct RegisteredFace {
  /// Weight class, typically `1.0..=1000.0`.
  pub weight: f32,
  /// CSS `font-style` value (`normal`, `italic`, or `oblique [<angle>deg]`).
  pub style: String,
  /// Width as a percentage of normal (e.g. `100.0`).
  pub width: f32,
  /// Index of the face within its source collection.
  pub index: u32,
}

/// The font file and descriptors one registration draws its faces from, which pick those faces
/// out of their family apart from the faces other registrations of the same file added.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct RegisteredSource {
  pub(crate) id: u64,
  pub(crate) descriptors: FontFaceDescriptors,
}

impl RegisteredSource {
  /// The id of the font file, [`FontResource::id`].
  pub fn id(&self) -> u64 {
    self.id
  }
}

/// A font decoded into faces, which registering it or [`Fonts::with_listed`] adds, sharing the
/// faces with every registry that adds them, as Blink shares a `FontFace` among the font sets that
/// add it.
#[doc(hidden)]
#[derive(Clone)]
pub struct LoadedFont {
  faces: Vec<Arc<FontFace>>,
  /// The generic keyword it lists its families under.
  generic_family: Option<&'static str>,
  /// A hash of its file's id, its descriptors, and its generic keyword, which tell what adding it
  /// changes.
  digest: u64,
}

impl LoadedFont {
  /// The families its faces belong to, each with its faces.
  pub fn families(&self) -> Vec<RegisteredFamily> {
    let mut families: Vec<RegisteredFamily> = Vec::new();

    for font_face in &self.faces {
      let Some(typeface) = font_face.custom_platform_data() else {
        continue;
      };

      let face = RegisteredFace {
        weight: typeface.attributes.weight.value(),
        style: font_style_css(typeface.attributes.style),
        width: typeface.attributes.stretch.ratio() * 100.0,
        index: typeface.index,
      };

      match families
        .iter_mut()
        .find(|family| *family.name == *font_face.family)
      {
        Some(family) => family.faces.push(face),
        None => families.push(RegisteredFamily {
          name: font_face.family.to_string(),
          faces: vec![face],
        }),
      }
    }

    families
  }
}

fn font_style_css(style: Style) -> String {
  match style {
    Style::Normal => "normal".to_string(),
    Style::Italic => "italic".to_string(),
    Style::Oblique(None) => "oblique".to_string(),
    Style::Oblique(Some(angle)) => format!("oblique {angle}deg"),
  }
}

const SBIX: Tag = Tag::new(b"sbix");
const COLR: Tag = Tag::new(b"COLR");
const CPAL: Tag = Tag::new(b"CPAL");
const CBDT: Tag = Tag::new(b"CBDT");
const CBLC: Tag = Tag::new(b"CBLC");

/// Color tables in the pairs Blink's `ColorTableLookup` accepts.
pub(crate) fn has_color_table(font: &FontRef) -> bool {
  font.table_data(SBIX).is_some()
    || (font.table_data(COLR).is_some() && font.table_data(CPAL).is_some())
    || (font.table_data(CBDT).is_some() && font.table_data(CBLC).is_some())
}

/// A font file's sfnt bytes, shared, with the id glyph caches key them by.
#[derive(Clone)]
pub struct FontBlob {
  data: SharedBytes,
  id: u64,
}

impl FontBlob {
  pub(crate) fn new(data: SharedBytes, id: u64) -> Self {
    Self { data, id }
  }

  /// The sfnt bytes.
  pub fn data(&self) -> &[u8] {
    (*self.data).as_ref()
  }

  /// The sfnt bytes, shared with the blob instead of copied.
  pub fn shared_data(&self) -> Arc<dyn AsRef<[u8]> + Send + Sync> {
    self.data.clone()
  }

  /// The id glyph caches key the bytes by.
  pub fn id(&self) -> u64 {
    self.id
  }
}

impl AsRef<[u8]> for FontBlob {
  fn as_ref(&self) -> &[u8] {
    self.data()
  }
}

impl Debug for FontBlob {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.debug_struct("FontBlob").field("id", &self.id).finish()
  }
}

impl FontPlatformData {
  /// Whether the face's `unicode-range` holds `codepoint`.
  pub(crate) fn covers(&self, codepoint: u32) -> bool {
    self.unicode_range.contains(codepoint)
  }

  /// The glyph `font`, the face's data, maps `character` to within its `unicode-range`.
  pub(crate) fn glyph(&self, font: &FontRef, character: char) -> Option<GlyphId> {
    self
      .covers(u32::from(character))
      .then(|| font.charmap().map(character))
      .flatten()
  }
}

/// The fonts a renderer draws with, Blink's `CSSFontSelector` over its `FontCache`, whose
/// snapshots share one copy-on-write registry.
#[derive(Clone, Default)]
pub struct Fonts {
  registry: Arc<FontRegistry>,
  /// The files available to this snapshot, including URLs no rule currently uses.
  #[cfg(feature = "font-face")]
  font_files: Arc<HashMap<Arc<str>, FontFile>>,
  /// The families a snapshot's fallback walks before the system fonts, in place of every
  /// registered family.
  fallback_families: Option<Vec<Arc<str>>>,
}

/// What registration builds, shared by a [`Fonts`] and every snapshot taken from it since.
#[derive(Clone, Default)]
pub(crate) struct FontRegistry {
  selector: CssFontSelector,
  /// The fonts installed with the registry, which no registration changes.
  system_fonts: Arc<SystemFonts>,
  /// A process-wide stamp of every change, which font-dependent caches key on.
  revision: u64,
  /// What fonts resolved to, by their byte length before resolving, while a face holds it.
  resolved_sources: FxHashMap<usize, Vec<ResolvedSource>>,
  /// The decoded faces of every font loaded, while a face holds them, so fonts of the same bytes
  /// share them whether or not the registry holds the fonts, as Blink's `FontCache` shares font
  /// data among documents.
  typefaces: Vec<Weak<FontCustomPlatformData>>,
}

/// The sfnt bytes a font resolved to and their id, without keeping the bytes alive.
#[derive(Clone)]
struct ResolvedSource {
  data: Weak<dyn AsRef<[u8]> + Send + Sync>,
  id: u64,
  /// [`SourceOrigin::digest`] of the bytes resolved.
  digest: Option<u128>,
}

impl ResolvedSource {
  /// The bytes as a source when `bytes` resolve to them and a face holds them.
  fn matching(&self, bytes: &[u8], digest: &mut Option<u128>) -> Option<FontSource<'static>> {
    let data = self.data.upgrade()?;
    let is_same = match self.digest {
      Some(resolved) => *digest.get_or_insert_with(|| xxh3_128(bytes)) == resolved,
      None => (*data).as_ref() == bytes,
    };

    is_same.then(|| FontSource::decoded(data, self.id))
  }

  fn is_held(&self) -> bool {
    self.data.strong_count() > 0
  }
}

impl FontRegistry {
  /// Marks the registry changed, so font-dependent caches can tell its states apart.
  fn revise(&mut self) {
    static REVISION: AtomicU64 = AtomicU64::new(1);

    self.revision = REVISION.fetch_add(1, Ordering::Relaxed);
  }

  /// Blink's `CSSFontSelector::GetFontData`: the registered faces `family` resolves to, or the
  /// system fonts of a named family no face is registered under.
  fn get_font_data(
    &self,
    font_description: &FontSelectionDescription,
    family: &str,
    family_is_generic: bool,
  ) -> Option<Vec<FaceData<FontPlatformData>>> {
    if family_is_generic {
      return self.selector.get_font_data(font_description, family, true);
    }

    self
      .selector
      .get_font_data(font_description, family, false)
      .or_else(|| self.system_fonts.get_font_data(font_description, family))
  }

  /// Each usable face of `data` under `descriptors`, sharing the decoded faces of a font loaded
  /// from the same bytes.
  fn load_faces(
    &mut self,
    data: &SharedBytes,
    id: u64,
    descriptors: &FontFaceDescriptors,
  ) -> Vec<Arc<FontFace>> {
    let faces: Vec<Arc<FontFace>> =
      FontFace::from_data(data, id, descriptors, |index| self.typeface(id, index))
        .into_iter()
        .map(Arc::new)
        .collect();

    self
      .typefaces
      .retain(|typeface| typeface.strong_count() > 0);

    for typeface in faces.iter().filter_map(|face| face.custom_platform_data()) {
      if self.typeface(typeface.id, typeface.index).is_none() {
        self.typefaces.push(Arc::downgrade(typeface));
      }
    }

    faces
  }

  /// The decoded face at `index` of the data `id` names, while a face holds it.
  fn typeface(&self, id: u64, index: u32) -> Option<Arc<FontCustomPlatformData>> {
    self
      .typefaces
      .iter()
      .filter_map(Weak::upgrade)
      .find(|typeface| typeface.id == id && typeface.index == index)
  }

  /// Adds `font`'s faces after every registered face.
  fn add(&mut self, font: &LoadedFont) {
    for font_face in &font.faces {
      self.selector.add(font_face, font.generic_family);
    }
  }

  /// Every face, the system fonts before the registered ones.
  fn font_faces(&self) -> impl Iterator<Item = &Arc<FontFace>> + '_ {
    self
      .system_fonts
      .font_faces()
      .chain(self.selector.font_faces())
  }
}

/// A render-local font handle: the registry as it stood, and the render's fallback families.
#[derive(Clone)]
pub struct FontsSnapshot(Fonts);

#[cfg(feature = "font-face")]
mod font_face_set;
#[cfg(feature = "woff")]
mod woff;
#[cfg(feature = "woff2")]
mod woff2;
#[cfg(feature = "font-face")]
use font_face_set::FontFile;
#[cfg(feature = "font-face")]
pub(crate) use font_face_set::{DocumentKey, DocumentRegistries};
impl Deref for FontsSnapshot {
  type Target = Fonts;

  fn deref(&self) -> &Fonts {
    &self.0
  }
}

/// Synthetic styling still needed after variable axes are applied.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RunSynthesis {
  /// Stroke width in px for synthetic bold.
  pub embolden: Option<f32>,
  /// Synthetic oblique angle in degrees.
  pub skew: Option<f32>,
}

/// What resolving a run's glyphs reads from it: its face, size, instance, and synthesis.
pub(crate) struct RunFace<'a> {
  pub(crate) font_id: u64,
  pub(crate) font_index: u32,
  pub(crate) font_size: f32,
  pub(crate) normalized_coords: &'a [F2Dot14],
  pub(crate) synthesis: RunSynthesis,
}

impl Fonts {
  /// The faces, loaded or pending, that provide `family`.
  pub(crate) fn family_faces(
    &self,
    family: &FontFamilyToken,
    description: &FontSelectionDescription,
  ) -> Option<Vec<FaceData<FontPlatformData>>> {
    let (name, generic) = match family {
      FontFamilyToken::Owned(name) => (name.as_str(), false),
      FontFamilyToken::Generic(generic) => (generic.keyword(), true),
    };
    self.registry.get_font_data(description, name, generic)
  }

  /// The faces each of `families` resolves to, as Blink's `FontFallbackList` takes them: every
  /// face of the family matching `description` best, several when `unicode-range` splits it. A
  /// family listed again adds nothing, since the first already has every glyph it could give.
  pub(crate) fn font_group(
    &self,
    families: &[FontFamilyToken],
    description: &FontSelectionDescription,
  ) -> Vec<Vec<FaceData<FontPlatformData>>> {
    let mut seen = FxHashSet::default();

    families
      .iter()
      .filter(|family| {
        if families.len() == 1 {
          return true;
        }

        seen.insert(match family {
          FontFamilyToken::Owned(name) => (false, Cow::Owned(fold_family_name(name))),
          FontFamilyToken::Generic(generic) => (true, Cow::Borrowed(generic.keyword())),
        })
      })
      .filter_map(|family| self.family_faces(family, description))
      .collect()
  }

  /// Families requested before the first available face, excluding implicit presets.
  pub(crate) fn missing_requested_families<'k>(
    &self,
    key: &'k FontFallbackKey,
    is_preset: bool,
  ) -> impl Iterator<Item = &'k str> + use<'_, 'k> {
    key
      .family
      .tokens()
      .iter()
      .take_while(move |family| self.family_faces(family, &key.selection).is_none())
      .filter_map(move |family| match family {
        FontFamilyToken::Owned(name) => Some(name.as_str()),
        FontFamilyToken::Generic(generic @ GenericFamilyType::Monospace) if !is_preset => {
          Some(generic.keyword())
        }
        FontFamilyToken::Generic(_) => None,
      })
  }

  /// The families `key` names that no face, loaded or pending, provides. Generic keywords resolve
  /// through the fallback families, so they never count.
  pub(crate) fn missing_families<'k>(
    &self,
    key: &'k FontFallbackKey,
  ) -> impl Iterator<Item = &'k str> + use<'_, 'k> {
    key.family.tokens().iter().filter_map(|token| match token {
      FontFamilyToken::Owned(name) if !self.has_family(name, &key.selection) => Some(name.as_str()),
      _ => None,
    })
  }

  /// The families the render falls back through, as its `fontFamilies` names them, that no face
  /// provides.
  pub(crate) fn missing_fallback_families<'a>(
    &'a self,
    description: &'a FontSelectionDescription,
  ) -> impl Iterator<Item = &'a str> + 'a {
    self
      .fallback_families
      .iter()
      .flatten()
      .filter(|family| !self.has_family(family, description))
      .map(|family| &**family)
  }

  /// Whether a face, loaded or pending, provides `family`.
  fn has_family(&self, family: &str, description: &FontSelectionDescription) -> bool {
    self
      .registry
      .get_font_data(description, family, false)
      .is_some()
  }

  /// The faces system font fallback picks from: the fallback families, then the system fonts, each
  /// by its best match for `description`.
  pub(crate) fn fallback_bucket(
    &self,
    description: &FontSelectionDescription,
  ) -> Vec<FaceData<FontPlatformData>> {
    let families: Vec<&Arc<str>> = match &self.fallback_families {
      Some(families) => families.iter().collect(),
      None => self.registry.selector.fallback_families().collect(),
    };

    families
      .into_iter()
      .filter_map(|family| self.registry.get_font_data(description, family, false))
      .chain(self.registry.system_fonts.fallback(description))
      .flatten()
      .collect()
  }

  /// Feeds `hasher` what selecting a face reads: the registry's revision and the fallback families.
  #[cfg(feature = "svg")]
  pub(crate) fn hash_selection(&self, hasher: &mut Xxh3Default) {
    hasher.update(&self.registry.revision.to_le_bytes());

    let Some(families) = &self.fallback_families else {
      return;
    };

    hasher.update(&(families.len() as u64).to_le_bytes());
    for family in families {
      hasher.update(&(family.len() as u64).to_le_bytes());
      hasher.update(family.as_bytes());
    }
  }

  /// Render-local snapshot with no extra fallbacks.
  pub fn snapshot(&self) -> FontsSnapshot {
    self.snapshot_with_fallbacks(None)
  }

  /// The registered family name of a face, by the font blob id and collection index a
  /// shaped run reports.
  pub(crate) fn face_family(&self, font_id: u64, index: u32) -> Option<&str> {
    self
      .registry
      .font_faces()
      .find(|face| {
        face
          .custom_platform_data()
          .is_some_and(|typeface| typeface.id == font_id && typeface.index == index)
      })
      .map(|face| &*face.family)
  }

  /// Render-local snapshot whose fallback walks the families of `fallbacks`, a generic one as the
  /// families registered for it, then the system fonts.
  pub fn snapshot_with_fallbacks(&self, fallbacks: Option<&FontFamily>) -> FontsSnapshot {
    let fallback_families = fallbacks.map(|fallbacks| {
      fallbacks
        .tokens()
        .iter()
        .flat_map(|token| match token {
          FontFamilyToken::Owned(name) => vec![Arc::from(name.as_str())],
          FontFamilyToken::Generic(generic) => self
            .registry
            .selector
            .family_names_from_settings(generic.keyword())
            .to_vec(),
        })
        .collect()
    });

    FontsSnapshot(Self {
      registry: Arc::clone(&self.registry),
      #[cfg(feature = "font-face")]
      font_files: Arc::clone(&self.font_files),
      fallback_families,
    })
  }

  /// `font` resolved to the bytes a face from the same source holds, decoding nothing.
  pub fn resolved(&self, font: &FontResource<'_>) -> Option<FontResource<'static>> {
    let bytes = font.source.as_ref();
    let mut digest = None;
    let source = self
      .registry
      .resolved_sources
      .get(&bytes.len())?
      .iter()
      .find_map(|resolved| resolved.matching(bytes, &mut digest))?;

    Some(FontResource {
      source,
      info_override: font.info_override.clone(),
      generic_family: font.generic_family,
      unicode_range: font.unicode_range.clone(),
      origin: None,
    })
  }

  /// A registry with `fonts` as its system fonts, which a family reaches only when no registered
  /// face has it and fallback tries last. A system font joins no generic family.
  pub fn with_system_fonts<'a>(
    fonts: impl IntoIterator<Item = FontResource<'a>>,
  ) -> Result<Self, FontError> {
    let mut system_fonts = SystemFonts::default();

    for font in fonts {
      let descriptors = font.descriptors();
      let (data, id) = font.source.into_sfnt_with_id()?;

      system_fonts.install(&data, id, &descriptors);
    }

    let mut registry = FontRegistry {
      system_fonts: Arc::new(system_fonts),
      ..FontRegistry::default()
    };

    registry.revise();

    Ok(Self {
      registry: Arc::new(registry),
      #[cfg(feature = "font-face")]
      font_files: Arc::default(),
      fallback_families: None,
    })
  }

  /// Registers a font, decoding it and skipping faces already registered under the same family
  /// in this context.
  pub fn register(&mut self, font: FontResource) -> Result<Vec<RegisteredFamily>, FontError> {
    let font = self.load(font)?;

    self.add(&font);

    Ok(font.families())
  }

  /// Decodes a font into faces that no registry holds yet, sharing the decoded faces registered
  /// from the same bytes.
  #[doc(hidden)]
  pub fn load(&mut self, font: FontResource) -> Result<LoadedFont, FontError> {
    let descriptors = font.descriptors();
    let FontResource {
      source,
      generic_family,
      origin,
      ..
    } = font;
    let (data, id) = source.into_sfnt_with_id()?;
    let registry = Arc::make_mut(&mut self.registry);

    if let Some(origin) = origin {
      registry.resolved_sources.retain(|_, sources| {
        sources.retain(ResolvedSource::is_held);
        !sources.is_empty()
      });
      registry
        .resolved_sources
        .entry(origin.len)
        .or_default()
        .push(ResolvedSource {
          data: Arc::downgrade(&data),
          id,
          digest: origin.digest,
        });
    }

    let generic_family = generic_family.map(|generic| generic.0.keyword());
    let mut digest = Xxh3Default::new();

    digest.update(&id.to_le_bytes());
    descriptors.hash(&mut digest);
    digest.update(generic_family.unwrap_or_default().as_bytes());

    Ok(LoadedFont {
      faces: registry.load_faces(&data, id, &descriptors),
      generic_family,
      digest: digest.digest(),
    })
  }

  /// Adds `font`'s faces after every registered face, as registering it again would.
  #[doc(hidden)]
  pub fn add(&mut self, font: &LoadedFont) {
    let registry = Arc::make_mut(&mut self.registry);

    registry.revise();
    registry.add(font);
  }

  /// These fonts with each of `listed` added after every registered face, in order, as a render
  /// whose `fonts` list names them sees them, the font listed last winning among equal matches.
  /// The revision derives from these fonts' revision and what each listed font adds, so renders
  /// that list the same fonts share what font-dependent caches hold.
  #[doc(hidden)]
  pub fn with_listed<'a>(&self, listed: impl IntoIterator<Item = &'a LoadedFont>) -> Self {
    let mut listed = listed.into_iter().peekable();
    let mut fonts = self.clone();

    if listed.peek().is_none() {
      return fonts;
    }

    let registry = Arc::make_mut(&mut fonts.registry);
    let mut revision = Xxh3Default::new();

    revision.update(&registry.revision.to_le_bytes());

    for font in listed {
      registry.add(font);
      revision.update(&font.digest.to_le_bytes());
    }

    registry.revision = revision.digest();

    fonts
  }

  /// Registers a face still loading, which [`RenderNeeds::faces`](crate::layout::needs::RenderNeeds::faces) reports when reached.
  pub fn register_pending(&mut self, face: PendingFontFace) {
    let registry = Arc::make_mut(&mut self.registry);

    registry.revise();
    registry.selector.register_pending(
      face.family,
      face.descriptors,
      PendingSource::Listed(face.id),
    );
  }

  /// Whether a pending face is registered.
  pub(crate) fn has_pending_faces(&self) -> bool {
    self.registry.selector.has_pending_faces()
  }

  /// Removes every face of `family`, pending ones included; false when it has none.
  pub fn unregister_family(&mut self, family: &str) -> bool {
    let registry = Arc::make_mut(&mut self.registry);

    if !registry.selector.unregister_family(family) {
      return false;
    }

    registry.revise();

    true
  }

  /// Removes the faces `family` draws from `source`, as registering it under `family` added them,
  /// and keeps the family's other faces; false when it has none.
  #[doc(hidden)]
  pub fn unregister_source(&mut self, family: &str, source: &RegisteredSource) -> bool {
    let registry = Arc::make_mut(&mut self.registry);

    if !registry.selector.unregister_source(family, source) {
      return false;
    }

    registry.revise();

    true
  }
}

mod metrics;
pub(crate) use metrics::{
  ExactFontMetrics, FontUnderline, PrimaryFontMetrics, cap_height, em_box_descent, zero_inline_size,
};

/// Bytes the caller already holds behind an `Arc`, taken as they are.
pub(crate) type SharedBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

#[cfg(any(feature = "woff", feature = "woff2"))]
mod sfnt;
mod source;
pub use source::FontSource;

/// A CSS generic font family a registered font fulfills.
/// <https://drafts.csswg.org/css-fonts/#generic-font-families>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenericFamily(GenericFamilyType);

impl GenericFamily {
  /// `serif`
  pub const SERIF: Self = Self(GenericFamilyType::Serif);
  /// `sans-serif`
  pub const SANS_SERIF: Self = Self(GenericFamilyType::SansSerif);
  /// `monospace`
  pub const MONOSPACE: Self = Self(GenericFamilyType::Monospace);
  /// `cursive`
  pub const CURSIVE: Self = Self(GenericFamilyType::Cursive);
  /// `fantasy`
  pub const FANTASY: Self = Self(GenericFamilyType::Fantasy);
  /// `system-ui`
  pub const SYSTEM_UI: Self = Self(GenericFamilyType::SystemUi);
  /// `ui-serif`
  pub const UI_SERIF: Self = Self(GenericFamilyType::UiSerif);
  /// `ui-sans-serif`
  pub const UI_SANS_SERIF: Self = Self(GenericFamilyType::UiSansSerif);
  /// `ui-monospace`
  pub const UI_MONOSPACE: Self = Self(GenericFamilyType::UiMonospace);
  /// `ui-rounded`
  pub const UI_ROUNDED: Self = Self(GenericFamilyType::UiRounded);
  /// `emoji`
  pub const EMOJI: Self = Self(GenericFamilyType::Emoji);
  /// `math`
  pub const MATH: Self = Self(GenericFamilyType::Math);
  /// `fangsong`
  pub const FANG_SONG: Self = Self(GenericFamilyType::FangSong);
}

impl FromStr for GenericFamily {
  type Err = FontError;

  /// Parses a CSS generic family keyword (e.g. `monospace`, `sans-serif`).
  fn from_str(keyword: &str) -> Result<Self, Self::Err> {
    GenericFamilyType::parse(keyword)
      .map(Self)
      .ok_or(FontError::UnknownGenericFamily)
  }
}

/// Metadata overrides for a registered font.
#[derive(Debug, Default, Clone)]
pub struct FontOverride {
  /// Family name to register the font under, instead of its embedded name.
  pub family_name: Option<Arc<str>>,
  /// Font weight (CSS numeric, e.g. `400.0`) to use instead of the embedded one.
  pub weight: Option<f32>,
  /// Font style (slant) to use instead of the embedded one.
  pub style: Option<CssFontStyle>,
  /// Font width as a percentage (e.g. `100.0` for normal) to use instead of the embedded one.
  pub width: Option<f32>,
  /// Default values for named variation axes (four-byte OpenType tags).
  pub axes: Vec<(String, f32)>,
}

impl FontOverride {
  /// The `@font-face` descriptors these overrides stand for.
  fn descriptors(&self) -> FontFaceDescriptors {
    FontFaceDescriptors {
      family: self.family_name.clone(),
      weight: self.weight.map(|weight| (weight, weight)),
      width: self.width.map(|width| (width, width)),
      slope: self.style.map(|style| (style.slope(), style.slope())),
      variation_settings: self
        .axes
        .iter()
        .filter_map(|(tag, value)| {
          Tag::new_checked(tag.as_bytes()).ok().map(|tag| Variation {
            tag: harfrust::Tag::new(&tag.to_be_bytes()),
            value: *value,
          })
        })
        .collect(),
      ..FontFaceDescriptors::default()
    }
  }
}

/// A face known by its `@font-face` descriptors before its data loads.
#[derive(Debug, Clone)]
pub struct PendingFontFace {
  id: usize,
  family: Arc<str>,
  descriptors: FontFaceDescriptors,
}

impl PendingFontFace {
  /// A face of `family` reported as `id`, every descriptor `normal`.
  pub fn new(id: usize, family: impl Into<Arc<str>>) -> Self {
    Self {
      id,
      family: family.into(),
      descriptors: FontFaceDescriptors::default(),
    }
  }

  /// Sets `font-weight` to the range `start` to `end`.
  pub fn weight(mut self, start: f32, end: f32) -> Self {
    self.descriptors.weight = Some((start, end));
    self
  }

  /// Sets `font-style`.
  pub fn style(mut self, style: CssFontStyle) -> Self {
    self.descriptors.slope = Some((style.slope(), style.slope()));
    self
  }

  /// Limits the codepoints the face serves, as `@font-face` `unicode-range` does.
  pub fn unicode_range(mut self, unicode_range: UnicodeRangeSet) -> Self {
    self.descriptors.unicode_range = unicode_range;
    self
  }
}

#[derive(Debug)]
/// Information of a font resource
pub struct FontResource<'a> {
  source: FontSource<'a>,
  info_override: Option<FontOverride>,
  generic_family: Option<GenericFamily>,
  unicode_range: UnicodeRangeSet,
  /// What [`Self::into_resolved`] replaced, so the same bytes registering again can reuse it.
  origin: Option<SourceOrigin>,
}

/// The bytes a font held before it resolved.
#[derive(Debug)]
struct SourceOrigin {
  len: usize,
  /// The bytes' hash when decoding replaced them, `None` when the resolved bytes are the same.
  digest: Option<u128>,
}

impl<'a> FontResource<'a> {
  /// Create a new font to load
  pub fn new(source: impl Into<FontSource<'a>>) -> Self {
    Self {
      source: source.into(),
      info_override: None,
      generic_family: None,
      unicode_range: UnicodeRangeSet::default(),
      origin: None,
    }
  }

  /// Set font metadata overrides
  pub fn override_info(self, info_override: FontOverride) -> Self {
    Self {
      info_override: Some(info_override),
      ..self
    }
  }

  /// Set generic family for the font
  pub fn generic_family(self, generic_family: GenericFamily) -> Self {
    Self {
      generic_family: Some(generic_family),
      ..self
    }
  }

  /// Limits the codepoints this font serves, as `@font-face` `unicode-range` does.
  pub fn unicode_range(self, unicode_range: UnicodeRangeSet) -> Self {
    Self {
      unicode_range,
      ..self
    }
  }

  /// Registers the font under the family `logical`.
  #[deprecated(note = "register every subset under its family name with `unicode_range` instead")]
  pub fn subset_of(self, logical: impl Into<Arc<str>>) -> Self {
    let mut info_override = self.info_override.unwrap_or_default();

    info_override.family_name = Some(logical.into());

    Self {
      info_override: Some(info_override),
      ..self
    }
  }

  /// Does nothing; `unicode_range` decides which subset serves a codepoint.
  #[deprecated(note = "use `unicode_range` instead")]
  pub fn subset_rank(self, _rank: u32) -> Self {
    self
  }

  /// The `@font-face` descriptors the font's faces take.
  fn descriptors(&self) -> FontFaceDescriptors {
    FontFaceDescriptors {
      unicode_range: self.unicode_range.clone(),
      ..self
        .info_override
        .as_ref()
        .map(FontOverride::descriptors)
        .unwrap_or_default()
    }
  }

  /// Bytes of its font data, as decoded once [`Self::into_resolved`] has run.
  pub fn byte_len(&self) -> usize {
    self.source.as_ref().len()
  }

  /// The id glyph caches key its bytes by, a hash of the decoded bytes, known once
  /// [`Self::into_resolved`] or [`Fonts::resolved`] gave it.
  pub fn id(&self) -> Option<u64> {
    self.source.id()
  }

  /// The source registering it adds faces from, none before it resolves.
  #[doc(hidden)]
  pub fn registered_source(&self) -> Option<RegisteredSource> {
    Some(RegisteredSource {
      id: self.id()?,
      descriptors: self.descriptors(),
    })
  }

  /// Decompresses and hashes the font, so registering it after costs the same at any size.
  pub fn into_resolved(self) -> Result<Self, FontError> {
    if self.source.id().is_some() {
      return Ok(self);
    }

    let bytes = self.source.as_ref();
    let origin = SourceOrigin {
      len: bytes.len(),
      digest: matches!(bytes.get(..4), Some(b"wOFF" | b"wOF2")).then(|| xxh3_128(bytes)),
    };
    let (data, id) = self.source.into_sfnt_with_id()?;

    Ok(Self {
      source: FontSource::decoded(data, id),
      origin: Some(origin),
      ..self
    })
  }

  /// This font with its bytes copied, so it outlives the buffer it borrowed.
  pub fn into_owned(self) -> FontResource<'static> {
    FontResource {
      source: self.source.into_owned(),
      ..self
    }
  }
}

impl GlyphCache {
  #[cfg(feature = "svg")]
  pub(crate) fn resolve(
    &self,
    face: RunFace<'_>,
    font_ref: FontRef,
    glyph_id: u32,
  ) -> Option<Arc<ResolvedGlyph>> {
    let mut resolved = GlyphTable::default();

    self.resolve_into(&mut resolved, face, font_ref, once(glyph_id));
    resolved.remove(&glyph_id).flatten()
  }

  /// Looks up the glyphs among `glyph_ids` that `resolved` lacks, drawn in `face`.
  pub(crate) fn resolve_into(
    &self,
    resolved: &mut GlyphTable,
    face: RunFace<'_>,
    font_ref: FontRef,
    glyph_ids: impl Iterator<Item = u32>,
  ) {
    let RunFace {
      font_id,
      font_index,
      font_size,
      normalized_coords,
      synthesis: RunSynthesis { embolden, skew },
    } = face;
    // Built on the first cache miss; a run whose glyphs are all cached never needs it.
    let resolver = OnceCell::new();
    let resolver = || {
      resolver.get_or_init(|| GlyphResolveContext {
        outline_glyphs: font_ref.outline_glyphs(),
        color_glyphs: font_ref.color_glyphs(),
        bitmap_strikes: font_ref.bitmap_strikes(),
        font_size,
        size: Size::new(font_size),
        location: LocationRef::new(normalized_coords),
        embolden,
        skew,
      })
    };

    let key_prefix = glyph_cache_key_prefix(
      font_id,
      font_index,
      font_size,
      normalized_coords,
      embolden,
      skew,
    );
    for glyph_id in glyph_ids {
      resolved.entry(glyph_id).or_insert_with(|| {
        self.resolved_glyph(resolved_glyph_cache_key(key_prefix, glyph_id), || {
          resolver().resolve_glyph(glyph_id)
        })
      });
    }
  }
}

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests;

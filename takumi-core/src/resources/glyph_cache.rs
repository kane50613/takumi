//! Resolved glyphs and the masks rasterized from them and from shapes, as one kind of data in a
//! [`Cache`](crate::Cache)'s pool.

use std::sync::{
  Arc,
  atomic::{AtomicBool, Ordering},
};

use crate::{
  content_key::ContentKey,
  diagnostics::Warnings,
  geometry::CoverageMask,
  resources::{
    cache::{HeapSize, Pool},
    glyph::{ColorBudget, ResolvedGlyph},
    image::ImageCacheMode,
    image_buffer::ImageBuffer,
  },
};

/// Whether caches built without a glyph mode of their own keep glyphs.
static KEEPS_GLYPHS: AtomicBool = AtomicBool::new(true);

/// Keeps no glyphs in the caches built after this call without a glyph mode of their own when
/// `bytes` is `0`, which includes [`Cache::shared`](crate::Cache::shared) when nothing used it
/// yet. Any other value keeps them, in the pool every kind shares.
#[deprecated(note = "use `CacheOptions::builder().glyphs(ImageCacheMode::None)`")]
pub fn set_glyph_cache_max_bytes(bytes: usize) {
  KEEPS_GLYPHS.store(bytes > 0, Ordering::Relaxed);
}

/// The glyph mode of a cache built without one of its own.
pub(crate) fn default_mode() -> ImageCacheMode {
  if KEEPS_GLYPHS.load(Ordering::Relaxed) {
    ImageCacheMode::Auto
  } else {
    ImageCacheMode::None
  }
}

/// Limit each raster to a 32nd of the glyph budget so it cannot crowd out other glyphs.
const ENTRY_SHARE: u64 = 32;

/// The glyph bytes an entry's share is taken from, the old default glyph budget.
const GLYPH_BYTES: u64 = 8 << 20;

#[derive(Clone)]
pub(crate) enum CachedGlyph {
  Resolved {
    glyph: Option<Arc<ResolvedGlyph>>,
    over_budget: bool,
  },
  Mask(CoverageMask<Arc<Vec<u8>>>),
  Picture(Arc<ImageBuffer>),
  Sound(bool),
  #[cfg(feature = "png")]
  Png(Arc<[u8]>),
}

impl HeapSize for CachedGlyph {
  fn heap_bytes(&self) -> usize {
    match self {
      Self::Resolved { glyph, .. } => glyph.heap_bytes(),
      Self::Mask(mask) => mask.alpha.heap_bytes(),
      Self::Picture(picture) => picture.heap_bytes(),
      Self::Sound(_) => 0,
      #[cfg(feature = "png")]
      Self::Png(png) => png.heap_bytes(),
    }
  }
}

/// Which stage a slot holds. Part of the key rather than a bit folded into it,
/// so a caller keeps its full key and the two stages cannot alias.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GlyphKind {
  Resolved,
  Mask,
  /// A picture of a font at one level of its mipmap.
  Picture(u32),
  /// Whether the picture decodes.
  Sound,
  /// The whole picture encoded as a PNG.
  #[cfg(feature = "png")]
  Png,
}

pub(crate) type GlyphKey = (ContentKey, GlyphKind);

/// The glyphs and masks a [`Cache`](crate::Cache) keeps.
#[doc(hidden)]
pub struct GlyphCache {
  store: Arc<Pool>,
}

impl GlyphCache {
  pub(crate) fn new(store: Arc<Pool>) -> Self {
    Self { store }
  }

  fn get_or_insert(
    &self,
    key: GlyphKey,
    f: impl FnOnce() -> Option<CachedGlyph>,
  ) -> Option<CachedGlyph> {
    self.store.get_or_insert_with(key, || f().ok_or(())).ok()
  }

  /// The resolved outline or bitmap for `key`, resolved once across concurrent misses.
  pub(crate) fn resolved_glyph(
    &self,
    key: ContentKey,
    warnings: &Warnings,
    resolve: impl FnOnce(&mut bool) -> Option<ResolvedGlyph>,
  ) -> Option<Arc<ResolvedGlyph>> {
    let cached = self.get_or_insert((key, GlyphKind::Resolved), || {
      let mut over_budget = false;
      let glyph = resolve(&mut over_budget).map(Arc::new);

      (glyph.is_some() || over_budget).then_some(CachedGlyph::Resolved { glyph, over_budget })
    });

    match cached {
      Some(CachedGlyph::Resolved { glyph, over_budget }) => {
        if over_budget {
          ColorBudget::warn_glyph(warnings);
        }
        glyph
      }
      _ => None,
    }
  }

  /// The picture `key` names at `level` of its mipmap, decoded once across concurrent misses.
  pub(crate) fn picture(
    &self,
    key: ContentKey,
    level: u32,
    decode: impl FnOnce() -> Option<ImageBuffer>,
  ) -> Option<Arc<ImageBuffer>> {
    let cached = self.get_or_insert((key, GlyphKind::Picture(level)), || {
      Some(CachedGlyph::Picture(Arc::new(decode()?)))
    });

    match cached {
      Some(CachedGlyph::Picture(picture)) => Some(picture),
      _ => None,
    }
  }

  /// Whether the picture `key` names decodes, tried once across concurrent misses.
  pub(crate) fn is_sound(&self, key: ContentKey, decodes: impl FnOnce() -> bool) -> bool {
    let cached = self.get_or_insert((key, GlyphKind::Sound), || {
      Some(CachedGlyph::Sound(decodes()))
    });

    matches!(cached, Some(CachedGlyph::Sound(true)))
  }

  /// The PNG of the picture `key` names, encoded once across concurrent misses.
  #[cfg(feature = "png")]
  pub(crate) fn png(
    &self,
    key: ContentKey,
    encode: impl FnOnce() -> Option<Arc<[u8]>>,
  ) -> Option<Arc<[u8]>> {
    let cached = self.get_or_insert((key, GlyphKind::Png), || Some(CachedGlyph::Png(encode()?)));

    match cached {
      Some(CachedGlyph::Png(png)) => Some(png),
      _ => None,
    }
  }

  /// The most bytes one cached mask should take, a fixed share of the pool up to
  /// [`GLYPH_BYTES`].
  pub fn max_entry_bytes(&self) -> u64 {
    self.store.max_bytes().min(GLYPH_BYTES) / ENTRY_SHARE
  }

  /// The rasterized mask for `key`, rendered once across concurrent misses.
  pub fn glyph_mask(
    &self,
    key: ContentKey,
    render: impl Fn() -> CoverageMask,
  ) -> CoverageMask<Arc<Vec<u8>>> {
    self.rasterize_mask(key, &render)
  }

  fn rasterize_mask(
    &self,
    key: ContentKey,
    render: &dyn Fn() -> CoverageMask,
  ) -> CoverageMask<Arc<Vec<u8>>> {
    let cached = self.get_or_insert((key, GlyphKind::Mask), || {
      Some(CachedGlyph::Mask(render().shared()))
    });

    match cached {
      Some(CachedGlyph::Mask(mask)) => mask,
      _ => render().shared(),
    }
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use super::*;
  use crate::{Cache, geometry::Placement, resources::glyph::ResolvedOutlineGlyph};

  fn outline(signature: u128) -> ResolvedGlyph {
    ResolvedGlyph::Outline(ResolvedOutlineGlyph::Plain {
      paths: Vec::new(),
      embolden: None,
      cache_signature: ContentKey::exact(signature),
      ink: None,
    })
  }

  fn signature_of(glyph: &ResolvedGlyph) -> Option<ContentKey> {
    match glyph {
      ResolvedGlyph::Outline(outline) => Some(outline.cache_signature()),
      ResolvedGlyph::Bitmap(_) => None,
    }
  }

  fn mask(alpha: Vec<u8>) -> CoverageMask {
    CoverageMask {
      alpha,
      placement: Placement {
        left: 0,
        top: 0,
        width: 1,
        height: 1,
      },
    }
  }

  fn cache() -> Cache {
    Cache::default()
  }

  #[test]
  fn the_two_kinds_do_not_alias_on_the_same_key() {
    let cache = cache();
    let cache = cache.glyphs();
    let key = ContentKey::exact(0x5eed_1234_5678_9abc);

    let cached = cache.glyph_mask(key, || mask(vec![7; 4]));
    let resolved = cache
      .resolved_glyph(key, &Warnings::empty(), |_| Some(outline(42)))
      .unwrap();

    // Same raw key, disjoint entries: the mask must survive resolving, and each
    // side must get back its own kind.
    assert_eq!(*cached.alpha, vec![7; 4]);
    assert_eq!(signature_of(&resolved), Some(ContentKey::exact(42)));
    assert_eq!(
      *cache.glyph_mask(key, || mask(vec![0; 4])).alpha,
      vec![7; 4]
    );
  }

  #[test]
  fn the_whole_key_is_kept() {
    let cache = cache();
    let cache = cache.glyphs();
    // Two keys that differ only in the top bit, which a key packed into a shifted
    // integer would have dropped.
    let low = cache
      .resolved_glyph(ContentKey::exact(0), &Warnings::empty(), |_| {
        Some(outline(1))
      })
      .unwrap();
    let high = cache
      .resolved_glyph(ContentKey::exact(1 << 127), &Warnings::empty(), |_| {
        Some(outline(2))
      })
      .unwrap();

    assert_eq!(signature_of(&low), Some(ContentKey::exact(1)));
    assert_eq!(signature_of(&high), Some(ContentKey::exact(2)));
  }

  #[test]
  fn a_cached_plain_outline_repeats_the_color_limit_warning_on_the_next_render() {
    let cache = cache();
    let key = ContentKey::exact(4);
    let warnings = Warnings::empty();

    cache
      .glyphs()
      .resolved_glyph(key, &warnings, |over_budget| {
        *over_budget = true;
        Some(outline(7))
      });
    assert_eq!(warnings.take().len(), 1);
    let cached = cache
      .glyphs()
      .resolved_glyph(key, &warnings, |_| None)
      .unwrap();

    assert_eq!(signature_of(&cached), Some(ContentKey::exact(7)));
    assert_eq!(warnings.take().len(), 1);
  }

  #[test]
  fn a_failed_resolve_caches_nothing_and_retries() {
    let cache = cache();
    let cache = cache.glyphs();
    let key = ContentKey::exact(0xfa11_0000_0000_0001);

    assert!(
      cache
        .resolved_glyph(key, &Warnings::empty(), |_| None)
        .is_none()
    );
    let resolved = cache
      .resolved_glyph(key, &Warnings::empty(), |_| Some(outline(7)))
      .unwrap();
    assert_eq!(signature_of(&resolved), Some(ContentKey::exact(7)));
  }
}

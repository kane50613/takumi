//! What renders keep for the renders after them, in one pool of bytes every kind of data shares.

use std::{
  any::{Any, TypeId},
  array,
  convert::Infallible,
  hash::{BuildHasher, Hash},
  marker::PhantomData,
  mem::take,
  ops::{Index, IndexMut},
  sync::{
    Arc, LazyLock, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
  },
};

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
use std::time::Duration;

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
use quick_cache::sync::GuardResult;
use quick_cache::{
  DefaultHashBuilder, Lifecycle, OptionsBuilder, Weighter,
  sync::{Cache as Store, DefaultLifecycle},
};
use typed_builder::TypedBuilder;
use xxhash_rust::xxh3::{Xxh3Builder, Xxh3Default, xxh3_64};

#[cfg(feature = "font-face")]
use crate::resources::font::{DocumentKey, DocumentRegistries, FontRegistry};
use crate::{
  diagnostics::{Warning, WarningKind, Warnings},
  layout::intercept::{InterceptCache, InterceptKey, Spans},
  resources::{
    glyph_cache::{self, CachedGlyph, GlyphCache, GlyphKey},
    held_fonts::{HeldFonts, IdleFont},
    image::{ImageCacheMode, ImageError, ImageLimits, ImageResult, ImageSource},
    image_buffer::ImageBuffer,
  },
  style::{
    ImageScalingAlgorithm, StyleSheet,
    tw::{CompiledClasses, TailwindCache},
  },
};
#[cfg(feature = "svg")]
use crate::{geometry::Size, resources::image::SvgPicture, svg::HostReads};

/// What renders keep across renders: decoded images and the rasters drawn from them, parsed
/// stylesheets and Tailwind classes, glyphs and their masks, the faces of `@font-face` rules, and
/// the font files a host holds. Only evictable entries share the budget. Clones share the same data.
#[derive(Clone)]
pub struct Cache(Arc<Caches>);

struct Caches {
  image_limits: ImageLimits,
  pool: Arc<Pool>,
  images: KindStore<ImageSource>,
  sized_images: KindStore<Arc<ImageBuffer>>,
  encoded_images: KindStore<EncodedImage>,
  #[cfg(feature = "svg")]
  pictures: KindStore<Arc<SvgPicture>>,
  #[cfg(feature = "svg")]
  host_reads: KindStore<HostReads>,
  stylesheets: KindStore<(Arc<StyleSheet>, Vec<Warning>)>,
  tailwind: TailwindCache,
  glyphs: GlyphCache,
  intercepts: InterceptCache,
  #[cfg(feature = "font-face")]
  font_faces: DocumentRegistries,
  fonts: HeldFonts,
}

/// The budget for evictable entries in a [`Cache`]. `0` disables reuse of those entries.
#[derive(TypedBuilder, Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[builder(build_method(into = Cache))]
pub struct CacheOptions {
  /// Decoding limits shared by all users of the cache, including uncached reads.
  #[builder(default)]
  pub image_limits: ImageLimits,
  /// The bytes every kind of data shares, not counting the fonts a render leases or the host pins.
  /// Approximate: entries are weighed by estimated size.
  #[builder(default = CacheOptions::DEFAULT_MAX_BYTES)]
  pub max_bytes: u64,
  /// Whether to keep decoded images, and the SVG rasters and downscaled bitmaps drawn from them.
  #[builder(default)]
  pub images: ImageCacheMode,
  /// Whether to keep resolved glyphs, and the masks rasterized from glyphs and shapes. Without one,
  /// what the deprecated [`set_glyph_cache_max_bytes`](glyph_cache::set_glyph_cache_max_bytes)
  /// set.
  #[builder(default = glyph_cache::default_mode())]
  pub glyphs: ImageCacheMode,
  /// Whether to keep the decoded font files a host holds, such as the fonts a binding registers,
  /// once no render leases or pins them.
  #[builder(default)]
  pub fonts: ImageCacheMode,
}

impl CacheOptions {
  /// The bytes a cache keeps unless its builder sets `max_bytes`.
  pub const DEFAULT_MAX_BYTES: u64 = if cfg!(target_family = "wasm") {
    32 << 20
  } else {
    128 << 20
  };

  /// Whether each kind is kept.
  fn kept(&self) -> PerKind<bool> {
    PerKind::from_fn(|kind| {
      let mode = match kind {
        Kind::Images => self.images,
        Kind::Glyphs => self.glyphs,
        Kind::Fonts => self.fonts,
        Kind::Other => ImageCacheMode::Auto,
      };

      matches!(mode, ImageCacheMode::Auto)
    })
  }
}

impl Default for CacheOptions {
  fn default() -> Self {
    Self {
      max_bytes: Self::DEFAULT_MAX_BYTES,
      image_limits: ImageLimits::default(),
      images: ImageCacheMode::default(),
      glyphs: glyph_cache::default_mode(),
      fonts: ImageCacheMode::default(),
    }
  }
}

impl From<CacheOptions> for Cache {
  fn from(options: CacheOptions) -> Self {
    let pool = Arc::new(Pool::new(options));

    Self(Arc::new(Caches {
      image_limits: options.image_limits,
      images: KindStore::new(&pool),
      sized_images: KindStore::new(&pool),
      encoded_images: KindStore::new(&pool),
      #[cfg(feature = "svg")]
      pictures: KindStore::new(&pool),
      #[cfg(feature = "svg")]
      host_reads: KindStore::new(&pool),
      stylesheets: KindStore::new(&pool),
      tailwind: KindStore::new(&pool),
      glyphs: GlyphCache::new(KindStore::new(&pool)),
      intercepts: KindStore::new(&pool),
      #[cfg(feature = "font-face")]
      font_faces: KindStore::new(&pool),
      fonts: HeldFonts::new(KindStore::new(&pool)),
      pool,
    }))
  }
}

impl Default for Cache {
  fn default() -> Self {
    CacheOptions::builder().build()
  }
}

impl Cache {
  /// The cache every render without one of its own shares, with the default size.
  pub fn shared() -> Self {
    static SHARED: LazyLock<Cache> = LazyLock::new(Cache::default);

    SHARED.clone()
  }

  /// What the cache holds and how its lookups went since it was built.
  pub fn stats(&self) -> CacheStats {
    self.0.pool.stats()
  }

  /// The decode limits of this cache.
  pub(crate) fn image_limits(&self) -> ImageLimits {
    self.0.image_limits
  }

  /// The image `bytes` hold, decoded once across concurrent misses, and kept unless `mode` is
  /// [`ImageCacheMode::None`].
  pub fn decode_image(&self, bytes: &[u8], mode: ImageCacheMode) -> ImageResult {
    Warnings::logged(|warnings| self.decode_image_with_warnings(bytes, mode, None, warnings))
  }

  /// Decode an image and identify the failing resource in diagnostics.
  pub fn decode_image_with_warnings(
    &self,
    bytes: &[u8],
    mode: ImageCacheMode,
    src: Option<&str>,
    warnings: &Warnings,
  ) -> ImageResult {
    let source = self.image(bytes, mode).inspect_err(|error| {
      warnings.push_once(("decode", src, xxh3_64(bytes)), || {
        WarningKind::ImageDecodeFailed {
          src: src.map(str::to_owned),
          frame: None,
          error: error.to_string(),
        }
      });
    })?;
    #[cfg(feature = "svg")]
    if let ImageSource::Svg(svg) = &source {
      warnings.replay(&svg.warnings);
    }
    Ok(source)
  }

  fn image(&self, bytes: &[u8], mode: ImageCacheMode) -> ImageResult {
    let hash = xxh3_64(bytes);

    if matches!(mode, ImageCacheMode::None) {
      return match self.0.images.get(hash) {
        Some(source) => Ok(source),
        None => ImageSource::read(bytes, self.image_limits(), None, || None),
      };
    }

    self.0.images.get_or_insert_with(hash, || {
      let source = ImageSource::read(bytes, self.image_limits(), Some(hash), || Some(hash))?;
      let bytes = source.estimated_bytes();

      Ok(Weighed::new(source, bytes))
    })
  }

  /// The stylesheet `sources` parse to, parsed once across renders that send the same CSS.
  pub fn parse_stylesheet(&self, sources: Vec<String>) -> Arc<StyleSheet> {
    Warnings::logged(|warnings| self.parse_stylesheet_with_warnings(sources, warnings))
  }

  /// Parse or reuse a sheet and replay its diagnostics into this call.
  pub fn parse_stylesheet_with_warnings(
    &self,
    sources: Vec<String>,
    output: &Warnings,
  ) -> Arc<StyleSheet> {
    let mut hasher = Xxh3Default::new();

    for source in &sources {
      hasher.update(source.as_bytes());
      hasher.update(&(source.len() as u64).to_le_bytes());
    }

    let (sheet, warnings) = self
      .0
      .stylesheets
      .get_or_insert_with(hasher.digest(), || {
        let parsed = Warnings::collect(|warnings| {
          Arc::new(StyleSheet::parse_with_warnings(sources, warnings))
        });
        let bytes = parsed
          .0
          .estimated_bytes()
          .saturating_add(Warning::list_bytes(&parsed.1));
        Ok::<_, Infallible>(Weighed::new(parsed, bytes))
      })
      .unwrap_or_else(|never| match never {});
    output.replay(&warnings);
    sheet
  }

  /// The picture kept under `key`, `lay_out` once across concurrent misses.
  #[cfg(feature = "svg")]
  pub(crate) fn picture(&self, key: u64, lay_out: impl FnOnce() -> SvgPicture) -> Arc<SvgPicture> {
    self
      .0
      .pictures
      .get_or_insert_with(key, || {
        let picture = Arc::new(lay_out());
        let bytes = picture.estimated_bytes();

        Ok::<_, Infallible>(Weighed::new(picture, bytes))
      })
      .unwrap_or_else(|never| match never {})
  }

  /// What the layout of the SVG source `source` at `viewport` read from its host, once one said,
  /// for the content of an `svg` element when `svg_element`.
  #[cfg(feature = "svg")]
  pub(crate) fn host_reads(
    &self,
    source: u64,
    viewport: Size<f32>,
    svg_element: bool,
  ) -> Option<HostReads> {
    self
      .0
      .host_reads
      .get(host_reads_key(source, viewport, svg_element))
  }

  /// Keeps what the layout of the SVG source `source` at `viewport` read from its host, for the
  /// content of an `svg` element when `svg_element`.
  #[cfg(feature = "svg")]
  pub(crate) fn keep_host_reads(
    &self,
    source: u64,
    viewport: Size<f32>,
    svg_element: bool,
    reads: HostReads,
  ) {
    self.0.host_reads.insert(
      host_reads_key(source, viewport, svg_element),
      Weighed::new(reads, 0),
    );
  }

  /// The glyphs and masks the cache keeps.
  #[doc(hidden)]
  pub fn glyphs(&self) -> &GlyphCache {
    &self.0.glyphs
  }

  pub(crate) fn tailwind(&self) -> &TailwindCache {
    &self.0.tailwind
  }

  pub(crate) fn intercepts(&self) -> &InterceptCache {
    &self.0.intercepts
  }

  #[cfg(feature = "font-face")]
  pub(crate) fn font_faces(&self) -> &DocumentRegistries {
    &self.0.font_faces
  }

  /// The font files a host holds, such as the fonts a binding registers.
  #[doc(hidden)]
  pub fn fonts(&self) -> &HeldFonts {
    &self.0.fonts
  }

  /// The buffer an image with the cache key `source` draws at a size, `compute`d once across
  /// concurrent misses. A source with no key computes on every call.
  pub(crate) fn sized(
    &self,
    source: Option<u64>,
    sized: SizedKey,
    compute: impl FnOnce() -> Result<Arc<ImageBuffer>, ImageError>,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    let Some(source) = source else {
      return compute();
    };

    self.0.sized_images.get_or_insert_with((source, sized), || {
      let buffer = compute()?;
      let bytes = buffer.data().len() + size_of::<ImageBuffer>();

      Ok(Weighed::new(buffer, bytes))
    })
  }

  /// What a backend encodes from `image` under `variant`, anything else the encoding depends on,
  /// such as the stream a PDF embeds it as. It is `encode`d once across concurrent misses and
  /// weighed by the bytes `encode` returns with it. A failed encoding is not kept.
  pub fn encoded_image<V, T>(
    &self,
    image: &ImageBuffer,
    variant: V,
    encode: impl FnOnce() -> Option<(T, usize)>,
  ) -> Option<T>
  where
    V: Hash + Eq + Send + Sync + 'static,
    T: Clone + Send + Sync + 'static,
  {
    let key = (
      TypeId::of::<(V, T)>(),
      image.content_hash(),
      Xxh3Builder::new().hash_one(&variant),
    );
    let mut variant = Some(variant);
    let mut encode = Some(encode);
    let encoded = self
      .0
      .encoded_images
      .get_or_insert_with(key, || {
        let encode = encode.take().ok_or(())?;
        let (value, bytes) = encode().ok_or(())?;

        Ok::<_, ()>(Weighed::new(
          EncodedImage(Arc::new((variant.take(), value))),
          bytes + size_of::<(Option<V>, T)>(),
        ))
      })
      .ok()?;
    let (kept_variant, value) = encoded.0.downcast_ref::<(Option<V>, T)>()?;

    // The key holds only a hash of the variant, so a hit under another variant encodes anew.
    if variant.is_none() || *kept_variant == variant {
      return Some(value.clone());
    }

    encode.take()?().map(|(value, _)| value)
  }
}

/// What a backend encoded from an image and the variant it was encoded under, as
/// [`Cache::encoded_image`] keeps it.
#[derive(Clone)]
pub(crate) struct EncodedImage(Arc<dyn Any + Send + Sync>);

/// The types a backend encoded an image into and keyed it by, the image's
/// [`ImageBuffer::content_hash`], and a hash of the encoding's variant.
type EncodedImageKey = (TypeId, u64, u64);

/// What a [`Cache`] holds of every kind together and of each kind, and how its lookups went since
/// it was built. Estimates include pinned and leased fonts, so totals can exceed the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CacheStats {
  /// Every kind together.
  pub memory: CacheMemoryStats,
  /// [`CacheOptions::images`].
  pub images: CacheKindStats,
  /// [`CacheOptions::glyphs`].
  pub glyphs: CacheKindStats,
  /// [`CacheOptions::fonts`].
  pub fonts: CacheKindStats,
}

/// The bytes a [`Cache`] holds of every kind together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CacheMemoryStats {
  /// The bytes held now.
  pub current: u64,
  /// The most bytes held at once since the cache was built, as measured after each entry it kept.
  pub high: u64,
}

/// What a [`Cache`] holds of one kind of data, and how lookups of that kind went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CacheKindStats {
  /// The bytes held now.
  pub current: u64,
  /// Lookups that found an entry.
  pub hits: u64,
  /// Lookups that found none.
  pub misses: u64,
  /// Entries dropped to stay within the bytes, counting entries too large to keep at all.
  pub evictions: u64,
}

/// A kind of data, one for each mode of [`CacheOptions`], and the data no mode covers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
  Images,
  Glyphs,
  Fonts,
  /// SVG pictures, stylesheets, Tailwind classes, decoration intercepts, and `@font-face` faces,
  /// which are always kept.
  Other,
}

const KINDS: usize = 4;

impl Kind {
  const ALL: [Self; KINDS] = [Self::Images, Self::Glyphs, Self::Fonts, Self::Other];
}

/// One value for each kind of data.
struct PerKind<T>([T; KINDS]);

impl<T> PerKind<T> {
  fn from_fn(mut value: impl FnMut(Kind) -> T) -> Self {
    Self(array::from_fn(|index| value(Kind::ALL[index])))
  }
}

impl<T> Index<Kind> for PerKind<T> {
  type Output = T;

  fn index(&self, kind: Kind) -> &T {
    &self.0[kind as usize]
  }
}

impl<T> IndexMut<Kind> for PerKind<T> {
  fn index_mut(&mut self, kind: Kind) -> &mut T {
    &mut self.0[kind as usize]
  }
}

/// How lookups of one kind went, and how many of its entries were evicted.
#[derive(Default)]
struct KindCounts {
  hits: AtomicU64,
  misses: AtomicU64,
  evictions: AtomicU64,
}

impl KindCounts {
  fn looked_up(&self, found: bool) {
    let counter = if found { &self.hits } else { &self.misses };

    counter.fetch_add(1, Ordering::Relaxed);
  }

  fn stats(&self, current: u64) -> CacheKindStats {
    CacheKindStats {
      current,
      hits: self.hits.load(Ordering::Relaxed),
      misses: self.misses.load(Ordering::Relaxed),
      evictions: self.evictions.load(Ordering::Relaxed),
    }
  }
}

type PoolStore = Store<PoolKey, Weighed<PoolEntry>, ByBytes, DefaultHashBuilder, PoolLifecycle>;

/// The bytes every kind shares, in one store keyed by kind.
struct Pool {
  store: PoolStore,
  max_bytes: u64,
  kept: PerKind<bool>,
  /// The bytes of the fonts in use, which are not in the store and count toward no limit.
  held_fonts: AtomicU64,
  /// The most bytes the pool and the fonts in use took after either grew.
  high: AtomicU64,
  lifecycle: PoolLifecycle,
}

impl Pool {
  fn new(options: CacheOptions) -> Self {
    let lifecycle = PoolLifecycle::default();

    Self {
      store: store(options.max_bytes, &lifecycle),
      max_bytes: options.max_bytes,
      kept: options.kept(),
      held_fonts: AtomicU64::new(0),
      high: AtomicU64::new(0),
      lifecycle,
    }
  }

  /// Records the bytes held after an entry was kept.
  fn kept_one(&self) {
    let held = self.store.weight() + self.held_fonts.load(Ordering::Relaxed);

    self.high.fetch_max(held, Ordering::Relaxed);
  }

  fn stats(&self) -> CacheStats {
    let kinds = self.kind_stats();
    let current = kinds.0.iter().map(|kind| kind.current).sum();

    CacheStats {
      memory: CacheMemoryStats {
        current,
        high: self.high.fetch_max(current, Ordering::Relaxed).max(current),
      },
      images: kinds[Kind::Images],
      glyphs: kinds[Kind::Glyphs],
      fonts: kinds[Kind::Fonts],
    }
  }

  /// What each kind holds and how its lookups went.
  fn kind_stats(&self) -> PerKind<CacheKindStats> {
    let mut held = PerKind::from_fn(|_| 0);

    held[Kind::Fonts] = self.held_fonts.load(Ordering::Relaxed);

    for (key, entry) in self.store.iter() {
      held[key.kind()] += ByBytes.weight(&key, &entry);
    }

    PerKind::from_fn(|kind| self.lifecycle.counts[kind].stats(held[kind]))
  }
}

/// Where one kind of data is kept in the pool, keeping nothing when its mode is
/// [`ImageCacheMode::None`].
pub(crate) struct KindStore<V> {
  pool: Arc<Pool>,
  kind: PhantomData<fn() -> V>,
}

impl<V> Clone for KindStore<V> {
  fn clone(&self) -> Self {
    Self {
      pool: Arc::clone(&self.pool),
      kind: PhantomData,
    }
  }
}

impl<V: Kept> KindStore<V> {
  fn new(pool: &Arc<Pool>) -> Self {
    Self {
      pool: Arc::clone(pool),
      kind: PhantomData,
    }
  }

  /// Whether the cache keeps this kind.
  fn kept(&self) -> bool {
    self.pool.kept[V::KIND]
  }

  fn counts(&self) -> &KindCounts {
    &self.pool.lifecycle.counts[V::KIND]
  }

  /// The bytes the whole cache keeps.
  pub(crate) fn max_bytes(&self) -> u64 {
    self.pool.max_bytes
  }

  /// The value kept under `key`.
  pub(crate) fn get(&self, key: V::Key) -> Option<V> {
    if !self.kept() {
      return None;
    }

    let value = self
      .pool
      .store
      .get(&V::pool_key(key))
      .and_then(|entry| V::from_entry(entry.value));

    self.counts().looked_up(value.is_some());

    value
  }

  /// The value kept under `key`, without counting a lookup or marking it used.
  pub(crate) fn peek(&self, key: V::Key) -> Option<V> {
    self
      .pool
      .store
      .peek(&V::pool_key(key))
      .and_then(|entry| V::from_entry(entry.value))
  }

  /// Drops the value kept under `key`, which counts as no eviction.
  pub(crate) fn remove(&self, key: V::Key) {
    self.pool.store.remove(&V::pool_key(key));
  }

  /// Keeps `value` under `key`.
  pub(crate) fn insert(&self, key: V::Key, value: Weighed<V>) {
    if !self.kept() {
      return;
    }

    self.pool.store.insert(V::pool_key(key), value.into_entry());
    self.pool.kept_one();
  }

  /// The value kept under `key`, `compute`d once across concurrent misses and kept unless it fails.
  pub(crate) fn get_or_insert_with<E>(
    &self,
    key: V::Key,
    compute: impl FnOnce() -> Result<Weighed<V>, E>,
  ) -> Result<V, E> {
    if !self.kept() {
      return compute().map(|weighed| weighed.value);
    }

    let pool_key = V::pool_key(key);
    // A wasm module without threads has no concurrent miss to wait on, so it skips quick_cache's
    // placeholder and the thread parking that comes with it.
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    let found = self.pool.store.get(&pool_key).ok_or(pool_key);
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    let found = match self.pool.store.get_value_or_guard(&pool_key, guard_wait()) {
      GuardResult::Value(entry) => Ok(entry),
      GuardResult::Guard(guard) => Err(guard),
      GuardResult::Timeout => return compute().map(|weighed| weighed.value),
    };

    self.counts().looked_up(found.is_ok());

    match found {
      Ok(entry) => match V::from_entry(entry.value) {
        Some(value) => Ok(value),
        None => compute().map(|weighed| weighed.value),
      },
      Err(slot) => {
        let weighed = compute()?;
        let value = weighed.value.clone();

        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        self.pool.store.insert(slot, weighed.into_entry());
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        let _ = slot.insert(weighed.into_entry());

        self.pool.kept_one();
        Ok(value)
      }
    }
  }
}

impl KindStore<IdleFont> {
  pub(crate) fn looked_up(&self, found: bool) {
    self.counts().looked_up(found);
  }

  /// Counts a font of `bytes` as in use, outside what the pool may evict.
  pub(crate) fn hold(&self, bytes: usize) {
    self
      .pool
      .held_fonts
      .fetch_add(bytes as u64, Ordering::Relaxed);
    self.pool.kept_one();
  }

  /// Stops counting a font of `bytes` as in use.
  pub(crate) fn release(&self, bytes: usize) {
    self
      .pool
      .held_fonts
      .fetch_sub(bytes as u64, Ordering::Relaxed);
  }

  /// Takes the font `id` names out of the pool, returning its bytes.
  pub(crate) fn take(&self, id: u64) -> Option<usize> {
    let (_, entry) = self.pool.store.remove(&PoolKey::Font(id))?;

    Some(entry.bytes)
  }

  /// Keeps the font `id` names, no longer in use, as long as the pool has room for it.
  pub(crate) fn keep_idle(&self, id: u64, bytes: usize) {
    if self.kept() {
      self.insert(id, Weighed::new(IdleFont, bytes));
    } else {
      self.pool.lifecycle.evicted(&PoolKey::Font(id));
    }
  }

  /// The ids of the fonts evicted since the last call.
  pub(crate) fn take_evicted(&self) -> Vec<u64> {
    self.pool.lifecycle.evicted_fonts.take()
  }
}

/// Counts the entries each kind loses to eviction, records the fonts evicted, and releases entries
/// as `quick_cache`'s default lifecycle does.
#[derive(Clone)]
struct PoolLifecycle {
  counts: Arc<PerKind<KindCounts>>,
  evicted_fonts: Arc<EvictedFonts>,
  release: DefaultLifecycle<PoolKey, Weighed<PoolEntry>>,
}

/// The ids of the fonts evicted since [`HeldFonts::take_evicted`] last took them, which evictions
/// on any thread push and the host takes.
#[derive(Default)]
struct EvictedFonts {
  /// Whether `ids` holds any, so a host that finds none, as on most calls, takes no lock.
  any: AtomicBool,
  ids: Mutex<Vec<u64>>,
}

impl EvictedFonts {
  fn lock(&self) -> MutexGuard<'_, Vec<u64>> {
    self.ids.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn push(&self, id: u64) {
    let mut ids = self.lock();

    ids.push(id);
    self.any.store(true, Ordering::Release);
  }

  fn take(&self) -> Vec<u64> {
    if !self.any.load(Ordering::Acquire) {
      return Vec::new();
    }

    let mut ids = self.lock();

    self.any.store(false, Ordering::Relaxed);
    take(&mut *ids)
  }
}

impl Default for PoolLifecycle {
  fn default() -> Self {
    Self {
      counts: Arc::new(PerKind::from_fn(|_| KindCounts::default())),
      evicted_fonts: Arc::default(),
      release: DefaultLifecycle::default(),
    }
  }
}

impl PoolLifecycle {
  fn evicted(&self, key: &PoolKey) {
    self.counts[key.kind()]
      .evictions
      .fetch_add(1, Ordering::Relaxed);

    if let PoolKey::Font(id) = key {
      self.evicted_fonts.push(*id);
    }
  }
}

impl Lifecycle<PoolKey, Weighed<PoolEntry>> for PoolLifecycle {
  type RequestState = <DefaultLifecycle<PoolKey, Weighed<PoolEntry>> as Lifecycle<
    PoolKey,
    Weighed<PoolEntry>,
  >>::RequestState;

  fn on_evict(&self, state: &mut Self::RequestState, key: PoolKey, entry: Weighed<PoolEntry>) {
    self.evicted(&key);
    self.release.on_evict(state, key, entry);
  }
}

/// A store holding at most `max_bytes`, with the pool's `lifecycle`.
fn store(max_bytes: u64, lifecycle: &PoolLifecycle) -> PoolStore {
  // ~4 KiB average entry, as glyphs and masks outnumber the rest ⇒ an item-count hint.
  let estimated_items = (max_bytes / (4 << 10)).max(1) as usize;
  // `quick_cache` refuses an entry over the hot part of its shard, so one shard that is all hot
  // takes any entry of up to `max_bytes`.
  #[expect(clippy::expect_used, reason = "both required capacities are set below")]
  let options = OptionsBuilder::new()
    .estimated_items_capacity(estimated_items)
    .weight_capacity(max_bytes)
    .shards(1)
    .hot_allocation(1.0)
    .build()
    .expect("the cache has both an item capacity and a weight capacity");
  Store::with_options(
    options,
    ByBytes,
    DefaultHashBuilder::default(),
    lifecycle.clone(),
  )
}

/// One kind of data the pool keeps, as a variant of its key and of its entry.
pub(crate) trait Kept: Clone {
  /// What finds a value of this kind.
  type Key;
  /// The mode that covers values of this kind.
  const KIND: Kind;

  fn pool_key(key: Self::Key) -> PoolKey;
  fn into_entry(self) -> PoolEntry;
  fn from_entry(entry: PoolEntry) -> Option<Self>;
}

/// Declares the kinds of data the pool keeps: the variants of [`PoolKey`] and [`PoolEntry`], and
/// the [`Kept`] impl that moves each kind in and out of them.
macro_rules! kinds {
  ($($(#[$attr:meta])* $variant:ident($key:ty) => $value:ty, $kind:ident;)*) => {
    #[derive(Clone, PartialEq, Eq, Hash)]
    pub(crate) enum PoolKey {
      $($(#[$attr])* $variant($key),)*
    }

    impl PoolKey {
      fn kind(&self) -> Kind {
        match self {
          $($(#[$attr])* Self::$variant(_) => Kind::$kind,)*
        }
      }
    }

    #[derive(Clone)]
    pub(crate) enum PoolEntry {
      $($(#[$attr])* $variant($value),)*
    }

    $(
      $(#[$attr])*
      impl Kept for $value {
        type Key = $key;
        const KIND: Kind = Kind::$kind;

        fn pool_key(key: $key) -> PoolKey {
          PoolKey::$variant(key)
        }

        fn into_entry(self) -> PoolEntry {
          PoolEntry::$variant(self)
        }

        fn from_entry(entry: PoolEntry) -> Option<Self> {
          match entry {
            PoolEntry::$variant(value) => Some(value),
            _ => None,
          }
        }
      }
    )*
  };
}

kinds! {
  Image(u64) => ImageSource, Images;
  SizedImage((u64, SizedKey)) => Arc<ImageBuffer>, Images;
  EncodedImage(EncodedImageKey) => EncodedImage, Images;
  #[cfg(feature = "svg")]
  Picture(u64) => Arc<SvgPicture>, Other;
  #[cfg(feature = "svg")]
  HostReads(HostReadsKey) => HostReads, Other;
  Stylesheet(u64) => (Arc<StyleSheet>, Vec<Warning>), Other;
  Tailwind(u64) => CompiledClasses, Other;
  Glyph(GlyphKey) => CachedGlyph, Glyphs;
  Intercept(InterceptKey) => Spans, Other;
  #[cfg(feature = "font-face")]
  FontFaces(DocumentKey) => Arc<FontRegistry>, Other;
  Font(u64) => IdleFont, Fonts;
}

/// An SVG source, the bits of the width and height of a viewport it is laid out at, and whether it
/// is the content of an `svg` element, which passes the host's `color` in.
#[cfg(feature = "svg")]
type HostReadsKey = (u64, u32, u32, bool);

#[cfg(feature = "svg")]
fn host_reads_key(source: u64, viewport: Size<f32>, svg_element: bool) -> HostReadsKey {
  (
    source,
    viewport.width.to_bits(),
    viewport.height.to_bits(),
    svg_element,
  )
}

/// How large an image draws: its buffer size and the filter it scales with.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SizedKey {
  /// A hash of whatever else the buffer depends on, such as an SVG raster's host.
  variant: u64,
  width: u32,
  height: u32,
  algorithm: u8,
}

impl SizedKey {
  pub(crate) fn new(
    variant: u64,
    width: u32,
    height: u32,
    algorithm: ImageScalingAlgorithm,
  ) -> Self {
    Self {
      variant,
      width,
      height,
      algorithm: match algorithm {
        ImageScalingAlgorithm::Smooth => 1,
        ImageScalingAlgorithm::Pixelated => 2,
        _ => 0,
      },
    }
  }
}

/// The allocation behind a collection, excluding the storage of the collection itself.
pub(crate) trait Allocation {
  fn allocated_bytes(&self) -> usize;
}

impl<T> Allocation for Vec<T> {
  fn allocated_bytes(&self) -> usize {
    self.capacity() * size_of::<T>()
  }
}

impl<A: smallvec::Array> Allocation for smallvec::SmallVec<A> {
  fn allocated_bytes(&self) -> usize {
    if self.spilled() {
      self.capacity() * size_of::<A::Item>()
    } else {
      0
    }
  }
}

impl<T> Allocation for thin_vec::ThinVec<T> {
  fn allocated_bytes(&self) -> usize {
    if self.capacity() == 0 {
      return 0;
    }

    size_of::<[usize; 2]>() + self.capacity() * size_of::<T>()
  }
}

/// A resident slot in quick_cache's linked slab, including the two links, state and
/// reference count, and the index the hash table keeps. Spare slots are not charged.
const ENTRY_OVERHEAD: usize =
  size_of::<(PoolKey, Weighed<PoolEntry>, [u32; 2], u16, u8)>() + size_of::<u32>();

/// A cached value and its approximate retained size in bytes.
#[derive(Clone)]
pub(crate) struct Weighed<T> {
  value: T,
  bytes: usize,
}

impl<T> Weighed<T> {
  pub(crate) fn new(value: T, bytes: usize) -> Self {
    Self { value, bytes }
  }
}

impl<V: Kept> Weighed<V> {
  fn into_entry(self) -> Weighed<PoolEntry> {
    // A font weighs exactly the file bytes the host holds.
    let bytes = if V::KIND == Kind::Fonts {
      self.bytes
    } else {
      self.bytes.saturating_add(ENTRY_OVERHEAD)
    };

    Weighed::new(self.value.into_entry(), bytes)
  }
}

#[derive(Clone)]
struct ByBytes;

impl<K, V> Weighter<K, Weighed<V>> for ByBytes {
  fn weight(&self, _key: &K, entry: &Weighed<V>) -> u64 {
    (entry.bytes as u64).max(1)
  }
}

/// How long a miss waits for another thread computing the same key: forever, except on a rayon
/// worker. There that computation may sit below this one on the worker's stack, stolen into a join,
/// so waiting would never end and the miss computes its own copy.
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
fn guard_wait() -> Option<Duration> {
  #[cfg(feature = "rayon")]
  if rayon::current_thread_index().is_some() {
    return Some(Duration::ZERO);
  }
  None
}

#[cfg(all(test, feature = "png"))]
mod tests {
  use std::{hash::Hasher, sync::Arc};

  use super::*;
  use crate::geometry::{CoverageMask, Placement};
  #[cfg(feature = "svg-raster")]
  use crate::{
    Fonts,
    context::RenderContext,
    geometry::Size,
    resources::image::{SvgOp, SvgRaster, SvgRasterizer},
    style::{Affine, SizingContext},
    viewport::Viewport,
  };

  /// PNG bytes that decode to a tiny bitmap.
  fn png_bytes() -> Vec<u8> {
    ImageBuffer::new(2, 2).unwrap().encode_png().unwrap()
  }

  fn sized(width: u32, height: u32) -> SizedKey {
    SizedKey::new(0, width, height, ImageScalingAlgorithm::Auto)
  }

  /// Keeps a `side`×`side` buffer for `source`, `width × height × 4` bytes.
  fn keep_buffer(cache: &Cache, source: u64, side: u32) {
    let _ = cache.sized(Some(source), sized(side, side), || {
      Ok(Arc::new(ImageBuffer::new(side, side).unwrap()))
    });
  }

  /// A miss on a rayon worker whose same-key computation sits below it on the stack computes its
  /// own copy instead of waiting for itself.
  #[cfg(feature = "rayon")]
  #[test]
  fn a_worker_never_waits_on_a_key_below_it_on_its_stack() {
    let (done, finished) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
      let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
      let cache = Cache::default();

      pool.install(|| {
        let _ = cache.sized(Some(1), sized(2, 2), || {
          rayon::scope(|scope| scope.spawn(|_| keep_buffer(&cache, 1, 2)));
          Ok(Arc::new(ImageBuffer::new(2, 2).unwrap()))
        });
      });
      let _ = done.send(());
    });

    assert!(
      finished
        .recv_timeout(std::time::Duration::from_secs(10))
        .is_ok()
    );
  }

  /// A sheet large enough to compete with images for the pool.
  fn keep_sheet(cache: &Cache, seed: u64) -> Arc<StyleSheet> {
    let source = (0..128)
      .map(|i| format!(".s{seed}-{i} {{ color: red; padding: 4px }}"))
      .collect();
    cache.parse_stylesheet(vec![source])
  }

  /// Keeps a glyph mask of about `bytes` bytes, unique to `seed`.
  fn keep_mask(cache: &Cache, seed: u64, bytes: usize) {
    let placement = Placement {
      left: 0,
      top: 0,
      width: 1,
      height: 1,
    };

    cache.glyphs().glyph_mask(seed, || CoverageMask {
      alpha: vec![0; bytes - ENTRY_OVERHEAD],
      placement,
    });
  }

  /// What `cache` holds of the kinds no mode covers, such as stylesheets.
  fn other(cache: &Cache) -> CacheKindStats {
    cache.0.pool.kind_stats()[Kind::Other]
  }

  fn pool_weight(cache: &Cache) -> u64 {
    cache.0.pool.store.weight()
  }

  /// Whether `cache` still keeps the buffer [`keep_buffer`] kept for `source`.
  fn keeps_buffer(cache: &Cache, source: u64, side: u32) -> bool {
    cache
      .0
      .sized_images
      .get((source, sized(side, side)))
      .is_some()
  }

  #[test]
  fn decodes_and_reuses_on_hit() {
    let cache = Cache::default();
    let bytes = png_bytes();

    let first = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
    let second = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

    match (&first, &second) {
      (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(Arc::ptr_eq(x, y)),
      _ => panic!("expected encoded bitmaps"),
    }
  }

  #[test]
  fn an_uncached_decode_keeps_nothing() {
    let cache = Cache::default();
    let bytes = png_bytes();

    let a = cache.decode_image(&bytes, ImageCacheMode::None).unwrap();
    let b = cache.decode_image(&bytes, ImageCacheMode::None).unwrap();

    match (&a, &b) {
      (ImageSource::Bitmap(x), ImageSource::Bitmap(y)) => assert!(!Arc::ptr_eq(x, y)),
      _ => panic!("expected bitmaps"),
    }
  }

  /// A rasterizer that draws nothing, for tests of what the cache keeps.
  #[cfg(feature = "svg-raster")]
  struct BlankRasterizer;

  #[cfg(feature = "svg-raster")]
  impl SvgRasterizer for BlankRasterizer {
    fn rasterize(
      &self,
      _ops: &[SvgOp],
      _transform: Affine,
      width: u32,
      height: u32,
    ) -> Option<ImageBuffer> {
      ImageBuffer::new(width, height)
    }
  }

  /// The raster an SVG draws is kept in the cache of the render that draws it, not the one that
  /// decoded it.
  #[cfg(feature = "svg-raster")]
  #[test]
  fn an_svg_raster_is_kept_by_the_render_that_draws_it() {
    let decoding = Cache::default();
    let drawing = Cache::default();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"></svg>"#;
    let source = decoding.decode_image(svg, ImageCacheMode::Auto).unwrap();
    let raster = |cache: &Cache| {
      let host = RenderContext::builder()
        .fonts(Fonts::default().snapshot())
        .sizing(
          SizingContext::builder()
            .viewport(Viewport::new((4, 4)))
            .build(),
        )
        .cache(cache.clone())
        .build();

      let ImageSource::Svg(svg) = &source else {
        panic!("expected an svg");
      };
      let viewport = Size {
        width: 4.0,
        height: 4.0,
      };

      svg
        .rasterize_cached(
          SvgRaster::whole(viewport, 4, 4),
          ImageScalingAlgorithm::Auto,
          &host,
          &BlankRasterizer,
        )
        .unwrap()
    };

    assert!(Arc::ptr_eq(&raster(&drawing), &raster(&drawing)));
    assert!(!Arc::ptr_eq(&raster(&drawing), &raster(&Cache::default())));
  }

  #[cfg(feature = "svg-raster")]
  #[test]
  fn an_svg_raster_without_pixels_is_refused_before_the_rasterizer_runs() {
    let cache = Cache::default();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"></svg>"#;
    let ImageSource::Svg(source) = cache.decode_image(svg, ImageCacheMode::Auto).unwrap() else {
      panic!("expected an svg");
    };
    let host = RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((4, 4)))
          .build(),
      )
      .cache(cache.clone())
      .build();
    let viewport = Size {
      width: 4.0,
      height: 4.0,
    };
    let raster = source.rasterize_cached(
      SvgRaster::whole(viewport, 0, 4),
      ImageScalingAlgorithm::Auto,
      &host,
      &BlankRasterizer,
    );

    assert!(matches!(raster, Err(ImageError::InvalidPixmapSize)));
  }

  #[test]
  #[cfg(feature = "svg")]
  fn a_cached_svg_reports_its_styles_to_each_render() {
    let cache = Cache::default();
    let svg=br#"<svg width="10" height="10"><style>rect { unknown-sheet: 1 }</style><rect style="unknown-attr: 2"/></svg>"#;
    for _ in 0..2 {
      let (image, received) = Warnings::collect(|warnings| {
        cache.decode_image_with_warnings(svg, ImageCacheMode::Auto, None, warnings)
      });
      image.unwrap();
      assert_eq!(received.len(), 2);
      assert!(received[0].to_string().contains("unknown-attr"));
      assert!(received[1].to_string().contains("unknown-sheet"));
    }
  }

  /// The nested document is read when the outer one is laid out.
  #[test]
  #[cfg(feature = "svg")]
  fn a_kept_svg_layout_repeats_its_warnings_to_each_render() {
    let cache = Cache::default();
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><image width='4' height='4' href=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect style='unknown-nested: 1'/></svg>\"/></svg>";
    let Ok(ImageSource::Svg(source)) = cache.decode_image(svg.as_bytes(), ImageCacheMode::Auto)
    else {
      unreachable!("valid svg");
    };

    for _ in 0..3 {
      let ((), warnings) = Warnings::collect(|warnings| {
        let host = RenderContext::builder()
          .warnings(warnings.clone())
          .fonts(Fonts::default().snapshot())
          .sizing(
            SizingContext::builder()
              .viewport(Viewport::new((10, 10)))
              .build(),
          )
          .cache(cache.clone())
          .build();

        source.picture(
          &host,
          Size {
            width: 10.0,
            height: 10.0,
          },
        );
      });

      assert_eq!(warnings.len(), 1, "{warnings:?}");
      assert!(warnings[0].to_string().contains("unknown-nested"));
    }
  }

  #[test]
  fn a_stylesheet_counts_its_parse_warnings() {
    let cache = Cache::default();
    let css = "div { unknown: 1 }";
    cache.parse_stylesheet(vec![css.to_owned()]);
    assert!(
      other(&cache).current as usize >= css.len() * 3 + size_of::<Warning>() + "unknown".len()
    );
  }

  #[test]
  fn a_stylesheet_is_parsed_once() {
    let cache = Cache::default();
    let sources = vec![".a { color: red; }".to_string()];

    let first = cache.parse_stylesheet(sources.clone());
    let second = cache.parse_stylesheet(sources);

    assert!(Arc::ptr_eq(&first, &second));
  }

  #[test]
  fn an_image_is_encoded_once_for_its_pixels_and_variant() {
    let cache = Cache::default();
    let image = |pixel: u8| ImageBuffer::from_premultiplied_rgba(vec![pixel; 16], 2, 2).unwrap();
    let encode = |label: &'static str| move || Some((label, 1));

    assert_eq!(
      cache.encoded_image(&image(0), 0, encode("first")),
      Some("first")
    );
    assert_eq!(
      cache.encoded_image(&image(0), 0, || unreachable!()),
      Some("first")
    );
    assert_eq!(
      cache.encoded_image(&image(0), 1, encode("variant")),
      Some("variant")
    );
    assert_eq!(
      cache.encoded_image(&image(1), 0, encode("pixels")),
      Some("pixels")
    );
    assert_eq!(
      cache.encoded_image(&image(2), 0, || None::<(u8, usize)>),
      None
    );
  }

  /// Two variants that hash alike still encode apart, since a hit compares the variant itself.
  #[test]
  fn a_variant_hash_collision_encodes_anew() {
    #[derive(PartialEq, Eq)]
    struct Colliding(u8);

    impl Hash for Colliding {
      fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u8(0);
      }
    }

    let cache = Cache::default();
    let image = ImageBuffer::from_premultiplied_rgba(vec![0; 4], 1, 1).unwrap();

    assert_eq!(
      cache.encoded_image(&image, Colliding(1), || Some(("one", 1))),
      Some("one")
    );
    assert_eq!(
      cache.encoded_image(&image, Colliding(2), || Some(("two", 1))),
      Some("two")
    );
    assert_eq!(
      cache.encoded_image(&image, Colliding(1), || unreachable!()),
      Some("one")
    );
  }

  #[test]
  fn an_entry_can_fill_the_entire_budget() {
    let probe = Cache::default();

    keep_buffer(&probe, 1, 5000);

    let cache = CacheOptions::builder()
      .max_bytes(pool_weight(&probe))
      .build();

    keep_buffer(&cache, 1, 5000);

    assert!(keeps_buffer(&cache, 1, 5000));
  }

  #[test]
  fn pinned_and_leased_fonts_leave_the_budget_available_for_images() {
    let cache = CacheOptions::builder().max_bytes(2 << 20).build();
    let lease = cache.fonts().keep(1, 64 << 20);

    drop(cache.fonts().keep(2, 64 << 20));
    drop(cache.fonts().keep(3, 1 << 20));
    assert!(cache.fonts().pin(3, true));
    keep_buffer(&cache, 1, 700);

    assert!(keeps_buffer(&cache, 1, 700));
    assert!(cache.fonts().is_held(1));
    assert_eq!(cache.stats().fonts.current, 65 << 20);

    drop(lease);

    assert!(keeps_buffer(&cache, 1, 700));
    assert_eq!(cache.fonts().take_evicted(), [1, 2]);
    assert_eq!(cache.stats().fonts.current, 1 << 20);
  }

  #[test]
  fn a_zero_size_keeps_nothing() {
    let cache = CacheOptions::builder().max_bytes(0).build();
    let bytes = png_bytes();
    let sheet = || cache.parse_stylesheet(vec![".a { color: red }".to_owned()]);

    let a = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
    let b = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

    match (&a, &b) {
      (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(!Arc::ptr_eq(x, y)),
      _ => panic!("expected encoded bitmaps"),
    }
    assert!(!Arc::ptr_eq(&sheet(), &sheet()));
  }

  #[test]
  fn a_kind_of_mode_none_keeps_none_of_its_kind() {
    let cache = CacheOptions::builder().images(ImageCacheMode::None).build();
    let bytes = png_bytes();
    let sheet = || cache.parse_stylesheet(vec![".a { color: red }".to_owned()]);

    let a = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
    let b = cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();

    match (&a, &b) {
      (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(!Arc::ptr_eq(x, y)),
      _ => panic!("expected encoded bitmaps"),
    }
    assert!(Arc::ptr_eq(&sheet(), &sheet()));
  }

  #[test]
  fn eviction_stays_within_the_size() {
    let max_bytes = 4096;
    let cache = CacheOptions::builder().max_bytes(max_bytes).build();

    for source in 0..64 {
      keep_buffer(&cache, source, 16);
    }

    assert!(pool_weight(&cache) <= max_bytes);
  }

  #[test]
  fn kinds_share_the_pool() {
    let max_bytes = 4 << 20;
    let cache = CacheOptions::builder().max_bytes(max_bytes).build();
    let images_kept = || {
      (0..4)
        .filter(|&source| keeps_buffer(&cache, source, 512))
        .count()
    };

    for source in 0..4 {
      keep_buffer(&cache, source, 512);
    }
    assert!(pool_weight(&cache) > 3 << 20);

    for seed in 0..64 {
      keep_sheet(&cache, seed);
    }

    assert!(images_kept() < 4);
    assert!(Arc::ptr_eq(
      &keep_sheet(&cache, 63),
      &keep_sheet(&cache, 63)
    ));
    assert!(pool_weight(&cache) <= max_bytes);
  }

  #[test]
  fn stats_count_each_kind_apart() {
    let cache = CacheOptions::builder().max_bytes(1 << 20).build();
    let bytes = png_bytes();

    for _ in 0..2 {
      cache.decode_image(&bytes, ImageCacheMode::Auto).unwrap();
      keep_sheet(&cache, 0);
    }

    let stats = cache.stats();

    assert_eq!((stats.images.hits, stats.images.misses), (1, 1));
    let sheets = other(&cache);

    assert_eq!((sheets.hits, sheets.misses), (1, 1));
    assert_eq!(sheets.evictions, 0);
    assert!(sheets.current > 0);
    assert_eq!(stats.memory.current, stats.images.current + sheets.current);

    for source in 0..8 {
      keep_buffer(&cache, source, 256);
    }

    let stats = cache.stats();

    assert!(stats.images.evictions >= 4, "{}", stats.images.evictions);
    assert!(stats.memory.current <= 1 << 20);
    assert!(stats.memory.high >= stats.memory.current);
  }

  /// Sets the old process-wide glyph size, which every cache built after it in this process takes.
  #[test]
  fn the_old_glyph_setter_turns_glyphs_off_at_zero() {
    let keeps_glyphs = |cache: Cache| {
      keep_mask(&cache, 0, 4 << 10);
      cache.stats().glyphs.current > 0
    };

    #[allow(deprecated)]
    glyph_cache::set_glyph_cache_max_bytes(0);

    let off = keeps_glyphs(Cache::default());
    let kept = keeps_glyphs(CacheOptions::builder().glyphs(ImageCacheMode::Auto).build());

    #[allow(deprecated)]
    glyph_cache::set_glyph_cache_max_bytes(8 << 20);

    assert!(!off);
    assert!(kept);
    assert!(keeps_glyphs(Cache::default()));
  }

  #[test]
  fn a_shared_cache_is_one_cache() {
    let bytes = png_bytes();
    let first = Cache::shared()
      .decode_image(&bytes, ImageCacheMode::Auto)
      .unwrap();
    let second = Cache::shared()
      .decode_image(&bytes, ImageCacheMode::Auto)
      .unwrap();

    match (&first, &second) {
      (ImageSource::Encoded(x), ImageSource::Encoded(y)) => assert!(Arc::ptr_eq(x, y)),
      _ => panic!("expected encoded bitmaps"),
    }
  }
}

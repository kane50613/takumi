//! What renders keep for the renders after them, in one pool of bytes every kind of data shares.

use std::{
  any::{Any, TypeId},
  array,
  collections::VecDeque,
  convert::Infallible,
  hash::Hash,
  mem::{needs_drop, take},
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

#[cfg(feature = "png")]
use crate::resources::deflate::{PngDeflate, Search};
use crate::{
  content_key::{ContentHasher, ContentKey},
  diagnostics::{WarningKind, Warnings},
  layout::intercept::{InterceptCache, InterceptKey, Spans},
  resources::{
    glyph_cache::{self, CachedGlyph, GlyphCache, GlyphKey, GlyphKind},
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
use crate::{geometry::Size, resources::image::SvgPicture, style::HostReads};

/// What renders keep across renders: decoded images and the rasters drawn from them, parsed
/// stylesheets and Tailwind classes, glyphs and their masks, and
/// the font files a host holds. Only evictable entries share the budget. Clones share the same data.
#[derive(Clone)]
pub struct Cache(Arc<Caches>);

/// A bitmap's render cache, held for as long as the renderer owns it.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct WeakCache(std::sync::Weak<Caches>);

impl WeakCache {
  /// Restores access to the render cache if it is still alive.
  pub fn upgrade(&self) -> Option<Cache> {
    self.0.upgrade().map(Cache)
  }

  #[inline]
  pub fn take_bytes(&self, len: usize) -> Option<Vec<u8>> {
    REUSES.then(|| self.upgrade()?.take_bytes(len)).flatten()
  }
}

struct Caches {
  pool: Arc<Pool>,
  glyphs: GlyphCache,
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
      glyphs: GlyphCache::new(Arc::clone(&pool)),
      fonts: HeldFonts::new(Arc::clone(&pool)),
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
  #[doc(hidden)]
  pub const REUSES: bool = REUSES;

  #[inline]
  #[doc(hidden)]
  pub fn take_bytes(&self, len: usize) -> Option<Vec<u8>> {
    REUSES
      .then(|| self.0.pool.reserve.as_ref()?.take_bytes(len))
      .flatten()
  }

  #[inline]
  #[doc(hidden)]
  pub fn put_bytes(&self, buf: Vec<u8>) {
    if REUSES && let Some(r) = &self.0.pool.reserve {
      r.put_bytes(buf);
      self.0.pool.kept_one();
    }
  }

  /// Borrows the lifetime of this cache without keeping its pool alive.
  #[doc(hidden)]
  pub fn downgrade(&self) -> WeakCache {
    WeakCache(Arc::downgrade(&self.0))
  }

  #[cfg(feature = "png")]
  pub(crate) fn keeps_png_segments(&self) -> bool {
    self.0.pool.kept(Kind::Images) && self.0.pool.max_bytes() != 0
  }

  #[cfg(feature = "png")]
  pub(crate) fn png_segment_pool(&self) -> &Pool {
    &self.0.pool
  }

  /// The cache every render without one of its own shares, with the default size.
  pub fn shared() -> Self {
    static SHARED: LazyLock<Cache> = LazyLock::new(Cache::default);

    SHARED.clone()
  }

  /// A drawing can retain one canvas of sampled SVG images, even when the host
  /// keeps nothing between renders.
  #[cfg(feature = "svg-raster")]
  pub fn for_svg() -> Self {
    CacheOptions::builder()
      .max_bytes(
        4 * crate::resources::image::MAX_RASTER_PIXELS
          + ENTRY_OVERHEAD as u64
          + size_of::<ImageBuffer>() as u64
          + ARC_COUNTS as u64,
      )
      .build()
  }

  /// The sampled pixels of one embedded bitmap. Failure also lasts for this drawing.
  #[cfg(feature = "svg-raster")]
  pub fn svg_bitmap(
    &self,
    key: ContentKey,
    sampled: Option<Size<u32>>,
    mut decode: impl FnMut() -> Option<ImageBuffer>,
    charge: impl FnOnce() -> Option<()>,
    sample: impl FnOnce(ImageBuffer) -> Option<ImageBuffer>,
  ) -> Option<Arc<ImageBuffer>> {
    // Invalid bytes cost only the read. Keep validity across sizes, even for a draw
    // that rounds to zero pixels, without keeping the full decode.
    let mut first = None;
    let valid = self
      .0
      .pool
      .get_or_insert_with(key, || {
        first = decode();
        Ok::<_, Infallible>(first.is_some())
      })
      .unwrap_or_else(|never| match never {});
    if !valid {
      return None;
    }
    charge()?;
    let size = sampled?;

    self
      .0
      .pool
      .get_or_insert_with((key, (size.width, size.height)), || {
        Ok::<_, Infallible>(first.or_else(decode).and_then(sample).map(Arc::new))
      })
      .unwrap_or_else(|never| match never {})
  }

  /// What the cache holds and how its lookups went since it was built.
  pub fn stats(&self) -> CacheStats {
    self.0.pool.stats()
  }

  /// The decode limits of this cache.
  pub(crate) fn image_limits(&self) -> ImageLimits {
    self.0.pool.options.image_limits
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
      warnings.push_once(("decode", src, ContentKey::of(bytes)), || {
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
    let key = ContentKey::of(bytes);
    let source = if matches!(mode, ImageCacheMode::None) {
      self.0.pool.get(key)
    } else {
      Some(self.0.pool.get_or_insert_with(key, || {
        ImageSource::read(bytes, self.image_limits(), Some(key), || Some(key))
      })?)
    };

    match source {
      Some(source) if source.is_read_from(bytes) => Ok(source),
      _ => ImageSource::read(bytes, self.image_limits(), None, || None),
    }
  }

  /// The stylesheet `sources` parse to, parsed once across renders that send the same CSS.
  pub fn parse_stylesheet(&self, sources: Vec<String>) -> Arc<StyleSheet> {
    let sheet = self.stylesheet(sources);

    sheet.log_warnings();
    sheet
  }

  /// [`Self::parse_stylesheet`] without logging, since a render gives the sheet's warnings.
  #[doc(hidden)]
  pub fn stylesheet(&self, sources: Vec<String>) -> Arc<StyleSheet> {
    let mut hasher = ContentHasher::new();

    for source in &sources {
      hasher.update(source.as_bytes());
      hasher.update(&(source.len() as u64).to_le_bytes());
    }

    self
      .0
      .pool
      .get_or_insert_with(hasher.key(), || {
        Ok::<_, Infallible>(Arc::new(
          StyleSheet::parse_with_mode(sources, true).unwrap_or_default(),
        ))
      })
      .unwrap_or_else(|never| match never {})
  }

  /// The picture kept under `key`, `lay_out` once across concurrent misses.
  #[cfg(feature = "svg")]
  pub(crate) fn picture(
    &self,
    key: ContentKey,
    lay_out: impl FnOnce() -> SvgPicture,
  ) -> Arc<SvgPicture> {
    self
      .0
      .pool
      .get_or_insert_with(key, || Ok::<_, Infallible>(Arc::new(lay_out())))
      .unwrap_or_else(|never| match never {})
  }

  /// What the layout of the SVG source `source` at `viewport` read from its host, once one said,
  /// for the content of an `svg` element when `svg_element`.
  #[cfg(feature = "svg")]
  pub(crate) fn host_reads(
    &self,
    source: ContentKey,
    viewport: Size<f32>,
    svg_element: bool,
  ) -> Option<HostReads> {
    self
      .0
      .pool
      .get(host_reads_key(source, viewport, svg_element))
  }

  /// Keeps what the layout of the SVG source `source` at `viewport` read from its host, for the
  /// content of an `svg` element when `svg_element`.
  #[cfg(feature = "svg")]
  pub(crate) fn keep_host_reads(
    &self,
    source: ContentKey,
    viewport: Size<f32>,
    svg_element: bool,
    reads: HostReads,
  ) {
    self
      .0
      .pool
      .insert(host_reads_key(source, viewport, svg_element), reads);
  }

  /// The glyphs and masks the cache keeps.
  #[doc(hidden)]
  pub fn glyphs(&self) -> &GlyphCache {
    &self.0.glyphs
  }

  pub(crate) fn tailwind(&self) -> &TailwindCache {
    &self.0.pool
  }

  pub(crate) fn intercepts(&self) -> &InterceptCache {
    &self.0.pool
  }

  /// The font files a host holds, such as the fonts a binding registers.
  #[doc(hidden)]
  pub fn fonts(&self) -> &HeldFonts {
    &self.0.fonts
  }

  /// The buffer an image with the cache key `source` draws at a size, `compute`d once across
  /// concurrent misses. A source with no key computes on every call.
  #[cfg(any(feature = "svg-raster", all(test, feature = "png")))]
  pub(crate) fn sized(
    &self,
    source: Option<ContentKey>,
    sized: SizedKey,
    compute: impl FnOnce() -> Result<Arc<ImageBuffer>, ImageError>,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    let Some(source) = source else {
      return compute();
    };

    self.0.pool.get_or_insert_with((source, sized), compute)
  }

  /// Only codecs, orientation and resampling run here. They never enter the cache or
  /// dispatch work to rayon, so even a worker can wait for the thread filling this key.
  pub(crate) fn decoded(
    &self,
    source: Option<ContentKey>,
    sized: SizedKey,
    decode: impl FnOnce() -> Result<Arc<ImageBuffer>, ImageError>,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    let Some(source) = source else {
      return decode();
    };
    let key = (source, sized);

    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    return self.0.pool.get_or_insert_with(key, decode);

    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    self.0.pool.decode_once(key, decode)
  }

  /// What a backend encodes from `image` under `variant`, anything else the encoding depends on,
  /// such as the stream a PDF embeds it as. It is `encode`d once across concurrent misses. A failed
  /// encoding is not kept.
  pub fn encoded_image<V, T>(
    &self,
    image: &ImageBuffer,
    variant: V,
    encode: impl FnOnce() -> Option<T>,
  ) -> Option<T>
  where
    V: Hash + Eq + HeapSize + Send + Sync + 'static,
    T: Clone + HeapSize + Send + Sync + 'static,
  {
    self.encoded_image_by_key(|| image.content_key(), variant, encode)
  }

  /// [`Self::encoded_image`] keyed by any image content key.
  #[doc(hidden)]
  pub fn encoded_image_by_key<V, T>(
    &self,
    content_key: impl FnOnce() -> ContentKey,
    variant: V,
    encode: impl FnOnce() -> Option<T>,
  ) -> Option<T>
  where
    V: Hash + Eq + HeapSize + Send + Sync + 'static,
    T: Clone + HeapSize + Send + Sync + 'static,
  {
    if !self.0.pool.kept(Kind::Images) {
      return encode();
    }
    let key = (
      TypeId::of::<(V, T)>(),
      ContentKey::of_value(&(content_key(), &variant)),
    );
    let mut variant = Some(variant);
    let mut encode = Some(encode);
    let encoded = self
      .0
      .pool
      .get_or_insert_with(key, || {
        let encode = encode.take().ok_or(())?;
        let value = encode().ok_or(())?;

        Ok::<_, ()>(EncodedImage::new((variant.take(), value)))
      })
      .ok()?;
    let (kept_variant, value) = encoded.value.downcast_ref::<(Option<V>, T)>()?;

    // The key holds the variant only by its hash, so a hit under another variant encodes anew.
    if variant.is_none() || *kept_variant == variant {
      return Some(value.clone());
    }

    encode.take()?()
  }
}

/// What a backend encoded from an image and the variant it was encoded under, as
/// [`Cache::encoded_image`] keeps it.
#[derive(Clone)]
pub(crate) struct EncodedImage {
  value: Arc<dyn Any + Send + Sync>,
  /// What `value` holds, found while its type is known.
  bytes: usize,
}

impl EncodedImage {
  fn new<V, T>(kept: (Option<V>, T)) -> Self
  where
    V: HeapSize + Send + Sync + 'static,
    T: HeapSize + Send + Sync + 'static,
  {
    let kept = Arc::new(kept);

    Self {
      bytes: kept.heap_bytes(),
      value: kept,
    }
  }
}

impl HeapSize for EncodedImage {
  fn heap_bytes(&self) -> usize {
    self.bytes
  }
}

/// The types a backend encoded an image into and keyed it by, and the key of the image's
/// [`ImageBuffer::content_key`] with the encoding's variant.
type EncodedImageKey = (TypeId, ContentKey);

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
  /// SVG pictures, stylesheets, Tailwind classes, and decoration intercepts,
  /// which are always kept.
  Other,
}

const KINDS: usize = Kind::Other as usize + 1;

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

// musl returns large freed blocks to the kernel on every free; glibc adapts its mmap threshold.
const REUSES: bool = cfg!(target_env = "musl");
const KEPT_BUFFERS: usize = 11 << 20;
const KEPT_DEFLATES: usize = 5 << 20;
const RESERVE_BYTES: u64 = (KEPT_BUFFERS + KEPT_DEFLATES) as u64;
/// Smaller buffers come back from the allocator fast enough.
const SMALLEST_KEPT: usize = 64 << 10;

#[derive(Default)]
struct Reserve {
  bytes: Mutex<(VecDeque<Vec<u8>>, usize)>,
  #[cfg(feature = "png")]
  deflates: Mutex<(Vec<(PngDeflate, usize)>, usize)>,
}

impl Reserve {
  fn bytes(&self) -> u64 {
    let bytes = self.bytes.lock().map_or(0, |b| b.1);
    #[cfg(feature = "png")]
    let deflates = self.deflates.lock().map_or(0, |d| d.1);
    #[cfg(not(feature = "png"))]
    let deflates = 0;
    (bytes + deflates) as u64
  }

  fn take_bytes(&self, len: usize) -> Option<Vec<u8>> {
    let fit = |v: &Vec<u8>| v.capacity() >= len && v.capacity() / 2 <= len;
    let mut b = (len >= SMALLEST_KEPT).then(|| self.bytes.lock().ok())??;
    let buf = b.0.iter().rposition(fit).and_then(|i| b.0.remove(i))?;
    b.1 -= buf.capacity();
    Some(buf)
  }

  fn put_bytes(&self, mut buf: Vec<u8>) {
    buf.clear();
    let cap = buf.capacity();
    let mut evicted = Vec::new();
    if (SMALLEST_KEPT..=KEPT_BUFFERS).contains(&cap)
      && let Ok(mut b) = self.bytes.lock()
    {
      while b.1 + cap > KEPT_BUFFERS
        && let Some(old) = b.0.pop_front()
      {
        b.1 -= old.capacity();
        evicted.push(old);
      }
      b.1 += cap;
      b.0.push_back(buf);
    }
  }

  #[cfg(feature = "png")]
  fn take_deflate(&self, search: Search) -> Option<PngDeflate> {
    let mut d = self.deflates.lock().ok()?;
    let (mut deflate, cost) = d.0.pop()?;
    d.1 -= cost;
    deflate.search = search;
    Some(deflate)
  }

  #[cfg(feature = "png")]
  fn put_deflate(&self, deflate: PngDeflate) {
    if let Some(cost) = deflate.reusable_bytes()
      && let Ok(mut d) = self.deflates.lock()
      && d.0.len() < 6
      && d.1 + cost <= KEPT_DEFLATES
    {
      d.1 += cost;
      d.0.push((deflate, cost));
    }
  }
}

/// The bytes every kind shares, in one store keyed by kind.
pub(crate) struct Pool {
  store: PoolStore,
  options: CacheOptions,
  /// The bytes of the fonts in use, which are not in the store and count toward no limit.
  held_fonts: AtomicU64,
  /// The most bytes the pool and the fonts in use took after either grew.
  high: AtomicU64,
  lifecycle: PoolLifecycle,
  trial: Mutex<Trial>,
  reserve: Option<Reserve>,
}

/// The images no later render has drawn yet, oldest first, and the bytes they take. They share
/// [`TRIAL_SHARE`] of the pool, so a stream of images that never return does not fill it.
#[derive(Default)]
struct Trial {
  entries: VecDeque<(PoolKey, u64)>,
  bytes: u64,
}

/// The part of the pool that images on trial may take, as a divisor of its limit.
const TRIAL_SHARE: u64 = 8;

/// The smallest image worth a place on trial.
const TRIAL_BYTES: u64 = 64 << 10;

impl Trial {
  fn take(&mut self, key: &PoolKey) {
    let index = self.entries.iter().position(|(kept, _)| kept == key);

    if let Some((_, bytes)) = index.and_then(|index| self.entries.remove(index)) {
      self.bytes -= bytes;
    }
  }
}

impl Pool {
  fn new(options: CacheOptions) -> Self {
    let reserve =
      (REUSES && options.max_bytes >= CacheOptions::DEFAULT_MAX_BYTES).then(Reserve::default);
    let limit = options.max_bytes - if reserve.is_some() { RESERVE_BYTES } else { 0 };
    let lifecycle = PoolLifecycle::default();

    Self {
      store: store(limit, &lifecycle),
      options,
      held_fonts: AtomicU64::new(0),
      high: AtomicU64::new(0),
      lifecycle,
      trial: Mutex::default(),
      reserve,
    }
  }

  #[cfg(feature = "png")]
  pub(crate) fn take_deflate(&self, search: Search) -> Option<PngDeflate> {
    REUSES
      .then(|| self.reserve.as_ref()?.take_deflate(search))
      .flatten()
  }

  #[cfg(feature = "png")]
  pub(crate) fn put_deflate(&self, deflate: PngDeflate) {
    if REUSES && let Some(r) = &self.reserve {
      r.put_deflate(deflate);
      self.kept_one();
    }
  }

  pub(crate) fn reserve_bytes(&self) -> u64 {
    self.reserve.as_ref().map_or(0, Reserve::bytes)
  }

  #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
  fn decode_once(
    &self,
    key: (ContentKey, SizedKey),
    decode: impl FnOnce() -> Result<Arc<ImageBuffer>, ImageError>,
  ) -> Result<Arc<ImageBuffer>, ImageError> {
    if let Some(image) = self.get::<Arc<ImageBuffer>>(key) {
      return Ok(image);
    }

    // A placeholder publishes to its waiters even when the store declines the entry.
    // Errors and uncached decodes last only for those waiters.
    let pool_key = PoolKey::SizedImage(key);

    match self.store.get_value_or_guard(&pool_key, None) {
      GuardResult::Value(entry) => match entry.value {
        PoolEntry::SizedImage(image) => {
          self.pass(&pool_key);
          Ok(image)
        }
        PoolEntry::Transient(result) => result.map_err(|error| error.duplicate()),
        _ => decode(),
      },
      GuardResult::Guard(guard) => {
        let result = decode();
        let entry = match &result {
          Ok(image) if self.kept(Kind::Images) => Weighed::entry(&key, Arc::clone(image)),
          _ => Weighed {
            value: PoolEntry::Transient(
              result
                .as_ref()
                .map(Arc::clone)
                .map_err(|error| Arc::new(error.duplicate())),
            ),
            bytes: 0,
          },
        };

        let bytes = entry.bytes;
        let _ = guard.insert(entry);

        self.kept_one();
        self.try_out(pool_key, bytes);
        result
      }
      GuardResult::Timeout => decode(),
    }
  }

  /// Records the bytes held after an entry was kept.
  fn kept_one(&self) {
    let held = self.store.weight() + self.held_fonts.load(Ordering::Relaxed) + self.reserve_bytes();

    self.high.fetch_max(held, Ordering::Relaxed);
  }

  fn stats(&self) -> CacheStats {
    let kinds = self.kind_stats();
    let current = kinds.iter().map(|kind| kind.current).sum::<u64>() + self.reserve_bytes();

    CacheStats {
      memory: CacheMemoryStats {
        current,
        high: self.high.fetch_max(current, Ordering::Relaxed).max(current),
      },
      images: kinds[Kind::Images as usize],
      glyphs: kinds[Kind::Glyphs as usize],
      fonts: kinds[Kind::Fonts as usize],
    }
  }

  /// What each kind holds and how its lookups went.
  fn kind_stats(&self) -> [CacheKindStats; KINDS] {
    let mut held = [0; KINDS];
    held[Kind::Fonts as usize] = self.held_fonts.load(Ordering::Relaxed);
    for (key, entry) in self.store.iter() {
      held[key.kind() as usize] += ByBytes.weight(&key, &entry);
    }
    array::from_fn(|index| self.lifecycle.counts[index].stats(held[index]))
  }

  fn kept(&self, kind: Kind) -> bool {
    let mode = match kind {
      Kind::Images => self.options.images,
      Kind::Glyphs => self.options.glyphs,
      Kind::Fonts => self.options.fonts,
      Kind::Other => return true,
    };
    mode == ImageCacheMode::Auto
  }

  fn counts(&self, kind: Kind) -> &KindCounts {
    &self.lifecycle.counts[kind as usize]
  }

  pub(crate) fn max_bytes(&self) -> u64 {
    self.options.max_bytes
  }

  /// The value kept under `key`.
  pub(crate) fn get<V: Kept>(&self, key: V::Key) -> Option<V> {
    if !self.kept(V::KIND) {
      return None;
    }

    let key = V::pool_key(key);
    let value = self
      .store
      .get(&key)
      .and_then(|entry| V::from_entry(entry.value));

    self.counts(V::KIND).looked_up(value.is_some());
    if matches!(V::KIND, Kind::Images) && value.is_some() {
      self.pass(&key);
    }

    value
  }

  /// Keeps `value` under `key`.
  pub(crate) fn insert<V: Kept>(&self, key: V::Key, value: V) {
    if !self.kept(V::KIND) {
      return;
    }

    let entry = Weighed::entry(&key, value);
    let bytes = entry.bytes;
    let key = V::pool_key(key);
    let image = matches!(V::KIND, Kind::Images).then(|| key.clone());

    self.store.insert(key, entry);
    self.kept_one();
    if let Some(key) = image {
      self.try_out(key, bytes);
    }
  }

  /// Ends the trial of the image under `key`, which another render drew.
  fn pass(&self, key: &PoolKey) {
    self.trial().take(key);
  }

  /// Puts a new image on trial, and drops the oldest ones past the trial's share, which leave a
  /// marker. An image whose marker is still there has returned and needs no trial.
  fn try_out(&self, key: PoolKey, bytes: usize) {
    let bytes = bytes as u64;

    if bytes < TRIAL_BYTES {
      return;
    }
    let marker = |key: &PoolKey| ContentKey::of_value(key);

    if self.store.remove(&PoolKey::Seen(marker(&key))).is_some() {
      return;
    }
    let mut trial = self.trial();
    let mut dropped = Vec::new();

    trial.take(&key);
    trial.entries.push_back((key, bytes));
    trial.bytes += bytes;
    while trial.bytes > self.max_bytes() / TRIAL_SHARE
      && trial.entries.len() > 1
      && let Some((key, bytes)) = trial.entries.pop_front()
    {
      trial.bytes -= bytes;
      dropped.push(key);
    }
    drop(trial);

    for key in dropped {
      if self.store.remove(&key).is_some() {
        self.insert(marker(&key), Seen);
        self.lifecycle.evicted(&key);
      }
    }
  }

  fn trial(&self) -> MutexGuard<'_, Trial> {
    self.trial.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Keeps the sample marker so a repeat can check the full content key.
  #[cfg(feature = "png")]
  #[inline(never)]
  pub(crate) fn saw_sample(&self, key: ContentKey) -> bool {
    if self.store.get(&PoolKey::Seen(key)).is_some() {
      return true;
    }
    self.insert(key, Seen);
    false
  }

  /// Remembers a first sight and consumes its marker on the second.
  #[cfg(feature = "png")]
  #[inline(never)]
  pub(crate) fn seen(&self, key: ContentKey) -> bool {
    if self.store.remove(&PoolKey::Seen(key)).is_some() {
      return true;
    }
    self.insert(key, Seen);
    false
  }

  /// The value kept under `key`, `compute`d once across concurrent misses and kept unless it fails.
  pub(crate) fn get_or_insert_with<V: Kept, E>(
    &self,
    key: V::Key,
    compute: impl FnOnce() -> Result<V, E>,
  ) -> Result<V, E> {
    if !self.kept(V::KIND) {
      return compute();
    }

    let key_bytes = key.heap_bytes();
    let pool_key = V::pool_key(key);
    let image = matches!(V::KIND, Kind::Images).then(|| pool_key.clone());
    // A wasm module without threads has no concurrent miss to wait on, so it skips quick_cache's
    // placeholder and the thread parking that comes with it.
    #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
    let found = self.store.get(&pool_key).ok_or(pool_key);
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    let found = match self.store.get_value_or_guard(&pool_key, guard_wait()) {
      GuardResult::Value(entry) => Ok(entry),
      GuardResult::Guard(guard) => Err(guard),
      GuardResult::Timeout => return compute(),
    };

    self.counts(V::KIND).looked_up(found.is_ok());

    match found {
      Ok(entry) => match V::from_entry(entry.value) {
        Some(value) => {
          if let Some(key) = &image {
            self.pass(key);
          }
          Ok(value)
        }
        None => compute(),
      },
      Err(slot) => {
        let value = compute()?;
        let entry = Weighed::entry_beside(key_bytes, value.clone());
        let bytes = entry.bytes;

        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        self.store.insert(slot, entry);
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        let _ = slot.insert(entry);

        self.kept_one();
        if let Some(key) = image {
          self.try_out(key, bytes);
        }
        Ok(value)
      }
    }
  }
}

impl Pool {
  pub(crate) fn has_idle(&self, id: ContentKey) -> bool {
    self.store.peek(&PoolKey::Font(id)).is_some()
  }

  pub(crate) fn looked_up(&self, found: bool) {
    self.counts(Kind::Fonts).looked_up(found);
  }

  /// Counts a font of `bytes` as in use, outside what the pool may evict.
  pub(crate) fn hold(&self, bytes: usize) {
    self.held_fonts.fetch_add(bytes as u64, Ordering::Relaxed);
    self.kept_one();
  }

  /// Stops counting a font of `bytes` as in use.
  pub(crate) fn release(&self, bytes: usize) {
    self.held_fonts.fetch_sub(bytes as u64, Ordering::Relaxed);
  }

  /// Takes the font `id` names out of the pool, returning its bytes.
  pub(crate) fn take(&self, id: ContentKey) -> Option<usize> {
    let (_, entry) = self.store.remove(&PoolKey::Font(id))?;

    Some(entry.bytes)
  }

  /// Keeps the font `id` names, no longer in use, as long as the pool has room for it.
  pub(crate) fn keep_idle(&self, id: ContentKey, bytes: usize) {
    if self.kept(Kind::Fonts) {
      self.insert(id, IdleFont { bytes });
    } else {
      self.lifecycle.evicted(&PoolKey::Font(id));
    }
  }

  /// The ids of the fonts evicted since the last call.
  pub(crate) fn take_evicted(&self) -> Vec<ContentKey> {
    self.lifecycle.evicted_fonts.take()
  }
}

/// Counts the entries each kind loses to eviction, records the fonts evicted, and releases entries
/// as `quick_cache`'s default lifecycle does.
#[derive(Clone, Default)]
struct PoolLifecycle {
  counts: Arc<[KindCounts; KINDS]>,
  evicted_fonts: Arc<EvictedFonts>,
  release: DefaultLifecycle<PoolKey, Weighed<PoolEntry>>,
}

/// The ids of the fonts evicted since [`HeldFonts::take_evicted`] last took them, which evictions
/// on any thread push and the host takes.
#[derive(Default)]
struct EvictedFonts {
  /// Whether `ids` holds any, so a host that finds none, as on most calls, takes no lock.
  any: AtomicBool,
  ids: Mutex<Vec<ContentKey>>,
}

impl EvictedFonts {
  fn lock(&self) -> MutexGuard<'_, Vec<ContentKey>> {
    self.ids.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn push(&self, id: ContentKey) {
    let mut ids = self.lock();

    ids.push(id);
    self.any.store(true, Ordering::Release);
  }

  fn take(&self) -> Vec<ContentKey> {
    if !self.any.load(Ordering::Acquire) {
      return Vec::new();
    }

    let mut ids = self.lock();

    self.any.store(false, Ordering::Relaxed);
    take(&mut *ids)
  }
}

impl PoolLifecycle {
  fn evicted(&self, key: &PoolKey) {
    self.counts[key.kind() as usize]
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
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    if matches!(entry.value, PoolEntry::Transient(_)) {
      return;
    }
    self.evicted(&key);
    self.release.on_evict(state, key, entry);
  }
}

/// A store holding at most `max_bytes`, with the pool's `lifecycle`.
fn store(max_bytes: u64, lifecycle: &PoolLifecycle) -> PoolStore {
  // A transient result must exceed every shard's capacity, even for an unlimited
  // cache. Leave room for the sum of two resident weights during admission.
  let max_bytes = max_bytes.min(u64::MAX / 2);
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
pub(crate) trait Kept: Clone + HeapSize {
  /// What finds a value of this kind.
  type Key: HeapSize;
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
      #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
      Transient(Result<Arc<ImageBuffer>, Arc<ImageError>>),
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

#[derive(Clone, Copy)]
pub(crate) struct Seen;

kinds! {
  Image(ContentKey) => ImageSource, Images;
  SizedImage((ContentKey, SizedKey)) => Arc<ImageBuffer>, Images;
  EncodedImage(EncodedImageKey) => EncodedImage, Images;
  #[cfg(feature = "svg-raster")]
  SvgValidity(ContentKey) => bool, Images;
  #[cfg(feature = "svg-raster")]
  SvgBitmap((ContentKey, (u32, u32))) => Option<Arc<ImageBuffer>>, Images;
  #[cfg(feature = "svg")]
  Picture(ContentKey) => Arc<SvgPicture>, Other;
  #[cfg(feature = "svg")]
  HostReads(HostReadsKey) => HostReads, Other;
  Stylesheet(ContentKey) => Arc<StyleSheet>, Other;
  Tailwind(ContentKey) => CompiledClasses, Other;
  Glyph(GlyphKey) => CachedGlyph, Glyphs;
  Intercept(InterceptKey) => Spans, Other;
  Font(ContentKey) => IdleFont, Fonts;
  Seen(ContentKey) => Seen, Other;
  PngSegment(ContentKey) => Arc<crate::resources::deflate::Segment>, Images;
}

/// An SVG source, the bits of the width and height of a viewport it is laid out at, and whether it
/// is the content of an `svg` element, which passes the host's `color` in.
#[cfg(feature = "svg")]
type HostReadsKey = (ContentKey, u32, u32, bool);

#[cfg(feature = "svg")]
fn host_reads_key(source: ContentKey, viewport: Size<f32>, svg_element: bool) -> HostReadsKey {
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
  /// The frame of an animation, `0` for a still image.
  frame: usize,
  width: u32,
  height: u32,
  algorithm: u8,
}

impl SizedKey {
  pub(crate) fn new(
    frame: usize,
    width: u32,
    height: u32,
    algorithm: ImageScalingAlgorithm,
  ) -> Self {
    Self {
      frame,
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

/// The bytes a value owns on the heap, which a [`Cache`] weighs every entry it keeps by. What
/// others share, such as a registered font, is left to its owner.
pub trait HeapSize {
  /// The bytes the value owns on the heap, not counting those of the value itself.
  fn heap_bytes(&self) -> usize;
}

/// Types that own nothing on the heap, which each one having nothing to drop proves.
macro_rules! no_heap {
  ($($type:ty),* $(,)?) => {
    $(
      impl HeapSize for $type {
        fn heap_bytes(&self) -> usize {
          const { assert!(!needs_drop::<$type>()) };
          0
        }
      }
    )*
  };
}

no_heap!(
  Seen,
  bool,
  u8,
  u32,
  u64,
  usize,
  ContentKey,
  &'static str,
  SizedKey,
  EncodedImageKey,
  GlyphKind,
  InterceptKey,
);
#[cfg(feature = "svg")]
no_heap!(HostReadsKey, HostReads);

impl<T: HeapSize> HeapSize for Arc<T> {
  fn heap_bytes(&self) -> usize {
    ARC_COUNTS + size_of::<T>() + T::heap_bytes(self)
  }
}

impl HeapSize for Arc<[u8]> {
  fn heap_bytes(&self) -> usize {
    ARC_COUNTS + self.len()
  }
}

impl HeapSize for Arc<str> {
  fn heap_bytes(&self) -> usize {
    ARC_COUNTS + self.len()
  }
}

impl<T: HeapSize> HeapSize for Option<T> {
  fn heap_bytes(&self) -> usize {
    self.as_ref().map_or(0, T::heap_bytes)
  }
}

impl<T: HeapSize> HeapSize for Vec<T> {
  fn heap_bytes(&self) -> usize {
    let owned = if needs_drop::<T>() {
      self.iter().map(T::heap_bytes).sum()
    } else {
      0
    };

    self.allocated_bytes() + owned
  }
}

impl<T: HeapSize, U: HeapSize> HeapSize for (T, U) {
  fn heap_bytes(&self) -> usize {
    self.0.heap_bytes() + self.1.heap_bytes()
  }
}

/// The strong and weak counts in front of what an [`Arc`] holds.
pub(crate) const ARC_COUNTS: usize = 2 * size_of::<usize>();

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
/// reference count, and the index the hash table keeps. Both double as they grow, so each
/// entry pays for a spare slot too.
const ENTRY_OVERHEAD: usize =
  2 * (size_of::<(PoolKey, Weighed<PoolEntry>, [u32; 2], u16, u8)>() + size_of::<u32>());

/// A cached value and its approximate retained size in bytes.
#[derive(Clone)]
pub(crate) struct Weighed<T> {
  value: T,
  bytes: usize,
}

impl Weighed<PoolEntry> {
  /// `value` as an entry under `key`, with what both own.
  fn entry<V: Kept>(key: &V::Key, value: V) -> Self {
    Self::entry_beside(key.heap_bytes(), value)
  }

  /// `value` as an entry under a key that owns `key_bytes`.
  fn entry_beside<V: Kept>(key_bytes: usize, value: V) -> Self {
    // A font weighs exactly the file bytes the host holds.
    let overhead = if V::KIND == Kind::Fonts {
      0
    } else {
      ENTRY_OVERHEAD
    };
    let bytes = value
      .heap_bytes()
      .saturating_add(key_bytes)
      .saturating_add(overhead);

    Self {
      value: value.into_entry(),
      bytes,
    }
  }
}

#[derive(Clone)]
struct ByBytes;

impl Weighter<PoolKey, Weighed<PoolEntry>> for ByBytes {
  fn weight(&self, _key: &PoolKey, entry: &Weighed<PoolEntry>) -> u64 {
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    if matches!(entry.value, PoolEntry::Transient(_)) {
      return u64::MAX;
    }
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
mod tests;

//! The font files a host holds in a [`Cache`](crate::Cache), by the id of their decoded bytes, and
//! the leases that keep the ones a render uses from eviction. A leased or pinned font is the host's
//! own, so it stays out of the pool and its bytes count toward no limit. Once nothing holds it, the
//! pool keeps it like anything else.

use std::{
  collections::hash_map::{Entry, OccupiedEntry},
  sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rustc_hash::FxHashMap;

use crate::resources::cache::KindStore;

/// The font files a host holds, each evicted on its own once no lease or pin keeps it. The cache
/// never touches a registry. The host takes what was evicted with [`Self::take_evicted`] and
/// unregisters it.
#[derive(Clone)]
pub struct HeldFonts {
  held: Arc<Mutex<HeldById>>,
  idle: KindStore<IdleFont>,
}

type HeldById = FxHashMap<u64, HeldFont>;

/// A font file a lease or a pin holds.
struct HeldFont {
  bytes: usize,
  /// One for this entry and one for each lease, which also tells the entry from a later one for the
  /// same bytes.
  leases: Arc<()>,
  pinned: bool,
}

/// A font file nothing holds, which the pool may evict.
#[derive(Clone)]
pub(crate) struct IdleFont;

/// Keeps one held font from eviction until it drops.
pub struct FontLease {
  id: u64,
  /// Taken only when the lease drops.
  lease: Option<Arc<()>>,
  fonts: HeldFonts,
}

impl Drop for FontLease {
  fn drop(&mut self) {
    let mut held = self.fonts.lock();
    let lease = self.lease.take();

    if let (Entry::Occupied(font), Some(lease)) = (held.entry(self.id), lease)
      && Arc::ptr_eq(&font.get().leases, &lease)
    {
      drop(lease);
      self.fonts.settle(font);
    }
  }
}

impl HeldFonts {
  pub(crate) fn new(idle: KindStore<IdleFont>) -> Self {
    Self {
      held: Arc::default(),
      idle,
    }
  }

  fn lock(&self) -> MutexGuard<'_, HeldById> {
    self.held.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// The font `id` names, out of the pool for a lease or pin to hold; none once it was evicted.
  fn hold<'h>(&self, held: &'h mut HeldById, id: u64) -> Option<&'h mut HeldFont> {
    match held.entry(id) {
      Entry::Occupied(font) => Some(font.into_mut()),
      Entry::Vacant(slot) => {
        let bytes = self.idle.take(id)?;

        Some(slot.insert(self.held_font(bytes)))
      }
    }
  }

  fn held_font(&self, bytes: usize) -> HeldFont {
    self.idle.hold(bytes);

    HeldFont {
      bytes,
      leases: Arc::default(),
      pinned: false,
    }
  }

  /// Hands `font` to the pool once no lease or pin holds it.
  fn settle(&self, font: OccupiedEntry<'_, u64, HeldFont>) {
    if font.get().pinned || Arc::strong_count(&font.get().leases) > 1 {
      return;
    }

    let (id, HeldFont { bytes, .. }) = font.remove_entry();

    self.idle.release(bytes);
    self.idle.keep_idle(id, bytes);
  }

  fn leased(&self, id: u64, font: &HeldFont) -> FontLease {
    FontLease {
      id,
      lease: Some(Arc::clone(&font.leases)),
      fonts: self.clone(),
    }
  }

  /// Holds the font file whose decoded bytes `id` names, `bytes` long, leased. A file the cache
  /// already holds, under any key, counts once.
  pub fn keep(&self, id: u64, bytes: u64) -> FontLease {
    let mut held = self.lock();
    let found = self.hold(&mut held, id).is_some();

    self.idle.looked_up(found);

    let font = held
      .entry(id)
      .or_insert_with(|| self.held_font(usize::try_from(bytes).unwrap_or(usize::MAX)));

    self.leased(id, font)
  }

  /// A lease on the font `id` names, none once it was evicted.
  pub fn lease(&self, id: u64) -> Option<FontLease> {
    let mut held = self.lock();
    let font = self.hold(&mut held, id);

    self.idle.looked_up(font.is_some());

    font.map(|font| self.leased(id, font))
  }

  /// Whether a lease or a pin keeps the font `id` names from eviction, which counts as no lookup.
  pub fn is_held(&self, id: u64) -> bool {
    self.lock().contains_key(&id)
  }

  /// Keeps the font `id` names from eviction, or lets it go, until [`Self::forget`]; false once it
  /// was evicted.
  pub fn pin(&self, id: u64, pinned: bool) -> bool {
    let mut held = self.lock();

    let Some(font) = self.hold(&mut held, id) else {
      return false;
    };

    font.pinned = pinned;

    if let Entry::Occupied(font) = held.entry(id) {
      self.settle(font);
    }

    true
  }

  /// Drops the font `id` names, which counts as no eviction, as a host does when it unregisters it.
  pub fn forget(&self, id: u64) {
    match self.lock().remove(&id) {
      Some(font) => self.idle.release(font.bytes),
      None => self.idle.remove(id),
    }
  }

  /// The ids of the fonts evicted since the last call, other than ones kept again since, which the
  /// host unregisters.
  pub fn take_evicted(&self) -> Vec<u64> {
    let mut evicted = self.idle.take_evicted();

    if evicted.is_empty() {
      return evicted;
    }

    let held = self.lock();

    evicted.sort_unstable();
    evicted.dedup();
    evicted.retain(|id| !held.contains_key(id) && self.idle.peek(*id).is_none());

    evicted
  }
}

#[cfg(test)]
mod tests {
  use crate::{
    Cache,
    resources::{cache::CacheOptions, image::ImageCacheMode},
  };

  const FONT: u64 = 64 << 10;

  /// Whether `cache` holds the font `id` names, which counts as no lookup.
  fn holds(cache: &Cache, id: u64) -> bool {
    cache.fonts().is_held(id) || cache.fonts().idle.peek(id).is_some()
  }

  fn cache(max_bytes: u64, fonts: ImageCacheMode) -> Cache {
    Cache::from(CacheOptions {
      max_bytes,
      fonts,
      ..CacheOptions::default()
    })
  }

  /// A cache that keeps no font once nothing holds it.
  fn keeping_none() -> Cache {
    cache(1 << 20, ImageCacheMode::None)
  }

  #[test]
  fn the_same_bytes_count_once() {
    let cache = cache(1 << 20, ImageCacheMode::Auto);
    let first = cache.fonts().keep(1, FONT);
    let second = cache.fonts().keep(1, FONT);

    drop((first, second));

    let stats = cache.stats().fonts;

    assert_eq!(stats.current, FONT);
    assert_eq!((stats.hits, stats.misses), (1, 1));
  }

  #[test]
  fn a_lease_keeps_a_font_until_it_drops_when_the_cache_keeps_none() {
    let cache = keeping_none();
    let lease = cache.fonts().keep(1, FONT);

    assert!(holds(&cache, 1));
    assert_eq!(cache.stats().fonts.current, FONT);
    assert!(cache.fonts().take_evicted().is_empty());

    let again = cache.fonts().lease(1).unwrap();

    drop(lease);
    assert!(holds(&cache, 1));
    drop(again);

    assert!(!holds(&cache, 1));
    assert_eq!(cache.fonts().take_evicted(), [1]);
    assert!(cache.fonts().take_evicted().is_empty());
    assert_eq!(cache.stats().fonts.evictions, 1);
  }

  #[test]
  fn a_lease_keeps_a_font_past_the_size_until_it_drops() {
    let cache = cache(0, ImageCacheMode::Auto);
    let lease = cache.fonts().keep(1, FONT);

    assert!(holds(&cache, 1));
    drop(lease);

    assert!(!holds(&cache, 1));
    assert_eq!(cache.fonts().take_evicted(), [1]);
  }

  #[test]
  fn fonts_past_the_size_go_least_recently_used_first() {
    let cache = cache(3 * FONT, ImageCacheMode::Auto);

    for id in 0..8 {
      drop(cache.fonts().keep(id, FONT));
      drop(cache.fonts().lease(0));
    }

    let mut evicted = cache.fonts().take_evicted();

    evicted.sort_unstable();

    assert!(cache.stats().fonts.current <= 3 * FONT);
    assert!(holds(&cache, 0));
    assert_eq!(evicted.len(), 5);
    assert!(!evicted.contains(&0));
  }

  #[test]
  fn a_font_is_held_while_leased_or_pinned() {
    let cache = cache(1 << 20, ImageCacheMode::Auto);
    let lease = cache.fonts().keep(1, FONT);

    assert!(cache.fonts().is_held(1));
    drop(lease);
    assert!(!cache.fonts().is_held(1));
    cache.fonts().pin(1, true);
    assert!(cache.fonts().is_held(1));
    assert!(!cache.fonts().is_held(2));
  }

  #[test]
  fn a_pinned_font_stays_until_it_is_let_go() {
    let cache = keeping_none();

    let lease = cache.fonts().keep(2, FONT);

    cache.fonts().pin(2, true);
    drop(lease);
    drop(cache.fonts().keep(3, FONT));

    assert!(holds(&cache, 2));

    cache.fonts().pin(2, false);

    assert!(!holds(&cache, 2));
  }

  #[test]
  fn a_lease_from_before_a_font_was_forgotten_lets_go_of_no_later_one() {
    let cache = keeping_none();
    let old = cache.fonts().keep(1, FONT);

    cache.fonts().forget(1);

    let new = cache.fonts().keep(1, FONT);

    drop(old);
    assert!(holds(&cache, 1));
    drop(new);
    assert!(!holds(&cache, 1));
  }

  #[test]
  fn a_font_kept_again_is_not_reported_evicted() {
    let cache = keeping_none();

    drop(cache.fonts().keep(1, FONT));

    let lease = cache.fonts().keep(1, FONT);

    assert!(cache.fonts().take_evicted().is_empty());
    drop(lease);
    assert_eq!(cache.fonts().take_evicted(), [1]);
  }

  #[test]
  fn a_forgotten_font_counts_as_no_eviction() {
    let cache = cache(1 << 20, ImageCacheMode::Auto);

    drop(cache.fonts().keep(1, FONT));
    cache.fonts().forget(1);

    assert!(!holds(&cache, 1));
    assert!(cache.fonts().take_evicted().is_empty());
    assert_eq!(cache.stats().fonts.evictions, 0);
  }
}

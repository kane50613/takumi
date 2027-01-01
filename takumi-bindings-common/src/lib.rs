//! Platform-agnostic glue shared by the napi and wasm bindings.
//!
//! Both bindings lower raw JS input into a takumi render request the same way —
//! the embedded fallback fonts, a font resource from optional fields, the
//! stylesheet, and the per-render options. That lowering lives here so neither binding re-derives it. Each
//! binding keeps only its platform-specific glue (JS type coercion, error
//! mapping, threading).

#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]
#![cfg_attr(
  test,
  allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
  )
)]
#[cfg(all(
  feature = "wasm",
  target_arch = "wasm32",
  not(target_feature = "atomics")
))]
pub mod heap;
pub mod input;
#[cfg(all(feature = "wasm", target_arch = "wasm32", target_feature = "simd128"))]
mod memcmp;
pub mod number;
#[cfg(feature = "raster")]
pub mod options;
pub mod panics;
#[cfg(feature = "pdf")]
pub mod pdf;
pub mod registrations;
pub mod renderer;
#[cfg(feature = "wasm")]
pub mod source;
pub mod source_cache;
pub mod warning;

#[cfg(feature = "wasm")]
#[doc(hidden)]
pub use js_sys;
#[cfg(feature = "wasm")]
use std::fmt::Display;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use input::{Font, ListedFont, ListedFonts, RegisteredFont, load_font};
use registrations::{FontRegistrations, RenderLeases, Retention};
#[cfg(feature = "wasm")]
use renderer::CacheStats;
use serde::Deserialize;
#[cfg(feature = "wasm")]
use serde_wasm_bindgen::{from_value, to_value};
#[cfg(feature = "wasm")]
use wasm_bindgen::{JsCast, JsValue};

use takumi_core::{
  Error as CoreError, Fonts,
  layout::needs::RenderNeeds,
  resources::{
    cache::Cache,
    font::{FontError, FontOverride, FontResource, FontSource, RegisteredFamily},
  },
  style::{CssSource, CssSourceError, KeyframesRule, Lang, StyleSheet},
  viewport::DEFAULT_DEVICE_PIXEL_RATIO,
};

/// The system fonts every renderer starts with, by family name.
const EMBEDDED_FONTS: &[(&[u8], &str)] = &[(
  include_bytes!("../../assets/fonts/geist/geist-latin-wght-300-800.ttf"),
  "Geist",
)];

/// The default font set, with the embedded fonts as its system fonts.
pub fn default_fonts() -> Result<Fonts, FontError> {
  Fonts::with_system_fonts(EMBEDDED_FONTS.iter().map(|(bytes, name)| {
    FontResource::new(FontSource::from_static(bytes)).override_info(FontOverride {
      family_name: Some((*name).into()),
      ..Default::default()
    })
  }))
}

/// The fonts one render sees, as a document's one `FontFaceSet` holds its faces and marks the
/// ones that failed.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct FontScope {
  /// The keys of the render's `fonts` list, in order.
  pub listed: Vec<String>,
  /// The `@font-face` files and optional fonts of the render that failed to load.
  pub failed: Vec<String>,
  /// The lease tracking the pending lookups of this read.
  pub loading: Option<u32>,
}

/// A renderer's registered fonts, the registrations that added them, and the leases its renders
/// hold, for every binding. A render shares the registry, and a change made while one does goes to a
/// copy, so the render keeps the fonts it started with.
pub struct FontStore {
  /// Every call comes from the binding's JS thread, so the lock never waits. It makes the store
  /// `Sync` for the napi tasks that carry it, and render workers never take it.
  book: Mutex<FontBook>,
  cache: Cache,
}

struct FontBook {
  fonts: Arc<Fonts>,
  registrations: FontRegistrations,
  leases: RenderLeases,
}

impl FontStore {
  /// A store holding the embedded system fonts, whose font files `cache` holds.
  pub fn new(cache: Cache) -> Result<Self, FontError> {
    Ok(Self {
      book: Mutex::new(FontBook {
        fonts: Arc::new(default_fonts()?),
        registrations: FontRegistrations::default(),
        leases: RenderLeases::default(),
      }),
      cache,
    })
  }

  /// The registry as it is now.
  pub fn current(&self) -> Arc<Fonts> {
    Arc::clone(&self.book().fonts)
  }

  /// The registry for a render in `scope`, with its listed fonts added as
  /// [`FontRegistrations::listing`] adds them and its failed files and fonts recorded.
  pub fn for_render(&self, scope: &FontScope) -> Arc<Fonts> {
    self.release_evicted();

    let book = self.book();
    let fonts = book.registrations.listing(&book.fonts, &scope.listed);
    let loading = scope.loading.and_then(|id| book.leases.loading(id));
    drop(book);
    let fonts = match loading {
      Some(load) => Arc::new(load.watch(&fonts)),
      None => fonts,
    };
    if scope.failed.is_empty() {
      fonts
    } else {
      Arc::new(fonts.with_failed_font_files(&scope.failed))
    }
  }

  /// The registry for a needs pass in `scope`, with each listed font still loading registered as
  /// pending.
  pub fn for_needs(
    &self,
    families: &mut Option<Vec<String>>,
    listed: Option<&ListedFonts>,
    scope: &FontScope,
  ) -> Arc<Fonts> {
    let Some(listed) = listed else {
      return self.for_render(scope);
    };

    if families.is_none() {
      families.clone_from(&listed.families);
    }

    Arc::new(listed.fonts(&self.for_render(scope)))
  }

  /// A render's `fonts` list read against the fonts this store holds.
  pub fn read_listed(&self, listed: Vec<ListedFont>) -> ListedFonts {
    self.release_evicted();

    ListedFonts::read(&self.book().registrations, listed)
  }

  /// Registers the font JavaScript describes under `key`, its file leased to `lease`, kept as
  /// `retention` says.
  #[cfg(feature = "wasm")]
  pub fn register_value<T: JsCast>(
    &self,
    font: impl Into<JsValue>,
    key: Option<&str>,
    retention: Retention,
    lease: Option<u32>,
  ) -> Result<T, js_sys::Error> {
    let font = Font::from_js(font.into()).map_err(js_error)?;
    let registered = self
      .register(font, key, retention, lease)
      .map_err(js_error)?;

    Ok(to_value(&registered).map_err(js_error)?.unchecked_into())
  }

  /// [`Self::cached`] as the binding's JavaScript type `T`.
  #[cfg(feature = "wasm")]
  pub fn cached_value<T: JsCast>(
    &self,
    key: &str,
    pin: bool,
    lease: Option<u32>,
  ) -> Result<Option<T>, js_sys::Error> {
    self
      .cached(key, pin, lease)
      .map(|registered| Ok(to_value(&registered).map_err(js_error)?.unchecked_into()))
      .transpose()
  }

  /// A render's `fonts` list, as JavaScript describes it, read against the fonts this store holds.
  #[cfg(feature = "wasm")]
  pub fn listed(&self, listed: Option<JsValue>) -> Result<Option<ListedFonts>, js_sys::Error> {
    listed
      .map(|listed| {
        from_value(listed)
          .map(|listed| self.read_listed(listed))
          .map_err(js_error)
      })
      .transpose()
  }

  /// What the cache holds, as the binding's JavaScript type `T`.
  #[cfg(feature = "wasm")]
  pub fn cache_stats_value<T: JsCast>(&self) -> Result<T, js_sys::Error> {
    Ok(
      to_value(&CacheStats::new(&self.cache))
        .map_err(js_error)?
        .unchecked_into(),
    )
  }

  fn book(&self) -> MutexGuard<'_, FontBook> {
    self.book.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Applies `change` to the registry, copied first only while a render shares it, and to the
  /// registrations. A change does what can fail, such as decoding a font, before it changes either.
  fn update<T>(&self, change: impl FnOnce(&mut Fonts, &mut FontRegistrations) -> T) -> T {
    let book = &mut *self.book();

    change(Arc::make_mut(&mut book.fonts), &mut book.registrations)
  }

  /// Unregisters what the font files the cache evicted held.
  fn release_evicted(&self) {
    let evicted = self.cache.fonts().take_evicted();

    if evicted.is_empty() {
      return;
    }

    self.update(|fonts, registrations| registrations.release(fonts, &evicted));
  }

  /// The families a registration under `key` added, while the cache holds its file. Leases the file
  /// to `lease`, or pins it for good when `pin` is set.
  pub fn cached(&self, key: &str, pin: bool, lease: Option<u32>) -> Option<Vec<RegisteredFamily>> {
    self.release_evicted();

    if pin {
      return self.update(|fonts, registrations| registrations.pin(fonts, &self.cache, key));
    }

    let mut book = self.book();
    let (families, held) = book.registrations.lease(&self.cache, key)?;

    book.leases.hold(lease, held);

    Some(families)
  }

  /// Registers `font` under `key`, its file leased to `lease`, kept as `retention` says.
  pub fn register(
    &self,
    font: Font,
    key: Option<&str>,
    retention: Retention,
    lease: Option<u32>,
  ) -> Result<Vec<RegisteredFamily>, FontError> {
    self.admit(key, retention, lease, |fonts| load_font(fonts, font))
  }

  /// Registers `resource`, which [`FontResource::into_resolved`] gave, under `key`, its file leased
  /// to `lease`, kept as `retention` says.
  pub fn register_resolved(
    &self,
    resource: FontResource<'_>,
    key: Option<&str>,
    retention: Retention,
    lease: Option<u32>,
  ) -> Result<Vec<RegisteredFamily>, FontError> {
    self.admit(key, retention, lease, |fonts| {
      RegisteredFont::load(fonts, resource)
    })
  }

  /// Records the font `register` adds under `key`, its file leased to `lease`, then unregisters the
  /// fonts the cache evicted to make room.
  fn admit(
    &self,
    key: Option<&str>,
    retention: Retention,
    lease: Option<u32>,
    register: impl FnOnce(&mut Fonts) -> Result<RegisteredFont, FontError>,
  ) -> Result<Vec<RegisteredFamily>, FontError> {
    let (families, held) = self.update(|fonts, registrations| {
      let registered = register(fonts)?;

      Ok(registrations.admit(fonts, &self.cache, key, registered, retention))
    })?;

    self.book().leases.hold(lease, held);
    self.release_evicted();

    Ok(families)
  }

  /// Removes every face registered under `family`; see [`Fonts::unregister_family`].
  pub fn unregister_family(&self, family: &str) -> bool {
    self.update(|fonts, registrations| {
      registrations.forget_family(&self.cache, family);
      fonts.unregister_family(family)
    })
  }

  /// Loads the `@font-face` file `url` names, as a needs pass reported it, leased to `lease`.
  pub fn cache_font_file(
    &self,
    url: &str,
    data: Vec<u8>,
    lease: Option<u32>,
  ) -> Result<(), FontError> {
    let (source, bytes) = FontSource::from(data).into_decoded()?;

    self.load_font_file(url, source, bytes as u64, lease)
  }

  /// Loads the `@font-face` file `url` names, `bytes` of decoded font data, leased to `lease`.
  pub fn load_font_file(
    &self,
    url: &str,
    source: FontSource<'static>,
    bytes: u64,
    lease: Option<u32>,
  ) -> Result<(), FontError> {
    let held = self.update(|fonts, registrations| {
      registrations.admit_file(fonts, &self.cache, url, source, bytes)
    })?;

    self.book().leases.hold(lease, held);
    self.release_evicted();

    Ok(())
  }

  /// Whether the cache still holds the `@font-face` file `url`, leasing it to `lease` when it does.
  pub fn cached_font_file(&self, url: &str, lease: u32) -> bool {
    self.release_evicted();

    let mut book = self.book();
    let Some(held) = book.registrations.lease_file(&self.cache, url) else {
      return false;
    };

    book.leases.hold(Some(lease), held);

    true
  }

  /// The next URLs reached after the last downloads settled.
  pub fn next_font_files(&self, lease: u32, failed: Vec<String>) -> Vec<String> {
    let book = self.book();
    let Some(load) = book.leases.loading(lease) else {
      return Vec::new();
    };
    let fonts = Arc::clone(&book.fonts);
    drop(book);
    load.next(&fonts, &failed).collect()
  }

  /// Opens a set of leases a render holds until [`Self::release_fonts`].
  pub fn lease_fonts(&self) -> u32 {
    self.book().leases.open()
  }

  /// Releases the leases of the set `lease` names, evicting what no longer fits.
  pub fn release_fonts(&self, lease: u32) {
    let released = self.book().leases.close(lease);

    // Released after the lock, since releasing can evict.
    drop(released);
    self.release_evicted();
  }

  /// Forgets the fonts registered under `keys` that no render leases; see
  /// [`FontRegistrations::forget_unleased`].
  pub fn drop_fonts(&self, keys: &[String]) -> Vec<String> {
    self.release_evicted();
    self.update(|fonts, registrations| registrations.forget_unleased(fonts, &self.cache, keys))
  }

  /// Goes back to the embedded system fonts alone.
  pub fn reset(&self) -> Result<(), FontError> {
    let system = default_fonts()?;

    self.update(|fonts, registrations| {
      *fonts = system;
      registrations.clear(&self.cache);
    });

    Ok(())
  }
}

/// The key of a font's bytes, by which a renderer finds the font again in another buffer while the
/// process runs.
pub fn hash_font(data: &[u8]) -> String {
  FontSource::hash(data).to_text()
}

/// Shared TypeScript `extern "C"` types used across the WASM bindings.
#[cfg(feature = "wasm")]
pub mod wasm_types {
  use wasm_bindgen::prelude::*;

  #[wasm_bindgen]
  extern "C" {
    /// A layout node, the `{ json }` text of one, or HTML markup to parse in its place.
    #[wasm_bindgen(typescript_type = "Node | string | { json: string }")]
    #[derive(Debug)]
    pub type NodeType;

    /// JavaScript type for font input (FontDetails or ByteBuf).
    #[wasm_bindgen(typescript_type = "Font")]
    pub type FontType;

    /// JavaScript object holding renderer construction options.
    #[wasm_bindgen(typescript_type = "RendererOptions")]
    pub type RendererOptionsType;

    /// JavaScript object reporting what a renderer's caches hold.
    #[wasm_bindgen(typescript_type = "CacheStats")]
    pub type CacheStatsType;

    /// JavaScript type for the families produced by `registerFont`.
    #[wasm_bindgen(typescript_type = "RegisteredFamily[]")]
    pub type RegisteredFamiliesType;

    /// JavaScript object listing what a node tree needs fetched.
    #[wasm_bindgen(typescript_type = "RenderNeeds")]
    pub type RenderNeedsType;

    /// JavaScript list of a render's fonts, described before their bytes arrive.
    #[wasm_bindgen(typescript_type = "ListedFont[]")]
    pub type ListedFontsType;
  }
}

/// `error` as the JavaScript error a wasm binding throws.
#[cfg(feature = "wasm")]
pub fn js_error(error: impl Display) -> js_sys::Error {
  js_sys::Error::new(&error.to_string())
}

/// Deserializes optional JavaScript options into `T`, falling back to `T::default()`.
#[cfg(feature = "wasm")]
pub fn read_options<T: serde::de::DeserializeOwned + Default>(
  options: Option<impl Into<JsValue>>,
) -> Result<T, js_sys::Error> {
  Ok(
    options
      .map(|options| from_value(options.into()).map_err(js_error))
      .transpose()?
      .unwrap_or_default(),
  )
}

/// A render's default language, parsed from its BCP-47 tag.
pub fn parse_lang(tag: Option<&str>) -> Result<Option<Lang>, CoreError> {
  tag.map(Lang::parse).transpose()
}

/// The timeline position in milliseconds, with negative times clamped to zero.
pub fn time_ms(time_ms: Option<i64>) -> u64 {
  time_ms.unwrap_or_default().max(0) as u64
}

/// The device pixel ratio, defaulting to [`DEFAULT_DEVICE_PIXEL_RATIO`].
pub fn device_pixel_ratio(ratio: Option<f32>) -> f32 {
  ratio.unwrap_or(DEFAULT_DEVICE_PIXEL_RATIO)
}

/// The CSS for a render, taking the deprecated `stylesheets` alias when `css`
/// is absent.
pub fn css_or_stylesheets(
  css: Option<Vec<CssSource>>,
  stylesheets: Option<Vec<String>>,
) -> Option<Vec<CssSource>> {
  css.or_else(|| stylesheets.map(|sheets| sheets.into_iter().map(CssSource::Text).collect()))
}

/// The CSS for a render followed by `document`, the CSS of an HTML source's `<style>` elements.
pub fn append_css(css: Option<Vec<CssSource>>, document: Vec<String>) -> Option<Vec<CssSource>> {
  if document.is_empty() {
    return css;
  }

  let mut css = css.unwrap_or_default();

  css.extend(document.into_iter().map(CssSource::Text));
  Some(css)
}

/// The stylesheet for a render: the loose-parsed sheet list with its keyframes.
/// Parsed sheets are cached by source text in `cache`; per-render keyframes are
/// grafted onto a copy so the cached parse stays pristine.
pub fn stylesheet(
  cache: &Cache,
  css: Option<Vec<CssSource>>,
  keyframes: Vec<KeyframesRule>,
) -> Result<Arc<StyleSheet>, CssSourceError> {
  let sheets = css
    .unwrap_or_default()
    .into_iter()
    .map(CssSource::into_css)
    .collect::<Result<Vec<_>, _>>()?;

  let sheet = cache.stylesheet(sheets);

  if keyframes.is_empty() {
    return Ok(sheet);
  }

  let mut extended = (*sheet).clone();
  extended.extend_keyframes(keyframes);
  Ok(Arc::new(extended))
}

/// Report listed font ids, including fonts without a unicode range.
pub fn listed_needs(mut needs: RenderNeeds, listed: Option<&ListedFonts>) -> RenderNeeds {
  needs.faces = listed.map_or_else(Default::default, |fonts| fonts.to_load(&needs.faces));
  needs
}

#[cfg(test)]
mod tests {
  use super::*;

  const FONT: &[u8] = include_bytes!("../../assets/fonts/geist/geist-latin-wght-300-800.ttf");

  fn register(store: &FontStore, key: &str) -> Vec<RegisteredFamily> {
    store
      .register(
        Font::Buffer(FONT.to_vec()),
        Some(key),
        Retention::Pinned,
        None,
      )
      .unwrap()
  }

  #[test]
  fn a_font_copies_the_registry_only_while_a_render_shares_it() {
    let store = FontStore::new(Cache::default()).unwrap();
    let registry = Arc::as_ptr(&store.current());

    for key in ["a", "b"] {
      register(&store, key);

      assert_eq!(Arc::as_ptr(&store.current()), registry);
    }

    let render = store.current();

    assert!(store.unregister_family("Geist"));
    assert!(!Arc::ptr_eq(&store.current(), &render));
    assert!(Fonts::clone(&render).unregister_family("Geist"));
    assert!(!Fonts::clone(&store.current()).unregister_family("Geist"));
  }

  #[test]
  fn a_font_that_fails_to_load_leaves_the_others() {
    let store = FontStore::new(Cache::default()).unwrap();
    let families = register(&store, "a");
    let broken = Font::Buffer(b"no font".to_vec());

    assert!(
      store
        .register(broken, Some("a"), Retention::Pinned, None)
        .is_err()
    );
    assert_eq!(
      store.cached("a", false, None).unwrap()[0].name,
      families[0].name
    );
    assert!(Fonts::clone(&store.current()).unregister_family("Geist"));
  }
}

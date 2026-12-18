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
#[cfg(feature = "wasm")]
use crate::error_code::{ErrorCode, coded_js_error, js_error};
pub mod document;
pub mod error_code;
#[cfg(all(
  feature = "wasm",
  target_arch = "wasm32",
  not(target_feature = "atomics")
))]
pub mod heap;
#[cfg(feature = "raster")]
pub mod image_document;
pub mod input;
pub mod job;
pub mod number;
#[cfg(feature = "raster")]
pub mod options;
#[cfg(feature = "pdf")]
pub mod pdf;
pub mod registrations;
pub mod renderer;
#[cfg(feature = "wasm")]
pub mod source;
pub mod source_cache;
#[cfg(feature = "wasm")]
pub mod warning;

use std::{
  collections::HashSet,
  sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use input::{Font, ListedFont, ListedFonts, RegisteredFont, load_font};
use registrations::{FontRegistrations, RenderLeases, Retention};
#[cfg(feature = "wasm")]
use renderer::CacheStats;
#[cfg(feature = "wasm")]
use serde_wasm_bindgen::to_value;
use source_cache::ParsedSource;
#[cfg(feature = "wasm")]
use wasm_bindgen::JsCast;

use takumi_core::{
  Error as CoreError, Fonts,
  layout::node::Node,
  resources::{
    cache::{Cache, CacheKind},
    font::{FontError, FontOverride, FontResource, FontSource, RegisteredFamily},
  },
  style::{CssSource, CssSourceError, Lang, StyleSheet},
  viewport::DEFAULT_DEVICE_PIXEL_RATIO,
};

/// The family the default font registers under.
pub(crate) const DEFAULT_FONT_FAMILY: &str = "Geist";

/// The default font, which a build with the `default-font` feature embeds.
#[cfg(feature = "default-font")]
const EMBEDDED_FONT: &[u8] =
  include_bytes!("../../assets/fonts/geist/geist-latin-wght-300-800.ttf");

/// The default font from `source`, as the system font every render falls back to.
fn default_font(source: FontSource<'_>) -> FontResource<'_> {
  FontResource::new(source).override_info(FontOverride {
    family_name: Some(DEFAULT_FONT_FAMILY.into()),
    ..Default::default()
  })
}

/// The font set a renderer starts with, holding the embedded default font as its system font, or
/// none when the build leaves it to the host.
#[cfg(feature = "default-font")]
pub fn default_fonts() -> Result<Fonts, FontError> {
  Fonts::with_system_fonts([default_font(FontSource::from_static(EMBEDDED_FONT))])
}

/// The font set a renderer starts with, holding the embedded default font as its system font, or
/// none when the build leaves it to the host.
#[cfg(not(feature = "default-font"))]
pub fn default_fonts() -> Result<Fonts, FontError> {
  Fonts::with_system_fonts([])
}

/// The fonts one render sees, as a document's one `FontFaceSet` holds its faces and marks the
/// ones that failed.
#[derive(Default, Clone)]
pub struct FontScope {
  /// The keys of the render's `fonts` list, in order.
  pub listed: Vec<String>,
  /// The `@font-face` files and optional fonts of the render that failed to load.
  pub failed: Vec<String>,
}

/// A renderer's registered fonts, the registrations that added them, and the leases its renders
/// hold, for every binding. A change publishes a new registry, so a render keeps the fonts it
/// started with.
pub struct FontStore {
  /// The default font comes from the host, now and after [`Self::reset`].
  lazy: bool,
  /// Every call comes from the binding's JS thread, so the lock never waits. It makes the store
  /// `Sync` for the napi tasks that carry it, and render workers never take it.
  book: Mutex<FontBook>,
  cache: Cache,
}

struct FontBook {
  fonts: Arc<Fonts>,
  registrations: FontRegistrations,
  leases: RenderLeases,
  /// The keys of fonts loaded with `cache: "none"` that no render has asked to keep since.
  transient: HashSet<String>,
  /// The keys of `transient` whose renders settled, forgotten once no render leases their files.
  unkept: HashSet<String>,
  /// Whether the default font is still to come from the host, which a render asks for once its
  /// text needs it.
  awaits_default_font: bool,
}

impl FontStore {
  /// A store holding the embedded default font, or awaiting it from the host in a build without
  /// the `default-font` feature, whose font files `cache` holds.
  pub fn new(cache: Cache) -> Result<Self, FontError> {
    Self::with_default_font(cache, !cfg!(feature = "default-font"))
  }

  /// A store that awaits the default font from the host whichever way the build embeds it.
  pub fn lazy(cache: Cache) -> Result<Self, FontError> {
    Self::with_default_font(cache, true)
  }

  pub(crate) fn with_default_font(cache: Cache, lazy: bool) -> Result<Self, FontError> {
    Ok(Self {
      lazy,
      book: Mutex::new(FontBook {
        fonts: Arc::new(Self::starting_fonts(lazy)?),
        awaits_default_font: lazy,
        registrations: FontRegistrations::default(),
        leases: RenderLeases::default(),
        transient: HashSet::new(),
        unkept: HashSet::new(),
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

    let fonts = {
      let book = self.book();

      book.registrations.listing(&book.fonts, &scope.listed)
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

  /// [`Self::cached`] as the binding's JavaScript type `T`.
  #[cfg(feature = "wasm")]
  pub fn cached_value<T: JsCast>(&self, key: &str, pin: bool) -> Result<Option<T>, js_sys::Error> {
    self
      .cached(key, pin, None)
      .map(|registered| Ok(to_value(&registered).map_err(js_error)?.unchecked_into()))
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

  /// Drops what the cache holds of the kind named `kind`, or everything but font files.
  #[cfg(feature = "wasm")]
  pub fn clear_cache(&self, kind: Option<String>) -> Result<(), js_sys::Error> {
    let kind = kind
      .map(|name| {
        CacheKind::from_name(&name).ok_or_else(|| {
          coded_js_error(
            ErrorCode::InvalidInput,
            format!("no cache kind is named {name:?}"),
          )
        })
      })
      .transpose()?;

    self.cache.clear(kind);

    Ok(())
  }

  fn book(&self) -> MutexGuard<'_, FontBook> {
    self.book.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Applies `change` to copies of the registry and the registrations, then publishes both, so a
  /// change that fails, or panics in a napi build that unwinds, leaves the store as it was.
  fn update<T>(
    &self,
    change: impl FnOnce(&mut Fonts, &mut FontRegistrations) -> Result<T, FontError>,
  ) -> Result<T, FontError> {
    let mut book = self.book();
    let mut fonts = Fonts::clone(&book.fonts);
    let mut registrations = book.registrations.clone();
    let changed = change(&mut fonts, &mut registrations)?;

    book.fonts = Arc::new(fonts);
    book.registrations = registrations;

    Ok(changed)
  }

  /// Unregisters what the font files the cache evicted held.
  ///
  /// It takes the evicted ids under the book, where every lease and keep happens, so a render that
  /// keeps the same file again cannot do so between taking an id and releasing what it held.
  fn release_evicted(&self) {
    let mut book = self.book();
    let evicted = self.cache.fonts().take_evicted();

    if evicted.is_empty() {
      return;
    }

    let mut fonts = Fonts::clone(&book.fonts);
    let mut registrations = book.registrations.clone();

    registrations.release(&mut fonts, &evicted);
    book.fonts = Arc::new(fonts);
    book.registrations = registrations;
  }

  /// The families a registration under `key` added, while the cache holds its file. Leases the file
  /// to `lease`, or pins it for good when `pin` is set.
  pub fn cached(&self, key: &str, pin: bool, lease: Option<u32>) -> Option<Vec<RegisteredFamily>> {
    self.release_evicted();

    if pin {
      let pinned = self
        .update(|fonts, registrations| Ok(registrations.pin(fonts, &self.cache, key)))
        .unwrap_or_default();

      if pinned.is_some() {
        self.keep(key, true);
      }

      return pinned;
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
  ///
  /// Two renders on two workers can load one evictable font at once. The later one leases what the
  /// earlier one registered, and a reuse leaves the font kept or transient as it was. The check,
  /// the registration, and the marks happen under one lock.
  fn admit(
    &self,
    key: Option<&str>,
    retention: Retention,
    lease: Option<u32>,
    register: impl FnOnce(&mut Fonts) -> Result<RegisteredFont, FontError>,
  ) -> Result<Vec<RegisteredFamily>, FontError> {
    let families = {
      let mut book = self.book();
      let book = &mut *book;
      let reused = key
        .filter(|_| retention.is_evictable())
        .and_then(|key| book.registrations.lease(&self.cache, key));
      let (families, held, fresh) = match reused {
        Some((families, held)) => (families, held, false),
        None => {
          let mut fonts = Fonts::clone(&book.fonts);
          let mut registrations = book.registrations.clone();
          let registered = register(&mut fonts)?;
          let (families, held) =
            registrations.admit(&mut fonts, &self.cache, key, registered, retention);

          book.fonts = Arc::new(fonts);
          book.registrations = registrations;

          (families, held, true)
        }
      };

      book.leases.hold(lease, held);

      if let Some(key) = key {
        if retention != Retention::Transient {
          book.transient.remove(key);
          book.unkept.remove(key);
        } else if fresh {
          book.transient.insert(key.to_owned());
        }
      }

      families
    };

    self.release_evicted();

    Ok(families)
  }

  /// Marks the font under `key` as one a render asked to keep, or with `keeps` unset as one loaded
  /// with `cache: "none"`, which [`Self::settle`] forgets.
  pub fn keep(&self, key: &str, keeps: bool) {
    let mut book = self.book();

    if keeps {
      book.transient.remove(key);
      book.unkept.remove(key);
    } else {
      book.transient.insert(key.to_owned());
    }
  }

  /// Forgets the fonts under `keys` loaded with `cache: "none"` that no render asked to keep, once
  /// no render leases their files. A render calls it after it settles, which also forgets the ones
  /// an earlier render left because another render leased them then. It holds the book throughout,
  /// so a render registering one of the keys meanwhile keeps its own mark.
  pub fn settle(&self, keys: &[String]) {
    self.release_evicted();

    {
      let mut book = self.book();
      let book = &mut *book;

      for key in keys {
        if book.transient.contains(key) {
          book.unkept.insert(key.clone());
        }
      }

      if book.unkept.is_empty() {
        return;
      }

      let unkept: Vec<String> = book.unkept.iter().cloned().collect();
      let mut fonts = Fonts::clone(&book.fonts);
      let mut registrations = book.registrations.clone();
      let forgotten = registrations.forget_unleased(&mut fonts, &self.cache, &unkept);

      book.fonts = Arc::new(fonts);
      book.registrations = registrations;

      for key in forgotten {
        book.transient.remove(&key);
        book.unkept.remove(&key);
      }
    }

    self.release_evicted();
  }

  /// Whether a registration is under `key`, which counts as no lookup.
  pub fn knows(&self, key: &str) -> bool {
    self.book().registrations.families(key).is_some()
  }

  /// Removes every face registered under `family`; see [`Fonts::unregister_family`].
  pub fn unregister_family(&self, family: &str) -> bool {
    self
      .update(|fonts, registrations| {
        registrations.forget_family(&self.cache, family);

        Ok(fonts.unregister_family(family))
      })
      .unwrap_or_default()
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
    self
      .update(|fonts, registrations| Ok(registrations.forget_unleased(fonts, &self.cache, keys)))
      .unwrap_or_default()
  }

  /// The fonts a store starts with, or goes back to, which hold no system font when the host
  /// gives the default one.
  fn starting_fonts(lazy: bool) -> Result<Fonts, FontError> {
    if lazy {
      Fonts::with_system_fonts([])
    } else {
      default_fonts()
    }
  }

  /// Whether the default font is still to come from the host.
  pub fn awaits_default_font(&self) -> bool {
    self.book().awaits_default_font
  }

  /// Installs the default font from `data` as the system font, unless a render did already.
  pub fn install_default_font(&self, data: Vec<u8>) -> Result<(), FontError> {
    let mut book = self.book();

    if !book.awaits_default_font {
      return Ok(());
    }

    let mut fonts = Fonts::clone(&book.fonts);

    fonts.install_system_fonts([default_font(FontSource::from(data))])?;
    book.fonts = Arc::new(fonts);
    book.awaits_default_font = false;

    Ok(())
  }

  /// Goes back to the default system fonts alone.
  pub fn reset(&self) -> Result<(), FontError> {
    let fonts = Self::starting_fonts(self.lazy)?;

    // One lock, so a render registering a font meanwhile keeps its own mark.
    let mut book = self.book();
    let mut registrations = book.registrations.clone();

    registrations.clear(&self.cache);
    book.fonts = Arc::new(fonts);
    book.registrations = registrations;
    book.transient.clear();
    book.unkept.clear();
    book.awaits_default_font = self.lazy;

    Ok(())
  }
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

/// The CSS for a render followed by `document`, the CSS of an HTML source's `<style>` elements.
pub fn append_css(css: Option<Vec<CssSource>>, document: Vec<String>) -> Option<Vec<CssSource>> {
  if document.is_empty() {
    return css;
  }

  let mut css = css.unwrap_or_default();

  css.extend(document.into_iter().map(CssSource::Text));
  Some(css)
}

/// An animation's scene trees, each with how long it shows, and the CSS every scene renders with.
pub struct Scenes {
  /// Each scene's tree and its duration in milliseconds.
  pub nodes: Vec<(Node, u32)>,
  /// The render's CSS followed by the CSS of each HTML scene's `<style>` elements.
  pub css: Option<Vec<CssSource>>,
}

impl Scenes {
  /// `scenes` with each source parsed by `read`, styled by `css` and every scene's `<style>`.
  pub fn read<S, C: Default, E>(
    scenes: impl IntoIterator<Item = (S, u32)>,
    css: Option<Vec<CssSource>>,
    read: impl Fn(S, &C) -> Result<ParsedSource, E>,
  ) -> Result<Self, E> {
    let mut document_css = Vec::new();
    let nodes = scenes
      .into_iter()
      .map(|(source, duration_ms)| {
        let (node, css) = read(source, &C::default())?;

        document_css.extend(css);

        Ok((node, duration_ms))
      })
      .collect::<Result<Vec<_>, E>>()?;

    Ok(Self {
      nodes,
      css: append_css(css, document_css),
    })
  }
}

/// The stylesheet for a render: the loose-parsed sheet list with its keyframes.
/// Parsed sheets are cached by source text in `cache`; per-render keyframes are
/// grafted onto a copy so the cached parse stays pristine.
pub fn stylesheet(
  cache: &Cache,
  css: Option<Vec<CssSource>>,
) -> Result<Arc<StyleSheet>, CssSourceError> {
  let sheets = css
    .unwrap_or_default()
    .into_iter()
    .map(CssSource::into_css)
    .collect::<Result<Vec<_>, _>>()?;

  Ok(cache.parse_stylesheet(sheets))
}

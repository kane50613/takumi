//! WebAssembly bindings for takumi's paint tree.
#![deny(missing_docs)]
#![deny(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::unreachable,
  clippy::todo,
  clippy::unimplemented
)]

use std::mem::take;

use js_sys::Uint8Array;

use serde::{Deserialize, Serialize};
use serde_wasm_bindgen::{Serializer, from_value, to_value};
use takumi_bindings_common::{
  FontScope, FontStore, NeedsOutput, append_css,
  input::{ImageSource, ListedFonts, decode_images, retain_svg},
  number,
  registrations::Retention,
  renderer::RendererOptions,
  source::{JsSourceCache, read_source},
  stylesheet,
  warning::Reporter,
};
use takumi_core::{
  diagnostics::Warnings,
  layout::inline::GraphemeImages,
  paint_tree::{
    PaintTree, PaintTreeOptions, paint_tree_needs_with_warnings, paint_tree_with_warnings,
  },
  resources::cache::Cache,
  style::{CssSource, FontFamily, Lang},
  viewport::{ColorScheme, DEFAULT_DEVICE_PIXEL_RATIO, Viewport},
};
use wasm_bindgen::prelude::*;

/// The heap, grown a part of the memory at a time.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
#[global_allocator]
static HEAP: takumi_bindings_common::heap::Heap = takumi_bindings_common::heap::Heap::new();

fn map_error(error: impl core::fmt::Display) -> js_sys::Error {
  js_sys::Error::new(&error.to_string())
}

#[wasm_bindgen(typescript_custom_section)]
const TS_APPEND_CONTENT: &'static str = include_str!("./dts-header.d.ts");

#[wasm_bindgen]
extern "C" {
  /// A layout node, the `{ json }` text of one, or HTML markup to parse in its place.
  #[wasm_bindgen(typescript_type = "Node | string | { json: string }")]
  pub type NodeType;
  /// JavaScript type for font input (details object or raw buffer).
  #[wasm_bindgen(typescript_type = "FontInput")]
  pub type FontType;
  /// JavaScript object holding the renderer options.
  #[wasm_bindgen(typescript_type = "RendererOptions")]
  pub type RendererOptionsType;
  /// JavaScript object reporting what a renderer's caches hold.
  #[wasm_bindgen(typescript_type = "CacheStats")]
  pub type CacheStatsType;
  /// JavaScript type for the families produced by `registerFont`.
  #[wasm_bindgen(typescript_type = "RegisteredFamily[]")]
  pub type RegisteredFamiliesType;
  /// JavaScript object representing render options.
  #[wasm_bindgen(typescript_type = "PaintOptions")]
  pub type RenderOptionsType;
  /// JavaScript object listing what a node tree needs fetched.
  #[wasm_bindgen(typescript_type = "RenderNeeds")]
  pub type RenderNeedsType;
  /// JavaScript list of a render's fonts, described before their bytes arrive.
  #[wasm_bindgen(typescript_type = "ListedFont[]")]
  pub type ListedFontsType;
  /// JavaScript object representing a painted tree.
  #[wasm_bindgen(typescript_type = "RawPaintTree")]
  pub type RawPaintTreeType;
}

/// Options for [`Painter::paint`].
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RenderOptions {
  #[serde(default, deserialize_with = "number::optional_width")]
  width: Option<u32>,
  #[serde(default, deserialize_with = "number::optional_height")]
  height: Option<u32>,
  device_pixel_ratio: Option<f32>,
  images: Option<Vec<ImageSource>>,
  /// The image `src` each grapheme cluster draws as, in place of its glyphs.
  grapheme_images: Option<GraphemeImages>,
  css: Option<Vec<CssSource>>,
  font_families: Option<Vec<String>>,
  /// The fonts the render lists and the ones that failed.
  #[serde(default)]
  font_scope: FontScope,
  lang: Option<String>,
  color_scheme: Option<ColorScheme>,
}

impl RenderOptions {
  /// The options JavaScript passed, or the defaults without any.
  fn read(options: Option<RenderOptionsType>) -> Result<Self, js_sys::Error> {
    Ok(
      options
        .map(|options| from_value(options.into()).map_err(map_error))
        .transpose()?
        .unwrap_or_default(),
    )
  }
}

/// A renderer holding registered fonts and a decoded-resource cache.
///
/// Every method takes `&self` and the fonts are copy-on-write, mirroring the
/// other wasm bindings: a panic mid-call can't leave the wasm-bindgen borrow
/// flag or the font store held.
#[wasm_bindgen]
pub struct Painter {
  fonts: FontStore,
  cache: Cache,
  sources: JsSourceCache,
}

impl Painter {
  /// Calls `run` with the paint options `node` and `options` describe.
  fn with_tree_options<T>(
    &self,
    node: NodeType,
    mut options: RenderOptions,
    listed: Option<&ListedFonts>,
    warnings: &Warnings,
    run: impl FnOnce(PaintTreeOptions<'_>, &Warnings) -> T,
  ) -> Result<T, js_sys::Error> {
    let (node, document_css) = read_source(node.into(), &self.sources, warnings)?;

    options.css = append_css(options.css.take(), document_css);
    let images = decode_images(
      warnings,
      &self.cache,
      options.images.as_deref().unwrap_or_default(),
    );
    let lang = options
      .lang
      .as_deref()
      .map(Lang::parse)
      .transpose()
      .map_err(map_error)?;
    let fonts = self
      .fonts
      .for_needs(&mut options.font_families, listed, &options.font_scope);
    Ok(run(
      PaintTreeOptions::builder()
        .viewport(
          Viewport::new((options.width, options.height))
            .with_device_pixel_ratio(
              options
                .device_pixel_ratio
                .unwrap_or(DEFAULT_DEVICE_PIXEL_RATIO),
            )
            .with_color_scheme(options.color_scheme.unwrap_or_default()),
        )
        .fonts(&fonts)
        .node(node)
        .images(images)
        .grapheme_images(options.grapheme_images.unwrap_or_default())
        .cache(self.cache.clone())
        .stylesheet(stylesheet(warnings, &self.cache, options.css, Vec::new()).map_err(map_error)?)
        .font_families(options.font_families.map(FontFamily::from_names))
        .lang(lang)
        .build(),
      warnings,
    ))
  }
}

#[wasm_bindgen]
impl Painter {
  /// Creates a renderer with the bundled last-resort fonts.
  #[wasm_bindgen(constructor)]
  pub fn new(options: Option<RendererOptionsType>) -> Result<Painter, js_sys::Error> {
    let options: RendererOptions = options
      .map(|options| from_value(options.into()).map_err(map_error))
      .transpose()?
      .unwrap_or_default();

    let cache = options.cache();

    Ok(Painter {
      fonts: FontStore::new(cache.clone()).map_err(map_error)?,
      cache,
      sources: JsSourceCache::default(),
    })
  }

  /// Registers a font (raw bytes or a details object), returning the families
  /// it produced.
  #[wasm_bindgen(js_name = registerFont)]
  pub fn register_font(
    &self,
    font: FontType,
    key: Option<String>,
  ) -> Result<RegisteredFamiliesType, js_sys::Error> {
    self
      .fonts
      .register_value(font, key.as_deref(), Retention::Pinned, None)
  }

  /// Registers a font a render's `fonts` list loaded under `key`, its file leased to `lease` and
  /// evicted once no lease holds it and the renderer's cache needs the room.
  #[wasm_bindgen(js_name = cacheFont)]
  pub fn cache_font(
    &self,
    font: FontType,
    key: &str,
    lease: Option<u32>,
  ) -> Result<RegisteredFamiliesType, js_sys::Error> {
    self
      .fonts
      .register_value(font, Some(key), Retention::Evictable, lease)
  }

  /// The families a registration under `key` added, while the renderer holds its file. Leases the
  /// file to `lease`, or with `pin` keeps it from eviction for good.
  #[wasm_bindgen(js_name = cachedFonts)]
  pub fn cached_fonts(
    &self,
    key: &str,
    pin: bool,
    lease: Option<u32>,
  ) -> Result<Option<RegisteredFamiliesType>, js_sys::Error> {
    self.fonts.cached_value(key, pin, lease)
  }

  /// Loads the `@font-face` file `url` names, as `needs` reported it, leased to `lease` and evicted
  /// once no lease holds it and the renderer's cache needs the room.
  #[wasm_bindgen(js_name = cacheFontFile)]
  pub fn cache_font_file(
    &self,
    url: &str,
    data: Vec<u8>,
    lease: Option<u32>,
  ) -> Result<(), js_sys::Error> {
    self
      .fonts
      .cache_font_file(url, data, lease)
      .map_err(map_error)
  }

  /// Whether the renderer still holds the `@font-face` file `url`, leasing it to `lease` when it
  /// does.
  #[wasm_bindgen(js_name = cachedFontFile)]
  pub fn cached_font_file(&self, url: &str, lease: u32) -> bool {
    self.fonts.cached_font_file(url, lease)
  }

  /// Opens a set of leases that keeps the font files a render uses from eviction until
  /// `releaseFonts`.
  #[wasm_bindgen(js_name = leaseFonts)]
  pub fn lease_fonts(&self) -> u32 {
    self.fonts.lease_fonts()
  }

  /// Releases the leases of the set `lease` names, evicting what no longer fits.
  #[wasm_bindgen(js_name = releaseFonts)]
  pub fn release_fonts(&self, lease: u32) {
    self.fonts.release_fonts(lease);
  }

  /// Forgets the fonts registered under `keys` whose files no render leases, as a font with
  /// `cache: "none"` asks once its render settles, returning those keys and the ones nothing is
  /// registered under.
  #[wasm_bindgen(js_name = dropFonts)]
  pub fn drop_fonts(&self, keys: Vec<String>) -> Vec<String> {
    self.fonts.drop_fonts(&keys)
  }

  /// What the renderer's caches hold and how their lookups went since it was created.
  #[wasm_bindgen(js_name = cacheStats)]
  pub fn cache_stats(&self) -> Result<CacheStatsType, js_sys::Error> {
    self.fonts.cache_stats_value()
  }

  /// Removes every face registered under `family`, each `unicodeRange` subset alike, returning
  /// whether it had any.
  #[wasm_bindgen(js_name = unregisterFont)]
  pub fn unregister_font(&self, family: &str) -> bool {
    self.fonts.unregister_family(family)
  }

  /// Removes every registered font, leaving the bundled fallback font.
  #[wasm_bindgen(js_name = clearFonts)]
  pub fn clear_fonts(&self) -> Result<(), js_sys::Error> {
    self.fonts.reset().map_err(map_error)
  }

  /// Lays out a node tree and returns what painting it would draw.
  pub fn paint(
    &self,
    node: NodeType,
    options: Option<RenderOptionsType>,
  ) -> Result<RenderedPaint, js_sys::Error> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let mut tree = self
        .with_tree_options(
          node,
          RenderOptions::read(options)?,
          None,
          warnings,
          paint_tree_with_warnings,
        )?
        .map_err(map_error)?;
      let raw = take(&mut tree.document)
        .serialize(&Serializer::json_compatible())
        .map_err(map_error)?;

      Ok(RenderedPaint { tree, raw })
    })
  }

  /// Reads the images a node tree looks up and the pending fonts its text loads.
  pub fn needs(
    &self,
    node: NodeType,
    options: Option<RenderOptionsType>,
    fonts: Option<ListedFontsType>,
  ) -> Result<RenderNeedsType, js_sys::Error> {
    Reporter::from_options(options.as_ref().map(AsRef::as_ref)).run(|warnings| {
      let listed = self.fonts.listed(fonts.map(Into::into))?;
      let mut options = RenderOptions::read(options)?;

      retain_svg(&mut options.images);

      let needs = self.with_tree_options(
        node,
        options,
        listed.as_ref(),
        warnings,
        paint_tree_needs_with_warnings,
      )?;

      Ok(
        to_value(&NeedsOutput::new(needs, listed.as_ref()))
          .map_err(map_error)?
          .unchecked_into(),
      )
    })
  }
}

/// A serialized tree, and the font files and run outlines it keeps in wasm memory.
#[wasm_bindgen]
pub struct RenderedPaint {
  tree: PaintTree,
  raw: JsValue,
}

#[wasm_bindgen]
impl RenderedPaint {
  /// The serialized tree.
  pub fn tree(&self) -> RawPaintTreeType {
    self.raw.clone().unchecked_into()
  }

  /// The file of the tree's font at `index`.
  #[wasm_bindgen(js_name = fontData)]
  pub fn font_data(&self, index: usize) -> Option<Uint8Array> {
    self.tree.font_data(index).map(Uint8Array::from)
  }

  /// The SVG path data of each glyph of run `run` of text node `node`, `null` for a glyph the
  /// run's color does not fill.
  #[wasm_bindgen(js_name = runOutlines, unchecked_return_type = "(string | null)[] | undefined")]
  pub fn run_outlines(&self, node: usize, run: usize) -> Option<Vec<JsValue>> {
    Some(
      self
        .tree
        .run_outlines(node, run)?
        .into_iter()
        .map(|outline| outline.map_or(JsValue::NULL, |outline| JsValue::from_str(&outline)))
        .collect(),
    )
  }
}

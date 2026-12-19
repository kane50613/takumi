//! Data models and types for the WebAssembly bindings.

#[cfg(feature = "raster")]
use serde::Deserialize;
#[cfg(feature = "raster")]
use takumi_bindings_common::number;
#[cfg(feature = "raster")]
pub use takumi_bindings_common::options::{AnimationOutputFormat, OutputFormat, RenderOptions};
pub use takumi_bindings_common::{
  input::{Font, ImageSource},
  renderer::RendererOptions,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
  /// A layout node, or HTML markup to parse in its place.
  #[wasm_bindgen(typescript_type = "unknown")]
  #[derive(Debug)]
  pub type SourceType;

  /// JavaScript object representing renderer construction options.
  #[wasm_bindgen(typescript_type = "RendererOptions")]
  pub type RendererOptionsType;

  /// JavaScript object reporting what a renderer's caches hold.
  #[wasm_bindgen(typescript_type = "CacheStats")]
  pub type CacheStatsType;

  /// JavaScript object representing animation render options.
  #[cfg(feature = "raster")]
  #[wasm_bindgen(typescript_type = "RenderAnimationOptions")]
  pub type RenderAnimationOptionsType;

  /// JavaScript type for the families produced by `registerFont`.
  #[wasm_bindgen(typescript_type = "RegisteredFamily[]")]
  pub type RegisteredFamiliesType;

}

/// A single scene in a sequential animation timeline.
#[cfg(feature = "raster")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationScene {
  /// The node tree to render for this scene, the `{ json }` text of one, or HTML markup.
  #[serde(with = "serde_wasm_bindgen::preserve")]
  pub node: JsValue,
  /// The duration of this scene in milliseconds.
  #[serde(deserialize_with = "number::duration")]
  pub duration: u32,
}

/// Options for rendering an animated image.
#[cfg(feature = "raster")]
pub type RenderAnimationOptions =
  takumi_bindings_common::options::RenderAnimationOptions<AnimationScene>;

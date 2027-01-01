//! Data models and types for the WebAssembly bindings.

use serde::Deserialize;
use takumi_bindings_common::number;
pub use takumi_bindings_common::{
  input::{Font, ImageSource},
  options::{AnimationOutputFormat, OutputFormat, RenderOptions},
  renderer::RendererOptions,
  wasm_types::*,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
  /// JavaScript object representing render options.
  #[wasm_bindgen(typescript_type = "RenderOptions")]
  pub type RenderOptionsType;

  /// JavaScript object representing SVG render options.
  #[wasm_bindgen(typescript_type = "SvgRenderOptions")]
  pub type SvgRenderOptionsType;

  /// JavaScript object representing animation render options.
  #[wasm_bindgen(typescript_type = "RenderAnimationOptions")]
  pub type RenderAnimationOptionsType;

  /// JavaScript object representing a measured node tree.
  #[wasm_bindgen(typescript_type = "MeasuredNode")]
  pub type MeasuredNodeType;
}

/// A single scene in a sequential animation timeline.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationScene {
  /// The node tree to render for this scene, the `{ json }` text of one, or HTML markup.
  #[serde(with = "serde_wasm_bindgen::preserve")]
  pub node: JsValue,
  /// The duration of this scene in milliseconds.
  #[serde(deserialize_with = "number::duration_ms")]
  pub duration_ms: u32,
}

/// Options for rendering an animated image.
pub type RenderAnimationOptions =
  takumi_bindings_common::options::RenderAnimationOptions<AnimationScene>;

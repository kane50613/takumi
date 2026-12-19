//! Images, SVG, measures, and animations on the shared renderer.

use js_sys::Uint8Array;
use serde_wasm_bindgen::{from_value, to_value};
use takumi_bindings_common::{
  document::{Document, Rendering},
  error_code::{ErrorCode, coded_js_error},
  image_document::{ImageDocument, Output, Rendered},
  job::Inputs,
};
use wasm_bindgen::prelude::*;

use crate::{
  helper::map_error,
  job::{JobDocument, converted},
  model::*,
  renderer::{RenderJob, Renderer},
};

#[wasm_bindgen]
impl Renderer {
  /// Starts a job that renders a node tree, or HTML, as `output` once it has every resource.
  #[wasm_bindgen(js_name = begin)]
  pub fn begin(
    &self,
    source: SourceType,
    #[wasm_bindgen(unchecked_param_type = "RenderOptions | SvgRenderOptions | undefined")]
    options: JsValue,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
    #[wasm_bindgen(unchecked_param_type = "\"image\" | \"dataUrl\" | \"svg\" | \"measure\"")]
    output: &str,
  ) -> Result<RenderJob, JsValue> {
    let output = Output::from_name(output).ok_or_else(|| {
      coded_js_error(
        ErrorCode::InvalidInput,
        format!("no job output is named {output:?}"),
      )
    })?;
    let options: RenderOptions = if options.is_undefined() {
      RenderOptions::default()
    } else {
      from_value(options).map_err(map_error)?
    };

    self.job(
      JobDocument::Image(Box::new(ImageDocument::single(
        source.into(),
        options,
        output,
      ))),
      plan,
    )
  }

  /// Starts a job that renders a sequential animation once it has every resource.
  #[wasm_bindgen(js_name = beginAnimation)]
  pub fn begin_animation(
    &self,
    options: RenderAnimationOptionsType,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
  ) -> Result<RenderJob, JsValue> {
    let options: RenderAnimationOptions = from_value(options.into()).map_err(map_error)?;

    if let Some(reason) = options.invalid() {
      return Err(coded_js_error(ErrorCode::InvalidInput, reason).into());
    }

    let (scenes, options) = options.take_scenes();
    let scenes = scenes
      .into_iter()
      .map(|scene| (scene.node, scene.duration))
      .collect();

    self.job(
      JobDocument::Image(Box::new(ImageDocument::animation(scenes, options))),
      plan,
    )
  }
}

/// Renders an image `document` under `inputs`, as JavaScript receives it.
// Out of line, as is `finish_image`, so the raster chunk takes the drawing and encoding instead of
// the job's `step`.
#[inline(never)]
pub(crate) fn render_image(
  document: &mut ImageDocument<JsValue>,
  renderer: &Renderer,
  inputs: Inputs<'_>,
) -> Result<Rendering<JsValue>, JsValue> {
  converted(document.render(renderer, inputs)?, image_output)
}

/// The output an image `document` held, from the zlib streams of its PNG data.
#[inline(never)]
pub(crate) fn finish_image(
  document: &mut ImageDocument<JsValue>,
  streams: Vec<Vec<u8>>,
) -> Result<Rendering<JsValue>, JsValue> {
  converted(
    Document::<Renderer>::finish(document, streams)?,
    image_output,
  )
}

/// What an image job rendered, as JavaScript receives it.
fn image_output(rendered: Rendered) -> Result<JsValue, JsValue> {
  Ok(match rendered {
    Rendered::Bytes(bytes) => Uint8Array::from(bytes.as_slice()).into(),
    Rendered::Text(text) => JsValue::from(text),
    Rendered::Measured(node) => to_value(&node).map_err(map_error)?,
  })
}

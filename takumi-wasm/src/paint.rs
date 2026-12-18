//! Paint trees on the shared renderer: what a render would draw, as data.

use std::{mem::take, sync::Arc};

use js_sys::Uint8Array;
use serde::{Deserialize, Serialize};
use serde_wasm_bindgen::{Serializer, from_value};
use takumi_bindings_common::{
  append_css,
  document::{Context, Document, Rendering},
  error_code::{ErrorCode, coded_js_error},
  input::{ImageSource, decode_images},
  job::Inputs,
  number, stylesheet,
};
use takumi_core::{
  layout::{needs::RenderNeeds, node::Node},
  paint_tree::{PaintTree, PaintTreeOptions, paint_tree, paint_tree_needs},
  style::{CssSource, FontFamily, Lang, StyleSheet},
  viewport::{ColorScheme, DEFAULT_DEVICE_PIXEL_RATIO, Viewport},
};
use wasm_bindgen::prelude::*;

use crate::{
  helper::map_error,
  job::JobDocument,
  model::SourceType,
  renderer::{RenderJob, Renderer},
};

#[wasm_bindgen(typescript_custom_section)]
const TS_PAINT: &'static str = include_str!("./paint.d.ts");

#[wasm_bindgen]
extern "C" {
  /// JavaScript object representing a painted tree.
  #[wasm_bindgen(typescript_type = "RawPaintTree")]
  pub type RawPaintTreeType;
}

/// Options for a paint job.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PaintOptions {
  #[serde(default, deserialize_with = "number::optional_width")]
  width: Option<u32>,
  #[serde(default, deserialize_with = "number::optional_height")]
  height: Option<u32>,
  device_pixel_ratio: Option<f32>,
  images: Option<Vec<ImageSource>>,
  css: Option<Vec<CssSource>>,
  lang: Option<String>,
  color_scheme: Option<ColorScheme>,
}

#[wasm_bindgen]
impl Renderer {
  /// Starts a job that lays out a node tree and returns what painting it would draw, once it has
  /// every resource.
  #[wasm_bindgen(js_name = beginPaint)]
  pub fn begin_paint(
    &self,
    source: SourceType,
    #[wasm_bindgen(unchecked_param_type = "PaintOptions | undefined")] options: JsValue,
    #[wasm_bindgen(unchecked_param_type = "object")] plan: JsValue,
  ) -> Result<RenderJob, JsValue> {
    self.job(
      JobDocument::Paint(Box::new(PaintDocument::new(source, options)?)),
      plan,
    )
  }
}

/// A node tree a job paints.
pub struct PaintDocument {
  source: Option<JsValue>,
  parsed: Option<(Node, Arc<StyleSheet>)>,
  options: PaintOptions,
}

impl PaintDocument {
  /// The document a paint job lays out from `source` under `options`.
  // Out of line, as are the `Document` methods, so the paint chunk takes the work instead of the
  // exports every output shares.
  #[inline(never)]
  fn new(source: SourceType, options: JsValue) -> Result<Self, JsValue> {
    let options: PaintOptions = if options.is_undefined() {
      PaintOptions::default()
    } else {
      from_value(options).map_err(map_error)?
    };

    Ok(Self {
      source: Some(source.into()),
      parsed: None,
      options,
    })
  }

  /// The images the paint provides, taken from its options.
  pub fn take_images(&mut self) -> Vec<ImageSource> {
    self.options.images.take().unwrap_or_default()
  }

  /// Calls `run` with the paint options of the tree under `inputs`, the images `images` keeps.
  fn run<T>(
    &mut self,
    renderer: &Renderer,
    inputs: Inputs<'_>,
    images: impl Fn(&ImageSource) -> bool,
    run: impl FnOnce(PaintTreeOptions<'_>) -> T,
  ) -> Result<T, JsValue> {
    if let Some(source) = self.source.take() {
      let (node, document_css) = renderer.parse(source)?;
      let css = append_css(self.options.css.take(), document_css);

      self.parsed = Some((node, stylesheet(&renderer.cache, css).map_err(map_error)?));
    }

    let Some((node, sheet)) = &self.parsed else {
      return Err(coded_js_error(ErrorCode::Internal, "this job already used its source").into());
    };
    let options = &self.options;
    let lang = options
      .lang
      .as_deref()
      .map(Lang::parse)
      .transpose()
      .map_err(map_error)?;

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
        .fonts(&inputs.fonts)
        .node(node.clone())
        .images(decode_images(
          &renderer.cache,
          inputs.images.iter().filter(|image| images(image)),
        ))
        .grapheme_images(inputs.grapheme_images)
        .cache(renderer.cache.clone())
        .stylesheet(Arc::clone(sheet))
        .font_families(inputs.font_families.map(FontFamily::from_names))
        .lang(lang)
        .build(),
    ))
  }
}

impl Document<Renderer> for PaintDocument {
  type Output = RenderedPaint;

  #[inline(never)]
  fn read(&mut self, renderer: &Renderer, inputs: Inputs<'_>) -> Result<RenderNeeds, JsValue> {
    self.run(renderer, inputs, ImageSource::is_svg, paint_tree_needs)
  }

  #[inline(never)]
  fn render(
    &mut self,
    renderer: &Renderer,
    inputs: Inputs<'_>,
  ) -> Result<Rendering<RenderedPaint>, JsValue> {
    let mut tree = self
      .run(renderer, inputs, |_| true, paint_tree)?
      .map_err(map_error)?;
    let raw = take(&mut tree.document)
      .serialize(&Serializer::json_compatible())
      .map_err(map_error)?;

    Ok(Rendering::Output(RenderedPaint { tree, raw }))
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

use std::sync::Arc;

use napi::bindgen_prelude::*;
use takumi_bindings_common::{
  css_or_stylesheets,
  input::decode_images,
  options::{Draw, RenderOptions},
};
use takumi_core::Fonts;

use crate::{
  NodeSource, RenderInput, map_error,
  renderer::RendererState,
  throwing,
  warning::{Reported, reported},
};

pub struct SvgRenderTask {
  input: Option<RenderInput>,
  state: Arc<RendererState>,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  fonts: Arc<Fonts>,
  options: RenderOptions,
}

impl SvgRenderTask {
  pub(crate) fn new(
    source: NodeSource,
    mut options: RenderOptions,
    state: Arc<RendererState>,
  ) -> Self {
    let input = RenderInput::new(
      source,
      css_or_stylesheets(options.css.take(), options.stylesheets.take()),
      options.keyframes.take().unwrap_or_default(),
    );

    Self {
      input: Some(input),
      fonts: state.fonts.for_render(&options.font_scope),
      state,
      options,
    }
  }
}

impl Task for SvgRenderTask {
  fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
    throwing(&env, Err(error))
  }
  type Output = Reported<String>;
  type JsValue = Reported<String>;

  fn compute(&mut self) -> Result<Self::Output> {
    reported(|| {
      let Some(input) = self.input.take() else {
        return Err(Error::from_reason("this render already used its input"));
      };
      let (node, stylesheet) = input.resolve(&self.state)?;
      let images = decode_images(
        &self.state.cache,
        &self.options.images.take().unwrap_or_default(),
      );
      let draw = Draw {
        fonts: &self.fonts,
        cache: &self.state.cache,
        stylesheet,
        images,
      };

      takumi_svg::render(self.options.svg(node, draw).map_err(map_error)?).map_err(map_error)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

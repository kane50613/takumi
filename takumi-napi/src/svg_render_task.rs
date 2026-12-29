use napi::bindgen_prelude::*;
use takumi_svg::render;

use crate::{map_error, render_job::RenderJob};

pub struct SvgRenderTask(pub(crate) RenderJob);

impl Task for SvgRenderTask {
  type Output = String;
  type JsValue = String;

  fn compute(&mut self) -> Result<Self::Output> {
    self
      .0
      .state
      .pool()?
      .install(|| render(self.0.svg()?).map_err(map_error))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

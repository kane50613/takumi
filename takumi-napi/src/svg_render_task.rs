use napi::bindgen_prelude::*;
use takumi_bindings_common::source_cache::Pass;
use takumi_svg::render;

use crate::{map_error, render_job::RenderJob, warning::Work};

pub struct SvgRenderTask(pub(crate) RenderJob);

impl Work for SvgRenderTask {
  type Output = String;
  type JsValue = String;

  fn compute(&mut self) -> Result<Self::Output> {
    render(self.0.image(Pass::Render)?.svg().map_err(map_error)?).map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

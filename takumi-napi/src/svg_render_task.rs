use napi::bindgen_prelude::*;
use takumi_core::diagnostics::Warnings;
use takumi_svg::render_with_warnings;

use crate::{map_error, render_job::RenderJob, warning::Work};

pub struct SvgRenderTask(pub(crate) RenderJob);

impl Work for SvgRenderTask {
  type Output = String;
  type JsValue = String;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    render_with_warnings(self.0.svg(warnings)?, warnings).map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output)
  }
}

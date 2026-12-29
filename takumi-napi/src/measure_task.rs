use napi::bindgen_prelude::*;
use takumi_core::diagnostics::Warnings;
use takumi_raster::measure_with_warnings;

use crate::{map_error, render_job::RenderJob, renderer::MeasuredNode, warning::Work};

pub struct MeasureTask(pub(crate) RenderJob);

impl Work for MeasureTask {
  type Output = takumi_raster::MeasuredNode;
  type JsValue = MeasuredNode;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    measure_with_warnings(self.0.raster(warnings)?, warnings).map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.into())
  }
}

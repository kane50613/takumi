use napi::bindgen_prelude::*;
use takumi_bindings_common::source_cache::Pass;
use takumi_raster::measure;

use crate::{map_error, pool::install, render_job::RenderJob, renderer::MeasuredNode};

pub struct MeasureTask(pub(crate) RenderJob);

impl Task for MeasureTask {
  type Output = takumi_raster::MeasuredNode;
  type JsValue = MeasuredNode;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| measure(self.0.raster(Pass::Render)?).map_err(map_error))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.into())
  }
}

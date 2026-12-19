use napi::bindgen_prelude::*;
use takumi_raster::measure;

use crate::{
  map_error,
  render_job::RenderJob,
  renderer::MeasuredNode,
  warning::{Reported, reported},
};

pub struct MeasureTask(pub(crate) RenderJob);

impl Task for MeasureTask {
  type Output = Reported<takumi_raster::MeasuredNode>;
  type JsValue = Reported<MeasuredNode>;

  fn compute(&mut self) -> Result<Self::Output> {
    reported(|| measure(self.0.raster()?).map_err(map_error))
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.map(Into::into))
  }
}

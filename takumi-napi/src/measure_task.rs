use napi::bindgen_prelude::*;
use takumi_bindings_common::source_cache::Pass;
use takumi_core::diagnostics::Warnings;
use takumi_raster::measure;

use crate::{map_error, render_job::RenderJob, warning::Work};

pub struct MeasureTask(pub(crate) RenderJob);

impl Work for MeasureTask {
  type Output = takumi_raster::MeasuredNode;
  type JsValue = Unknown<'static>;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    measure(
      self
        .0
        .image(Pass::Render, warnings)?
        .raster()
        .map_err(map_error)?,
      warnings,
    )
    .map_err(map_error)
  }

  fn resolve(&mut self, env: Env, output: Self::Output) -> Result<Self::JsValue> {
    env.to_js_value(&output)
  }
}

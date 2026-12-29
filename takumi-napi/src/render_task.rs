use napi::bindgen_prelude::*;

use takumi_bindings_common::source_cache::Pass;
use takumi_core::diagnostics::Warnings;

use crate::{map_error, render_job::RenderJob, warning::Work};

pub struct RenderTask(pub(crate) RenderJob);

impl Work for RenderTask {
  type Output = Vec<u8>;
  type JsValue = Buffer;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    self
      .0
      .image(Pass::Render, warnings)?
      .encode(warnings)
      .map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.into())
  }
}

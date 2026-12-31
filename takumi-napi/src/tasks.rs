use std::{mem::take, sync::Arc};

use napi::bindgen_prelude::*;
use takumi_bindings_common::{registrations::Retention, source_cache::Pass};
use takumi_core::resources::font::{FontResource, FontSource};

use crate::{JsBytes, map_error, render_job::RenderJob, renderer::RendererState, warning::Work};

work_task! {
  RenderTask(RenderJob) -> Vec<u8> => Buffer;
  compute(this) { this.0.image(Pass::Render)?.encode().map_err(map_error) }
  resolve(_env, output) { Ok(output.into()) }
}

work_task! {
  SvgRenderTask(RenderJob) -> String => String;
  compute(this) { takumi_svg::render(this.0.image(Pass::Render)?.svg().map_err(map_error)?).map_err(map_error) }
  resolve(_env, output) { Ok(output) }
}

work_task! {
  MeasureTask(RenderJob) -> takumi_raster::MeasuredNode => Unknown<'static>;
  compute(this) { takumi_raster::measure(this.0.image(Pass::Render)?.raster().map_err(map_error)?).map_err(map_error) }
  resolve(env, output) { env.to_js_value(&output) }
}

pub struct LoadFontTask {
  pub(crate) state: Arc<RendererState>,
  pub(crate) resource: Option<FontResource<'static>>,
  pub(crate) key: Option<String>,
  pub(crate) retention: Retention,
  /// The leases of the render that loads it, which hold its file.
  pub(crate) lease: Option<u32>,
}

impl Work for LoadFontTask {
  type Output = FontResource<'static>;
  type JsValue = Unknown<'static>;

  /// Decompresses the font off the JS thread, the costly part of loading it.
  fn compute(&mut self) -> Result<Self::Output> {
    self
      .resource
      .take()
      .ok_or_else(|| Error::from_reason("The font was already loaded"))?
      .into_resolved()
      .map_err(map_error)
  }

  /// Registers the font on the JS thread, where every font change runs, then unregisters the
  /// fonts the cache evicted to make room.
  fn resolve(&mut self, env: Env, resource: Self::Output) -> Result<Self::JsValue> {
    let families = self
      .state
      .fonts
      .register_resolved(resource, self.key.as_deref(), self.retention, self.lease)
      .map_err(|e| Error::from_reason(format!("Failed to register font: {e}")))?;

    env.to_js_value(&families)
  }
}

/// Loads an `@font-face` file a render's `needs` reported.
pub struct LoadFontFileTask {
  pub(crate) state: Arc<RendererState>,
  pub(crate) url: String,
  pub(crate) buffer: JsBytes,
  /// The leases of the render that loads it, which hold the file.
  pub(crate) lease: Option<u32>,
}

impl Work for LoadFontFileTask {
  type Output = (FontSource<'static>, usize);
  type JsValue = ();

  /// Decompresses the file off the JS thread, the costly part of loading it.
  fn compute(&mut self) -> Result<Self::Output> {
    FontSource::from(take(&mut self.buffer).into_vec())
      .into_decoded()
      .map_err(map_error)
  }

  /// Hands the file over on the JS thread, where every font change runs, then unregisters the
  /// fonts the cache evicted to make room.
  fn resolve(&mut self, _env: Env, (source, bytes): Self::Output) -> Result<Self::JsValue> {
    self
      .state
      .fonts
      .load_font_file(&self.url, source, bytes as u64, self.lease)
      .map_err(map_error)
  }
}

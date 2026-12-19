use std::sync::Arc;

use napi::bindgen_prelude::*;

use takumi_bindings_common::{error_code::ErrorCode, registrations::Retention};
use takumi_core::resources::font::FontResource;

use crate::{
  RegisteredFamily, map_error, pool::install, renderer::RendererState, tagged, throwing,
};

pub struct LoadFontTask {
  pub(crate) state: Arc<RendererState>,
  pub(crate) resource: Option<FontResource<'static>>,
  pub(crate) key: Option<String>,
  pub(crate) retention: Retention,
  /// The leases of the render that loads it, which hold its file.
  pub(crate) lease: Option<u32>,
}

impl Task for LoadFontTask {
  fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
    throwing(&env, Err(error))
  }
  type Output = FontResource<'static>;
  type JsValue = Vec<RegisteredFamily>;

  /// Decompresses the font off the JS thread, the costly part of loading it.
  fn compute(&mut self) -> Result<Self::Output> {
    let resource = self
      .resource
      .take()
      .ok_or_else(|| Error::from_reason("The font was already loaded"))?;

    install(move || resource.into_resolved().map_err(map_error))
  }

  /// Registers the font on the JS thread, where every font change runs, then unregisters the
  /// fonts the cache evicted to make room, so nothing is released between a render checking its
  /// fonts and starting.
  fn resolve(&mut self, env: Env, resource: Self::Output) -> Result<Self::JsValue> {
    let families = self
      .state
      .fonts
      .register_resolved(resource, self.key.as_deref(), self.retention, self.lease)
      .map_err(|error| tagged(ErrorCode::Font, format!("Failed to register font: {error}")));

    Ok(
      throwing(&env, families)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }
}

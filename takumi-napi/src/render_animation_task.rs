use std::sync::Arc;

use napi::bindgen_prelude::*;
use serde::de::{IgnoredAny, value::Error as ValueError};
use takumi_bindings_common::{
  number::round,
  options::{Animation, RenderAnimationOptions},
  source_cache::Pass,
};
use takumi_core::{Fonts, diagnostics::Warnings};

use crate::{
  NodeSource, deserialize_with_tracing, map_error,
  renderer::{AnimationScene, RendererState},
  warning::Work,
};

/// An animation's scenes and what they lay out with, read on the JS thread.
pub(crate) struct AnimationInput {
  scenes: Option<Vec<(NodeSource, u32)>>,
  state: Arc<RendererState>,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  pub(crate) fonts: Arc<Fonts>,
  /// The options, their scenes read into [`Self::scenes`].
  pub(crate) options: RenderAnimationOptions<IgnoredAny>,
  warnings: Warnings,
}

impl AnimationInput {
  /// Reads `options`, its scenes through napi so a scene's node stays a JS object until parsed.
  pub(crate) fn read(
    warnings: &Warnings,
    options: Object,
    listed_families: impl FnOnce(&mut Option<Vec<String>>),
    state: Arc<RendererState>,
  ) -> Result<Self> {
    let scenes = options
      .get::<Vec<AnimationScene>>("scenes")?
      .unwrap_or_default()
      .into_iter()
      .map(|scene| {
        let duration_ms = round::<u32, ValueError>("durationMs", scene.duration_ms)
          .map_err(|error| Error::new(Status::InvalidArg, error.to_string()))?;

        Ok((NodeSource::from_js(scene.node, warnings)?, duration_ms))
      })
      .collect::<Result<Vec<_>>>()?;
    let mut options: RenderAnimationOptions<IgnoredAny> = deserialize_with_tracing(options)?;

    if let Some(reason) = options.invalid() {
      return Err(Error::new(Status::InvalidArg, reason.to_owned()));
    }

    listed_families(&mut options.font_families);

    Ok(Self {
      scenes: Some(scenes),
      fonts: state.fonts.for_render(&options.font_scope),
      state,
      options,
      warnings: warnings.clone(),
    })
  }

  /// Each scene's render options and how long it shows, its HTML parsed.
  pub(crate) fn scenes(&mut self) -> Result<Animation<'_>> {
    let Some(scenes) = self.scenes.take() else {
      return Err(Error::from_reason("this render already used its scenes"));
    };
    let warnings = &self.warnings;

    self.options.animation(
      &self.fonts,
      &self.state.cache,
      warnings,
      scenes,
      |source| source.into_parts(&Default::default(), Pass::Render, warnings),
      map_error,
    )
  }
}

pub struct RenderAnimationTask(pub(crate) AnimationInput);

impl Work for RenderAnimationTask {
  type Output = Vec<u8>;
  type JsValue = Buffer;

  fn compute(&mut self) -> Result<Self::Output> {
    self.0.scenes()?.encode().map_err(map_error)
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.into())
  }
}

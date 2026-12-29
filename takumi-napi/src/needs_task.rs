use std::sync::Arc;

use napi::bindgen_prelude::*;
use takumi_bindings_common::{
  input::{ListedFont, ListedFonts, retain_svg},
  options::RenderOptions,
};
use takumi_bindings_common::{listed_needs, source_cache::Pass};
use takumi_core::{Fonts, diagnostics::Warnings};
use takumi_raster::needs;

use crate::{
  NodeSource, map_error, render_animation_task::AnimationInput, render_job::RenderJob,
  renderer::RendererState, warning::Work,
};

/// `fonts` with each font `listed` still loading registered as a pending face.
pub(crate) fn with_listed(fonts: Arc<Fonts>, listed: Option<&ListedFonts>) -> Arc<Fonts> {
  match listed {
    Some(listed) => Arc::new(listed.fonts(&fonts)),
    None => fonts,
  }
}

pub struct NeedsTask {
  job: RenderJob,
  listed: Option<ListedFonts>,
}

impl NeedsTask {
  pub(crate) fn new(
    source: NodeSource,
    mut options: RenderOptions,
    fonts: Option<Vec<ListedFont>>,
    state: Arc<RendererState>,
  ) -> Self {
    let listed = state.listed(&mut options.font_families, fonts);

    retain_svg(&mut options.images);

    let mut job = RenderJob::new(source, options, state);

    job.fonts = with_listed(job.fonts, listed.as_ref());

    Self { job, listed }
  }
}

impl Work for NeedsTask {
  type Output = takumi_raster::RenderNeeds;
  type JsValue = Unknown<'static>;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    Ok(needs(
      self
        .job
        .image(Pass::Needs, warnings)?
        .raster()
        .map_err(map_error)?,
      warnings,
    ))
  }

  fn resolve(&mut self, env: Env, output: Self::Output) -> Result<Self::JsValue> {
    env.to_js_value(&listed_needs(output, self.listed.as_ref()))
  }
}

/// Reads what every scene of an animation needs fetched before it renders.
pub struct AnimationNeedsTask {
  input: AnimationInput,
  listed: Option<ListedFonts>,
}

impl AnimationNeedsTask {
  pub(crate) fn read(
    warnings: &Warnings,
    options: Object,
    fonts: Option<Vec<ListedFont>>,
    state: Arc<RendererState>,
  ) -> Result<Self> {
    let mut listed = None;
    let mut input = AnimationInput::read(
      warnings,
      options,
      |families| listed = state.listed(families, fonts),
      Arc::clone(&state),
    )?;

    input.fonts = with_listed(input.fonts, listed.as_ref());
    retain_svg(&mut input.options.images);

    Ok(Self { input, listed })
  }
}

impl Work for AnimationNeedsTask {
  type Output = takumi_raster::RenderNeeds;
  type JsValue = Unknown<'static>;

  fn compute(&mut self, warnings: &Warnings) -> Result<Self::Output> {
    Ok(self.input.scenes(warnings)?.needs(warnings))
  }

  fn resolve(&mut self, env: Env, output: Self::Output) -> Result<Self::JsValue> {
    env.to_js_value(&listed_needs(output, self.listed.as_ref()))
  }
}

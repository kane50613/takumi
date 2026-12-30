//! A render of a node tree: its source, the fonts it draws with, and its options.

use std::{mem::take, sync::Arc};

use napi::bindgen_prelude::*;
use takumi_bindings_common::source_cache::Pass;
use takumi_bindings_common::{
  input::decode_images,
  options::{Image, RenderOptions},
};
use takumi_core::{Fonts, diagnostics::Warnings};

use crate::{NodeSource, map_error, renderer::RendererState};

/// A render of a node tree, read on the JS thread and drawn on a worker.
pub(crate) struct RenderJob {
  source: Option<NodeSource>,
  state: Arc<RendererState>,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  pub(crate) fonts: Arc<Fonts>,
  pub(crate) options: RenderOptions,
  warnings: Warnings,
}

impl RenderJob {
  pub(crate) fn new(
    source: NodeSource,
    options: RenderOptions,
    state: Arc<RendererState>,
    warnings: &Warnings,
  ) -> Self {
    Self {
      source: Some(source),
      fonts: state.fonts.for_render(&options.font_scope),
      state,
      options,
      warnings: warnings.clone(),
    }
  }

  pub(crate) fn image(&mut self, pass: Pass) -> Result<Image<'_>> {
    let Some(source) = self.source.take() else {
      return Err(Error::from_reason("this render already used its input"));
    };
    let (node, css) = source.into_parts(&self.state.sources, pass, &self.warnings)?;
    let mut options = take(&mut self.options);
    let stylesheet = options
      .stylesheet(&self.state.cache, css)
      .map_err(map_error)?;
    let images = decode_images(
      &self.warnings,
      &self.state.cache,
      &options.images.take().unwrap_or_default(),
    );
    Ok(Image {
      node,
      options,
      fonts: &self.fonts,
      cache: &self.state.cache,
      stylesheet,
      images,
      warnings: self.warnings.clone(),
    })
  }
}

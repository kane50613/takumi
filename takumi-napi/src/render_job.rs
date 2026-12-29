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
}

impl RenderJob {
  pub(crate) fn new(source: NodeSource, options: RenderOptions, state: Arc<RendererState>) -> Self {
    Self {
      source: Some(source),
      fonts: state.fonts.for_render(&options.font_scope),
      state,
      options,
    }
  }

  pub(crate) fn image(&mut self, pass: Pass, warnings: &Warnings) -> Result<Image<'_>> {
    let Some(source) = self.source.take() else {
      return Err(Error::from_reason("this render already used its input"));
    };
    let (node, css) = source.into_parts(&self.state.sources, pass, warnings)?;
    let mut options = take(&mut self.options);
    let stylesheet = options
      .stylesheet(&self.state.cache, css, warnings)
      .map_err(map_error)?;
    let images = decode_images(
      warnings,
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
    })
  }
}

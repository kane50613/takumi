//! A render of a node tree: its source, the fonts it draws with, and its options.

use std::sync::Arc;

use napi::bindgen_prelude::*;
use takumi_bindings_common::source_cache::Pass;
use takumi_bindings_common::{
  css_or_stylesheets,
  input::decode_images,
  options::{Draw, RenderOptions},
};
use takumi_core::{Fonts, diagnostics::Warnings, layout::node::Node};

use crate::{NodeSource, RenderInput, map_error, renderer::RendererState};

/// A render of a node tree, read on the JS thread and drawn on a worker.
pub(crate) struct RenderJob {
  input: Option<RenderInput>,
  state: Arc<RendererState>,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  pub(crate) fonts: Arc<Fonts>,
  pub(crate) options: RenderOptions,
}

impl RenderJob {
  pub(crate) fn new(
    source: NodeSource,
    mut options: RenderOptions,
    state: Arc<RendererState>,
  ) -> Self {
    let input = RenderInput::new(
      source,
      css_or_stylesheets(options.css.take(), options.stylesheets.take()),
      options.keyframes.take().unwrap_or_default(),
    );

    Self {
      input: Some(input),
      fonts: state.fonts.for_render(&options.font_scope),
      state,
      options,
    }
  }

  /// The raster options of the render.
  pub(crate) fn raster(
    &mut self,
    pass: Pass,
    warnings: &Warnings,
  ) -> Result<takumi_raster::RenderOptions<'_>> {
    let (options, node, draw) = self.inputs(pass, warnings)?;

    options.raster(node, draw).map_err(map_error)
  }

  /// The SVG options of the render.
  pub(crate) fn svg(&mut self, warnings: &Warnings) -> Result<takumi_svg::SvgOptions<'_>> {
    let (options, node, draw) = self.inputs(Pass::Render, warnings)?;

    options.svg(node, draw).map_err(map_error)
  }

  /// The options as they were read, the source parsed, and what it draws with.
  fn inputs(
    &mut self,
    pass: Pass,
    warnings: &Warnings,
  ) -> Result<(&RenderOptions, Node, Draw<'_>)> {
    let Some(input) = self.input.take() else {
      return Err(Error::from_reason("this render already used its input"));
    };
    let (node, stylesheet) = input.resolve(&self.state, pass, warnings)?;
    let images = decode_images(
      warnings,
      &self.state.cache,
      &self.options.images.take().unwrap_or_default(),
    );
    let draw = Draw {
      fonts: &self.fonts,
      cache: &self.state.cache,
      stylesheet,
      images,
    };

    Ok((&self.options, node, draw))
  }
}

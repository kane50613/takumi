use std::sync::Arc;

use napi::bindgen_prelude::*;
use serde::de::{IgnoredAny, value::Error as ValueError};
use takumi_bindings_common::{
  Scenes,
  input::decode_images,
  number::round,
  options::{Draw, RenderAnimationOptions},
  stylesheet,
};
use takumi_core::Fonts;
use takumi_raster::{RenderOptions, SequentialScene, write_animation};

use crate::{
  NodeSource, deserialize_with_tracing, map_error,
  renderer::{AnimationScene, RendererState},
  throwing,
  warning::{Reported, reported},
};

/// An animation's scene sources, each with how long it shows.
pub(crate) type AnimationSources = Vec<(NodeSource, u32)>;

/// Reads an animation's `options`, its scenes through napi so a scene's node stays a JS object
/// until parsed.
pub(crate) fn read_animation(
  options: Object,
) -> Result<(AnimationSources, RenderAnimationOptions<IgnoredAny>)> {
  let scenes = options
    .get::<Vec<AnimationScene>>("scenes")?
    .unwrap_or_default()
    .into_iter()
    .map(|scene| {
      let duration_ms = round::<u32, ValueError>("durationMs", scene.duration_ms)
        .map_err(|error| Error::new(Status::InvalidArg, error.to_string()))?;

      Ok((NodeSource::from_js(scene.node)?, duration_ms))
    })
    .collect::<Result<Vec<_>>>()?;
  let options: RenderAnimationOptions<IgnoredAny> = deserialize_with_tracing(options)?;

  if let Some(reason) = options.invalid() {
    return Err(Error::new(Status::InvalidArg, reason.to_owned()));
  }

  Ok((scenes, options))
}

/// An animation's scenes and what they lay out with, read on the JS thread.
pub(crate) struct AnimationInput {
  scenes: Option<AnimationSources>,
  state: Arc<RendererState>,
  /// The fonts as they were when the call was made, so a later change leaves this one alone.
  pub(crate) fonts: Arc<Fonts>,
  /// The options, their scenes read into [`Self::scenes`].
  pub(crate) options: RenderAnimationOptions<IgnoredAny>,
}

impl AnimationInput {
  /// Reads `options`, its scenes through napi so a scene's node stays a JS object until parsed.
  pub(crate) fn read(
    options: Object,
    listed_families: impl FnOnce(&mut Option<Vec<String>>),
    state: Arc<RendererState>,
  ) -> Result<Self> {
    let (scenes, mut options) = read_animation(options)?;

    listed_families(&mut options.font_families);

    Ok(Self {
      scenes: Some(scenes),
      fonts: state.fonts.for_render(&options.font_scope),
      state,
      options,
    })
  }

  /// Each scene's render options and how long it shows, its HTML parsed.
  pub(crate) fn scenes(&mut self) -> Result<Vec<(RenderOptions<'_>, u32)>> {
    let Some(scenes) = self.scenes.take() else {
      return Err(Error::from_reason("this render already used its scenes"));
    };
    let options = &mut self.options;
    let images = decode_images(
      &self.state.cache,
      &options.images.take().unwrap_or_default(),
    );
    let Scenes { nodes, css } = Scenes::read(scenes, options.css.take(), NodeSource::into_parts)?;
    let stylesheet = stylesheet(&self.state.cache, css).map_err(map_error)?;
    let draw = Draw {
      fonts: &self.fonts,
      cache: &self.state.cache,
      stylesheet,
      images,
    };

    self.options.frames(nodes, draw).map_err(map_error)
  }
}

pub struct RenderAnimationTask(pub(crate) AnimationInput);

impl Task for RenderAnimationTask {
  fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
    throwing(&env, Err(error))
  }
  type Output = Reported<Vec<u8>>;
  type JsValue = Reported<Buffer>;

  fn compute(&mut self) -> Result<Self::Output> {
    let options = &self.0.options;
    let format = options
      .format
      .unwrap_or_default()
      .raster(options.quality, options.lossless);
    let fps = options.fps;

    reported(move || {
      let scenes = self
        .0
        .scenes()?
        .into_iter()
        .map(|(options, duration_ms)| {
          SequentialScene::builder()
            .duration_ms(duration_ms)
            .options(options)
            .build()
        })
        .collect::<Vec<_>>();
      let mut buffer = Vec::new();

      write_animation(&scenes, fps, format, &mut buffer).map_err(map_error)?;

      Ok(buffer)
    })
  }

  fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
    Ok(output.map(Into::into))
  }
}

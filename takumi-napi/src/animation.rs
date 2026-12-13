//! An animation's options and scenes, read from JS.

use napi::bindgen_prelude::*;
use serde::de::{IgnoredAny, value::Error as ValueError};
use takumi_bindings_common::{number::round, options::RenderAnimationOptions};

use crate::{NodeSource, deserialize_with_tracing, renderer::AnimationScene};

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

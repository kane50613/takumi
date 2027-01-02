//! The page window a prepared tree emits through: what it paints, what it
//! owns, and the clip and translation that put it on the page.

pub(crate) use takumi_core::scene::{LineFrame, PageWindow as Window};
use takumi_core::{
  geometry::{Point, Rect},
  path::Path,
  style::{Affine, FillRule},
};

use crate::{
  emitter::Emitter,
  options::PdfError,
  writer::{surface::Surface, tagging::ContentTag},
};

/// One windowed emit: its clip, translation, window, and whether it repeats.
pub(crate) struct ContentWindow {
  /// Clip rect on the page, as `(x, y, width, height)`.
  pub(crate) clip: (f32, f32, f32, f32),
  /// Translation from content to page coordinates.
  pub(crate) translate: Point<f32>,
  pub(crate) window: Window,
  pub(crate) background_bleed: f32,
  /// A repeated occurrence is an artifact: the first one carried the tags.
  pub(crate) artifact: bool,
}

impl ContentWindow {
  pub(crate) fn emit(
    &self,
    mut emitter: Emitter<'_>,
    surface: &mut Surface,
  ) -> Result<(), PdfError> {
    let (x, y, width, height) = self.clip;
    let Some(path) = Rect::from_xywh(x, y, width, height).map(Path::from_rect) else {
      return Ok(());
    };

    if self.artifact {
      surface.start_tagged(ContentTag::Artifact);
    }
    surface.push_clip_path(&path, &FillRule::NonZero);
    surface.push_transform(&Affine::translation(self.translate.x, self.translate.y));
    emitter.window = self.window;
    emitter.background_bleed = self.background_bleed;
    emitter.emit(surface)?;
    surface.pop();
    surface.pop();
    if self.artifact {
      surface.end_tagged();
    }
    Ok(())
  }
}

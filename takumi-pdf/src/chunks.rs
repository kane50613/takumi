//! A scene's paint chunks, resolved once and indexed by height for each page window.

use takumi_core::{
  paint_chunk::{HeightIndex, PaintChunk},
  painter::OwnContent,
  scene::{NodePaint, SceneView},
};

use crate::window::Window;

/// One chunk with the box it paints and what that box paints inside itself.
pub(crate) struct ResolvedChunk<'s> {
  pub(crate) chunk: PaintChunk<'s>,
  pub(crate) content: OwnContent<'s>,
}

/// A scene's chunks in paint order, with the box owning each effect.
pub(crate) struct SceneChunks<'s> {
  pub(crate) chunks: Vec<ResolvedChunk<'s>>,
  pub(crate) owners: Vec<Option<&'s NodePaint>>,
  index: HeightIndex,
}

impl<'s> SceneChunks<'s> {
  pub(crate) fn new(scene: SceneView<'s>) -> Self {
    let chunks = PaintChunk::in_paint_order(scene.contexts);
    let owners = PaintChunk::effect_owners(&chunks, scene.properties);
    let chunks = chunks
      .into_iter()
      .map(|chunk| ResolvedChunk {
        content: OwnContent::of_paint(scene, chunk.node.resolve(scene.boxes), chunk.node),
        chunk,
      })
      .collect::<Vec<_>>();
    let index = HeightIndex::new(
      &chunks
        .iter()
        .map(|resolved| resolved.chunk.node.paint_bounds)
        .collect::<Vec<_>>(),
    );

    Self {
      chunks,
      owners,
      index,
    }
  }

  /// The chunks whose paint reaches `window`, in paint order.
  pub(crate) fn visible(&self, window: Window) -> Vec<&ResolvedChunk<'s>> {
    let mut indices = match window.y {
      Some((top, bottom)) => self.index.candidates(top, bottom),
      None => (0..self.chunks.len()).collect(),
    };

    indices.retain(|&index| !window.excludes_bounds(self.chunks[index].chunk.node.paint_bounds));
    indices
      .into_iter()
      .map(|index| &self.chunks[index])
      .collect()
  }
}

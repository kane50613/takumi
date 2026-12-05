//! A scene's paint chunks, resolved once and indexed by height for each page window.

use rustc_hash::FxHashMap;
use takumi_core::{
  layout::tree::RenderNode,
  paint_chunk::{ChunkPart, HeightIndex, PaintChunk},
  painter::OwnContent,
  scene::{NodePaint, SceneView},
};

use crate::window::Window;

/// One chunk with the box it paints and what that box paints inside itself.
pub(crate) struct ResolvedChunk<'s> {
  pub(crate) chunk: PaintChunk<'s>,
  pub(crate) node: Option<&'s RenderNode>,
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
    let raw_chunks = PaintChunk::in_paint_order(scene.contexts);
    let owners = PaintChunk::effect_owners(&raw_chunks, scene.properties);
    let mut resolved_nodes: FxHashMap<*const NodePaint, Option<&'s RenderNode>> =
      FxHashMap::with_capacity_and_hasher(raw_chunks.len() / 2, Default::default());
    let mut bounds = Vec::with_capacity(raw_chunks.len());
    let mut chunks = Vec::with_capacity(raw_chunks.len());

    for chunk in raw_chunks {
      let ptr = chunk.node as *const NodePaint;
      let node = *resolved_nodes
        .entry(ptr)
        .or_insert_with(|| scene.root.node_at_path(&chunk.node.path));
      let content = if chunk.part == ChunkPart::Content {
        node.map_or(OwnContent::None, |node| {
          OwnContent::of_paint(scene.root, node, chunk.node)
        })
      } else {
        OwnContent::None
      };

      bounds.push(chunk.node.paint_bounds);
      chunks.push(ResolvedChunk {
        chunk,
        node,
        content,
      });
    }

    let index = HeightIndex::new(&bounds);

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

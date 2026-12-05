//! Text boxes' inline layout, read from the fragment items layout left on each
//! box, resolved once for the page that shows it.

use std::{cell::RefCell, rc::Rc};

use rustc_hash::FxHashMap;
use takumi_core::{
  font_style::SizedFontStyle,
  geometry::{ComputedLayout as Layout, NodeId},
  layout::tree::RenderNode,
  paint_chunk::ChunkPart,
  painter::{OwnContent, PaintedInline},
  scene::SceneView,
};

use crate::{chunks::SceneChunks, options::PdfError};

/// A box and which of its fragments.
type FragmentKey = (NodeId, usize);

/// A text box's resolved runs, kept for the pages that show it.
struct PreparedInline<'c> {
  painted: PaintedInline<'c>,
  font_style: &'c SizedFontStyle<'c>,
}

/// The text boxes' resolved runs, resolved on first use and dropped once a page
/// goes by without using them.
pub(crate) struct InlineCache<'c> {
  boxes: FxHashMap<FragmentKey, &'c TextBox<'c>>,
  built: RefCell<FxHashMap<FragmentKey, Rc<PreparedInline<'c>>>>,
}

/// A text-bearing box's fragment in a prepared tree, with the resolved font style its inline layout
/// borrows.
pub(crate) struct TextBox<'t> {
  node: &'t RenderNode,
  key: FragmentKey,
  layout: Layout,
  font_style: SizedFontStyle<'t>,
}

impl<'t> TextBox<'t> {
  /// Collects text boxes from already-resolved scene chunks without re-walking the scene tree.
  pub(crate) fn collect_from_chunks(scene: SceneView<'t>, chunks: &SceneChunks<'t>) -> Vec<Self> {
    let mut boxes = Vec::new();

    for resolved in &chunks.chunks {
      if resolved.chunk.part != ChunkPart::Content {
        continue;
      }
      if !matches!(resolved.content, OwnContent::Inline(_)) {
        continue;
      }
      let Some(node) = resolved.node else {
        continue;
      };
      let paint = resolved.chunk.node;
      let Ok(layout) = scene.enter(paint) else {
        continue;
      };

      boxes.push(Self {
        node,
        key: (paint.node_id, paint.fragment_index),
        layout,
        font_style: SizedFontStyle::from_style(&node.context.style, &node.context),
      });
    }

    boxes
  }
}

impl<'c> InlineCache<'c> {
  pub(crate) fn new(boxes: &'c [TextBox<'c>]) -> Self {
    let mut map = FxHashMap::with_capacity_and_hasher(boxes.len(), Default::default());

    for text_box in boxes {
      map.insert(text_box.key, text_box);
    }

    Self {
      boxes: map,
      built: RefCell::default(),
    }
  }

  /// The layout of the fragment `key` names of a text box, built now if no page kept it.
  fn get(&self, key: FragmentKey) -> Result<Option<Rc<PreparedInline<'c>>>, PdfError> {
    if let Some(prepared) = self.built.borrow().get(&key) {
      return Ok(Some(Rc::clone(prepared)));
    }
    let Some(text_box) = self.boxes.get(&key) else {
      return Ok(None);
    };
    let Some(painted) =
      OwnContent::of(text_box.node).lay_out_inline(&text_box.font_style, text_box.layout)
    else {
      return Ok(None);
    };
    let prepared = Rc::new(PreparedInline {
      painted: painted.map_err(PdfError::Font)?,
      font_style: &text_box.font_style,
    });

    self.built.borrow_mut().insert(key, Rc::clone(&prepared));
    Ok(Some(prepared))
  }
}

/// Visits the inline layout of `content`, the text the box of `node` at `layout` paints: the one
/// `cache` holds, or one laid out now. `None` when the box lays out no runs.
pub(crate) fn visit_inline_layout<R>(
  cache: Option<&InlineCache<'_>>,
  (node, content): (&RenderNode, OwnContent<'_>),
  node_id: NodeId,
  layout: Layout,
  visit: impl FnOnce(&PaintedInline<'_>, &SizedFontStyle<'_>) -> R,
) -> Result<Option<R>, PdfError> {
  let key = (node_id, node.context.fragment_index());

  if let OwnContent::Inline(_) = content
    && let Some(prepared) = cache.map(|cache| cache.get(key)).transpose()?.flatten()
  {
    return Ok(Some(visit(&prepared.painted, prepared.font_style)));
  }
  let font_style = content.font_style(&node.context);

  content
    .lay_out_inline(&font_style, layout)
    .map(|painted| Ok(visit(&painted.map_err(PdfError::Font)?, &font_style)))
    .transpose()
}

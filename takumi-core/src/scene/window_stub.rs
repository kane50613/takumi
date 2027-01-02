//! Zero-sized page-window stand-ins when pagination is compiled out.

use crate::{
  geometry::Rect,
  paint_chunk::PaintChunk,
  painter::LineItem,
  scene::{NodePaint, SceneBounds, SceneView},
  style::Affine,
};

/// The content windows one emit walk filters by, in content coordinates.
#[derive(Clone, Copy, Default)]
pub struct PageWindow(());

impl PageWindow {
  /// Content-space page-area clip applied to foreign chunks when bleed is active.
  #[inline(always)]
  pub fn area(&self) -> Option<Rect<f32>> {
    None
  }

  /// Whether the vertical interval `[top, bottom)` lies outside the paint window.
  #[inline(always)]
  pub fn excludes(&self, _top: f32, _bottom: f32) -> bool {
    false
  }

  /// Whether `rect`, in the space of the box painting, lies outside.
  #[inline(always)]
  pub fn excludes_rect(&self, _rect: Rect<f32>) -> bool {
    false
  }

  /// Whether known device-space `bounds` lie outside the paint window.
  #[inline(always)]
  pub fn excludes_bounds(&self, _bounds: Option<SceneBounds>) -> bool {
    false
  }

  /// Whether a chunk laid out at `page_top` originates on another page.
  #[inline(always)]
  pub fn is_foreign(&self, _page_top: f32) -> bool {
    false
  }

  /// Whether `paint` originates on another page.
  #[inline(always)]
  pub fn is_foreign_node(&self, _paint: &NodePaint) -> bool {
    false
  }

  /// Whether `paint` is a foreign bleed fragment that this page omits.
  #[inline(always)]
  pub fn skips_bleed(&self, _paint: &NodePaint) -> bool {
    false
  }

  /// Whether this page draws a line's item.
  #[inline(always)]
  pub fn shows_line_item(&self, _item: LineItem) -> bool {
    true
  }

  /// Whether this page holds a point at height `y`.
  #[inline(always)]
  pub fn holds_point(&self, _y: f32, _page_top: f32) -> bool {
    true
  }

  /// Whether the line holding `item` belongs to another page.
  #[inline(always)]
  pub fn disowns_line(&self, _item: LineItem) -> bool {
    false
  }

  /// Narrows the paint window and the clip to a box clipping its overflow.
  #[inline(always)]
  pub fn narrow(&mut self, _top: f32, _bottom: f32) {}

  /// Vertical visible range in a box's local coordinates when `transform` is a pure translation.
  #[inline(always)]
  pub fn local_y_range(&self, _transform: Affine) -> Option<(f32, f32)> {
    None
  }

  /// Predicate testing whether a local `LineItem` is visible through this window.
  #[inline(always)]
  pub fn line_filter(
    self,
    _block_transform: Affine,
    _width: f32,
    _ink_reach: f32,
  ) -> impl Fn(LineItem) -> bool {
    |_| true
  }

  /// Resolves which chunks of `scene` can contribute to this window.
  #[inline(always)]
  pub fn visible_chunks<'s>(
    &self,
    _chunks: &[PaintChunk<'s>],
    _owners: &[Option<&'s NodePaint>],
    _scene: SceneView<'s>,
  ) -> ChunkWindows {
    ChunkWindows(())
  }
}

/// Per-chunk visibility windows returned by [`PageWindow::visible_chunks`].
#[derive(Clone, Copy, Default)]
pub struct ChunkWindows(());

impl ChunkWindows {
  /// The effective [`PageWindow`] for chunk `index`, or `None` if it should be skipped.
  #[inline(always)]
  pub fn window_for(&self, _index: usize) -> Option<PageWindow> {
    Some(PageWindow(()))
  }
}

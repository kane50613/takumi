//! Border boxes of the main document's named fragments on the pages that draw them.

use takumi_core::{
  geometry::{Point, Rect, Size},
  paint_property::{ClipId, ClipKind, PropertyTrees},
  painter::OwnContent,
  scene::{NodePaint, SceneView},
  style::{Affine, Visibility},
};

use crate::{emitter::DocumentState, options::PT_PER_PX, paint::shape_path};

/// The clipped border box of one element fragment, in points from the top left of its page.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub struct PageRect {
  /// The element's HTML id.
  pub id: String,
  /// One-based page in the output file.
  pub page: usize,
  /// Left edge.
  pub x: f32,
  /// Top edge.
  pub y: f32,
  /// Horizontal extent.
  pub width: f32,
  /// Vertical extent.
  pub height: f32,
}

struct PageRects<'a> {
  page: usize,
  translate: Point<f32>,
  clip: Rect<f32>,
  rects: &'a mut Vec<PageRect>,
}

impl DocumentState<'_> {
  pub(crate) fn record_rects(
    &self,
    scene: SceneView<'_>,
    page: usize,
    translate: Point<f32>,
    (x, y, w, h): (f32, f32, f32, f32),
  ) {
    let Some(rects) = &self.rects else { return };
    let Some(clip) = Rect::from_xywh(x - translate.x, y - translate.y, w, h) else {
      return;
    };
    let mut page = PageRects {
      page,
      translate,
      clip,
      rects: &mut rects.borrow_mut(),
    };
    scene.for_each_paint(|paint| page.record(scene, paint));
  }
}

impl PageRects<'_> {
  fn record(&mut self, scene: SceneView<'_>, paint: &NodePaint) {
    let Some(node) = scene.root.node_at_path(&paint.path) else {
      return;
    };
    let Ok(layout) = paint.layout(scene.results) else {
      return;
    };
    if paint.inline_layer.is_none()
      && let Some(id) = node.node.as_ref().and_then(|source| source.id())
      && node.context.style.inherited_data.visibility == Visibility::Visible
    {
      self.push(
        id,
        paint.transform,
        (Point::ZERO, layout.size),
        scene.properties,
        paint.properties.border_box.clip,
      );
    }
    if paint.inline_layer.is_some() || node.should_create_inline_layout() {
      let content = OwnContent::of_paint(scene.root, node, paint);
      let font_style = content.font_style(&node.context);
      if let Some(items) = content.fragment_items(&font_style, layout) {
        for (id, origin, size) in items.named_rects(&content) {
          self.push(
            id,
            paint.transform,
            (origin, size),
            scene.properties,
            paint.properties.contents.clip,
          );
        }
      }
    }
  }

  fn push(
    &mut self,
    id: &str,
    transform: Affine,
    (origin, size): (Point<f32>, Size<f32>),
    properties: &PropertyTrees,
    clip: Option<ClipId>,
  ) {
    let Some(clip) = clipped(self.clip, properties, clip) else {
      return;
    };
    let rect = if size.width == 0.0 || size.height == 0.0 {
      let (x, y) = transform.transform_point(origin.x, origin.y);
      if !(clip.left..clip.right).contains(&x) || !(clip.top..clip.bottom).contains(&y) {
        return;
      }
      Rect::from_xywh(x, y, 0.0, 0.0)
    } else {
      Rect::from_xywh(origin.x, origin.y, size.width, size.height)
        .and_then(|rect| rect.transformed(transform))
        .and_then(|rect| rect.intersection(&clip))
    };
    if let Some(rect) = rect {
      self.rects.push(PageRect {
        id: id.to_owned(),
        page: self.page,
        x: (rect.left + self.translate.x) * PT_PER_PX,
        y: (rect.top + self.translate.y) * PT_PER_PX,
        width: rect.width() * PT_PER_PX,
        height: rect.height() * PT_PER_PX,
      });
    }
  }
}

/// Nonrectangular clips contribute their axis-aligned bounds.
fn clipped(
  mut rect: Rect<f32>,
  properties: &PropertyTrees,
  mut clip: Option<ClipId>,
) -> Option<Rect<f32>> {
  while let Some(id) = clip {
    let node = properties.clip(id);
    clip = node.parent;
    if let ClipKind::Shape(shape) | ClipKind::ClipPath(shape) = &node.kind {
      let bounds = shape_path(shape, Point::ZERO)?
        .compute_tight_bounds()?
        .transformed(node.transform)?;
      rect = rect.intersection(&bounds)?;
    }
  }
  Some(rect)
}

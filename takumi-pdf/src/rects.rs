//! Border boxes of the main document's named fragments on the pages that draw them.

use takumi_core::{
  geometry::{Point, Rect, Size},
  paint_property::{ClipId, ClipKind, PropertyTrees},
  painter::{FillShape, LineItem, OwnContent},
  scene::{NodePaint, SceneView},
  style::Visibility,
};

use crate::{
  emitter::{DocumentState, vertical_extent},
  options::PT_PER_PX,
  paint::shape_path,
  window::{ContentWindow, LineFrame, Window},
};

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
  window: Window,
  rects: &'a mut Vec<PageRect>,
}

impl DocumentState<'_> {
  /// Records the named fragments `content` shows of `scene` on output page `page`.
  pub(crate) fn record_rects(&self, scene: SceneView<'_>, page: usize, content: &ContentWindow) {
    let Some(rects) = &self.rects else { return };
    let (x, y, width, height) = content.clip;
    let translate = content.translate;
    // The page's own top, which subtracting the translation again would round.
    let top = content.window.y.map_or(y - translate.y, |(top, _)| top);
    let Some(clip) = Rect::from_xywh(x - translate.x, top, width, height) else {
      return;
    };
    let mut page = PageRects {
      page,
      translate,
      clip,
      window: content.window,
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
      self.push_box(id, paint, layout.size, scene.properties);
    }
    if paint.inline_layer.is_some() || node.should_create_inline_layout() {
      let content = OwnContent::of_paint(scene.root, node, paint);
      let font_style = content.font_style(&node.context);
      if let Some(items) = content.fragment_items(&font_style, layout) {
        let frame = LineFrame {
          transform: paint.transform,
          left: 0.0,
          right: layout.size.width,
        };
        for (id, origin, size, line) in items.named_rects(&content) {
          self.push_line(id, paint, (origin, size), (line, frame), scene.properties);
        }
      }
    }
  }

  fn push_box(&mut self, id: &str, paint: &NodePaint, size: Size<f32>, properties: &PropertyTrees) {
    let Some((clip, _)) = self.clipped(properties, paint.properties.border_box.clip) else {
      return;
    };
    if size.has_area() {
      self.push(id, paint, (Point::ZERO, size), &clip);
      return;
    }
    let (_, y) = paint.transform.transform_point(0.0, 0.0);
    if self.window.holds_point(y, paint.page_top) {
      self.push(id, paint, (Point::ZERO, Size::ZERO), &clip);
    }
  }

  fn push_line(
    &mut self,
    id: &str,
    paint: &NodePaint,
    (origin, size): (Point<f32>, Size<f32>),
    (line, frame): (LineItem, LineFrame),
    properties: &PropertyTrees,
  ) {
    let Some((clip, mut window)) = self.clipped(properties, paint.properties.contents.clip) else {
      return;
    };
    window.frame = Some(frame);
    let shown = if size.has_area() {
      window.shows_line_item(line)
    } else {
      !window.disowns_line(line)
    };
    if shown {
      self.push(id, paint, (origin, size), &clip);
    }
  }

  /// Adds the part of a rect inside `clip`, or its top left corner when the rect has no area.
  fn push(
    &mut self,
    id: &str,
    paint: &NodePaint,
    (origin, size): (Point<f32>, Size<f32>),
    clip: &Rect<f32>,
  ) {
    let Some(rect) = Rect::from_xywh(origin.x, origin.y, size.width, size.height)
      .and_then(|rect| rect.transformed(paint.transform))
      .and_then(|rect| overlap(&rect, clip))
    else {
      return;
    };
    let shown = if size.has_area() {
      Size::new(rect.width(), rect.height())
    } else {
      Size::ZERO
    };
    if size.has_area() && !shown.has_area() {
      return;
    }
    self.rects.push(PageRect {
      id: id.to_owned(),
      page: self.page,
      x: (rect.left + self.translate.x) * PT_PER_PX,
      y: (rect.top + self.translate.y) * PT_PER_PX,
      width: shown.width * PT_PER_PX,
      height: shown.height * PT_PER_PX,
    });
  }

  /// The page's clip and window inside `clip` and the clips around it. Nonrectangular clips
  /// contribute their axis-aligned bounds.
  fn clipped(
    &self,
    properties: &PropertyTrees,
    mut clip: Option<ClipId>,
  ) -> Option<(Rect<f32>, Window)> {
    let (mut rect, mut window) = (self.clip, self.window);

    while let Some(id) = clip {
      let node = properties.clip(id);
      clip = node.parent;
      if let ClipKind::Shape(shape) | ClipKind::ClipPath(shape) = &node.kind {
        rect = overlap(&rect, &shape_bounds(shape)?.transformed(node.transform)?)?;
        if node.transform.only_translation()
          && let Some((top, bottom)) = vertical_extent(shape)
        {
          window.narrow(node.transform.y + top, node.transform.y + bottom);
        }
      }
    }
    Some((rect, window))
  }
}

fn shape_bounds(shape: &FillShape) -> Option<Rect<f32>> {
  match shape {
    FillShape::Rect(size) => Rect::from_xywh(0.0, 0.0, size.width, size.height),
    _ => shape_path(shape, Point::ZERO)?.compute_tight_bounds(),
  }
}

/// The rect both cover, without area where they only touch.
fn overlap(a: &Rect<f32>, b: &Rect<f32>) -> Option<Rect<f32>> {
  Rect::from_ltrb(
    a.left.max(b.left),
    a.top.max(b.top),
    a.right.min(b.right),
    a.bottom.min(b.bottom),
  )
}

//! The page window a paint walk filters by: what chunks and lines a page shows, what foreign
//! bleed it skips or clips, and how filters and backdrops widen the input a page needs.

use crate::{
  geometry::{Point, Rect},
  paint_chunk::PaintChunk,
  paint_property::{ClipId, EffectKind, PropertyTrees},
  painter::{FillShape, LineItem},
  scene::{NodePaint, SceneBounds, SceneView},
  style::{Affine, Filter, MapDirection, map_filter_bounds_at},
};

/// The transform a box's lines paint under, and the horizontal span they take in its space.
#[derive(Clone, Copy)]
pub struct LineFrame {
  /// The transform from the box's space into scene coordinates.
  pub transform: Affine,
  /// Left edge of the box's line span in its space.
  pub left: f32,
  /// Right edge of the box's line span in its space.
  pub right: f32,
}

impl LineFrame {
  /// `item` in the space the transform maps into: its extent and line box across the span, and
  /// its baseline at the span's middle.
  pub fn map(self, item: LineItem) -> LineItem {
    let y = |x: f32, y: f32| self.transform.transform_point(x, y).1;
    let extent = |top: f32, bottom: f32| {
      let corners = [
        y(self.left, top),
        y(self.right, top),
        y(self.left, bottom),
        y(self.right, bottom),
      ];

      (
        corners.into_iter().fold(f32::INFINITY, f32::min),
        corners.into_iter().fold(f32::NEG_INFINITY, f32::max),
      )
    };
    let (top, bottom) = extent(item.top, item.bottom);

    LineItem {
      baseline: y((self.left + self.right) / 2.0, item.baseline),
      top,
      bottom,
      line: extent(item.line.0, item.line.1),
    }
  }
}

/// The content windows one emit walk filters by, in content coordinates.
#[derive(Clone, Copy, Default)]
pub struct PageWindow {
  /// The vertical paint window `[top, bottom)`, outside which nothing paints.
  pub y: Option<(f32, f32)>,
  /// Content-space top of the page slice when painting paginated document content.
  /// Chunks whose `page_top` differs originate on another page.
  pub page_top: Option<f32>,
  /// Content-space page-area clip applied to foreign chunks when bleed is active.
  pub area: Option<Rect<f32>>,
  /// The text-line ownership window, so a line's text lands on one page.
  pub lines: Option<(f32, f32)>,
  /// The extent the boxes clipping their overflow leave, which [`Self::narrow`] sets.
  pub clip: Option<(f32, f32)>,
  /// How the box painting maps its lines into these windows when it paints under a transform:
  /// the transform and the horizontal span its lines take.
  pub frame: Option<LineFrame>,
}

impl PageWindow {
  /// Whether the vertical interval `[top, bottom)` lies outside the paint window.
  pub fn excludes(&self, top: f32, bottom: f32) -> bool {
    self.y.is_some_and(|(y0, y1)| bottom <= y0 || top >= y1)
  }

  /// Whether `rect`, in the space of the box painting, lies outside.
  pub fn excludes_rect(&self, rect: Rect<f32>) -> bool {
    let rect = match self.frame {
      Some(frame) => rect.transformed(frame.transform),
      None => Some(rect),
    };

    rect.is_some_and(|rect| self.excludes(rect.top, rect.bottom))
  }

  /// Whether known device-space `bounds` lie outside the paint window.
  pub fn excludes_bounds(&self, bounds: Option<SceneBounds>) -> bool {
    bounds.is_some_and(|b| self.excludes(b.top as f32, b.bottom as f32))
  }

  /// Whether a chunk laid out at `page_top` originates on another page.
  pub fn is_foreign(&self, page_top: f32) -> bool {
    self.page_top.is_some_and(|top| top != page_top)
  }

  /// Whether `paint` is a foreign bleed fragment that this page omits.
  pub fn skips_bleed(&self, paint: &NodePaint) -> bool {
    self.is_foreign(paint.page_top) && paint.in_bleed
  }

  /// Whether this page draws a line's item: any part of it the clips leave, on the page that owns
  /// its line and on every other page its line box reaches, as Blink paints a line on each page it
  /// shows on.
  pub fn shows_line_item(&self, item: LineItem) -> bool {
    let item = self.in_window(item);
    let (line_top, line_bottom) = item.line;

    !self.excludes(item.top, item.bottom)
      && (!self.disowns(item) || !self.excludes(line_top, line_bottom))
  }

  /// Whether this page holds a point at height `y` that was laid out on the page starting at
  /// `page_top`. A point where two pages meet stays on the upper one when it was laid out there.
  pub fn holds_point(&self, y: f32, page_top: f32) -> bool {
    self.lines.is_none_or(|(y0, y1)| {
      if page_top < y {
        y > y0 && y <= y1
      } else {
        y >= y0 && y < y1
      }
    })
  }

  /// Whether the line holding `item` belongs to another page.
  pub fn disowns_line(&self, item: LineItem) -> bool {
    self.disowns(self.in_window(item))
  }

  /// A line belongs to the page holding its baseline, or the middle of the part a clip leaves
  /// when the clip cuts its baseline away. Blink has no owner and draws a line's text on every page
  /// it shows on, so a PDF Chromium prints repeats it. Here one page holds its text, and the others
  /// draw outlines.
  fn disowns(&self, item: LineItem) -> bool {
    let height = match self.clip {
      Some((top, bottom)) if item.baseline < top || item.baseline >= bottom => {
        (item.top.max(top) + item.bottom.min(bottom)) / 2.0
      }
      _ => item.baseline,
    };

    self
      .lines
      .is_some_and(|(y0, y1)| height < y0 || height >= y1)
  }

  fn in_window(&self, item: LineItem) -> LineItem {
    self.frame.map_or(item, |frame| frame.map(item))
  }

  /// Narrows the paint window and the clip to a box clipping its overflow.
  pub fn narrow(&mut self, top: f32, bottom: f32) {
    let narrowed = |(from, to): (f32, f32)| (from.max(top), to.min(bottom));

    self.y = self.y.map(narrowed);
    self.clip = Some(self.clip.map_or((top, bottom), narrowed));
  }

  /// Narrows this window by every axis-aligned clip in `clip`'s ancestor chain.
  pub fn narrow_by_clips(&mut self, properties: &PropertyTrees, mut clip: Option<ClipId>) {
    while let Some(id) = clip {
      let node = properties.clip(id);
      clip = node.parent;
      if let Some(shape) = node.kind.shape()
        && node.transform.only_translation()
        && let Some((top, bottom)) = Self::vertical_extent(shape)
      {
        self.narrow(node.transform.y + top, node.transform.y + bottom);
      }
    }
  }

  /// How far `shape` reaches down from its origin, as `(top, bottom)`.
  pub fn vertical_extent(shape: &FillShape) -> Option<(f32, f32)> {
    match shape {
      FillShape::Rect(size) => Some((0.0, size.height)),
      FillShape::RoundedRect { size, offset, .. } => Some((offset.y, offset.y + size.height)),
      FillShape::Ellipse { center, radius } => Some((center.y - radius.y, center.y + radius.y)),
      FillShape::Contoured(clip) => Some((clip.offset.y, clip.offset.y + clip.size.height)),
      FillShape::Path { .. } => None,
    }
  }

  /// Page-space clip `(x, y, width, height)` for foreign chunks, shifted by `translate`.
  pub fn foreign_clip_in(&self, translate: Point<f32>) -> Option<(f32, f32, f32, f32)> {
    self.area.map(|area| {
      (
        area.left + translate.x,
        area.top + translate.y,
        area.width(),
        area.height(),
      )
    })
  }

  /// Vertical visible range in a box's local coordinates when `transform` is a pure translation.
  pub fn local_y_range(&self, transform: Affine) -> Option<(f32, f32)> {
    transform
      .only_translation()
      .then_some(self.y)
      .flatten()
      .map(|(top, bottom)| (top - transform.y, bottom - transform.y))
  }

  /// Returns a window widened vertically by `reach` px, for ink such as text shadows or strokes.
  pub fn expanded_y(mut self, reach: f32) -> Self {
    if reach > 0.0 {
      if let Some((y0, y1)) = self.y {
        self.y = Some((y0 - reach, y1 + reach));
      }
      if let Some((l0, l1)) = self.lines {
        self.lines = Some((l0 - reach, l1 + reach));
      }
    }
    self
  }

  /// Predicate testing whether a local `LineItem` of a block at scene transform `block_transform`
  /// and border-box `width` is visible through this window.
  pub fn line_filter(self, block_transform: Affine, width: f32) -> impl Fn(LineItem) -> bool {
    let (window, offset_y) = if block_transform.only_translation() {
      (
        Self {
          frame: None,
          ..self
        },
        block_transform.y,
      )
    } else {
      (
        Self {
          frame: Some(LineFrame {
            transform: block_transform,
            left: 0.0,
            right: width,
          }),
          ..self
        },
        0.0,
      )
    };

    move |item| window.shows_line_item(item.below(offset_y))
  }

  /// Resolves which chunks of `scene` can contribute to this window, preserving chunks needed as
  /// input to visible pixel-moving filters and backdrop filters.
  pub fn visible_chunks<'s>(
    &self,
    chunks: &[PaintChunk<'s>],
    owners: &[Option<&'s NodePaint>],
    scene: SceneView<'s>,
  ) -> ChunkWindows {
    if self.y.is_none() && self.page_top.is_none() {
      return ChunkWindows::All(*self);
    }

    let root_need = match self.y {
      Some((y0, y1)) => VerticalNeed::Range(y0, y1),
      None => VerticalNeed::Unbounded,
    };
    let effect_needs = compute_effect_needs(root_need, owners, scene);

    // Check if any visible group has a backdrop-filter that samples earlier chunks.
    let mut backdrop_need = VerticalNeed::Hidden;
    let mut visible_backdrops = vec![false; scene.properties.effect_count()];
    let mut has_visible_backdrop = false;

    for id in scene.properties.effect_ids() {
      let effect = scene.properties.effect(id);
      if effect.kind != EffectKind::Group {
        continue;
      }
      let Some(owner) = owners[id.index()] else {
        continue;
      };
      let context = &owner.resolve(scene.boxes).get().context;
      let backdrop = &context.style.misc1_data.backdrop_filter;
      if backdrop.is_empty() {
        continue;
      }
      let need = effect_needs[id.index()];
      if need.excludes_bounds(owner.paint_bounds) {
        continue;
      }

      has_visible_backdrop = true;
      visible_backdrops[id.index()] = true;
      let sampled = match (owner.paint_bounds, need) {
        _ if has_reference_filter(backdrop) => VerticalNeed::Unbounded,
        (None, _) => VerticalNeed::Unbounded,
        (Some(ob), VerticalNeed::Unbounded) => {
          let rev = map_filter_bounds_at(
            backdrop,
            ob,
            ob,
            context.zoom(),
            owner.transform,
            MapDirection::Reverse,
          );
          let u = ob.union(rev);
          VerticalNeed::Range(u.top as f32, u.bottom as f32)
        }
        (Some(ob), VerticalNeed::Range(ny0, ny1)) => {
          let vis = SceneBounds {
            left: ob.left,
            right: ob.right,
            top: ob.top.max(clamp_i32(ny0.floor())),
            bottom: ob.bottom.min(clamp_i32(ny1.ceil())),
          };
          if vis.top < vis.bottom {
            let rev = map_filter_bounds_at(
              backdrop,
              vis,
              ob,
              context.zoom(),
              owner.transform,
              MapDirection::Reverse,
            );
            let u = vis.union(rev);
            VerticalNeed::Range(u.top as f32, u.bottom as f32)
          } else {
            VerticalNeed::Hidden
          }
        }
        (Some(_), VerticalNeed::Hidden) => VerticalNeed::Hidden,
      };
      backdrop_need = backdrop_need.union(sampled);
    }

    let (last_backdrop_chunk, pre_backdrop_root, pre_backdrop_effects) = if has_visible_backdrop {
      let last = chunks
        .iter()
        .rposition(|chunk| {
          let mut cur = chunk.state().effect;
          while let Some(id) = cur {
            if visible_backdrops[id.index()] {
              return true;
            }
            cur = scene.properties.effect(id).parent;
          }
          false
        })
        .unwrap_or(0);
      let pre_root = root_need.union(backdrop_need);
      let pre_effects = compute_effect_needs(pre_root, owners, scene);
      (last, pre_root, pre_effects)
    } else {
      (0, root_need, Vec::new())
    };

    let mut per_chunk = Vec::with_capacity(chunks.len());
    for (index, chunk) in chunks.iter().enumerate() {
      if self.skips_bleed(chunk.node) {
        per_chunk.push(None);
        continue;
      }
      let need = if has_visible_backdrop && index < last_backdrop_chunk {
        chunk
          .state()
          .effect
          .map_or(pre_backdrop_root, |id| pre_backdrop_effects[id.index()])
      } else {
        chunk
          .state()
          .effect
          .map_or(root_need, |id| effect_needs[id.index()])
      };
      if need.excludes_bounds(chunk.node.paint_bounds) {
        per_chunk.push(None);
      } else {
        per_chunk.push(need.to_window(*self));
      }
    }

    ChunkWindows::Filtered(per_chunk)
  }
}

/// Per-chunk visibility windows returned by [`PageWindow::visible_chunks`].
pub enum ChunkWindows {
  /// No page culling is active; every chunk paints with the same window.
  All(PageWindow),
  /// Per-chunk effective window, or `None` when the chunk cannot contribute to the page.
  Filtered(Vec<Option<PageWindow>>),
}

impl ChunkWindows {
  /// The effective [`PageWindow`] for chunk `index`, or `None` if it should be skipped.
  pub fn window_for(&self, index: usize) -> Option<PageWindow> {
    match self {
      Self::All(window) => Some(*window),
      Self::Filtered(windows) => windows.get(index).copied().flatten(),
    }
  }
}

#[derive(Clone, Copy)]
enum VerticalNeed {
  Hidden,
  Range(f32, f32),
  Unbounded,
}

impl VerticalNeed {
  fn excludes_bounds(self, bounds: Option<SceneBounds>) -> bool {
    match self {
      Self::Hidden => true,
      Self::Unbounded => false,
      Self::Range(y0, y1) => {
        bounds.is_some_and(|b| (b.bottom as f32) <= y0 || (b.top as f32) >= y1)
      }
    }
  }

  fn union(self, other: Self) -> Self {
    match (self, other) {
      (Self::Hidden, x) | (x, Self::Hidden) => x,
      (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
      (Self::Range(a0, a1), Self::Range(b0, b1)) => Self::Range(a0.min(b0), a1.max(b1)),
    }
  }

  fn to_window(self, base: PageWindow) -> Option<PageWindow> {
    match self {
      Self::Hidden => None,
      Self::Unbounded => Some(PageWindow {
        y: None,
        lines: None,
        ..base
      }),
      Self::Range(y0, y1) => {
        if base.y == Some((y0, y1)) {
          Some(base)
        } else {
          Some(PageWindow {
            y: Some((y0, y1)),
            lines: Some((y0, y1)),
            ..base
          })
        }
      }
    }
  }
}

fn has_reference_filter(filters: &[Filter]) -> bool {
  filters.iter().any(|filter| match filter {
    Filter::Url(_) => true,
    #[cfg(feature = "svg")]
    Filter::Reference(_) => true,
    _ => false,
  })
}

fn clamp_i32(value: f32) -> i32 {
  if !value.is_finite() {
    if value.is_sign_negative() {
      i32::MIN
    } else {
      i32::MAX
    }
  } else {
    value.clamp(i32::MIN as f32, i32::MAX as f32) as i32
  }
}

fn compute_effect_needs(
  root_need: VerticalNeed,
  owners: &[Option<&NodePaint>],
  scene: SceneView<'_>,
) -> Vec<VerticalNeed> {
  let count = scene.properties.effect_count();
  let mut needs = vec![root_need; count];

  for id in scene.properties.effect_ids() {
    let effect = scene.properties.effect(id);
    let parent_need = effect.parent.map_or(root_need, |p| needs[p.index()]);
    if matches!(parent_need, VerticalNeed::Hidden) {
      needs[id.index()] = VerticalNeed::Hidden;
      continue;
    }
    if effect.kind != EffectKind::Filter {
      needs[id.index()] = parent_need;
      continue;
    }
    let Some(owner) = owners[id.index()] else {
      needs[id.index()] = VerticalNeed::Unbounded;
      continue;
    };
    let context = &owner.resolve(scene.boxes).get().context;
    let filters = &context.style.misc1_data.filter;
    if has_reference_filter(filters) {
      needs[id.index()] = VerticalNeed::Unbounded;
      continue;
    }
    if parent_need.excludes_bounds(effect.bounds) {
      needs[id.index()] = VerticalNeed::Hidden;
      continue;
    }
    if !filters.iter().any(Filter::moves_pixels) {
      needs[id.index()] = parent_need;
      continue;
    }
    needs[id.index()] = match (parent_need, effect.content_bounds) {
      (VerticalNeed::Range(py0, py1), Some(cb)) => {
        let target = SceneBounds {
          left: cb.left,
          right: cb.right,
          top: clamp_i32(py0.floor()),
          bottom: clamp_i32(py1.ceil()),
        };
        let mapped = map_filter_bounds_at(
          filters,
          target,
          cb,
          context.zoom(),
          owner.transform,
          MapDirection::Reverse,
        );
        VerticalNeed::Range(mapped.top as f32, mapped.bottom as f32)
      }
      _ => VerticalNeed::Unbounded,
    };
  }

  needs
}

//! Offsets are logical until CSS reorders the runs. A cluster may cover several addressable
//! characters, but only its first character places the outline.
use std::ops::Range;

use super::{Span, owner};
use crate::{
  context::BoxStyle,
  fonts::{font_baseline::FontBaseline as Baseline, shaping::shape_result_view::ShapeResultView},
  geometry::Rect,
  layout::{
    inline::{inline_item::InlineItemType, inline_node_data::InlineNodeData},
    tree::BoxRef,
  },
  resources::font::PrimaryFontMetrics as Metrics,
  style::{
    Affine, AlignmentBaseline as Align, Angle, BaselineShift, Direction,
    DominantBaseline as Dominant, Length, TextAnchor,
  },
  svg::{
    layout::budget::Budget,
    length::{LengthAxis, SvgLengthContext},
  },
  text::bidi_paragraph::BidiParagraph,
};

#[derive(Default)]
pub(super) struct Line<'a> {
  pub(super) runs: Vec<Run<'a>>,
  places: Vec<Place>,
}

pub(super) struct Run<'a> {
  pub(super) node: BoxRef<'a>,
  pub(super) shape: ShapeResultView,
  pub(super) metrics: Option<Metrics>,
  pub(super) transform: Affine,
  pub(super) origin: (f32, f32),
  pub(super) width: f32,
  ascent: f32,
  chars: Range<usize>,
  order: usize,
}

#[derive(Default)]
struct Place {
  run: usize,
  middle: bool,
  split: bool,
  anchor: bool,
  path: Option<usize>,
  absolute: [Option<f32>; 2],
  angle: f32,
  x: f32,
  y: f32,
  width: f32,
  scale: f32,
  shift: f32,
  adjusted: bool,
  boundary: bool,
}

struct BoxMetrics {
  font: Option<Metrics>,
  baseline: Baseline,
  rise: f32,
  shift: f32,
  ascent: f32,
}

impl BoxMetrics {
  fn new(context: &BoxStyle, parent: Option<&Self>, root: Option<Baseline>) -> Self {
    let style = &context.style;
    let font = context.primary_font_metrics(style, context.font_size());
    let dominant = style.svg_inherited_data.dominant_baseline;
    let baseline = match dominant {
      Dominant::NoChange => parent.map_or(Baseline::Alphabetic, |p| p.baseline),
      Dominant::Ideographic => Baseline::IdeographicUnder,
      Dominant::Hanging => Baseline::Hanging,
      Dominant::Mathematical => Baseline::Math,
      Dominant::Central => Baseline::Central,
      Dominant::Middle => Baseline::XMiddle,
      Dominant::TextAfterEdge => Baseline::TextUnder,
      Dominant::TextBeforeEdge => Baseline::TextOver,
      _ => Baseline::Alphabetic,
    };
    let align = match style.svg_data.alignment_baseline {
      Align::Auto | Align::Baseline => baseline,
      Align::BeforeEdge | Align::TextBeforeEdge => Baseline::TextOver,
      Align::AfterEdge | Align::TextAfterEdge => Baseline::TextUnder,
      Align::Middle => Baseline::XMiddle,
      Align::Central => Baseline::Central,
      Align::Ideographic => Baseline::IdeographicUnder,
      Align::Alphabetic => Baseline::Alphabetic,
      Align::Hanging => Baseline::Hanging,
      Align::Mathematical => Baseline::Math,
    };
    let height = font.map_or(0., Metrics::float_height);
    let delta = match &style.svg_misc_data.baseline_shift {
      BaselineShift::Length(v) => -v.used_px(context.zoom(), context.font_size()),
      BaselineShift::Super => -height / 2.,
      BaselineShift::Sub => height / 2.,
    };
    let above = |b| font.map_or(0., |m| m.float_ascent(b));
    let rise = above(baseline) - above(align);
    let shift = parent.map_or(0., |p| p.shift) + delta + (rise - parent.map_or(0., |p| p.rise));
    let ascent = above(if dominant == Dominant::Auto {
      root.unwrap_or(baseline)
    } else {
      baseline
    });
    Self {
      font,
      baseline,
      rise,
      shift,
      ascent,
    }
  }
}

struct List<'a> {
  id: usize,
  first: usize,
  context: &'a BoxStyle,
  inside: bool,
  values: &'a [Length],
}

/// Each axis can exhaust an inner list at a different character. Popping it reveals the
/// enclosing list at the current offset. Rotation repeats its last entry instead.
#[derive(Default)]
struct Cursor<'a> {
  axes: [Vec<List<'a>>; 4],
  rotations: Vec<(usize, usize, &'a [f32])>,
  local: usize,
  delta: (f32, f32),
}

impl Cursor<'_> {
  fn next(
    &mut self,
    i: usize,
    units: SvgLengthContext,
    path: Option<(usize, usize)>,
    spaced: bool,
  ) -> Place {
    let Self {
      axes,
      rotations,
      delta,
      ..
    } = self;
    let mut values = [None; 4];
    let mut local_x = false;
    for (n, axis) in axes.iter_mut().enumerate() {
      while let Some(list) = axis.last() {
        if let Some(v) = list.values.get(i - list.first) {
          let direction = if n % 2 == 0 {
            LengthAxis::X
          } else {
            LengthAxis::Y
          };
          values[n] = Some(units.resolve(v, direction, list.context.cascade_sizing()));
          local_x |= list.inside && n == 0;
          break;
        }
        axis.pop();
      }
    }
    let [mut x, mut y, dx, dy] = values;
    let entry = path.is_some_and(|(_, at)| at == i);
    let anchor = i == 0
      || entry
      || if self.local > 0 {
        local_x
      } else {
        x.is_some() || y.is_some()
      };
    if entry || i == 0 {
      x.get_or_insert(0.);
    }
    if path.is_some() {
      y = None;
    }
    if x.is_some() {
      delta.0 = 0.;
    }
    if entry || y.is_some() {
      delta.1 = 0.;
    }
    delta.0 += dx.unwrap_or_default();
    delta.1 += dy.unwrap_or_default();
    let angle = rotations
      .last()
      .map(|(_, at, list)| list[(i - at).min(list.len() - 1)]);
    let starts = spaced || path.is_some() || angle.is_some() || values.iter().any(Option::is_some);

    Place {
      anchor,
      split: starts,
      absolute: [x, y],
      x: delta.0,
      y: delta.1,
      angle: angle.unwrap_or_default(),
      path: path.map(|v| v.0),
      scale: 1.,
      ..Default::default()
    }
  }
}

impl<'a> Line<'a> {
  pub(super) fn layout(
    &mut self,
    root: BoxRef<'a>,
    data: &InlineNodeData<'a>,
    spans: &[Span],
    viewport: Rect<f32>,
    budget: &mut Budget,
  ) -> Option<Rect<f32>> {
    let units = SvgLengthContext::new(viewport);
    let mut boxes: Vec<(usize, BoxMetrics)> = Vec::new();
    let mut levels = Vec::new();
    let mut adjustments = Vec::new();
    let mut path = None;
    let mut spaced = 0;
    let mut cursor = Cursor::default();
    // The CSS root contributes no tag items. Include it so every list has a matching close.
    let open = std::iter::once((InlineItemType::OpenTag, root, None));
    let close = std::iter::once((InlineItemType::CloseTag, root, None));
    let items = data
      .items
      .iter()
      .filter_map(|i| Some((i.item_type, i.layout_object?.node(), Some(i))));
    for (kind, node, item) in open.chain(items).chain(close) {
      let id = owner(&node);
      let span = &spans[id];
      let first = self.places.len();
      match kind {
        InlineItemType::OpenTag => {
          let metrics = BoxMetrics::new(
            &node.context,
            boxes.last().map(|v| &v.1),
            boxes.first().map(|v| v.1.baseline),
          );
          boxes.push((first, metrics));
          if span.on_path {
            path = Some((id, first));
          }
          if let Some(list) = &span.lists {
            cursor.local += usize::from(path.is_some());
            for (axis, values) in cursor.axes.iter_mut().zip(&list.axes) {
              if !values.is_empty() {
                axis.push(List {
                  id,
                  first,
                  context: &node.get().context,
                  inside: path.is_some(),
                  values,
                });
              }
            }
            if !list.angles.is_empty() {
              cursor.rotations.push((id, first, &list.angles));
            }
          }
          spaced += usize::from(span.length.is_some() && !span.stretch);
        }
        InlineItemType::CloseTag => {
          let (start, _) = boxes.pop()?;
          if let Some(length) = span.length {
            spaced -= usize::from(!span.stretch);
            if first > start {
              adjustments.push((start..first, length, span.stretch));
            }
          }
          if span.lists.is_some() {
            cursor.local -= usize::from(path.is_some());
            for axis in &mut cursor.axes {
              axis.pop_if(|v| v.id == id);
            }
            cursor.rotations.pop_if(|v| v.0 == id);
          }
          if span.on_path {
            path = None;
          }
        }
        InlineItemType::Text => {
          let item = item?;
          let Some(shape) = &item.shape_result else {
            continue;
          };
          let metrics = &boxes.last()?.1;
          let start = item.start_offset();
          let end = shape.end_index() as usize;
          let mut split = false;
          for _ in data.text_content[start..end].chars() {
            let i = self.places.len();
            let p = cursor.next(i, units, path, spaced > 0);
            split |= i > first && p.split;
            self.places.push(p);
          }
          // A position inside a ligature takes effect at the next glyph boundary.
          let mut clusters = Vec::new();
          if split {
            clusters.extend(
              ShapeResultView::create_from_result(shape)
                .glyphs()
                .map(|glyph| glyph.character as usize),
            );
            if shape.is_rtl() {
              clusters.reverse();
            }
          }
          let mut bytes = start;
          let mut from = first;
          let mut at = first;
          let mut previous = start;
          for limit in clusters.into_iter().skip(1).chain([end]) {
            let limit = limit.max(previous);
            let next = if limit == end {
              self.places.len()
            } else {
              at + data.text_content[previous..limit].chars().count()
            };
            let cut = limit == end || (at + 1..=next).any(|j| self.places[j].split);
            previous = limit;
            at = next;
            if !cut || from == at {
              continue;
            }
            let view = ShapeResultView::create_from_result_range(shape, bytes as u32, limit as u32);
            let ascent = metrics
              .font
              .map_or(0., |m| m.float_ascent(metrics.baseline));
            let y = metrics.shift - metrics.ascent + ascent;
            for (n, p) in self.places[from..at].iter_mut().enumerate() {
              p.run = self.runs.len();
              p.middle = n > 0;
              p.width = view.width;
              p.y += y;
            }
            levels.push(item.bidi_level());
            self.runs.push(Run {
              node,
              metrics: metrics.font,
              ascent,
              chars: from..at,
              shape: view,
              transform: Affine::IDENTITY,
              origin: (0., 0.),
              width: 0.,
              order: 0,
            });
            from = at;
            bytes = limit;
          }
        }
        _ => {}
      }
    }
    // Store runs logically for SVG, assigning their CSS offsets in visual order.
    let mut offset = 0.;
    let mut place = |order, index: usize| {
      let run = &mut self.runs[index];
      run.order = order;
      for p in &mut self.places[run.chars.clone()] {
        p.x += offset;
        if let Some(x) = &mut p.absolute[0] {
          *x -= offset;
        }
      }
      offset += run.shape.width;
    };
    if data.is_bidi_enabled {
      for (order, i) in BidiParagraph::indices_in_visual_order(&levels)
        .into_iter()
        .enumerate()
      {
        place(order, i);
      }
    } else {
      for i in 0..levels.len() {
        place(i, i);
      }
    }
    for (range, length, stretch) in adjustments {
      self.adjust(range, length, stretch, budget)?;
    }
    self.anchor();
    self.map_paths(spans)
  }

  /// Resolve inner textLength ranges first. A resolved range occupies one gap in its parent.
  fn adjust(
    &mut self,
    range: Range<usize>,
    length: f32,
    stretch: bool,
    budget: &mut Budget,
  ) -> Option<()> {
    budget.spend_painted(range.len()).then_some(())?;
    let region = &mut self.places[range.clone()];
    let (left, right) = extent(region);
    if left == f32::INFINITY || stretch && left >= right {
      return Some(());
    }
    let extra = length - (right - left);
    let mut advance = 0.;
    if stretch {
      let scale = length / (right - left);
      for p in &mut *region {
        let x = left + (p.x - left) * scale;
        p.shift += x - p.x;
        p.x = x;
        if !p.middle && !p.adjusted {
          p.width *= scale;
          p.scale = scale;
        }
        p.adjusted = true;
      }
      advance = extra;
    } else {
      let mut order = region.iter_mut().collect::<Vec<_>>();
      order.sort_by_key(|p| self.runs[p.run].order);
      let gap = |p: &Place| !p.middle && (!p.adjusted || p.boundary);
      let count = order.iter().filter(|p| gap(p)).count();
      let step = if count > 1 {
        extra / (count - 1) as f32
      } else {
        0.
      };
      for p in order {
        p.x += advance;
        p.shift += advance;
        if gap(p) {
          advance += step;
        }
        p.adjusted = true;
      }
    }
    region[0].boundary = true;
    let mut tail = 0;
    for p in self.places[range.end..]
      .iter_mut()
      .take_while(|p| !p.anchor)
    {
      p.x += advance;
      tail += 1;
    }
    budget.spend_painted(tail).then_some(())
  }

  fn anchor(&mut self) {
    let mut origin = (0., 0.);
    let mut previous = None;
    let mut pending = false;
    for p in &mut self.places {
      if let Some(x) = p.absolute[0] {
        origin.0 = x - p.shift;
      }
      if let Some(y) = p.absolute[1] {
        origin.1 = y;
      }
      if p.path.is_some() && p.path != previous {
        origin.1 = 0.;
      }
      previous = p.path;
      p.x += origin.0;
      p.y += origin.1;
      pending |= p.anchor;
      p.anchor = pending && !p.middle;
      pending &= p.middle;
    }
    let mut rest = &mut self.places[..];
    while let Some(first) = rest.first() {
      let count = 1
        + rest[1..]
          .iter()
          .take_while(|p| !p.anchor && p.path == first.path)
          .count();
      let style = &self.runs[first.run].node.context.style;
      let anchor = match (
        style.inherited_data.direction,
        style.svg_inherited_data.text_anchor,
      ) {
        (Direction::Rtl, TextAnchor::Start) => TextAnchor::End,
        (Direction::Rtl, TextAnchor::End) => TextAnchor::Start,
        (_, anchor) => anchor,
      };
      let (chunk, tail) = rest.split_at_mut(count);
      rest = tail;
      let (left, right) = extent(chunk);
      if left != f32::INFINITY {
        let delta = chunk[0].x - left + anchor.offset(right - left);
        for p in chunk {
          p.x += delta;
        }
      }
    }
  }

  fn map_paths(&mut self, spans: &[Span]) -> Option<Rect<f32>> {
    let mut bounds: Option<Rect<f32>> = None;
    let mut last = (0., 0.);
    let mut active = None;
    let mut continuation = None;
    self.runs.retain_mut(|run| {
      let p = &self.places[run.chars.start];
      let (mut x, mut y, mut angle) = (p.x, p.y, p.angle);
      let half = p.width / 2.;
      let mut rise = 0.;
      if let Some(id) = p.path {
        active = Some(id);
        let Some((path, start)) = &spans[id].path else {
          return false;
        };

        let Some(point) = path.normal_at(x + half + start) else {
          return false;
        };
        angle += point.angle;
        if angle == 0. {
          x = point.x - half;
          y += point.y;
        } else {
          rise = y;
          x = point.x;
          y = point.y;
        }
      } else {
        if let Some(id) = active.take() {
          let (ex, ey) = spans[id]
            .path
            .as_ref()
            .map_or(last, |(path, _)| path.end().unwrap_or_default());
          continuation = Some((ex - x, ey - y));
        }
        if p.anchor {
          continuation = None;
        }
        if let Some((dx, dy)) = continuation {
          x += dx;
          y += dy;
        }
      }
      last = (x + p.width, y);
      let top = y - run.ascent;
      let baseline = top + run.metrics.map_or(0., |m| m.ascent);
      let translate = Affine::translation;
      let rotate = Affine::rotation(Angle::new(angle));
      let scale = Affine::scale(p.scale, 1.);
      let (frame, transform) = if p.path.is_some() && angle != 0. {
        let center = top + run.ascent;
        let base = translate(x, center) * rotate * translate(-half, rise);
        let back = translate(-x, -center);
        (base * back, base * scale * back)
      } else {
        let frame = if angle == 0. {
          Affine::IDENTITY
        } else {
          translate(x, baseline) * rotate * translate(-x, -baseline)
        };
        (frame, translate(x - p.scale * x, 0.) * scale * frame)
      };
      let height = run.metrics.map_or(0., Metrics::float_height);
      if let Some(rect) =
        Rect::positive_from_xywh(x, top, p.width, height).and_then(|r| r.transformed(frame))
      {
        bounds = Some(bounds.map_or(rect, |other| other.union(&rect)));
      }
      run.origin = (x, baseline);
      run.transform = transform;
      run.width = p.width / p.scale;
      true
    });
    bounds
  }
}

fn extent(places: &[Place]) -> (f32, f32) {
  places
    .iter()
    .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, r), p| {
      (l.min(p.x), r.max(p.x + p.width))
    })
}

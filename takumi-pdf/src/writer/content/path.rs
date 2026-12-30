use super::{ContentBuilder, operators::FilledRect};
use smallvec::SmallVec;
use takumi_core::geometry::{PathCommand, Point};
impl ContentBuilder {
  pub(super) fn content_draw_path(&mut self, operations: SmallVec<[PathOp; 8]>) {
    // Taken from resvg
    fn calc(n1: f32, n2: f32) -> f32 {
      (n1 + n2 * 2.0) / 3.0
    }

    let mut p_prev = None;

    for operation in operations {
      let operation = match operation {
        PathOp::Rect(FilledRect { x, y, w, h }) => {
          self.content.rect(x, y, w, h);
          continue;
        }
        PathOp::Segment(segment) => segment,
      };

      match operation {
        PathCommand::MoveTo(p) => {
          self.content.move_to(p.x, p.y);
          p_prev = Some(p);
        }
        PathCommand::LineTo(p) => {
          self.content.line_to(p.x, p.y);
          p_prev = Some(p);
        }
        PathCommand::QuadTo(p1, p2) => {
          // Since PDF doesn't support quad curves, we need to convert them into
          // cubic.
          let Some(prev) = p_prev else {
            continue;
          };
          self.content.cubic_to(
            calc(prev.x, p1.x),
            calc(prev.y, p1.y),
            calc(p2.x, p1.x),
            calc(p2.y, p1.y),
            p2.x,
            p2.y,
          );
          p_prev = Some(p2);
        }
        PathCommand::CubicTo(p1, p2, p3) => {
          self.content.cubic_to(p1.x, p1.y, p2.x, p2.y, p3.x, p3.y);
          p_prev = Some(p3);
        }
        PathCommand::Close => {
          self.content.close_path();
        }
      };
    }
  }
}

/// One drawing operation of a simplified path.
pub(super) enum PathOp {
  Segment(PathCommand),
  /// An axis-aligned rectangle, which `re` writes in four numbers instead of
  /// four operators.
  Rect(FilledRect),
}

/// Rewrites a path into the shortest operators that paint the same region.
///
/// Box decorations arrive from the shared geometry builder with every corner
/// point repeated, from the zero-radius arcs, and with the closing edge written
/// out before the close. Neither paints anything. What is left of a rectangle is
/// then four points, which `re` states in one operator.
pub(super) fn simplify_path(path_data: impl Iterator<Item = PathCommand>) -> SmallVec<[PathOp; 8]> {
  let mut out = SmallVec::new();
  let mut subpath: SmallVec<[PathCommand; 8]> = SmallVec::new();

  let flush =
    |subpath: &mut SmallVec<[PathCommand; 8]>, out: &mut SmallVec<[PathOp; 8]>, closed: bool| {
      // `re` appends a closed subpath, so it stands in for the close as well.
      if closed && let Some(rect) = as_rect(subpath) {
        subpath.clear();
        out.push(rect);
        return;
      }

      out.extend(subpath.drain(..).map(PathOp::Segment));

      if closed {
        out.push(PathOp::Segment(PathCommand::Close));
      }
    };

  for segment in path_data {
    match segment {
      PathCommand::MoveTo(_) => {
        flush(&mut subpath, &mut out, false);
        subpath.push(segment);
      }
      // A segment that goes nowhere. One right after the move stays until another segment
      // draws, since a round-capped stroke paints `m` then `l` to the same point as a dot but
      // paints nothing for a bare `m`.
      PathCommand::LineTo(p)
        if subpath.len() > 1 && subpath.last().and_then(end_point) == Some(p) => {}
      PathCommand::Close => {
        // `h` draws the closing edge itself.
        if let (Some(PathCommand::MoveTo(start)), Some(PathCommand::LineTo(last))) =
          (subpath.first().copied(), subpath.last().copied())
          && start == last
        {
          subpath.pop();
        }

        flush(&mut subpath, &mut out, true);
      }
      _ => {
        if let [PathCommand::MoveTo(start), PathCommand::LineTo(end)] = subpath[..]
          && start == end
        {
          subpath.pop();
        }

        subpath.push(segment);
      }
    }
  }

  flush(&mut subpath, &mut out, false);
  out
}

fn end_point(segment: &PathCommand) -> Option<Point<f32>> {
  match *segment {
    PathCommand::MoveTo(p) | PathCommand::LineTo(p) => Some(p),
    PathCommand::QuadTo(_, p) | PathCommand::CubicTo(_, _, p) => Some(p),
    PathCommand::Close => None,
  }
}

/// Matches a subpath that `re` traces point for point: a horizontal edge, then a
/// vertical one, then a horizontal one back. Any other winding or start point
/// stays as it is, so the fill rule and the dash phase cannot shift.
fn as_rect(subpath: &[PathCommand]) -> Option<PathOp> {
  let [
    PathCommand::MoveTo(p0),
    PathCommand::LineTo(p1),
    PathCommand::LineTo(p2),
    PathCommand::LineTo(p3),
  ] = subpath
  else {
    return None;
  };

  (p0.y == p1.y && p1.x == p2.x && p2.y == p3.y && p3.x == p0.x).then_some(PathOp::Rect(
    FilledRect {
      x: p0.x,
      y: p0.y,
      w: p1.x - p0.x,
      h: p2.y - p1.y,
    },
  ))
}

#[cfg(test)]
mod tests {
  use super::{FilledRect, PathOp, simplify_path};

  use takumi_core::geometry::{PathCommand, Point};

  fn line(x: f32, y: f32) -> PathCommand {
    PathCommand::LineTo(Point::new(x, y))
  }

  fn start(x: f32, y: f32) -> PathCommand {
    PathCommand::MoveTo(Point::new(x, y))
  }

  fn describe(segments: Vec<PathCommand>) -> Vec<String> {
    simplify_path(segments.into_iter())
      .into_iter()
      .map(|op| match op {
        PathOp::Rect(FilledRect { x, y, w, h }) => format!("re {x} {y} {w} {h}"),
        PathOp::Segment(PathCommand::MoveTo(p)) => format!("m {} {}", p.x, p.y),
        PathOp::Segment(PathCommand::LineTo(p)) => format!("l {} {}", p.x, p.y),
        PathOp::Segment(PathCommand::Close) => "h".to_string(),
        PathOp::Segment(_) => "curve".to_string(),
      })
      .collect()
  }

  #[test]
  fn a_rectangle_with_repeated_corners_collapses_to_one_operator() {
    let path = vec![
      start(36.0, 55.0),
      line(359.0, 55.0),
      line(359.0, 55.0),
      line(359.0, 57.0),
      line(359.0, 57.0),
      line(36.0, 57.0),
      line(36.0, 57.0),
      line(36.0, 55.0),
      PathCommand::Close,
    ];

    assert_eq!(describe(path), ["re 36 55 323 2"]);
  }

  #[test]
  fn a_rectangle_traced_the_other_way_stays_a_path() {
    let path = vec![
      start(0.0, 0.0),
      line(0.0, 10.0),
      line(20.0, 10.0),
      line(20.0, 0.0),
      PathCommand::Close,
    ];

    assert_eq!(
      describe(path),
      ["m 0 0", "l 0 10", "l 20 10", "l 20 0", "h"]
    );
  }

  #[test]
  fn an_open_path_keeps_its_closing_edge() {
    let path = vec![start(0.0, 0.0), line(10.0, 0.0), line(0.0, 0.0)];

    assert_eq!(describe(path), ["m 0 0", "l 10 0", "l 0 0"]);
  }
}

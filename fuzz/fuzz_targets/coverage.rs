#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use takumi_core::{
  geometry::{Point, Rect, Size},
  path::{Path, PathVerb},
  style::FillRule,
};
use takumi_fuzz::{Ops, Transform, arbitrary_clip};
use takumi_raster::fuzzing::{clip_segment, edge_counts, fill_path, fill_path_aliased};

#[derive(Debug)]
struct Input {
  ops: Ops,
  transform: Transform,
  even_odd: bool,
  size: Size<u32>,
  clip: Rect<f32>,
  can_cull_to_the_right: bool,
}

impl<'a> Arbitrary<'a> for Input {
  fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
    let size = if u.ratio(1u8, 16)? {
      Size::new(u.int_in_range(8100..=8300)?, u.int_in_range(1..=3)?)
    } else {
      Size::new(u.int_in_range(1..=96)?, u.int_in_range(1..=96)?)
    };

    Ok(Input {
      size,
      even_odd: u.arbitrary()?,
      can_cull_to_the_right: u.arbitrary()?,
      clip: arbitrary_clip(u)?,
      transform: u.arbitrary()?,
      ops: u.arbitrary()?,
    })
  }
}

/// Checks pixels far enough from the outline against the winding at their centres: the aliased
/// fill samples centres, and the anti-aliased fill covers a pixel wholly inside fully.
fn check_against_winding(
  path: &Path,
  even_odd: bool,
  size: Size<u32>,
  anti_aliased: &[u8],
  aliased: &[u8],
) {
  let outline = Outline::new(path);
  let bounds = path.bounds();
  let extent = f64::from((bounds.right - bounds.left).max(bounds.bottom - bounds.top));

  // Skia steps a curve's edge in at most 64 lines of fixed point, so allow for their sag.
  if !(extent < 1e5) {
    return;
  }
  // Skia's `chopMonoQuadAt` finds no root where a curve starts a subnormal distance past the
  // clip, as the division in `SkFindUnitQuadRoots` underflows, and then pins the whole curve to
  // the clip's edge, which leaves winding behind. Takumi keeps Skia's behaviour.
  // <https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkEdgeClipper.cpp>
  if path
    .points()
    .iter()
    .any(|point| point.x.is_subnormal() || point.y.is_subnormal())
  {
    return;
  }
  let margin = 0.5 + extent / 256.0;
  let width = size.width as usize;
  let pixels = anti_aliased.len();
  let step = (pixels / 512).max(1);

  for index in (0..pixels).step_by(step) {
    let (x, y) = ((index % width) as f64 + 0.5, (index / width) as f64 + 0.5);
    let distance = outline.distance(x, y);

    if distance <= margin {
      continue;
    }

    let winding = outline.winding(x, y);
    let inside = if even_odd {
      winding % 2 != 0
    } else {
      winding != 0
    };
    let expected = if inside { 255 } else { 0 };

    assert_eq!(
      aliased[index], expected,
      "aliased fill of {path:?} at ({x}, {y}), {distance} from the outline with winding {winding}"
    );

    if distance > margin + 0.71 {
      assert_eq!(
        anti_aliased[index], expected,
        "anti-aliased fill of {path:?} at ({x}, {y}), {distance} from the outline with winding {winding}"
      );
    }
  }
}

/// A path's closed contours flattened finely in double precision.
struct Outline(Vec<[(f64, f64); 2]>);

impl Outline {
  fn new(path: &Path) -> Self {
    const STEPS: usize = 256;

    let mut lines = Vec::new();
    let mut start = (0.0, 0.0);
    let mut last = (0.0, 0.0);
    let mut points = path
      .points()
      .iter()
      .map(|p| (f64::from(p.x), f64::from(p.y)));
    let mut next = || points.next().unwrap_or_default();
    let push_curve = |lines: &mut Vec<_>, last: (f64, f64), eval: &dyn Fn(f64) -> (f64, f64)| {
      let mut previous = last;

      for step in 1..=STEPS {
        let point = eval(step as f64 / STEPS as f64);

        lines.push([previous, point]);
        previous = point;
      }
    };

    for verb in path.verbs() {
      match verb {
        PathVerb::Move => {
          if last != start {
            lines.push([last, start]);
          }
          start = next();
          last = start;
        }
        PathVerb::Line => {
          let to = next();

          lines.push([last, to]);
          last = to;
        }
        PathVerb::Quad => {
          let (p0, p1, p2) = (last, next(), next());

          push_curve(&mut lines, p0, &|t| {
            let u = 1.0 - t;

            (
              u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
              u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
            )
          });
          last = p2;
        }
        PathVerb::Cubic => {
          let (p0, p1, p2, p3) = (last, next(), next(), next());

          push_curve(&mut lines, p0, &|t| {
            let u = 1.0 - t;

            (
              u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0,
              u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1,
            )
          });
          last = p3;
        }
        PathVerb::Close => {
          if last != start {
            lines.push([last, start]);
          }
          last = start;
        }
      }
    }
    if last != start {
      lines.push([last, start]);
    }

    Outline(lines)
  }

  fn winding(&self, x: f64, y: f64) -> i32 {
    let mut winding = 0;

    for &[(x0, y0), (x1, y1)] in &self.0 {
      if (y0 <= y) != (y1 <= y) && x0 + (y - y0) * (x1 - x0) / (y1 - y0) > x {
        winding += if y1 > y0 { 1 } else { -1 };
      }
    }

    winding
  }

  fn distance(&self, x: f64, y: f64) -> f64 {
    self
      .0
      .iter()
      .map(|&[(x0, y0), (x1, y1)]| {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let length = dx * dx + dy * dy;
        let t = if length > 0.0 {
          (((x - x0) * dx + (y - y0) * dy) / length).clamp(0.0, 1.0)
        } else {
          0.0
        };

        (x0 + t * dx - x).hypot(y0 + t * dy - y)
      })
      .fold(f64::INFINITY, f64::min)
  }
}

fn check_clipper(path: &Path, clip: Rect<f32>, can_cull_to_the_right: bool) {
  let tolerance = |value: f32| value.abs().max(1.0) * 1e-3;
  let mut last = Point::ZERO;
  let mut points = path.points().iter().copied();

  for verb in path.verbs() {
    let segment: Vec<Point<f32>> = match verb {
      PathVerb::Move => {
        last = points.next().unwrap_or_default();
        continue;
      }
      PathVerb::Line => vec![last, points.next().unwrap_or_default()],
      PathVerb::Quad => vec![
        last,
        points.next().unwrap_or_default(),
        points.next().unwrap_or_default(),
      ],
      PathVerb::Cubic => vec![
        last,
        points.next().unwrap_or_default(),
        points.next().unwrap_or_default(),
        points.next().unwrap_or_default(),
      ],
      PathVerb::Close => continue,
    };

    last = *segment.last().unwrap_or(&last);

    for piece in clip_segment(&segment, clip, can_cull_to_the_right) {
      for point in [piece[0], piece[piece.len() - 1]] {
        assert!(
          point.x.is_finite() && point.y.is_finite(),
          "clipped {segment:?} to {clip:?} into a non-finite {piece:?}"
        );
        assert!(
          point.y >= clip.top - tolerance(clip.top)
            && point.y <= clip.bottom + tolerance(clip.bottom),
          "clipped {segment:?} to {clip:?} into {piece:?}, above or below the clip"
        );
        assert!(
          point.x >= clip.left - tolerance(clip.left)
            && point.x <= clip.right + tolerance(clip.right),
          "clipped {segment:?} to {clip:?} into {piece:?}, left or right of the clip"
        );
      }
    }
  }
}

fuzz_target!(|input: Input| {
  let scale = input.size.width.max(input.size.height) as f32 / 64.0;
  let Some(path) = input
    .ops
    .build(scale, (0.0, 0.0))
    .and_then(|path| path.transform(input.transform.0))
  else {
    return;
  };
  let rule = if input.even_odd {
    FillRule::EvenOdd
  } else {
    FillRule::NonZero
  };
  let pixels = input.size.width as usize * input.size.height as usize;

  check_clipper(&path, input.clip, input.can_cull_to_the_right);
  edge_counts(&path, Some(input.clip));
  // The scans build edges unclipped only for a path within a tile, which their fixed point holds.
  let bounds = path.bounds();
  const TILE: f32 = 8191.0;

  if [bounds.left, bounds.top, bounds.right, bounds.bottom]
    .iter()
    .all(|side| side.abs() <= TILE)
    && bounds.right - bounds.left <= TILE
    && bounds.bottom - bounds.top <= TILE
  {
    edge_counts(&path, None);
  }

  let anti_aliased = fill_path(&path, rule, input.size);
  let aliased = fill_path_aliased(&path, rule, input.size);

  assert_eq!(anti_aliased.len(), pixels);
  assert_eq!(aliased.len(), pixels);
  assert!(aliased.iter().all(|&alpha| alpha == 0 || alpha == 255));

  // Nothing is covered past the path's bounds, grown by a pixel for rounding.
  let width = input.size.width as usize;

  for (index, (&aa, &bw)) in anti_aliased.iter().zip(&aliased).enumerate() {
    let (x, y) = ((index % width) as f32, (index / width) as f32);
    let outside = x + 1.0 < bounds.left - 1.0
      || x > bounds.right + 1.0
      || y + 1.0 < bounds.top - 1.0
      || y > bounds.bottom + 1.0;

    assert!(
      !outside || (aa == 0 && bw == 0),
      "covered ({x}, {y}) outside {bounds:?}: anti-aliased {aa}, aliased {bw}"
    );
  }

  check_against_winding(&path, input.even_odd, input.size, &anti_aliased, &aliased);
});

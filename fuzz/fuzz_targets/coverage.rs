#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use takumi_core::geometry::{Point, Rect, Size};
use takumi_core::path::{Path, PathVerb};
use takumi_core::style::FillRule;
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

/// `path` as a tiny-skia path, point for point.
fn to_tiny_skia(path: &Path) -> Option<tiny_skia::Path> {
  let mut builder = tiny_skia::PathBuilder::new();
  let mut points = path.points().iter();
  let mut next = || points.next().copied().unwrap_or_default();

  for verb in path.verbs() {
    match verb {
      PathVerb::Move => {
        let p = next();
        builder.move_to(p.x, p.y);
      }
      PathVerb::Line => {
        let p = next();
        builder.line_to(p.x, p.y);
      }
      PathVerb::Quad => {
        let (p1, p2) = (next(), next());
        builder.quad_to(p1.x, p1.y, p2.x, p2.y);
      }
      PathVerb::Cubic => {
        let (p1, p2, p3) = (next(), next(), next());
        builder.cubic_to(p1.x, p1.y, p2.x, p2.y, p3.x, p3.y);
      }
      PathVerb::Close => builder.close(),
    }
  }

  builder.finish()
}

fn tiny_skia_mask(path: &Path, even_odd: bool, size: Size<u32>, anti_alias: bool) -> Option<Vec<u8>> {
  let path = to_tiny_skia(path)?;
  let mut mask = tiny_skia::Mask::new(size.width, size.height)?;
  let rule = if even_odd {
    tiny_skia::FillRule::EvenOdd
  } else {
    tiny_skia::FillRule::Winding
  };

  mask.fill_path(&path, rule, anti_alias, tiny_skia::Transform::identity());
  Some(mask.data().to_vec())
}

/// Whether the pixel at `index` differs from a neighbour in `mask`.
fn on_boundary(mask: &[u8], width: usize, index: usize) -> bool {
  let height = mask.len() / width;
  let (x, y) = (index % width, index / width);

  (y.saturating_sub(1)..=(y + 1).min(height - 1)).any(|ny| {
    (x.saturating_sub(1)..=(x + 1).min(width - 1)).any(|nx| mask[ny * width + nx] != mask[index])
  })
}

/// Up to eight `(x, y, ours, reference)` where `differ` holds away from either mask's boundary.
/// Skia changed its edge stepping since the version tiny-skia ports, so a pixel along an edge may
/// fall either way.
fn differing(
  ours: &[u8],
  reference: &[u8],
  width: usize,
  differ: impl Fn(u8, u8) -> bool,
) -> Vec<(usize, usize, u8, u8)> {
  ours
    .iter()
    .zip(reference)
    .enumerate()
    .filter(|&(index, (&a, &b))| {
      differ(a, b) && !on_boundary(ours, width, index) && !on_boundary(reference, width, index)
    })
    .map(|(index, (&a, &b))| (index % width, index / width, a, b))
    .take(8)
    .collect()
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
      PathVerb::Quad => vec![last, points.next().unwrap_or_default(), points.next().unwrap_or_default()],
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
          point.y >= clip.top - tolerance(clip.top) && point.y <= clip.bottom + tolerance(clip.bottom),
          "clipped {segment:?} to {clip:?} into {piece:?}, above or below the clip"
        );
        assert!(
          point.x >= clip.left - tolerance(clip.left) && point.x <= clip.right + tolerance(clip.right),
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
  // The scans build edges unclipped only for a path inside a clip that fits their fixed point.
  let bounds = path.bounds();

  if [bounds.left, bounds.top, bounds.right, bounds.bottom]
    .iter()
    .all(|side| side.abs() <= 16384.0)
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

  // Compare with tiny-skia, also a Skia port, where its fixed point holds the path.
  let moderate = path.points().iter().all(|p| p.x.abs() < 4096.0 && p.y.abs() < 4096.0);

  if !moderate || input.size.width > 1024 {
    return;
  }

  if let Some(reference) = tiny_skia_mask(&path, input.even_odd, input.size, false) {
    let differ: Vec<_> = differing(&aliased, &reference, width, |a, b| a != b);

    assert!(differ.is_empty(), "aliased fill of {path:?} differs from tiny-skia at {differ:?}");
  }

  if let Some(reference) = tiny_skia_mask(&path, input.even_odd, input.size, true) {
    // tiny-skia supersamples where Skia's analytic scan computes areas, so only a full pixel
    // against an empty one is a disagreement.
    let opposite = differing(&anti_aliased, &reference, width, |a, b| a.abs_diff(b) == 255);

    assert!(opposite.is_empty(), "anti-aliased fill of {path:?} is opposite tiny-skia at {opposite:?}");
  }
});

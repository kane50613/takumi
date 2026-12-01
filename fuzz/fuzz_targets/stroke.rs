#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use takumi_core::{
  path::{Path, PathVerb, Stroke, StrokeDash},
  style::{LineCap, LineJoin},
};
use takumi_fuzz::{Coord, Ops};

#[derive(Debug)]
struct Input {
  ops: Ops,
  width: f32,
  miter_limit: f32,
  cap: u8,
  join: u8,
  dash: Option<(Vec<f32>, f32)>,
  resolution_scale: f32,
}

/// A length: mostly a few pixels, sometimes an extreme or any bit pattern.
fn length(u: &mut Unstructured<'_>) -> arbitrary::Result<f32> {
  Ok(if u.ratio(1u8, 4)? {
    u.arbitrary::<Coord>()?.0
  } else {
    f32::from(u.int_in_range(0u16..=2048)?) / 64.0
  })
}

impl<'a> Arbitrary<'a> for Input {
  fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
    let width = length(u)?;
    let miter_limit = length(u)?;
    let cap = u.int_in_range(0..=2)?;
    let join = u.int_in_range(0..=2)?;
    let dash = if u.arbitrary()? {
      let count = u.int_in_range(0usize..=8)?;
      let mut intervals = Vec::with_capacity(count);

      for _ in 0..count {
        intervals.push(length(u)?);
      }
      Some((intervals, length(u)?))
    } else {
      None
    };
    // `SkStroke::setResScale` asserts a positive finite scale, as takumi's callers guarantee.
    let resolution_scale = if u.ratio(1u8, 4)? {
      let scale = u.arbitrary::<Coord>()?.0.abs();

      if scale.is_finite() && scale > 0.0 {
        scale
      } else {
        1.0
      }
    } else {
      1.0
    };

    Ok(Input {
      width,
      miter_limit,
      cap,
      join,
      dash,
      resolution_scale,
      ops: u.arbitrary()?,
    })
  }
}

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

const SIZE: u32 = 96;

fn coverage(path: &tiny_skia::Path) -> Vec<u8> {
  let mut mask = tiny_skia::Mask::new(SIZE, SIZE).unwrap_or_else(|| unreachable!());

  mask.fill_path(
    path,
    tiny_skia::FillRule::Winding,
    true,
    tiny_skia::Transform::identity(),
  );
  mask.data().to_vec()
}

fuzz_target!(|input: Input| {
  let Some(path) = input.ops.build(1.0, (48.0, 48.0)) else {
    return;
  };
  let bounds = path.bounds();

  // Skia's stroker gives up on a span only at a recursion depth of 24, so a curve this far past
  // the resolution emits up to 2^24 lines and times the target out.
  if (bounds.right - bounds.left).max(bounds.bottom - bounds.top) > 1e6 {
    return;
  }
  let (line_cap, ts_cap) = match input.cap {
    0 => (LineCap::Butt, tiny_skia::LineCap::Butt),
    1 => (LineCap::Round, tiny_skia::LineCap::Round),
    _ => (LineCap::Square, tiny_skia::LineCap::Square),
  };
  let (line_join, ts_join) = match input.join {
    0 => (LineJoin::Miter, tiny_skia::LineJoin::Miter),
    1 => (LineJoin::Round, tiny_skia::LineJoin::Round),
    _ => (LineJoin::Bevel, tiny_skia::LineJoin::Bevel),
  };
  let dash = input
    .dash
    .as_ref()
    .and_then(|(intervals, phase)| StrokeDash::new(intervals.clone(), *phase));

  if let Some(dash) = &dash {
    let _ = path.dash(dash, input.resolution_scale);
  }

  let stroke = Stroke {
    width: input.width,
    miter_limit: input.miter_limit,
    line_cap,
    line_join,
    dash: dash.clone(),
  };
  let outline = path.stroke(&stroke, input.resolution_scale);

  if let Some(outline) = &outline {
    assert!(
      outline
        .points()
        .iter()
        .all(|p| p.x.is_finite() && p.y.is_finite())
    );
  }

  // Compare with tiny-skia's older port of the same stroker, both outlines filled by tiny-skia.
  let moderate = input.width > 0.0
    && input.width <= 32.0
    && (1.0..=16.0).contains(&input.miter_limit)
    && input.resolution_scale == 1.0
    && path
      .points()
      .iter()
      .all(|p| (-16.0..=112.0).contains(&p.x) && (-16.0..=112.0).contains(&p.y));

  if !moderate {
    return;
  }

  let Some(ts_path) = to_tiny_skia(&path) else {
    return;
  };
  let ts_stroke = tiny_skia::Stroke {
    width: input.width,
    miter_limit: input.miter_limit,
    line_cap: ts_cap,
    line_join: ts_join,
    dash: input
      .dash
      .as_ref()
      .and_then(|(intervals, phase)| tiny_skia::StrokeDash::new(intervals.clone(), *phase)),
  };
  assert_eq!(
    dash.is_some(),
    ts_stroke.dash.is_some(),
    "dash {:?} validity differs from tiny-skia",
    input.dash
  );

  // tiny-skia's `Path::stroke` leaves dashing to its caller. Its dashing differs from Skia's
  // `SkDashPath` in two places, which takumi follows: a lone zero-length line is not lengthened by
  // `adjust_zero_length_line` so its caps draw, and past `kMaxDashCount` tiny-skia draws nothing
  // where Skia strokes the path undashed. Neither is compared.
  // <https://skia.googlesource.com/skia/+/refs/heads/main/src/utils/SkDashPath.cpp>
  let reference = match &ts_stroke.dash {
    Some(dash) => {
      let zero_length_line = matches!(
        (path.verbs(), path.points()),
        ([PathVerb::Move, PathVerb::Line], [start, end]) if start == end
      );

      if zero_length_line {
        return;
      }

      let Some(dashed) = ts_path.dash(dash, 1.0) else {
        return;
      };

      Some(dashed)
    }
    None => Some(ts_path),
  }
  .and_then(|path| path.stroke(&ts_stroke, 1.0));
  let ours = outline
    .as_ref()
    .map(|outline| coverage(&to_tiny_skia(outline).unwrap_or_else(|| unreachable!())));
  let reference = reference.map(|outline| coverage(&outline));

  match (ours, reference) {
    (Some(ours), Some(reference)) => {
      let opposite = ours
        .iter()
        .zip(&reference)
        .filter(|&(&a, &b)| a.abs_diff(b) >= 192)
        .count();

      assert!(
        opposite == 0,
        "stroke outline coverage differs from tiny-skia by 192+ in {opposite} pixels"
      );
    }
    (Some(ours), None) => assert!(
      ours.iter().all(|&a| a == 0),
      "stroked where tiny-skia draws nothing"
    ),
    (None, Some(reference)) => {
      assert!(
        reference.iter().all(|&a| a == 0),
        "drew nothing where tiny-skia strokes"
      )
    }
    (None, None) => {}
  }
});

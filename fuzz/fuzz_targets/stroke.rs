//! Strokes and dashes arbitrary paths, whose outlines must stay finite.
#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use takumi_core::{
  geometry::Rect,
  path::{Stroke, StrokeDash},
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
  let line_cap = match input.cap {
    0 => LineCap::Butt,
    1 => LineCap::Round,
    _ => LineCap::Square,
  };
  let line_join = match input.join {
    0 => LineJoin::Miter,
    1 => LineJoin::Round,
    _ => LineJoin::Bevel,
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
  // A path can hold a million dashes, so only those in the frame are outlined, as in a draw.
  let frame = Rect::from_ltrb(0.0, 0.0, 96.0, 96.0);
  let outline = path.stroke(&stroke, input.resolution_scale, frame);

  if let Some(outline) = &outline {
    assert!(
      outline
        .points()
        .iter()
        .all(|p| p.x.is_finite() && p.y.is_finite())
    );
  }
});

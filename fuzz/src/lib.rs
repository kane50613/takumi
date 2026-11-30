//! Structured inputs the Skia port targets share: coordinates, paths, and transforms.

use arbitrary::{Arbitrary, Unstructured};
use takumi_core::geometry::Rect;
use takumi_core::path::{Path, PathBuilder};
use takumi_core::style::Affine;

/// A coordinate: mostly a small value on a 1/64 grid, sometimes any bit pattern.
#[derive(Clone, Copy, Debug)]
pub struct Coord(pub f32);

impl<'a> Arbitrary<'a> for Coord {
  fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
    Ok(Coord(match u.int_in_range(0u8..=15)? {
      0 => f32::from_bits(u.arbitrary()?),
      1 => [
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        f32::EPSILON,
        1e9,
        -1e9,
        32767.0,
        -32768.0,
        0.5,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
      ][u.choose_index(12)?],
      2 => f32::from(u.arbitrary::<i16>()?) / 4.0,
      _ => f32::from(u.arbitrary::<i16>()?) / 64.0,
    }))
  }
}

/// A path command with its points.
#[derive(Clone, Copy, Debug, Arbitrary)]
pub enum Op {
  Move(Coord, Coord),
  Line(Coord, Coord),
  Quad(Coord, Coord, Coord, Coord),
  Cubic(Coord, Coord, Coord, Coord, Coord, Coord),
  Close,
}

/// A list of path commands, at most 64 long.
#[derive(Clone, Debug)]
pub struct Ops(pub Vec<Op>);

impl<'a> Arbitrary<'a> for Ops {
  fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
    let len = u.int_in_range(1usize..=64)?;
    let mut ops = Vec::with_capacity(len);

    for _ in 0..len {
      if u.is_empty() {
        break;
      }
      ops.push(u.arbitrary()?);
    }

    Ok(Ops(ops))
  }
}

impl Ops {
  /// The path the commands build, scaled by `scale` and moved by `offset`.
  pub fn build(&self, scale: f32, offset: (f32, f32)) -> Option<Path> {
    let mut builder = PathBuilder::new();
    let x = |c: Coord| c.0 * scale + offset.0;
    let y = |c: Coord| c.0 * scale + offset.1;

    for op in &self.0 {
      match *op {
        Op::Move(x0, y0) => builder.move_to(x(x0), y(y0)),
        Op::Line(x0, y0) => builder.line_to(x(x0), y(y0)),
        Op::Quad(x0, y0, x1, y1) => builder.quad_to(x(x0), y(y0), x(x1), y(y1)),
        Op::Cubic(x0, y0, x1, y1, x2, y2) => {
          builder.cubic_to(x(x0), y(y0), x(x1), y(y1), x(x2), y(y2))
        }
        Op::Close => builder.close(),
      }
    }

    builder.finish()
  }

  /// The same commands as a tiny-skia path, scaled and moved alike.
  pub fn build_tiny_skia(&self, scale: f32, offset: (f32, f32)) -> Option<tiny_skia::Path> {
    let mut builder = tiny_skia::PathBuilder::new();
    let x = |c: Coord| c.0 * scale + offset.0;
    let y = |c: Coord| c.0 * scale + offset.1;

    for op in &self.0 {
      match *op {
        Op::Move(x0, y0) => builder.move_to(x(x0), y(y0)),
        Op::Line(x0, y0) => builder.line_to(x(x0), y(y0)),
        Op::Quad(x0, y0, x1, y1) => builder.quad_to(x(x0), y(y0), x(x1), y(y1)),
        Op::Cubic(x0, y0, x1, y1, x2, y2) => {
          builder.cubic_to(x(x0), y(y0), x(x1), y(y1), x(x2), y(y2))
        }
        Op::Close => builder.close(),
      }
    }

    builder.finish()
  }
}

/// A transform: mostly identity or a scale, rotation, and translation, sometimes any six values.
#[derive(Clone, Copy, Debug)]
pub struct Transform(pub Affine);

impl<'a> Arbitrary<'a> for Transform {
  fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
    Ok(Transform(match u.int_in_range(0u8..=3)? {
      0 => Affine::IDENTITY,
      1 => Affine {
        a: u.arbitrary::<Coord>()?.0,
        b: u.arbitrary::<Coord>()?.0,
        c: u.arbitrary::<Coord>()?.0,
        d: u.arbitrary::<Coord>()?.0,
        x: u.arbitrary::<Coord>()?.0,
        y: u.arbitrary::<Coord>()?.0,
      },
      _ => {
        let angle = f32::from(u.arbitrary::<u8>()?) / 255.0 * std::f32::consts::TAU;
        let scale = f32::from(u.int_in_range(1u16..=1024)?) / 64.0;

        Affine {
          a: angle.cos() * scale,
          b: angle.sin() * scale,
          c: -angle.sin() * scale,
          d: angle.cos() * scale,
          x: f32::from(u.arbitrary::<i8>()?),
          y: f32::from(u.arbitrary::<i8>()?),
        }
      }
    }))
  }
}

/// A clip rect, `left <= right` and `top <= bottom`, possibly empty.
pub fn arbitrary_clip(u: &mut Unstructured<'_>) -> arbitrary::Result<Rect<f32>> {
  let mut side = || -> arbitrary::Result<f32> { Ok(f32::from(u.arbitrary::<i16>()?) / 16.0) };
  let (x0, x1, y0, y1) = (side()?, side()?, side()?, side()?);

  Ok(Rect {
    left: x0.min(x1),
    right: x0.max(x1),
    top: y0.min(y1),
    bottom: y0.max(y1),
  })
}

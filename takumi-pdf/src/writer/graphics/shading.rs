use std::{
  hash::{Hash, Hasher},
  mem::discriminant,
  ops::DerefMut,
};

use pdf_writer::{
  Buf, Filter, Finish, Name, Ref,
  types::{FunctionShadingType, PostScriptOp},
};
use takumi_core::{
  geometry::{Point, Rect},
  paint::SpreadMethod,
  style::Affine,
};

use crate::writer::{
  configure::ValidationError,
  geom::{expand, rotation_at},
  graphics::{
    color::ColorSpace,
    paint::{Gradient, GradientLine, Stop},
  },
  num::NormalizedF32,
  serialize::{Cacheable, SerializeContext},
  util::{SipHashable, typed_hash},
};

/// A gradient of two stops or more as PDF draws it within some bounds.
#[derive(Clone, Copy)]
pub(crate) struct Shading<'a> {
  stops: &'a [Stop],
  geometry: Geometry,
  /// Draws the opacities of the stops in gray, for a mask, instead of their colors.
  opacities: bool,
}

#[derive(Clone, Copy)]
enum Geometry {
  Axial([f32; 4]),
  Radial([f32; 6]),
  /// What only a PostScript function can color: a sweep around a point, or a horizontal axis that
  /// repeats.
  Function {
    sweep: Option<Point<f32>>,
    range: [f32; 2],
    spread: SpreadMethod,
    domain: Rect<f32>,
  },
}

impl Hash for Geometry {
  fn hash<H: Hasher>(&self, state: &mut H) {
    let mut numbers = |numbers: &[f32]| {
      for number in numbers {
        number.to_bits().hash(state);
      }
    };

    match self {
      Self::Axial(coords) => numbers(coords),
      Self::Radial(coords) => numbers(coords),
      Self::Function {
        sweep,
        range,
        spread,
        domain,
      } => {
        numbers(range);
        if let Some(center) = sweep {
          numbers(&[center.x, center.y]);
        }
        spread.hash(state);
        domain.hash(state);
      }
    }
    discriminant(self).hash(state);
  }
}

impl<'a> Shading<'a> {
  /// The shading that colors `bounds`, and the transform from its space.
  pub(crate) fn new(gradient: &'a Gradient, bounds: Rect<f32>) -> (Self, Affine) {
    let mut transform = gradient.transform;
    let geometry = match gradient.line {
      GradientLine::Linear { start, end } if gradient.spread == SpreadMethod::Pad => {
        Geometry::Axial([start.x, start.y, end.x, end.y])
      }
      GradientLine::Linear { start, end } => {
        let angle = (end.y - start.y).atan2(end.x - start.x).to_degrees();

        transform = transform * rotation_at(angle, start.x, start.y);
        Geometry::Function {
          sweep: None,
          range: [start.x, start.x + start.distance(end)],
          spread: gradient.spread,
          domain: expanded(bounds, transform),
        }
      }
      GradientLine::Radial {
        focal,
        focal_radius,
        center,
        radius,
      } => Geometry::Radial([focal.x, focal.y, focal_radius, center.x, center.y, radius]),
      GradientLine::Sweep { center, angles } => Geometry::Function {
        sweep: Some(center),
        range: angles,
        spread: gradient.spread,
        domain: expanded(bounds, transform),
      },
    };
    let shading = Self {
      stops: &gradient.stops,
      geometry,
      opacities: false,
    };

    (shading, transform)
  }

  pub(crate) fn of_opacities(self) -> Self {
    Self {
      opacities: true,
      ..self
    }
  }

  fn components(&self, stop: &Stop) -> Vec<f32> {
    if self.opacities {
      vec![stop.opacity.get()]
    } else {
      stop.color.components().to_vec()
    }
  }

  /// The function from an offset between 0 and 1 to its color.
  fn offset_function(&self, sc: &mut SerializeContext) -> Ref {
    let mut stops = self.stops.to_vec();

    if stops[0].offset != NormalizedF32::ZERO {
      stops.insert(0, stops[0].at(NormalizedF32::ZERO));
    }
    if let Some(last) = stops.last()
      && last.offset != NormalizedF32::ONE
    {
      stops.push(last.at(NormalizedF32::ONE));
    }
    if let [first, last] = stops.as_slice() {
      return self.exponential(first, last, sc);
    }
    separate_coincident_stops(&mut stops);

    let id = sc.new_ref();
    let functions: Vec<Ref> = stops
      .windows(2)
      .map(|pair| self.exponential(&pair[0], &pair[1], sc))
      .collect();
    let mut chunk = sc.new_chunk();
    let mut stitching = chunk.stitching_function(id);

    stitching.domain([0.0, 1.0]);
    stitching.range(self.range());
    stitching.functions(functions);
    stitching.bounds(
      stops[1..stops.len() - 1]
        .iter()
        .map(|stop| stop.offset.get()),
    );
    stitching.encode([0.0, 1.0].repeat(stops.len() - 1));
    stitching.finish();
    sc.output.object(chunk);
    id
  }

  /// The function from 0 at `first` to 1 at `second`.
  fn exponential(&self, first: &Stop, second: &Stop, sc: &mut SerializeContext) -> Ref {
    let id = sc.new_ref();
    let mut chunk = sc.new_chunk();
    let mut exponential = chunk.exponential_function(id);

    exponential.range(self.range());
    exponential.c0(self.components(first));
    exponential.c1(self.components(second));
    exponential.domain([0.0, 1.0]);
    exponential.n(1.0);
    exponential.finish();
    sc.output.object(chunk);
    id
  }

  fn space(&self) -> ColorSpace {
    if self.opacities {
      ColorSpace::Gray
    } else {
      ColorSpace::Rgb
    }
  }

  /// The bounds of every component.
  fn range(&self) -> Vec<f32> {
    [0.0, 1.0].repeat(usize::from(self.space().components()))
  }

  /// The function from a point of `domain` to its color, which `code` turns into an x coordinate
  /// between `min` and `max` first.
  fn point_function(
    &self,
    code: &[PostScriptOp<'_>],
    [min, max]: [f32; 2],
    domain: [f32; 4],
    sc: &mut SerializeContext,
  ) -> Ref {
    let id = sc.new_ref();
    let stops = padded_stops(self.stops);
    let pieces: Vec<_> = stops
      .windows(2)
      .map(|pair| {
        let [start, end] = [&pair[0], &pair[1]].map(|stop| min + (max - min) * stop.offset.get());
        let [from, to] = [&pair[0], &pair[1]].map(|stop| self.components(stop));

        (end, interpolate(&from, &to, start, end))
      })
      .collect();
    let last: Vec<_> = stops
      .last()
      .into_iter()
      .flat_map(|stop| self.components(stop))
      .map(PostScriptOp::Real)
      .collect();
    let encoded = encode_pieces(code, &pieces, &last);

    sc.register_limits(encoded.limits());

    let encoded = sc.compress(&encoded);
    let mut chunk = sc.new_chunk();
    let mut function = chunk.post_script_function(id, &[]);

    function.filter(Filter::FlateDecode);
    function.domain(domain);
    function.range(self.range());
    function.finish();
    sc.output.stream(chunk, &encoded);
    id
  }
}

impl SipHashable for Shading<'_> {
  fn sip_hash(&self) -> u128 {
    typed_hash::<Shading<'static>>(&(self.stops, self.geometry, self.opacities))
  }
}

impl Cacheable for Shading<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    if matches!(self.geometry, Geometry::Function { .. }) {
      sc.register_validation_error(ValidationError::ContainsPostScript);
    }

    let space = self.space();
    let icc = sc.icc_space(space);
    let (kind, function) = match &self.geometry {
      Geometry::Axial(_) => (FunctionShadingType::Axial, self.offset_function(sc)),
      Geometry::Radial(_) => (FunctionShadingType::Radial, self.offset_function(sc)),
      Geometry::Function {
        sweep,
        range,
        spread,
        domain,
      } => {
        let mut code = sweep.map_or_else(|| vec![PostScriptOp::Pop], encode_angle);

        encode_spread_method(*range, &mut code, *spread);
        (
          FunctionShadingType::Function,
          self.point_function(&code, *range, pdf_domain(domain), sc),
        )
      }
    };
    let mut chunk = sc.new_chunk();
    let mut shading = chunk.function_shading(root_ref);

    shading.shading_type(kind);
    space.write(icc, shading.deref_mut().insert(Name(b"ColorSpace")));
    if kind == FunctionShadingType::Function {
      shading.matrix(Affine::IDENTITY.to_cols_array());
    }
    shading.anti_alias(false);
    shading.function(function);
    match &self.geometry {
      Geometry::Axial(coords) => {
        shading.coords(*coords).extend([true, true]);
      }
      Geometry::Radial(coords) => {
        shading.coords(*coords).extend([true, true]);
      }
      Geometry::Function { domain, .. } => {
        shading.domain(pdf_domain(domain));
      }
    }
    shading.finish();
    sc.output.object(chunk);
  }
}

fn pdf_domain(domain: &Rect<f32>) -> [f32; 4] {
  [domain.left, domain.right, domain.top, domain.bottom]
}

/// A shading as the paint of a fill or a stroke.
pub(crate) struct ShadingPattern<'a> {
  pub(crate) shading: Shading<'a>,
  pub(crate) transform: Affine,
}

impl SipHashable for ShadingPattern<'_> {
  fn sip_hash(&self) -> u128 {
    typed_hash::<ShadingPattern<'static>>(&(self.shading.sip_hash(), self.transform))
  }
}

impl Cacheable for ShadingPattern<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let shading = sc.register_cacheable(self.shading);
    let mut chunk = sc.new_chunk();
    let mut pattern = chunk.shading_pattern(root_ref);

    pattern.pair(Name(b"Shading"), shading);
    pattern.matrix(self.transform.to_cols_array());
    pattern.finish();
    sc.output.object(chunk);
  }
}

/// `bounds` grown to cover what it is in the space `transform` maps from.
fn expanded(mut bounds: Rect<f32>, transform: Affine) -> Rect<f32> {
  if let Some(inner) = transform
    .skia_invert()
    .and_then(|inverted| bounds.transformed(inverted))
  {
    expand(&mut bounds, &inner);
  }
  bounds
}

/// Puts `stops` in order, drops any stop between two at its offset, and moves the remaining
/// coincident offsets apart, as Skia's `gradientStitchCode` does, by at most half the gap to the
/// stop beyond. A zero-width subdomain divides by zero when the stitching function's `Encode`
/// maps into it, which some readers draw black.
/// <https://github.com/google/skia/blob/main/src/pdf/SkPDFGradientShader.cpp>
fn separate_coincident_stops(stops: &mut Vec<Stop>) {
  const NUDGE: f32 = 0.00001;

  let mut kept: Vec<Stop> = Vec::with_capacity(stops.len());

  for mut stop in stops.drain(..) {
    if let Some(previous) = kept.last() {
      stop.offset = stop.offset.max(previous.offset);
    }
    if let [.., first, second] = kept.as_slice()
      && first.offset == second.offset
      && second.offset == stop.offset
    {
      kept.pop();
    }
    kept.push(stop);
  }
  *stops = kept;

  let nudged = |offset: NormalizedF32, neighbour: NormalizedF32| {
    let gap = neighbour.get() - offset.get();

    NormalizedF32::new(offset.get() + NUDGE.min(gap.abs() / 2.0).copysign(gap)).unwrap_or(offset)
  };
  let last = stops.len() - 1;

  for index in 1..last {
    if stops[index - 1].offset == stops[index].offset {
      stops[index].offset = nudged(stops[index].offset, stops[index + 1].offset);
    }
  }
  if stops[last - 1].offset == stops[last].offset {
    let neighbour = last
      .checked_sub(2)
      .map_or(NormalizedF32::ZERO, |index| stops[index].offset);

    stops[last - 1].offset = nudged(stops[last - 1].offset, neighbour);
  }
}

/// Postscript code for the angle of a point around `center`, from 0 to 360.
fn encode_angle(center: Point<f32>) -> Vec<PostScriptOp<'static>> {
  use pdf_writer::types::PostScriptOp::*;

  vec![
    Real(center.y),
    Sub,
    Exch,
    Real(center.x),
    Sub,
    Dup,
    Dup,
    Real(0.0001),
    Lt,
    Exch,
    Real(-0.0001),
    Gt,
    And,
    If(&[Pop, Real(0.0001)]),
    Atan,
  ]
}

const MAX_POSTSCRIPT_STOPS: usize = 97;

fn trim_stops(stops: &[Stop]) -> Vec<Stop> {
  let len = stops.len();
  let factor = len as f32 / MAX_POSTSCRIPT_STOPS as f32;
  let mut cur_index: f32 = 0.0;

  let get_index = |i: f32| i.round() as usize;

  let mut new_stops = vec![];

  while get_index(cur_index) < stops.len() {
    new_stops.push(stops[get_index(cur_index)]);
    cur_index += factor;
  }

  new_stops
}

/// Postscript code that, given an arbitrary x coordinate, normalizes it to an x coordinate
/// between min and max that yields the correct color, depending on the spread mode. In the case
/// of the `Pad` spread methods, the coordinate will not be normalized since the Postscript functions
/// assign the correct value by default.
fn encode_spread_method(
  [min, max]: [f32; 2],
  code: &mut Vec<PostScriptOp>,
  spread_method: SpreadMethod,
) {
  use pdf_writer::types::PostScriptOp::*;

  if spread_method == SpreadMethod::Pad {
    return;
  }

  let length = max - min;

  code.extend([
    // We do the following:
    // 1. Normalize by doing n = x - min.
    // 2. Calculate the "interval" we are in by doing i = floor(n / length)
    // 3. Calculate the offset by doing o = n - i * length
    // 4. If the spread method is repeat, we additionally calculate o = length - 0 if i % 2 == 1
    // 5. Calculate the final value with x_new = min + o.

    // Current stack:
    // x
    Real(length),
    Real(min),
    // x length min
    Integer(2),
    Index,
    // x length min x
    Integer(1),
    Index,
    // x length min x min
    Sub,
    // x length min n
    Dup,
    // x length min n n
    Integer(3),
    Index,
    // x length min n n length
    Div,
    // x length min n {n/length}
    Floor,
    // x length min n i
    Exch,
    // x length min i n
    Integer(1),
    Index,
    // x length min i n i
    Integer(4),
    Index,
    // x length min i n i length
    Mul,
    // x length min i n {i * length}
    Sub,
    // x length min i o
    Exch,
    // x length min o i
    Cvi,
    Abs,
    // x length min o abs(i)
    Integer(2),
    Mod,
    // x length min o {abs(i) % 2}
    // See https://github.com/google/skia/blob/645b77ce61449951cb9f3cf754b47d4977b68e1a/src/pdf/SkPDFGradientShader.cpp#L402-L408
    // for why we check > 0 instead of == 1.
    Integer(0),
    Gt,
    // x length min o {(abs(i) % 2) > 0}
    if spread_method == SpreadMethod::Reflect {
      If(&[Integer(2), Index, Exch, Sub])
    } else {
      Pop
    },
    // x length min o
    Add,
    // x length x_new
    Integer(3),
    Integer(1),
    Roll,
    // x_new x length
    Pop,
    Pop,
    // x_new
  ]);
}

/// The stops with one at each end of the gradient, few enough to bound how deep the conditionals nest.
fn padded_stops(stops: &[Stop]) -> Vec<Stop> {
  let mut stops = if stops.len() > MAX_POSTSCRIPT_STOPS {
    trim_stops(stops)
  } else {
    stops.to_vec()
  };

  if let (Some(&first), Some(&last)) = (stops.first(), stops.last()) {
    stops.insert(0, first.at(NormalizedF32::ZERO));
    stops.push(last.at(NormalizedF32::ONE));
  }
  stops
}

/// `code`, then each of `pieces` up to the x coordinate it ends at, then `rest`. A conditional
/// borrows the code of both its branches, so each piece from the last back is wrapped around the
/// ones after it in a call of its own, as deep as [`MAX_POSTSCRIPT_STOPS`] allows.
fn encode_pieces(
  code: &[PostScriptOp<'_>],
  pieces: &[(f32, Vec<PostScriptOp<'_>>)],
  rest: &[PostScriptOp<'_>],
) -> Buf {
  use pdf_writer::types::PostScriptOp::*;

  match pieces {
    [] => PostScriptOp::encode(&[code, rest].concat()),
    [before @ .., (end, piece)] => {
      encode_pieces(code, before, &[Dup, Real(*end), Le, IfElse(piece, rest)])
    }
  }
}

/// Postscript code that turns an x coordinate between `min` and `max` into the color between `c0`
/// and `c1`.
fn interpolate<'a>(c0: &[f32], c1: &[f32], min: f32, max: f32) -> Vec<PostScriptOp<'a>> {
  use pdf_writer::types::PostScriptOp::*;

  if min == max {
    let mut code = vec![Pop];

    code.extend(c0.iter().copied().map(Real));
    return code;
  }

  // Sanity check that both stops have the same number of components.
  debug_assert_eq!(
    c0.len(),
    c1.len(),
    "cannot create gradient with stops from different color spaces"
  );

  // Normalize the x coordinate to be between 0 and 1.
  let mut code = vec![Real(min), Sub, Real(max), Real(min), Sub, Div];

  for i in 0..c0.len() {
    // Interpolate each color component c0 + x_norm * (x1 - c0).
    code.extend([
      Integer(i as i32),
      Index,
      Real(c0[i]),
      Exch,
      Real(c1[i]),
      Real(c0[i]),
      Sub,
      Mul,
      Add,
    ]);
    // x_norm, c0, c1, ...
  }
  // Remove x_norm from the stack.
  code.extend([Integer((c0.len() + 1) as i32), Integer(-1), Roll, Pop]);
  // c0, c1, c2, ...
  code
}

#[cfg(test)]
mod tests {
  use super::{NormalizedF32, Stop, separate_coincident_stops};
  use crate::writer::graphics::color::Color;

  fn offsets(offsets: &[f32]) -> Vec<f32> {
    let mut stops: Vec<Stop> = offsets
      .iter()
      .map(|&offset| Stop {
        offset: NormalizedF32::new(offset).unwrap(),
        color: Color::default(),
        opacity: NormalizedF32::ONE,
      })
      .collect();

    separate_coincident_stops(&mut stops);
    stops.iter().map(|stop| stop.offset.get()).collect()
  }

  #[test]
  fn coincident_stops_move_apart_as_skia_moves_them() {
    let nudge = 0.00001;

    assert_eq!(
      offsets(&[0.0, 0.55, 0.55, 1.0]),
      [0.0, 0.55, 0.55 + nudge, 1.0]
    );
    assert_eq!(
      offsets(&[0.0, 0.5, 0.5, 0.5, 1.0]),
      [0.0, 0.5, 0.5 + nudge, 1.0]
    );
    assert_eq!(offsets(&[0.0, 0.5, 1.0, 1.0]), [0.0, 0.5, 1.0 - nudge, 1.0]);
    // A stop before the one ahead of it moves up to it.
    assert_eq!(offsets(&[0.0, 0.6, 0.4, 1.0]), [0.0, 0.6, 0.6 + nudge, 1.0]);
  }

  #[test]
  fn a_nudge_stops_halfway_to_a_close_neighbour() {
    assert_eq!(
      offsets(&[0.0, 0.5, 0.5, 0.500005, 1.0]),
      [0.0, 0.5, (0.5 + 0.500005) / 2.0, 0.500005, 1.0]
    );
    assert_eq!(
      offsets(&[0.0, 0.999995, 1.0, 1.0]),
      [0.0, 0.999995, (0.999995 + 1.0) / 2.0, 1.0]
    );
  }
}

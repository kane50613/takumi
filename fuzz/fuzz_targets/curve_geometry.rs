//! Solves and splits arbitrary curves: roots stay inside the curve, and a split keeps its ends.
#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi_core::{
  geometry::Point,
  path::{chop_cubic_at, chop_quad_at, find_cubic_extrema, find_unit_quad_roots},
};
use takumi_fuzz::Coord;

fn check_roots(roots: &[f32], what: &str) {
  assert!(roots.len() <= 2, "{what}: {roots:?}");
  for &t in roots {
    assert!(
      t > 0.0 && t < 1.0,
      "{what}: root {t} outside (0, 1) in {roots:?}"
    );
  }
  if let [t0, t1] = *roots {
    assert!(t0 < t1, "{what}: roots {roots:?} not ascending");
  }
}

fn same(a: Point<f32>, b: Point<f32>) -> bool {
  a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits()
}

fuzz_target!(|input: ([Coord; 8], Coord, u16)| {
  let ([a, b, c, d, e, f, g, h], raw_t, unit) = input;
  let (a, b, c, d) = (a.0, b.0, c.0, d.0);

  check_roots(
    &find_unit_quad_roots(a, b, c),
    &format!("find_unit_quad_roots({a:?}, {b:?}, {c:?})"),
  );

  check_roots(
    &find_cubic_extrema(a, b, c, d),
    &format!("find_cubic_extrema({a:?}, {b:?}, {c:?}, {d:?})"),
  );

  let quad = [Point::new(a, b), Point::new(c, d), Point::new(e.0, f.0)];
  let cubic = [quad[0], quad[1], quad[2], Point::new(g.0, h.0)];

  for t in [raw_t.0, f32::from(unit) / f32::from(u16::MAX)] {
    let chopped = chop_quad_at(quad, t);
    assert!(
      same(chopped[0], quad[0]) && same(chopped[4], quad[2]),
      "chop_quad_at({quad:?}, {t}) moved an end: {chopped:?}"
    );

    let chopped = chop_cubic_at(&cubic, t);
    assert!(
      same(chopped[0], cubic[0]) && same(chopped[6], cubic[3]),
      "chop_cubic_at({cubic:?}, {t}) moved an end: {chopped:?}"
    );
  }
});

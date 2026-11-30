#![no_main]

use libfuzzer_sys::fuzz_target;
use takumi_core::{
  geometry::Point,
  path::{chop_cubic_at, chop_quad_at, find_cubic_extrema, find_unit_quad_roots},
};
use takumi_fuzz::Coord;
use tiny_skia_path::path_geometry;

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

fn to_tiny_skia(point: Point<f32>) -> tiny_skia::Point {
  tiny_skia::Point::from_xy(point.x, point.y)
}

fuzz_target!(|input: ([Coord; 8], Coord, u16)| {
  let ([a, b, c, d, e, f, g, h], raw_t, unit) = input;
  let (a, b, c, d) = (a.0, b.0, c.0, d.0);

  let roots = find_unit_quad_roots(a, b, c);
  check_roots(
    &roots,
    &format!("find_unit_quad_roots({a:?}, {b:?}, {c:?})"),
  );

  let mut reference = path_geometry::new_t_values();
  let count = path_geometry::find_unit_quad_roots(a, b, c, &mut reference);
  let reference: Vec<f32> = reference[..count].iter().map(|t| t.get()).collect();
  assert!(
    roots
      .iter()
      .map(|t| t.to_bits())
      .eq(reference.iter().map(|t| t.to_bits())),
    "find_unit_quad_roots({a:?}, {b:?}, {c:?}) is {roots:?}, tiny-skia {reference:?}"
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

    if t > 0.0 && t < 1.0 {
      let Some(t_ref) = tiny_skia_path::NormalizedF32Exclusive::new(t) else {
        continue;
      };
      let mut reference = [tiny_skia::Point::zero(); 5];
      path_geometry::chop_quad_at(&quad.map(to_tiny_skia), t_ref, &mut reference);
      let ours = chop_quad_at(quad, t);
      assert!(
        ours
          .iter()
          .zip(&reference)
          .all(|(p, r)| p.x.to_bits() == r.x.to_bits() && p.y.to_bits() == r.y.to_bits()),
        "chop_quad_at({quad:?}, {t}) is {ours:?}, tiny-skia {reference:?}"
      );
    }
  }
});

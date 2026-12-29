use super::{
  Path, PathBuilder, RectContour, Stroke, StrokeDash,
  conic::{CONIC_TOLERANCE, Conic, ConicSplit},
  find_unit_quad_roots,
};
use crate::{
  geometry::{PathCommand, Point, Rect},
  style::{Affine, LineCap, LineJoin},
};

fn line(from: (f32, f32), to: (f32, f32)) -> Path {
  let mut builder = PathBuilder::new();

  builder.move_to(from.0, from.1);
  builder.line_to(to.0, to.1);
  builder.finish().unwrap()
}

fn bounds(path: &Path) -> Rect<f32> {
  path.compute_tight_bounds().unwrap()
}

#[test]
fn a_butt_capped_line_strokes_to_its_width() {
  let stroke = Stroke {
    width: 4.0,
    ..Stroke::default()
  };
  let outline = line((10.0, 10.0), (30.0, 10.0))
    .stroke(&stroke, 1.0, None)
    .unwrap();

  assert_eq!(
    bounds(&outline),
    Rect {
      left: 10.0,
      top: 8.0,
      right: 30.0,
      bottom: 12.0,
    }
  );
}

#[test]
fn square_and_round_caps_reach_half_the_width_past_the_ends() {
  for line_cap in [LineCap::Square, LineCap::Round] {
    let stroke = Stroke {
      width: 4.0,
      line_cap,
      ..Stroke::default()
    };
    let Rect {
      left,
      top,
      right,
      bottom,
    } = bounds(
      &line((10.0, 10.0), (30.0, 10.0))
        .stroke(&stroke, 1.0, None)
        .unwrap(),
    );

    assert!(
      (left - 8.0).abs() < 1e-3 && (right - 32.0).abs() < 1e-3,
      "{line_cap:?}"
    );
    assert!(
      (top - 8.0).abs() < 1e-3 && (bottom - 12.0).abs() < 1e-3,
      "{line_cap:?}"
    );
  }
}

#[test]
fn a_right_angle_miters_to_its_corner() {
  let mut builder = PathBuilder::new();

  builder.move_to(10.0, 10.0);
  builder.line_to(30.0, 10.0);
  builder.line_to(30.0, 30.0);

  let stroke = Stroke {
    width: 4.0,
    line_join: LineJoin::Miter,
    ..Stroke::default()
  };
  let outline = builder
    .finish()
    .unwrap()
    .stroke(&stroke, 1.0, None)
    .unwrap();

  assert_eq!(
    bounds(&outline),
    Rect {
      left: 10.0,
      top: 8.0,
      right: 32.0,
      bottom: 30.0,
    }
  );
  assert!(outline.points().contains(&Point::new(32.0, 8.0)));
}

#[test]
fn a_dash_cuts_a_line_into_its_on_intervals() {
  let dash = StrokeDash::new(vec![4.0, 6.0], 0.0).unwrap();
  let dashed = line((0.0, 0.0), (30.0, 0.0)).dash(&dash, 1.0).unwrap();
  let moves = dashed
    .verbs()
    .iter()
    .filter(|&&verb| verb == super::PathVerb::Move)
    .count();

  assert_eq!(moves, 3);
  assert_eq!(
    dashed.bounds(),
    Rect::from_ltrb(0.0, 0.0, 24.0, 0.0).unwrap()
  );
}

#[test]
fn a_path_past_the_dash_limit_strokes_undashed() {
  let line = line((0.0, 0.0), (3_000_000.0, 0.0));
  let stroke = Stroke {
    width: 2.0,
    dash: StrokeDash::new(vec![1.0, 1.0], 0.0),
    ..Stroke::default()
  };

  assert!(line.dash(stroke.dash.as_ref().unwrap(), 1.0).is_none());
  assert_eq!(
    line.stroke(&stroke, 1.0, None).unwrap().bounds(),
    Rect::from_ltrb(0.0, -1.0, 3_000_000.0, 1.0).unwrap(),
  );
}

#[test]
fn an_invalid_dash_pattern_is_rejected() {
  assert!(StrokeDash::new(vec![4.0], 0.0).is_none());
  assert!(StrokeDash::new(vec![4.0, -1.0], 0.0).is_none());
  assert!(StrokeDash::new(vec![0.0, 0.0], 0.0).is_none());
}

#[test]
fn a_lone_zero_length_dash_draws_its_round_cap() {
  let stroke = Stroke {
    width: 4.0,
    line_cap: LineCap::Round,
    dash: StrokeDash::new(vec![5.0, 5.0], 0.0),
    ..Stroke::default()
  };
  let Rect {
    left,
    top,
    right,
    bottom,
  } = bounds(
    &line((10.0, 10.0), (10.0, 10.0))
      .stroke(&stroke, 1.0, None)
      .unwrap(),
  );

  assert!((left - 8.0).abs() < 1e-2 && (right - 12.0).abs() < 1e-2);
  assert!((top - 8.0).abs() < 1e-2 && (bottom - 12.0).abs() < 1e-2);
}

#[test]
fn a_lone_zero_length_line_in_a_gap_dashes_to_nothing() {
  let dash = StrokeDash::new(vec![5.0, 5.0], 5.0).unwrap();

  assert!(line((10.0, 10.0), (10.0, 10.0)).dash(&dash, 1.0).is_none());
}

#[test]
fn a_round_cap_splits_finer_at_a_larger_resolution_scale() {
  let stroke = Stroke {
    width: 4.0,
    line_cap: LineCap::Round,
    ..Stroke::default()
  };
  let verbs = |scale: f32| {
    line((10.0, 10.0), (30.0, 10.0))
      .stroke(&stroke, scale, None)
      .unwrap()
      .verbs()
      .len()
  };

  assert!(verbs(100.0) > verbs(1.0));
}

/// An outline too far out for floats to place to a quarter pixel stops at what they can place.
#[test]
fn a_curve_strokes_in_few_pieces_at_any_size() {
  let pieces = |size: f32, width: f32, scale: f32| {
    let mut wave = PathBuilder::new();

    wave.move_to(0.0, 0.0);
    wave.cubic_to(size, size, size, -size, size * 2.0, 0.0);

    let stroke = Stroke {
      width,
      ..Stroke::default()
    };

    wave
      .finish()
      .unwrap()
      .stroke(&stroke, scale, None)
      .unwrap()
      .verbs()
      .len()
  };

  for (size, width, scale) in [(20.0, 4.0, 1.0), (4e9, 2e9, 1.0), (20.0, 4.0, 2e9)] {
    let pieces = pieces(size, width, scale);

    assert!(pieces < 2000, "{pieces} pieces at {size}, {width}, {scale}");
  }
}

/// How far out one part of a path runs leaves the rest of its outline as it is.
#[test]
fn a_far_point_leaves_near_lines_and_curves_as_they_are() {
  let points = |far: bool| {
    let mut path = PathBuilder::new();

    path.move_to(0.0, 0.0);
    path.line_to(20.0, 0.0);
    path.cubic_to(40.0, 20.0, 40.0, -20.0, 60.0, 0.0);

    if far {
      path.move_to(1e12, 0.0);
      path.line_to(2e12, 0.0);
    }

    let stroke = Stroke {
      width: 4.0,
      ..Stroke::default()
    };

    path
      .finish()
      .unwrap()
      .stroke(&stroke, 1.0, None)
      .unwrap()
      .points()
      .to_vec()
  };
  let near = points(false);

  assert_eq!(points(true)[..near.len()], near);
}

#[test]
fn appending_a_builder_replaces_a_pending_move_and_continues_its_contour() {
  let mut builder = PathBuilder::new();
  let mut other = PathBuilder::new();

  builder.move_to(0.0, 0.0);
  builder.line_to(10.0, 0.0);
  builder.move_to(50.0, 50.0);
  other.move_to(20.0, 0.0);
  other.line_to(30.0, 0.0);
  other.close();
  builder.push_builder(&other);
  builder.line_to(25.0, 10.0);

  let path = builder.finish().unwrap();
  let bounds = path.compute_tight_bounds().unwrap();

  assert_eq!((bounds.right, bounds.bottom), (30.0, 10.0));
  assert_eq!(path.points().last().copied(), Some(Point::new(25.0, 10.0)));
  assert_eq!(
    path.points()[path.points().len() - 2],
    Point::new(20.0, 0.0)
  );
}

#[test]
fn a_rect_traced_through_collinear_points_and_an_implicit_close_is_a_rect() {
  let contour = |points: &[(f32, f32)], close: bool| {
    let mut builder = PathBuilder::new();

    builder.move_to(points[0].0, points[0].1);

    for &(x, y) in &points[1..] {
      builder.line_to(x, y);
    }

    if close {
      builder.close();
    }

    builder.finish().unwrap().rect_contour()
  };
  let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 8.0).unwrap();

  assert_eq!(
    contour(
      &[(0.0, 0.0), (4.0, 0.0), (10.0, 0.0), (10.0, 8.0), (0.0, 8.0)],
      true
    ),
    Some(RectContour {
      rect,
      closed: true,
      clockwise: true,
    })
  );
  assert_eq!(
    contour(
      &[(0.0, 0.0), (0.0, 8.0), (0.0, 8.0), (10.0, 8.0), (10.0, 0.0)],
      false
    ),
    Some(RectContour {
      rect,
      closed: false,
      clockwise: false,
    })
  );
  assert_eq!(
    contour(&[(0.0, 0.0), (10.0, 0.0), (10.0, 8.0), (1.0, 8.0)], true),
    None
  );
  assert_eq!(
    contour(&[(0.0, 0.0), (10.0, 0.0), (0.0, 0.0), (10.0, 0.0)], true),
    None
  );
}

#[test]
fn a_closed_rect_strokes_to_its_outer_and_inner_rects() {
  let rect = Path::from_rect(Rect::from_ltrb(10.0, 10.0, 30.0, 20.0).unwrap());
  let outline = |width: f32, line_join: LineJoin| {
    rect
      .stroke(
        &Stroke {
          width,
          line_join,
          ..Stroke::default()
        },
        1.0,
        None,
      )
      .unwrap()
  };
  let mitered = outline(4.0, LineJoin::Miter);

  assert_eq!(
    mitered.points(),
    [
      (8.0, 8.0),
      (32.0, 8.0),
      (32.0, 22.0),
      (8.0, 22.0),
      (12.0, 12.0),
      (12.0, 18.0),
      (28.0, 18.0),
      (28.0, 12.0),
    ]
    .map(|(x, y)| Point::new(x, y))
  );
  assert_eq!(outline(4.0, LineJoin::Bevel).points().len(), 12);
  assert_eq!(
    outline(4.0, LineJoin::Round).points()[0],
    Point::new(8.0, 20.0)
  );
  assert_eq!(outline(12.0, LineJoin::Miter).points().len(), 4);
}

#[test]
fn a_heavy_conic_whose_halves_nearly_meet_splits_into_two_lines() {
  let conic = Conic {
    points: [
      Point::new(0.0, 0.0),
      Point::new(1000.0, 0.0),
      Point::new(1000.0, 1000.0),
    ],
    weight: 1e7,
  };

  assert_eq!(
    conic
      .to_quads(ConicSplit {
        tolerance: CONIC_TOLERANCE,
        cull: None,
      })
      .len(),
    4
  );
}

#[test]
fn a_transformed_rect_maps_its_own_edges() {
  let rect = Rect {
    left: -1e8,
    top: 0.0,
    right: 1.0,
    bottom: 1.0,
  };

  assert_eq!(rect.transformed(Affine::IDENTITY), Some(rect));
}

#[test]
fn a_path_from_an_inverted_rect_sorts_its_bounds() {
  let path = Path::from_rect(Rect {
    left: 10.0,
    top: 20.0,
    right: 0.0,
    bottom: 5.0,
  });

  assert_eq!(
    path.bounds(),
    Rect {
      left: 0.0,
      top: 5.0,
      right: 10.0,
      bottom: 20.0,
    }
  );
  assert_eq!(path.points()[0], Point::new(10.0, 20.0));
}

#[test]
fn a_round_joined_rect_splits_its_corners_at_the_resolution_scale() {
  let rect = Path::from_rect(Rect::from_ltrb(0.0, 0.0, 10.0, 10.0).unwrap());
  let stroke = Stroke {
    width: 2.0,
    line_join: LineJoin::Round,
    ..Stroke::default()
  };
  let points = |scale: f32| rect.stroke(&stroke, scale, None).unwrap().points().len();

  assert!(points(100.0) > points(1.0));
}

#[test]
fn curve_roots_compare_only_the_roots_they_hold() {
  let linear = find_unit_quad_roots(0.0, 2.0, -1.0);
  let double = find_unit_quad_roots(1.0, -1.0, 0.25);

  assert_eq!(*linear, [0.5]);
  assert_eq!(linear, double);
}

#[test]
fn a_curve_past_the_recursion_limit_stops_splitting() {
  let mut builder = PathBuilder::new();

  builder.move_to(-344.0, 32815.0);
  builder.cubic_to(47.984375, 48.0, 32815.0, -230.54688, 372.0, 48.0);

  let stroke = Stroke {
    width: 1e38,
    line_cap: LineCap::Round,
    dash: StrokeDash::new(vec![1000.0, 9000.0], 23.859375),
    ..Stroke::default()
  };
  let outline = builder
    .finish()
    .unwrap()
    .stroke(&stroke, 1.0, None)
    .unwrap();

  assert!(outline.points().len() < 10_000);
}

#[test]
fn a_culled_stroke_outlines_only_the_dashes_near_the_cull_rect() {
  let mut builder = PathBuilder::new();

  builder.move_to(48.0, 48.0);
  builder.quad_to(-32720.0, 673_347.0, 292.0, 48.0);

  let stroke = Stroke {
    width: 28.0,
    line_cap: LineCap::Round,
    dash: StrokeDash::new(vec![0.4375, 2.0], 0.0),
    ..Stroke::default()
  };

  let path = builder.finish().unwrap();
  let frame = Rect::from_ltrb(0.0, 0.0, 96.0, 64.0);
  let dashes = path.dash(stroke.dash.as_ref().unwrap(), 2000.0).unwrap();
  let outline = path.stroke(&stroke, 2000.0, frame).unwrap();

  assert!(dashes.points().len() > 500_000);
  assert!(outline.points().len() < 50_000);
}

#[test]
fn a_culled_stroke_keeps_every_contour_that_reaches_the_cull_rect() {
  let cull = Rect::from_ltrb(400.0, 0.0, 420.0, 20.0).unwrap();

  for (line_cap, line_join, reach) in [
    (LineCap::Butt, LineJoin::Bevel, 3.0),
    (LineCap::Round, LineJoin::Round, 3.0),
    (
      LineCap::Square,
      LineJoin::Bevel,
      3.0 * std::f32::consts::SQRT_2,
    ),
    (LineCap::Butt, LineJoin::Miter, 12.0),
  ] {
    let stroke = Stroke {
      width: 6.0,
      line_cap,
      line_join,
      dash: StrokeDash::new(vec![2.0, 3.0], 0.0),
      ..Stroke::default()
    };
    let path = line((0.0, 10.0), (1000.0, 10.0));
    let whole = path.stroke(&stroke, 1.0, None).unwrap();
    let culled = path.stroke(&stroke, 1.0, Some(cull)).unwrap();
    let first = (0..200).find(|dash| (dash * 5 + 2) as f32 >= 400.0 - reach);
    let last = (0..200).rfind(|dash| (dash * 5) as f32 <= 420.0 + reach);
    let starts = |path: &Path| {
      path
        .segments()
        .filter_map(|segment| match segment {
          PathCommand::MoveTo(point) => Some(point),
          _ => None,
        })
        .collect::<Vec<_>>()
    };

    assert_eq!(
      starts(&culled),
      starts(&whole)[first.unwrap()..=last.unwrap()]
    );
  }
}

#[test]
fn a_round_cap_far_wider_than_the_cull_rect_takes_few_pieces() {
  let path = line((0.0, 10.0), (1000.0, 10.0));
  let stroke = Stroke {
    width: 1e30,
    line_cap: LineCap::Round,
    dash: StrokeDash::new(vec![0.0, 10.0], 0.0),
    ..Stroke::default()
  };
  let cull = Rect::from_ltrb(400.0, 0.0, 420.0, 20.0);
  let whole = path.stroke(&stroke, 1.0, None).unwrap();
  let culled = path.stroke(&stroke, 1.0, cull).unwrap();

  assert!(whole.points().len() > 100 * 256);
  assert!(culled.points().len() < 100 * 32);
}

#[test]
fn only_dashes_are_culled() {
  let cull = Rect::from_ltrb(0.0, 100.0, 50.0, 150.0);
  let path = line((0.0, 10.0), (50.0, 10.0));
  let solid = Stroke::default();
  let dashed = Stroke {
    dash: StrokeDash::new(vec![2.0, 2.0], 0.0),
    ..solid.clone()
  };

  assert!(path.stroke(&solid, 1.0, cull).is_some());
  assert!(path.stroke(&dashed, 1.0, cull).is_none());
}

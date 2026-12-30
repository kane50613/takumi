use std::sync::Arc;

use takumi_core::{
  Cache,
  layout::border::BorderProperties,
  paint_property::ClipKind,
  path::{Stroke, StrokeDash},
  style::{Angle, LineCap, LineJoin, Sides, SpacePair},
};

use crate::{int_rect::IntRect, style::FillRule};

use super::*;

#[test]
fn nested_clips_only_keep_pixels_inside_the_canvas() {
  let mut canvas = Canvas::new(Size::new(1, 1));
  let clip = ClipNode {
    parent: None,
    transform: Affine::IDENTITY,
    kind: ClipKind::Shape(Arc::new(FillShape::Rect(Size::new(4096.0, 4096.0)))),
    owner: 0..1,
  };

  for _ in 0..48 {
    let mask = PlacedMask::of_clip(&clip, clip.transform, canvas.viewport()).unwrap();
    assert_eq!(mask.mask.data(), &[255]);
    canvas.push_mask(mask);
  }
  assert_eq!(canvas.constraint_mask_stack.len(), 48);
  assert!(
    canvas
      .constraint_mask_stack
      .iter()
      .all(|entry| entry.mask.data() == [255])
  );
}

#[test]
fn a_stroke_under_a_transform_splits_its_caps_at_the_device_scale() {
  let paths = [
    PathCommand::MoveTo(Point::new(1.0, 1.0)),
    PathCommand::LineTo(Point::new(3.0, 1.0)),
  ];
  let stroke = Stroke {
    width: 1.0,
    line_cap: LineCap::Round,
    ..Stroke::default()
  };
  let transform = Affine::scale(40.0, 40.0);
  let outline = PathCommand::build_path(&paths)
    .and_then(|path| path.stroke(&stroke, 40.0, None))
    .and_then(|path| path.transform(transform))
    .unwrap();
  let bounds = IntRect::round_out(outline.compute_tight_bounds().unwrap()).unwrap();
  let local = outline
    .transform(Affine::translation(
      -(bounds.left as f32),
      -(bounds.top as f32),
    ))
    .unwrap();
  let size = bounds.size();
  let mask = render_mask(&paths, Some(transform), Some(Style::Stroke(stroke)), None).alpha;

  assert_eq!(mask, coverage::fill_path(&local, FillRule::NonZero, size));
}

#[test]
fn a_culled_dashed_stroke_covers_the_same_pixels() {
  let paths = [
    PathCommand::MoveTo(Point::new(0.0, 20.0)),
    PathCommand::LineTo(Point::new(300.0, 40.0)),
    PathCommand::QuadTo(Point::new(500.0, 260.0), Point::new(20.0, 200.0)),
  ];
  let cull = CanvasViewport {
    origin: Point { x: 140, y: 30 },
    size: Size::new(48, 32),
  };

  for width in [4.0, 40.0, 180.0, 900.0] {
    let mask = |cull| {
      let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        dash: StrokeDash::new(vec![90.0, 170.0], 0.0),
        ..Stroke::default()
      };

      render_mask(&paths, None, Some(Style::Stroke(stroke)), cull)
    };
    let alphas = |mask: CoverageMask| {
      let Placement {
        left,
        top,
        width,
        height,
      } = mask.placement;

      (30..62)
        .flat_map(|y| (140..188).map(move |x| (x - left, y - top)))
        .map(|(x, y)| {
          if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
            mask.alpha[(y * width as i32 + x) as usize]
          } else {
            0
          }
        })
        .collect::<Vec<u8>>()
    };

    assert_eq!(alphas(mask(Some(cull))), alphas(mask(None)), "{width}");
  }
}

#[test]
fn a_rect_past_the_fixed_point_range_fills_as_a_path() {
  let cull = CanvasViewport::local(Size::new(100, 10));

  assert!(render_rect_mask(Size::new(40000.0, 10.0), Affine::IDENTITY, Some(cull)).is_none());
  assert!(render_rect_mask(Size::new(400.0, 10.0), Affine::IDENTITY, Some(cull)).is_some());
}

#[test]
fn a_cached_mask_matches_a_fresh_one_and_is_reused() {
  let mut paths = Vec::new();
  let border = BorderProperties {
    radius: Sides([SpacePair { x: 9.5, y: 9.5 }; 4]),
    ..Default::default()
  };
  let size = Size::new(73.0, 41.0);

  border.append_mask_commands(&mut paths, size, Point::ZERO);

  let transform = Affine::translation(11.25, 7.75);
  let cull = CanvasViewport {
    origin: Point { x: 0, y: 0 },
    size: Size::new(200, 100),
  };
  let fresh = render_mask(&paths, Some(transform), None, Some(cull));
  let glyphs = Cache::default();
  let first = render_cached_mask(glyphs.glyphs(), &paths, size, transform, cull);
  let second = render_cached_mask(glyphs.glyphs(), &paths, size, transform, cull);

  assert_eq!(
    (first.alpha.as_slice(), first.placement),
    (fresh.alpha.as_slice(), fresh.placement)
  );
  assert!(Arc::ptr_eq(&first.alpha, &second.alpha));
}

#[test]
fn the_cache_takes_a_fill_by_its_rasterized_bounds() {
  let cache = Cache::default();
  let glyphs = cache.glyphs();
  let strip = Size::new(1_000.0, 1.0);
  let widest = Size::new(glyphs.max_entry_bytes() as f32, 1.0);

  assert!(fits_glyph_cache(
    glyphs,
    Size::new(270.0, 70.0),
    Affine::IDENTITY
  ));
  assert!(fits_glyph_cache(glyphs, strip, Affine::IDENTITY));
  assert!(!fits_glyph_cache(
    glyphs,
    strip,
    Affine::rotation(Angle::new(45.0))
  ));
  assert!(fits_glyph_cache(glyphs, widest, Affine::IDENTITY));
  assert!(!fits_glyph_cache(
    glyphs,
    widest,
    Affine::translation(0.5, 0.5)
  ));
}

#[test]
fn a_row_covers_only_the_offsets_inside_the_mask() {
  let mask = Mask::from_vec((0..12).collect(), Pixmap::checked_size(4, 3).unwrap()).unwrap();
  let view = |x: i32| MaskView {
    mask: &mask,
    origin: Point { x, y: 0 },
    canvas_origin: Point { x: 0, y: 0 },
  };

  assert_eq!(view(0).covered(1, -2, 3), (2, &[4u8][..]));
  assert_eq!(view(0).covered(1, 2, 5), (0, &[6u8, 7][..]));
  assert_eq!(view(0).covered(3, 0, 4), (0, &[][..]));
  assert_eq!(view(10).covered(0, 0, 4), (0, &[][..]));
}

fn attenuate_reference(alpha: u8, mask_alpha: u8) -> u8 {
  if mask_alpha == 0 {
    return alpha;
  }

  mul_div_255(alpha, 255 - mask_alpha)
}

#[test]
fn attenuate_matches_the_branching_formula_for_every_pair() {
  let placement = Placement {
    left: 0,
    top: 0,
    width: 256,
    height: 256,
  };

  let dst: Vec<u8> = (0..256 * 256).map(|i| (i / 256) as u8).collect();
  let mask: Vec<u8> = (0..256 * 256).map(|i| (i % 256) as u8).collect();
  let dst = clip_alpha(
    CoverageMask {
      alpha: dst,
      placement,
    },
    &CoverageMask {
      alpha: mask,
      placement,
    },
    true,
  )
  .unwrap()
  .alpha;

  for (i, &alpha) in dst.iter().enumerate() {
    assert_eq!(
      alpha,
      attenuate_reference((i / 256) as u8, (i % 256) as u8),
      "index {i}"
    );
  }
}

#[test]
fn intersect_alpha_masks_respects_overlap_placement() {
  let lhs = vec![
    0, 64, 0, 0, //
    0, 255, 0, 0, //
    0, 0, 0, 0, //
  ];
  let rhs = vec![
    0, 0, 0, //
    255, 255, 128, //
    0, 0, 0, //
  ];

  let lhs_placement = Placement {
    left: 0,
    top: 0,
    width: 4,
    height: 3,
  };
  let rhs_placement = Placement {
    left: 1,
    top: 0,
    width: 3,
    height: 3,
  };

  let Some(CoverageMask {
    alpha: mask,
    placement,
  }) = clip_alpha(
    CoverageMask {
      alpha: lhs,
      placement: lhs_placement,
    },
    &CoverageMask {
      alpha: rhs,
      placement: rhs_placement,
    },
    false,
  )
  else {
    unreachable!("should overlap");
  };
  assert_eq!(
    placement,
    Placement {
      left: 1,
      top: 0,
      width: 3,
      height: 3
    }
  );
  assert_eq!(mask[0], 0);
  assert_eq!(mask[3], 255);
  assert_eq!(mask[4], 0);
}

#[test]
fn attenuate_alpha_by_mask_applies_overlap_only() {
  let dst = vec![
    255, 255, 255, //
    255, 255, 255, //
    255, 255, 255, //
  ];
  let mask = vec![
    0, 128, 0, //
    255, 0, 0, //
  ];

  let dst_placement = Placement {
    left: 0,
    top: 0,
    width: 3,
    height: 3,
  };
  let mask_placement = Placement {
    left: 1,
    top: 1,
    width: 3,
    height: 2,
  };

  let dst = clip_alpha(
    CoverageMask {
      alpha: dst,
      placement: dst_placement,
    },
    &CoverageMask {
      alpha: mask,
      placement: mask_placement,
    },
    true,
  )
  .unwrap()
  .alpha;

  assert_eq!(dst[0], 255);
  assert_eq!(dst[4], 255);
  assert_eq!(dst[5], mul_div_255(255, 255 - 128));
  assert_eq!(dst[7], 0);
}

#[test]
fn a_mask_outside_the_cull_rect_is_skipped() {
  let cull = CanvasViewport {
    origin: Point { x: 100, y: 100 },
    size: Size {
      width: 50,
      height: 50,
    },
  };

  assert_eq!(cull_bounds([0, 0, 100, 200], Some(cull)), None);
  assert_eq!(cull_bounds([150, 120, 160, 130], Some(cull)), None);
  assert_eq!(
    cull_bounds([99, 99, 101, 101], Some(cull)),
    Placement::from_bounds(99, 99, 101, 101)
  );
  assert_eq!(
    cull_bounds([0, 0, 100, 200], None),
    Placement::from_bounds(0, 0, 100, 200)
  );
}

#[test]
fn clipping_packs_rows_in_the_original_allocation() {
  let dst = CoverageMask {
    alpha: (0..20).collect::<Vec<_>>(),
    placement: Placement {
      left: -3,
      top: -2,
      width: 5,
      height: 4,
    },
  };
  let storage = dst.alpha.as_ptr();
  let clip = CoverageMask {
    alpha: vec![255; 6],
    placement: Placement {
      left: -2,
      top: -1,
      width: 2,
      height: 3,
    },
  };
  let result = clip_alpha(dst, &clip, false).unwrap();
  assert_eq!(result.placement, clip.placement);
  assert_eq!(result.alpha, [6, 7, 11, 12, 16, 17]);
  assert_eq!(result.alpha.as_ptr(), storage);
}

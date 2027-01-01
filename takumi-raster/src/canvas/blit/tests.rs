use crate::{
  Bitmap,
  pixmap::{Mask, Pixmap, PixmapRef},
};
use takumi_core::geometry::Size;

use super::*;
use crate::{
  BorderProperties, Canvas, PaintSource, PlacedMask, Result, canvas::noise,
  resources::image_buffer::ImageBuffer, source_over::composite_premultiplied_over,
  style::ImageScalingAlgorithm,
};

#[test]
fn an_opaque_row_blends_to_the_bytes_it_copies() {
  // Destinations of every alpha, under rows that are opaque, opaque but for one pixel, and
  // translucent throughout.
  for (case, width) in [1, 7, 8, 9, 64, 97].into_iter().enumerate() {
    for translucent_at in [None, Some(0), Some(width / 2), Some(width - 1)] {
      let dst: Vec<[u8; 4]> = (0..width)
        .map(|index| {
          let alpha = noise(index + case, 3);

          [
            noise(index, 4) % alpha.saturating_add(1),
            noise(index, 5) % alpha.saturating_add(1),
            noise(index, 6) % alpha.saturating_add(1),
            alpha,
          ]
        })
        .collect();
      let row: Vec<[u8; 4]> = (0..width)
        .map(|index| {
          let alpha = if translucent_at == Some(index) {
            noise(index, 7) / 2
          } else {
            u8::MAX
          };

          [
            noise(index, 8) % alpha.saturating_add(1),
            noise(index, 9) % alpha.saturating_add(1),
            noise(index, 10) % alpha.saturating_add(1),
            alpha,
          ]
        })
        .collect();
      let mut blended = dst.clone();
      let mut composited = dst.clone();

      blend_row(&mut blended, &row, BlendMode::Normal);
      composite_premultiplied_over_row(&mut composited, &row);
      assert_eq!(alpha_bits(&row).0 == u8::MAX, translucent_at.is_none());
      assert_eq!(
        blended, composited,
        "width {width}, hole {translucent_at:?}"
      );
    }
  }
}

#[test]
fn mixed_alpha_runs_match_source_over() {
  let source: Vec<_> = (0..277)
    .map(|x| match x / 64 {
      0 => [32, 16, 4, 255],
      1 => [0; 4],
      2 => [10, 42, 60, 80],
      3 => [41, 31, 22, x as u8],
      _ => [128, 40, 50, 0],
    })
    .collect();
  let mut result = vec![[20, 5, 80, 90]; source.len()];
  let mut expected = result.clone();

  blend_row(&mut result, &source, BlendMode::Normal);
  composite_premultiplied_over_row(&mut expected, &source);
  assert_eq!(result, expected);
}

#[test]
fn normal_rows_match_the_pixel_path() {
  let canvas = Size::new(29, 13);
  let clip = Mask::from_vec(
    (0..24 * 11)
      .map(|index| match noise(index / 12, 1) % 3 {
        0 => 0,
        1 => u8::MAX,
        _ => noise(index, 2),
      })
      .collect(),
    Pixmap::checked_size(24, 11).unwrap(),
  )
  .unwrap();
  let view = MaskView {
    mask: &clip,
    origin: Point { x: 1, y: 0 },
    canvas_origin: Point { x: 0, y: 0 },
  };
  // Sources and destinations both include transparent pixels that keep colour.
  let pixel = |index: usize, salt: u32| {
    let [red, green, blue, alpha] = [0, 1, 2, 3].map(|lane| noise(index * 4 + lane, salt));

    [
      red,
      green,
      blue,
      if index.is_multiple_of(6) { 0 } else { alpha },
    ]
  };
  let bounds = Placement {
    left: -2,
    top: 1,
    width: 27,
    height: 14,
  }
  .clamp_to(canvas)
  .unwrap();
  let start: Vec<[u8; 4]> = (0..29 * 13).map(|index| pixel(index, 3)).collect();
  let fill = |y: u32, row: &mut [[u8; 4]]| {
    for (x, src) in row.iter_mut().enumerate() {
      *src = pixel(y as usize * 31 + x, 4);
    }
  };

  for clip in [None, Some(view)] {
    let mut actual = start.clone();
    let mut expected = start.clone();

    let mut source = Pixmap::new(Size::new(27, 14)).unwrap();
    for (y, row) in source
      .pixels_mut()
      .as_chunks_mut::<27>()
      .0
      .iter_mut()
      .enumerate()
    {
      fill(y as u32, &mut row[2..]);
    }
    let mut target = Pixmap::new(canvas).unwrap();
    target.pixels_mut().copy_from_slice(&actual);
    PaintSource::Pixmap(source.as_ref()).blit(
      &mut target.as_mut(),
      Point::new(-2, 1),
      BlendMode::Normal,
      clip,
      None,
    );
    actual.copy_from_slice(target.pixels());
    for dest_y in bounds.top..bounds.bottom() {
      let mut row = vec![[0; 4]; bounds.width as usize];

      fill((dest_y - 1) as u32, &mut row);
      for (offset, &src) in row.iter().enumerate() {
        let dst = &mut expected[dest_y as usize * 29 + bounds.left as usize + offset];
        let alpha = clip.map_or(u8::MAX, |view| {
          view
            .covered(dest_y, bounds.left + offset as i32, 1)
            .1
            .first()
            .copied()
            .unwrap_or(0)
        });

        if src[3] != 0 && alpha != 0 {
          composite_premultiplied_over(dst, scale_premultiplied_pixel(src, alpha));
        }
      }
    }
    assert_eq!(actual, expected, "clipped: {}", clip.is_some());
  }
}

/// A pixmap of valid premultiplied pixels, varied by `seed`.
fn noisy_pixmap(width: u32, height: u32, seed: u32) -> Pixmap {
  let mut pixmap = Pixmap::new(Size::new(width, height)).unwrap();
  let mut state = seed;

  for pixel in pixmap.pixels_mut() {
    let mut next = || {
      state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
      (state >> 16) as u8
    };
    let alpha = next();

    *pixel = [
      next() % (alpha.saturating_add(1)),
      next() % (alpha.saturating_add(1)),
      next() % (alpha.saturating_add(1)),
      alpha,
    ];
  }
  pixmap
}

#[test]
fn whole_pixel_bounds_keep_offsets_past_f32_precision() {
  let bounds = Placement {
    left: 16_777_217,
    top: 0,
    width: 1,
    height: 1,
  }
  .clamp_to(Size::new(16_777_218, 1))
  .unwrap();
  assert_eq!((bounds.left, bounds.right()), (16_777_217, 16_777_218));
}

#[test]
fn translucent_blit_scales_then_composites_as_skia_neon_does() {
  let rounded = |v: u32| ((v + 127) / 255) as u8;
  let source = noisy_pixmap(37, 23, 7);

  for (offset, opacity) in [
    (Point { x: 3, y: 4 }, 0.1),
    (Point { x: -5, y: 2 }, 1.0 / 3.0),
    (Point { x: 20, y: -6 }, 0.5),
    (Point { x: 30, y: 30 }, 0.731),
    (Point { x: 0, y: 0 }, 0.999),
  ] {
    let before = noisy_pixmap(50, 40, 11);
    let mut ours = before.clone();
    let alpha = u32::from(unorm_to_byte(opacity));

    composite_layer(
      &mut ours.as_mut(),
      &source,
      offset,
      BlendMode::Normal,
      opacity,
      None,
    );

    for y in 0..40 {
      for x in 0..50 {
        let index = (y * 50 + x) as usize * 4;
        let dest = &before.data()[index..index + 4];
        let from = Point::new(x, y) - offset;
        let expected: [u8; 4] = if (0..37).contains(&from.x) && (0..23).contains(&from.y) {
          let at = (from.y * 37 + from.x) as usize * 4;
          let scaled: [u8; 4] =
            std::array::from_fn(|lane| rounded(u32::from(source.data()[at + lane]) * alpha));

          std::array::from_fn(|lane| {
            scaled[lane] + rounded(u32::from(dest[lane]) * u32::from(255 - scaled[3]))
          })
        } else {
          [dest[0], dest[1], dest[2], dest[3]]
        };

        assert_eq!(
          &ours.data()[index..index + 4],
          expected,
          "({x}, {y}) at {opacity}"
        );
      }
    }
  }
}

#[test]
fn placement_overlap_tracks_both_source_offsets() {
  let overlap = placement_overlap(
    Placement {
      left: 0,
      top: 0,
      width: 4,
      height: 3,
    },
    Placement {
      left: -1,
      top: 1,
      width: 4,
      height: 3,
    },
  )
  .unwrap();

  assert_eq!(
    overlap.placement,
    Placement {
      left: 0,
      top: 1,
      width: 3,
      height: 2,
    }
  );
  assert_eq!(overlap.lhs_offset, Point::new(0, 1));
  assert_eq!(overlap.rhs_offset, Point::new(1, 0));
  assert!(
    placement_overlap(
      Placement {
        left: 0,
        top: 0,
        width: 1,
        height: 1,
      },
      Placement {
        left: 1,
        top: 0,
        width: 1,
        height: 1,
      },
    )
    .is_none()
  );
}

#[test]
fn test_subcanvas_overlay_sampled_image_matches_direct_render() -> Result<()> {
  let source = Bitmap::from_fn(2, 1, |x, _| {
    if x == 0 {
      [255, 0, 0, 255]
    } else {
      [0, 0, 255, 255]
    }
  });
  let source_buffer =
    ImageBuffer::from_rgba_bytes(source.as_raw().to_vec(), source.width(), source.height())
      .expect("fixture image buffer");
  let source_pixmap = Pixmap::try_from(&source_buffer).expect("fixture pixmap conversion");

  let mut direct = Canvas::new(Size {
    width: 8,
    height: 6,
  });
  direct.overlay_sampled_pixmap(
    source_pixmap.as_ref(),
    Size {
      width: 4,
      height: 2,
    },
    BorderProperties::default(),
    Affine::translation(2.0, 2.0),
    SamplingOptions {
      logical_to_source: Affine::scale(0.5, 0.5),
      algorithm: ImageScalingAlgorithm::Pixelated,
    },
    BlendMode::Normal,
  );

  let mut isolated = Canvas::new(Size {
    width: 8,
    height: 6,
  });
  let subcanvas = isolated.begin_subcanvas(Placement {
    left: 2,
    top: 2,
    width: 4,
    height: 2,
  })?;
  isolated.overlay_sampled_pixmap(
    source_pixmap.as_ref(),
    Size {
      width: 4,
      height: 2,
    },
    BorderProperties::default(),
    Affine::translation(2.0, 2.0),
    SamplingOptions {
      logical_to_source: Affine::scale(0.5, 0.5),
      algorithm: ImageScalingAlgorithm::Pixelated,
    },
    BlendMode::Normal,
  );
  isolated.composite_subcanvas(subcanvas, BlendMode::Normal, 1.0);

  assert_eq!(
    direct.into_inner()?.into_raw(),
    isolated.into_inner()?.into_raw()
  );
  Ok(())
}

#[test]
fn test_overlay_image_with_parent_mask() {
  use takumi_core::style::{Sides, SpacePair};

  let mut canvas = Canvas::new(Size {
    width: 10,
    height: 10,
  });

  let mut parent_mask = Mask::new(Size::new(10, 10)).unwrap();
  parent_mask.data_mut()[0..50].fill(255);
  canvas.push_mask(PlacedMask::covering(canvas.viewport(), parent_mask));

  let image_data = [0u8, 255, 0, 255].repeat(16);
  let image_pixmap = PixmapRef::from_bytes(&image_data, Size::new(4, 4)).unwrap();
  let paint_source = PaintSource::Pixmap(image_pixmap);

  let border = BorderProperties {
    radius: Sides([SpacePair::from_single(1.0); 4]),
    ..Default::default()
  };

  canvas.overlay_image(
    paint_source,
    border,
    Affine::translation(1.0, 1.0),
    ImageScalingAlgorithm::Pixelated,
    BlendMode::Normal,
  );

  canvas.pop_mask();

  let output = canvas.into_inner().unwrap();
  let pixel = output.get_pixel(2, 2);
  assert_eq!(pixel[1], 255);
  assert_eq!(pixel[3], 255);
}

#[test]
fn composite_pixmap_matches_fill_across_modes_alpha_and_clip() {
  use crate::canvas::{MaskView, composite::Fill};
  use crate::pixmap::Pixmap;

  let size = Size::new(320, 240);
  let mut src = Pixmap::new(size).unwrap();
  for (i, pixel) in src.pixels_mut().iter_mut().enumerate() {
    let a = match i % 17 {
      0..=5 => 0,
      6..=11 => 255,
      _ => ((i * 29) & 255) as u8,
    };
    let r = (((i * 7) & 255) as u32 * u32::from(a) / 255) as u8;
    let g = (((i * 13) & 255) as u32 * u32::from(a) / 255) as u8;
    let b = (((i * 19) & 255) as u32 * u32::from(a) / 255) as u8;
    *pixel = [r, g, b, a];
  }
  let mut base_dst = Pixmap::new(size).unwrap();
  for (i, pixel) in base_dst.pixels_mut().iter_mut().enumerate() {
    *pixel = [((i * 3) & 255) as u8, ((i * 5) & 255) as u8, 120, 255];
  }
  let mut clip_mask = Mask::new(size).unwrap();
  for y in 0..size.height {
    for x in 0..size.width {
      let idx = (y * size.width + x) as usize;
      clip_mask.data_mut()[idx] = if !(16..300).contains(&x) || !(12..225).contains(&y) {
        0
      } else if x < 24 || y < 20 {
        ((x + y) & 255) as u8
      } else {
        255
      };
    }
  }
  let clip_view = MaskView::local(&clip_mask);

  for mode in [BlendMode::Normal, BlendMode::Multiply] {
    for alpha in [0u8, 180, 255] {
      for clip in [None, Some(clip_view)] {
        let mut actual = base_dst.clone();
        composite_pixmap(
          &mut actual.as_mut(),
          src.as_ref(),
          Point::new(5, -3),
          mode,
          alpha,
          clip,
        );

        let mut expected = base_dst.clone();
        if alpha != 0 || !matches!(mode, BlendMode::Normal | BlendMode::PlusLighter) {
          Fill {
            placement: crate::Placement {
              left: 5,
              top: -3,
              width: size.width,
              height: size.height,
            },
            coverage: None,
            clip,
            mode,
          }
          .paint(&mut expected.as_mut(), Paint::Layer(src.as_ref(), alpha));
        }

        assert_eq!(
          actual.data(),
          expected.data(),
          "mode={mode:?} alpha={alpha} clipped={}",
          clip.is_some()
        );
      }
    }
  }
}

#[test]
fn screen_matches_individual_pixels_for_every_byte_pair() {
  for s in 0..=255u8 {
    let src: Vec<_> = (0..=255u8).map(|a| [s, a, 255 - s, a]).collect();
    let mut dst: Vec<_> = (0..=255u8).map(|d| [d, s, d, s]).collect();
    let mut expected = dst.clone();
    for (pixel, &source) in expected.iter_mut().zip(&src) {
      blend_premultiplied_pixel(pixel, source, BlendMode::Screen);
    }
    blend_row(&mut dst, &src, BlendMode::Screen);
    assert_eq!(dst, expected);
  }
}

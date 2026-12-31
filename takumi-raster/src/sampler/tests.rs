use crate::pixmap::Pixmap;
use takumi_core::geometry::{Rect, Size};

use takumi_core::paint::SpreadMethod;

use super::{
  Bilerp, BilinearAxis, BilinearColumns, ImageFilter, ImageShader, PixmapRef, ScaledColumns,
  ScaledRows, interpolate, interpolate_bilinear, scale_premultiplied_pixel, unorm_to_byte,
};
use crate::style::{Affine, ImageScalingAlgorithm};

#[test]
fn a_filled_row_mixes_each_column_alone() {
  let pixmap = noisy_pixmap();
  // Rows that repeat, step within one source row, skip rows, go back, and reach the last row,
  // where both taps read the same source row.
  let sample_ys = [
    0.0, 0.2, 0.7, 0.9, 1.6, 5.3, 5.4, 2.1, 30.5, 60.2, 61.0, 60.9, 13.37,
  ];

  for (case, width) in [1, 7, 8, 9, 23, 97].into_iter().enumerate() {
    let step = 97.0 / width as f32 * 0.83;
    let columns: Vec<BilinearAxis> = (0..width)
      .map(|index| BilinearAxis::new(index as f32 * step + 0.1 * case as f32, 97, Bilerp::Lowp))
      .collect();
    let mut filler = BilinearColumns::new(pixmap.as_ref(), columns.clone());

    for sample_y in sample_ys {
      let row = BilinearAxis::new(sample_y + case as f32 * 0.3, 61, Bilerp::Lowp);
      let mut filled = vec![[0; 4]; width];

      filler.fill(row, &mut filled);
      for (column, filled) in columns.iter().zip(&filled) {
        assert_eq!(
          *filled,
          column.mix(row.rows(pixmap.as_ref())),
          "width {width} at y {sample_y}"
        );
      }
    }
  }
}

/// A 97x61 pixmap of legal premultiplied noise.
fn noisy_pixmap() -> Pixmap {
  let mut pixmap = Pixmap::new(Size::new(97, 61)).unwrap();

  for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
    let byte = |shift: u32| ((index as u32).wrapping_mul(2_654_435_761) >> shift) as u8;
    let alpha = byte(24);

    *pixel = [
      byte(3) % (alpha.saturating_add(1)),
      byte(9) % (alpha.saturating_add(1)),
      byte(15) % (alpha.saturating_add(1)),
      alpha,
    ];
  }
  pixmap
}

#[test]
fn shifted_rows_match_the_per_pixel_sampler() {
  let pixmap = noisy_pixmap();
  let source = pixmap.as_ref().into();
  let width = 25;

  // Row offsets off the pixel centre and rows past either edge still read through bilinear taps.
  for (shift_x, shift_y, row_offset) in [
    (7.0, 3.0, 0.5),
    (7.0, 3.0, 0.75),
    (0.0, -2.0, 0.5),
    (72.0, 50.0, 0.5),
  ] {
    let transform = Affine::translation(shift_x, shift_y);
    let mut rows = ScaledRows::new(
      source,
      transform,
      ImageScalingAlgorithm::Auto,
      Bilerp::Lowp,
      0.5,
      width,
    )
    .unwrap();
    let mut row = vec![[0; 4]; width];

    assert!(matches!(rows.columns, ScaledColumns::Shift { .. }));
    for y in 0..20 {
      let y = y as f32 + row_offset;
      let (mut sample_x, sample_y) = transform.transform_point(0.5, y);

      rows.fill(y, &mut row);
      for &pixel in &row {
        let expected = interpolate(
          source,
          ImageScalingAlgorithm::Auto,
          Bilerp::Lowp,
          sample_x,
          sample_y,
        )
        .unwrap_or([0; 4]);

        assert_eq!(pixel, expected, "shift {shift_x},{shift_y} at row {y}");
        sample_x += 1.0;
      }
    }
  }
}

#[test]
fn scaled_rows_match_the_per_pixel_sampler() {
  let pixmap = noisy_pixmap();

  for (scale_x, scale_y) in [(3.1, 2.4), (2.7, 0.6), (0.8, 1.9)] {
    let transform = Affine::translation(1.25, -0.5) * Affine::scale(scale_x, scale_y);
    let width = 25;
    let source = pixmap.as_ref().into();
    let mut rows = ScaledRows::new(
      source,
      transform,
      ImageScalingAlgorithm::Auto,
      Bilerp::Lowp,
      0.5,
      width,
    )
    .unwrap();
    let mut row = vec![[0; 4]; width];

    for y in 0..20 {
      let (mut sample_x, sample_y) = transform.transform_point(0.5, y as f32 + 0.5);

      rows.fill(y as f32 + 0.5, &mut row);
      for &pixel in &row {
        let expected = interpolate(
          source,
          ImageScalingAlgorithm::Auto,
          Bilerp::Lowp,
          sample_x,
          sample_y,
        )
        .unwrap_or([0; 4]);

        assert_eq!(pixel, expected, "scale {scale_x}x{scale_y} row {y}");
        sample_x += transform.a;
      }
    }
  }
}

/// Sampling takes pixel-centre coordinates: a draw that lands whole-pixel
/// must read a texel exactly, not blend two of them.
#[test]
fn sampling_a_pixel_centre_reads_that_pixel() -> Result<(), &'static str> {
  let mut pixmap = Pixmap::new(Size::new(2, 1)).ok_or("failed to create pixmap")?;
  let pixels = pixmap.pixels_mut();
  pixels[0] = [0, 0, 0, 255];
  pixels[1] = [255, 255, 255, 255];

  let centre =
    interpolate_bilinear(pixmap.as_ref().into(), Bilerp::Lowp, 0.5, 0.5).ok_or("sampled")?;
  assert_eq!(centre[0], 0, "a pixel centre reads the pixel itself");

  let corner =
    interpolate_bilinear(pixmap.as_ref().into(), Bilerp::Lowp, 0.0, 0.5).ok_or("sampled")?;
  assert_eq!(corner[0], 0, "clamped at the left edge");

  let between =
    interpolate_bilinear(pixmap.as_ref().into(), Bilerp::Lowp, 1.0, 0.5).ok_or("sampled")?;
  assert_eq!(
    between,
    [128, 128, 128, 255],
    "halfway between two pixels rounds as Skia's lowp lerps do"
  );

  Ok(())
}

/// A draw whose bounds leave the 16-bit range lowp quantizes into samples every point through
/// highp, those inside the range too, as `SkImageShader` picks one stage for the whole draw.
#[test]
fn a_draw_past_the_lowp_range_samples_in_highp() -> Result<(), &'static str> {
  let width = 40_001;
  let mut pixmap = Pixmap::new(Size::new(width, 1)).ok_or("failed to create pixmap")?;

  pixmap.pixels_mut()[width as usize - 1] = [255; 4];
  pixmap.pixels_mut()[0] = [0, 0, 255, 255];
  pixmap.pixels_mut()[1] = [255, 0, 0, 255];

  let bilerp = Bilerp::for_draw(
    Rect::from_xywh(0.0, 0.0, width as f32, 1.0),
    Affine::IDENTITY,
  );
  let source = pixmap.as_ref().into();
  let sample = |x| interpolate_bilinear(source, bilerp, x, 0.5).ok_or("sampled");

  assert_eq!(bilerp, Bilerp::Highp);
  let shader = ImageShader::new(
    pixmap.as_ref(),
    Affine::translation(-0.5, 0.0),
    Rect::from_xywh(0.0, 0.0, width as f32, 1.0),
    SpreadMethod::Pad,
    ImageFilter::Linear,
    1.0,
  )
  .ok_or("image shader")?;
  assert!(shader.needs_highp());
  let mut row = [[0.0; 4]];
  shader.shade_row_highp(0, 0, &mut row);
  assert_eq!(row, [[0.5, 0.0, 0.5, 1.0]]);
  assert_eq!(
    Bilerp::for_draw(Rect::from_xywh(0.0, 0.0, 100.0, 1.0), Affine::IDENTITY),
    Bilerp::Lowp
  );
  assert_eq!(sample(40_000.5)?, [255; 4]);
  assert_eq!(sample(-40_000.0)?, [0, 0, 255, 255]);
  assert_eq!(
    sample(0.8)?,
    BilinearAxis::new(0.8, width, Bilerp::Highp).mix_taps(
      BilinearAxis::new(0.5, 1, Bilerp::Highp),
      [
        [0, 0, 255, 255],
        [255, 0, 0, 255],
        [0, 0, 255, 255],
        [255, 0, 0, 255]
      ],
    )
  );
  Ok(())
}

/// A nearest sample on a texel edge reads the texel before it, as Skia's gather does.
#[test]
fn nearest_sampling_on_a_texel_edge_reads_the_texel_before_it() -> Result<(), &'static str> {
  let pixels = [[0, 0, 255, 255], [255, 0, 0, 255]];
  let image = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(2, 1)).ok_or("image")?;
  let sample = |x| {
    interpolate(
      image.into(),
      ImageScalingAlgorithm::Pixelated,
      Bilerp::Lowp,
      x,
      0.5,
    )
  };

  assert_eq!(sample(1.0), Some([0, 0, 255, 255]));
  assert_eq!(sample(1.5), Some([255, 0, 0, 255]));
  assert_eq!(sample(2.0), Some([255, 0, 0, 255]));
  Ok(())
}

#[test]
fn lowp_lerps_match_skias_two_rounding_steps() {
  for offset in 0..=u16::MAX {
    let axis = BilinearAxis::new(0.5 + f32::from(offset) / 65536.0, 2, Bilerp::Lowp);
    let scaled = |width: i32| ((i32::from(offset) - 32768) * width + (1 << 14)) >> 15;
    let left = [0, 255, 74, offset as u8];
    let right = [255, 0, 74, (offset >> 8) as u8];
    let result = axis.lerp_x(left, right);

    for ((x, left), right) in result.into_iter().zip(left).zip(right) {
      let left = i32::from(left) << 7;
      let right = i32::from(right) << 7;
      let expected = (left + right + scaled(right - left) + 1) >> 1;

      assert_eq!(i32::from(x), expected);
    }

    for (top, bottom) in [
      (0, 32640),
      (32640, 0),
      (result[0], result[3]),
      (result[2], result[2]),
    ] {
      let width = i32::from(bottom) - i32::from(top);
      let expected = (i32::from(top + bottom) + scaled(width) + 128) >> 8;

      assert_eq!(i32::from(axis.lerp_y(top, bottom)), expected);
    }
  }
}

/// At `-32768.0`, the bottom of the lowp range, the 16.16 quantization wraps as Skia's vector
/// subtraction does and reads the last texel.
#[test]
fn lowp_wraps_at_the_bottom_of_its_range() -> Result<(), &'static str> {
  let pixels = [[0, 0, 255, 255], [255, 0, 0, 255]];
  let image = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(2, 1)).ok_or("image")?;

  assert_eq!(
    interpolate_bilinear(image.into(), Bilerp::Lowp, -32768.0, 0.5),
    Some([255, 0, 0, 255])
  );
  Ok(())
}

/// A sample point on a texel centre reads that texel exactly, on every channel value.
#[test]
fn a_sample_on_a_texel_centre_reads_the_texel() {
  let column = BilinearAxis::new(3.5, 8, Bilerp::Lowp);
  let row = BilinearAxis::new(0.5, 1, Bilerp::Lowp);

  assert!(column.on_texel());
  for value in 0..=u8::MAX {
    let texel = [value, value / 2, value / 3, value];

    assert_eq!(
      column.mix_taps(row, [texel, [255; 4], texel, [255; 4]]),
      texel
    );
  }
}

#[cfg(feature = "svg")]
#[test]
fn nearest_sampling_on_a_texel_edge_takes_the_texel_before_it() {
  let red = [255, 0, 0, 255];
  let blue = [0, 0, 255, 255];
  let pixels = [red, blue, red, blue];
  let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(4, 1)) else {
    unreachable!("four pixels make a 4 by 1 image");
  };
  let Some(shader) = ImageShader::new(
    image,
    Affine::scale(0.5, 1.0),
    Rect::from_xywh(0.0, 0.0, 2.0, 1.0),
    SpreadMethod::Pad,
    ImageFilter::Nearest,
    1.0,
  ) else {
    unreachable!("a half scale inverts");
  };
  let mut row = [[0; 4]; 2];

  shader.shade_row(0, 0, &mut row);

  assert_eq!(row, [red, red]);
}

/// A mirrored image reflects past each edge, Skia's `mirror_x`: the texel past the right edge
/// is the last one again, and the one past the left edge the first.
#[test]
fn a_mirrored_image_reflects_past_its_edges() {
  let pixels = [[10; 4], [20; 4], [30; 4], [40; 4]];
  let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(4, 1)) else {
    unreachable!("four pixels make a 4 by 1 image");
  };
  let Some(shader) = ImageShader::new(
    image,
    Affine::translation(2.0, 0.0),
    None,
    SpreadMethod::Reflect,
    ImageFilter::Linear,
    1.0,
  ) else {
    unreachable!("a translation inverts");
  };
  let mut row = [[0; 4]; 8];

  shader.shade_row(0, 0, &mut row);

  assert_eq!(row.map(|pixel| pixel[0]), [20, 10, 10, 20, 30, 40, 40, 30]);
}

/// An image moved by whole pixels shades as the sampler weighs it, past every edge.
#[test]
fn a_tiled_image_moved_by_whole_pixels_shades_as_sampled() {
  for (width, height) in [(1, 1), (1, 3), (2, 2), (5, 3), (7, 1)] {
    let pixels: Vec<[u8; 4]> = (0..width * height)
      .map(|index| [index as u8 * 7, index as u8 * 3, index as u8, 200])
      .collect();
    let Some(image) = PixmapRef::from_bytes(pixels.as_flattened(), Size::new(width, height)) else {
      unreachable!("the pixels fill the image");
    };

    for (spread, opacity, offset) in [SpreadMethod::Repeat, SpreadMethod::Reflect]
      .into_iter()
      .flat_map(|spread| [1.0, 0.4].map(|opacity| (spread, opacity)))
      .flat_map(|(spread, opacity)| {
        [(0.0, 0.0), (3.0, -4.0), (-11.0, 6.0)].map(|offset| (spread, opacity, offset))
      })
    {
      let transform = Affine::translation(offset.0, offset.1);
      let Some(shader) =
        ImageShader::new(image, transform, None, spread, ImageFilter::Linear, opacity)
      else {
        unreachable!("a translation inverts");
      };

      assert!(shader.whole_offset().is_some());

      for y in -9..9 {
        let mut row = [[0; 4]; 37];
        let mut sampled = row;
        let alpha = unorm_to_byte(opacity);

        shader.shade_row(-13, y, &mut row);
        shader.sample_row(-13, y, &mut sampled, |u, v| {
          scale_premultiplied_pixel(shader.bilinear(u - 0.5, v - 0.5), alpha)
        });

        assert_eq!(
          row, sampled,
          "{width}x{height} {spread:?} {offset:?} row {y}"
        );
      }
    }
  }
}

#[test]
fn read_reflected_matches_image_shader_upright_and_rotated() {
  use super::read_reflected;
  use crate::{Placement, style::Angle};

  let canvas_w = 40u32;
  let canvas_h = 30u32;
  let mut canvas = Pixmap::new(Size::new(canvas_w, canvas_h)).unwrap();
  for (i, pixel) in canvas.pixels_mut().iter_mut().enumerate() {
    let x = (i as u32) % canvas_w;
    let y = (i as u32) / canvas_w;
    *pixel = [
      ((x * 9 + y * 3) & 255) as u8,
      ((x * 5 + y * 11) & 255) as u8,
      ((x * 13 + y * 7) & 255) as u8,
      255,
    ];
  }
  let crop = Placement {
    left: 6,
    top: 4,
    width: 24,
    height: 18,
  };
  let mut cropped = Pixmap::new(Size::new(crop.width, crop.height)).unwrap();
  for y in 0..crop.height as usize {
    let src_row = &canvas.as_ref().pixels()
      [(crop.top as usize + y) * canvas_w as usize + crop.left as usize..][..crop.width as usize];
    cropped.pixels_mut()[y * crop.width as usize..][..crop.width as usize].copy_from_slice(src_row);
  }
  let dst_size = Size::new(36, 28);

  // Upright offsets: must be byte-identical to ImageShader.
  for (tx, ty) in [(0.0, 0.0), (5.0, -7.0), (-11.0, 9.0)] {
    let to_pixels = Affine::translation(tx, ty);
    let actual = read_reflected(canvas.as_ref(), crop, to_pixels, dst_size).unwrap();
    let shader = ImageShader::new(
      cropped.as_ref(),
      to_pixels,
      None,
      SpreadMethod::Reflect,
      ImageFilter::Linear,
      1.0,
    )
    .unwrap();
    let mut expected = Pixmap::new(dst_size).unwrap();
    for (y, row) in expected
      .pixels_mut()
      .chunks_exact_mut(dst_size.width as usize)
      .enumerate()
    {
      shader.shade_row(0, y as i32, row);
    }
    assert_eq!(actual.pixels(), expected.pixels(), "upright ({tx}, {ty})");
  }

  // Rotated transforms: each channel within 1/255 of ImageShader.
  for deg in [5.0f32, 37.0, -23.0] {
    let to_pixels = Affine::translation(18.0, 14.0)
      * Affine::rotation(Angle::new(deg))
      * Affine::translation(-12.0, -9.0);
    let actual = read_reflected(canvas.as_ref(), crop, to_pixels, dst_size).unwrap();
    let shader = ImageShader::new(
      cropped.as_ref(),
      to_pixels,
      None,
      SpreadMethod::Reflect,
      ImageFilter::Linear,
      1.0,
    )
    .unwrap();
    let mut expected = Pixmap::new(dst_size).unwrap();
    for (y, row) in expected
      .pixels_mut()
      .chunks_exact_mut(dst_size.width as usize)
      .enumerate()
    {
      shader.shade_row(0, y as i32, row);
    }
    let max_diff = actual
      .data()
      .iter()
      .zip(expected.data())
      .map(|(&a, &b)| a.abs_diff(b))
      .max()
      .unwrap_or(0);
    assert!(max_diff <= 1, "rot {deg} deg max_diff={max_diff}");
  }

  // Huge translation past fixed-point range still succeeds via ImageShader fallback.
  let huge = Affine::translation(1e8, -1e8) * Affine::rotation(Angle::new(12.0));
  assert!(read_reflected(canvas.as_ref(), crop, huge, Size::new(4, 4)).is_some());
}

#[cfg(feature = "rayon")]
#[test]
fn paint_transformed_into_empty_matches_image_shader() {
  use super::paint_transformed_into_empty;
  use crate::Placement;
  use crate::source_over::scale_premultiplied_pixel;
  use takumi_core::style::Angle;

  let src_size = Size::new(200, 180);
  let mut src = Pixmap::new(src_size).unwrap();
  for y in 0..src_size.height {
    for x in 0..src_size.width {
      let i = (y * src_size.width + x) as usize;
      src.pixels_mut()[i] = [
        ((x * 5 + y * 3) & 255) as u8,
        ((x * 11 + y * 7) & 255) as u8,
        ((x * 13 + y * 17) & 255) as u8,
        255,
      ];
    }
  }

  let dst_size = Size::new(220, 200);
  let mask_placement = Placement {
    left: 10,
    top: 10,
    width: 190,
    height: 180,
  };
  let mut mask_alpha = vec![0u8; (mask_placement.width * mask_placement.height) as usize];
  for y in 0..mask_placement.height {
    for x in 0..mask_placement.width {
      let i = (y * mask_placement.width + x) as usize;
      mask_alpha[i] = if x < 4 || x >= mask_placement.width - 4 {
        0
      } else if x < 8 || y < 4 {
        128
      } else {
        255
      };
    }
  }

  for deg in [5.0f32, 37.0] {
    let to_dst = Affine::translation(110.0, 100.0)
      * Affine::rotation(Angle::new(deg))
      * Affine::translation(-100.0, -90.0);
    let inverse = to_dst.skia_invert().unwrap();
    let mut actual = Pixmap::new(dst_size).unwrap();
    assert!(paint_transformed_into_empty(
      &mut actual.as_mut(),
      src.as_ref(),
      inverse,
      mask_placement,
      &mask_alpha,
    ));

    let shader = ImageShader::new(
      src.as_ref(),
      to_dst,
      None,
      SpreadMethod::Pad,
      ImageFilter::Linear,
      1.0,
    )
    .unwrap();
    let mut expected = Pixmap::new(dst_size).unwrap();
    let mut row_buf = vec![[0u8; 4]; mask_placement.width as usize];
    for y in 0..mask_placement.height {
      let dy = mask_placement.top + y as i32;
      shader.shade_row(mask_placement.left, dy, &mut row_buf);
      let dst_row = &mut expected.pixels_mut()
        [dy as usize * dst_size.width as usize + mask_placement.left as usize..]
        [..mask_placement.width as usize];
      let alphas =
        &mask_alpha[y as usize * mask_placement.width as usize..][..mask_placement.width as usize];
      for ((dst_px, &src_px), &cov) in dst_row.iter_mut().zip(&row_buf).zip(alphas) {
        if cov != 0 {
          *dst_px = scale_premultiplied_pixel(src_px, cov);
        }
      }
    }

    let max_diff = actual
      .data()
      .iter()
      .zip(expected.data())
      .map(|(&a, &b)| a.abs_diff(b))
      .max()
      .unwrap_or(0);
    assert!(max_diff <= 1, "deg={deg} max_diff={max_diff}");
  }

  let mut dst = Pixmap::new(Size::new(16, 16)).unwrap();
  let huge = Affine::translation(1e9, -1e9);
  assert!(!paint_transformed_into_empty(
    &mut dst.as_mut(),
    src.as_ref(),
    huge,
    Placement {
      left: 0,
      top: 0,
      width: 16,
      height: 16,
    },
    &vec![255; 256],
  ));
}

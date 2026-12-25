//! CSS gradient tiles: their shader's rows, filled once and copied where the shader is constant
//! along an axis.

use std::ops::Range;

use takumi_core::geometry::{Point, Size};

use super::{
  MaskView,
  blit::{HighpBlend, OverlayBounds, RowBlend, blit_rows},
};
use crate::{
  BackgroundTile, RenderContext,
  gradient::{ConstantAxis, Gradient},
  pixmap::PixmapMut,
  shader::{ShadedPixel, Shader},
  style::{Affine, BackgroundImage, BlendMode},
};

/// A CSS gradient over a tile of whole pixels: its shader, or the solid color a degenerate gradient
/// paints, shaded and dithered on the device pixels the tile lands on.
pub(crate) struct GradientTile {
  size: Size<u32>,
  /// The device pixel the tile's top-left pixel lands on.
  origin: Point<i32>,
  shader: Shader<'static>,
}

/// A gradient tile's rows of `P` over columns `x_start..x_start + width`.
pub(crate) struct GradientRows<'a, P = [u8; 4]> {
  shader: &'a Shader<'static>,
  /// The device pixel the tile's top-left pixel lands on.
  origin: Point<i32>,
  x_start: u32,
  repeat: RowRepeat<P>,
}

/// What a gradient's rows repeat, filled once.
enum RowRepeat<P> {
  /// Row `y` is row `y % period`, these `period` rows one after another.
  Rows { period: usize, rows: Vec<P> },
  /// Each row repeats its first `period` pixels.
  Pixels { period: usize },
  /// Every pixel is shaded.
  None,
}

impl GradientTile {
  /// `image`'s gradient over a tile of `size`, stretched over the whole pixels that cover it as
  /// Skia's picture shader rasterizes a recorded tile, with its top-left pixel on device pixel
  /// `origin`. `None` for an image that is not a gradient.
  pub(crate) fn new(
    image: &BackgroundImage,
    size: Size<f32>,
    origin: Point<i32>,
    context: &RenderContext,
  ) -> Option<Self> {
    let pixels = Size::new(size.width.ceil() as u32, size.height.ceil() as u32);
    let scale = |pixels: u32, length: f32| {
      if length > 0.0 {
        pixels as f32 / length
      } else {
        1.0
      }
    };
    let transform = Affine::translation(origin.x as f32, origin.y as f32)
      * Affine::scale(
        scale(pixels.width, size.width),
        scale(pixels.height, size.height),
      );
    let gradient = match image {
      BackgroundImage::Linear(gradient) => Gradient::css_linear(gradient, size, transform, context),
      BackgroundImage::Radial(gradient) => Gradient::css_radial(gradient, size, transform, context),
      BackgroundImage::Conic(gradient) => Gradient::css_conic(gradient, size, transform, context),
      _ => return None,
    };

    Some(Self {
      size: pixels,
      origin,
      shader: match gradient {
        Ok(gradient) => Shader::Gradient(gradient),
        Err(color) => Shader::Solid(color.unwrap_or([0; 4])),
      },
    })
  }

  pub(crate) fn width(&self) -> u32 {
    self.size.width
  }

  pub(crate) fn height(&self) -> u32 {
    self.size.height
  }

  pub(crate) fn get_pixel(&self, x: u32, y: u32) -> [u8; 4] {
    let mut pixel = [[0; 4]];

    self.shader.shade_row(
      self.origin.x + x as i32,
      self.origin.y + y as i32,
      &mut pixel,
    );
    pixel[0]
  }

  /// The rows over columns `x_start..x_start + width`, what repeats filled once.
  pub(crate) fn rows<P: ShadedPixel>(&self, x_start: u32, width: u32) -> GradientRows<'_, P> {
    let repeat = match self.shader.constant_axis() {
      Some((ConstantAxis::Vertical, period)) if self.height() as usize > period => {
        let width = width as usize;
        let mut rows = vec![P::default(); period * width];

        for (y, row) in rows.chunks_exact_mut(width.max(1)).enumerate() {
          P::shade_row(
            &self.shader,
            self.origin.x + x_start as i32,
            self.origin.y + y as i32,
            row,
          );
        }
        RowRepeat::Rows { period, rows }
      }
      Some((ConstantAxis::Horizontal, period)) => RowRepeat::Pixels { period },
      _ => RowRepeat::None,
    };

    GradientRows {
      shader: &self.shader,
      origin: self.origin,
      x_start,
      repeat,
    }
  }

  /// Draws the tile at `offset`, a translation in whole pixels, onto `pixmap`.
  pub(crate) fn overlay(
    &self,
    pixmap: &mut PixmapMut<'_>,
    offset: Point<f32>,
    mode: BlendMode,
    combined_mask: Option<MaskView<'_>>,
  ) {
    let width = pixmap.width();
    let Some(bounds) = OverlayBounds::new(pixmap.size(), offset, self.size) else {
      return;
    };
    let pixels = pixmap.pixels_mut();

    // Skia reduces src-over to src for an opaque shader at full coverage.
    if mode == BlendMode::Normal && combined_mask.is_none() && self.shader.is_opaque() {
      let rows = self.rows(bounds.source_x(), bounds.width());

      for y in bounds.y_min..bounds.y_max {
        rows.fill(
          (y - bounds.offset_y) as u32,
          0,
          bounds.row_mut(pixels, width, y),
        );
      }
    } else if self.shader.draws_in_highp(mode) {
      let blend = HighpBlend {
        mode,
        dithered: self.shader.dithers(),
      };

      self.blit_rows(pixels, width, bounds, blend, combined_mask);
    } else {
      self.blit_rows(pixels, width, bounds, mode, combined_mask);
    }
  }

  /// [`Self::overlay`] with rows of `B::Pixel` blended as `blend` has them.
  fn blit_rows<B: RowBlend>(
    &self,
    pixels: &mut [[u8; 4]],
    width: u32,
    bounds: OverlayBounds,
    blend: B,
    combined_mask: Option<MaskView<'_>>,
  ) where
    B::Pixel: ShadedPixel,
  {
    let rows = self.rows(bounds.source_x(), bounds.width());

    blit_rows(
      pixels,
      width,
      bounds,
      blend,
      combined_mask,
      |y, span, row| rows.fill_span(y, span, row),
    );
  }
}

impl<P: ShadedPixel> GradientRows<'_, P> {
  /// Row `y`: the filled row it repeats, or `None` once `out` is filled over `span`.
  fn fill_span(&self, y: u32, span: Range<usize>, out: &mut [P]) -> Option<&[P]> {
    if let RowRepeat::Rows { period, rows } = &self.repeat {
      let width = rows.len() / period;

      return Some(&rows[y as usize % period * width..][..width]);
    }

    self.fill(y, span.start, &mut out[span]);
    None
  }

  /// Fills `out` with row `y` from column `x_start + offset` on.
  pub(crate) fn fill(&self, y: u32, offset: usize, out: &mut [P]) {
    let x = self.origin.x + self.x_start as i32 + offset as i32;
    let device_y = self.origin.y + y as i32;

    match &self.repeat {
      RowRepeat::Rows { period, rows } => {
        let width = rows.len() / period;
        // The cached rows start at the tile's top, on device row `origin.y`.
        let row = &rows[y as usize % period * width..][..width];

        out.copy_from_slice(&row[offset..offset + out.len()]);
      }
      RowRepeat::Pixels { period } => {
        let mut written = (*period).min(out.len());

        P::shade_row(self.shader, x, device_y, &mut out[..written]);
        if written == 1 {
          out.fill(out[0]);
          return;
        }

        while written < out.len() {
          let copy = written.min(out.len() - written);

          out.copy_within(..copy, written);
          written += copy;
        }
      }
      RowRepeat::None => P::shade_row(self.shader, x, device_y, out),
    }
  }
}

/// Overlays a gradient [`BackgroundTile`] at a plain translation, reporting whether the tile was
/// one. Other tiles are left for the caller's generic overlay path.
pub(crate) fn try_overlay_gradient_tile(
  pixmap: &mut PixmapMut<'_>,
  tile: &BackgroundTile,
  offset: Point<f32>,
  mode: BlendMode,
  combined_mask: Option<MaskView<'_>>,
) -> bool {
  let BackgroundTile::Gradient(gradient) = tile else {
    return false;
  };

  gradient.overlay(pixmap, offset, mode, combined_mask);
  true
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    Fonts, PaintSource,
    blend::blend_highp_pixel,
    gradient::{
      GradientShape, GradientStop,
      tests::{BLUE, LIME, RED, row, stop, svg_gradient},
    },
    int_rect::IntRect,
    pixmap::Pixmap,
    source_over::composite_premultiplied_over,
    style::{FromCssStr, ImageScalingAlgorithm, SizingContext},
    viewport::Viewport,
  };
  use takumi_core::paint::SpreadMethod;

  fn context(size: Size<u32>, dither: bool) -> RenderContext {
    RenderContext::builder()
      .fonts(Fonts::default().snapshot())
      .sizing(
        SizingContext::builder()
          .viewport(Viewport::new((size.width, size.height)))
          .build(),
      )
      .dither_gradients(dither)
      .build()
  }

  fn tile(css: &str, size: Size<u32>, dither: bool) -> GradientTile {
    placed_tile(css, size, Point::default(), dither)
  }

  fn placed_tile(css: &str, size: Size<u32>, origin: Point<i32>, dither: bool) -> GradientTile {
    let image = BackgroundImage::from_css_str(css).unwrap();

    GradientTile::new(
      &image,
      Size::new(size.width as f32, size.height as f32),
      origin,
      &context(size, dither),
    )
    .unwrap()
  }

  /// Every pixel of `tile`, filled through its rows.
  fn tile_pixels(tile: &GradientTile) -> Vec<[u8; 4]> {
    let rows = tile.rows(0, tile.width());
    let mut pixels = vec![[0; 4]; (tile.width() * tile.height()) as usize];

    for (y, row) in pixels.chunks_exact_mut(tile.width() as usize).enumerate() {
      rows.fill(y as u32, 0, row);
    }
    pixels
  }

  /// Every pixel of a `size` box of the SVG gradient of `shape` through `stops` under `transform`,
  /// shaded directly.
  fn shaded(
    shape: GradientShape,
    stops: &[GradientStop],
    transform: Affine,
    size: Size<u32>,
  ) -> Vec<[u8; 4]> {
    let gradient = svg_gradient(shape, stops, SpreadMethod::Pad, transform).unwrap();

    (0..size.height as i32)
      .flat_map(|y| row(&gradient, y, size.width as usize))
      .collect()
  }

  /// Both offsets overflow when they normalize, which left NaN stops before `AddColorStop`'s clamp.
  #[test]
  fn stops_that_overflow_while_normalizing_shade_without_panicking() {
    tile_pixels(&tile(
      "repeating-radial-gradient(circle 0.5px, red 3e38px, blue 3e38px)",
      Size::new(4, 4),
      false,
    ));
  }

  /// The LUT the tiles sampled before missed these pixels by up to 2 a channel.
  #[test]
  fn an_oblique_linear_gradient_shades_as_skia_does() {
    let size = Size::new(37, 23);
    let css = tile_pixels(&tile("linear-gradient(33deg, red, blue)", size, false));
    // Blink's `EndPointsFromAngle` for 33deg.
    let slope = ((90.0f32 - 33.0) * std::f32::consts::PI / 180.0).tan();
    let perpendicular = -1.0 / slope;
    let intercept = 11.5 - perpendicular * 18.5;
    let end_x = intercept / (slope - perpendicular);
    let end_y = perpendicular * end_x + intercept;
    let expected = shaded(
      GradientShape::Linear {
        start: Point::new(18.5 - end_x, 11.5 + end_y),
        end: Point::new(18.5 + end_x, 11.5 - end_y),
      },
      &[stop(0.0, RED), stop(1.0, BLUE)],
      Affine::IDENTITY,
      size,
    );

    assert_eq!(css[6], [110, 0, 145, 255]);
    assert_eq!(css, expected);
  }

  /// The LUT the tiles sampled before missed these pixels by up to 3 a channel.
  #[test]
  fn a_radial_gradient_shades_as_skia_does() {
    let size = Size::new(41, 29);
    let css = tile_pixels(&tile(
      "radial-gradient(circle, red, lime 30%, blue)",
      size,
      false,
    ));
    let expected = shaded(
      GradientShape::Conical {
        start: Point::new(20.5, 14.5),
        start_radius: 0.0,
        end: Point::new(20.5, 14.5),
        end_radius: 20.5f32.hypot(14.5),
      },
      &[stop(0.0, RED), stop(0.3, LIME), stop(1.0, BLUE)],
      Affine::IDENTITY,
      size,
    );

    assert_eq!(css[3], [0, 45, 210, 255]);
    assert_eq!(css, expected);
  }

  /// The LUT snapped the stop at 3.7 pixels onto 3.5, so pixel 3 turned blue.
  #[test]
  fn a_hard_stop_stays_where_it_is() {
    let css = tile_pixels(&tile(
      "linear-gradient(to right, red 37%, blue 37%, lime)",
      Size::new(10, 1),
      false,
    ));

    assert_eq!(css[3], [255, 0, 0, 255]);
    assert_eq!(css[4], [0, 32, 223, 255]);
  }

  #[test]
  fn a_conic_gradient_sweeps_clockwise_from_its_angle() {
    let size = Size::new(32, 32);
    let css = tile_pixels(&tile(
      "conic-gradient(from 90deg, red, lime, blue)",
      size,
      false,
    ));
    let center = Point::new(16.0, 16.0);
    let expected = shaded(
      GradientShape::Sweep {
        center,
        start_angle: 0.0,
        end_angle: 360.0,
      },
      &[stop(0.0, RED), stop(0.5, LIME), stop(1.0, BLUE)],
      Affine::IDENTITY,
      size,
    );
    let at = |x: usize, y: usize| css[y * 32 + x];

    assert_eq!(css, expected);
    // The seam runs right of the center, red below it and blue above.
    assert_eq!(at(31, 16), [252, 3, 0, 255]);
    assert_eq!(at(31, 15), [0, 3, 252, 255]);
    assert_eq!(at(0, 16), [3, 252, 0, 255]);
  }

  #[test]
  fn repeating_gradients_tile_their_stops() {
    let rings = tile_pixels(&tile(
      "repeating-radial-gradient(circle 20px, red 0 5px, blue 5px 10px)",
      Size::new(40, 40),
      false,
    ));
    let quadrants = tile_pixels(&tile(
      "repeating-conic-gradient(red 0 25%, blue 25% 50%)",
      Size::new(40, 40),
      false,
    ));
    let at = |pixels: &[[u8; 4]], x: usize, y: usize| pixels[y * 40 + x];

    for (x, color) in [(22, RED), (27, BLUE), (32, RED), (37, BLUE)] {
      assert_eq!(
        at(&rings, x, 20),
        color.map(|channel| (channel * 255.0) as u8)
      );
    }
    // Clockwise from the top: red, blue, red, blue.
    for ((x, y), color) in [
      ((30, 5), RED),
      ((30, 35), BLUE),
      ((5, 35), RED),
      ((5, 5), BLUE),
    ] {
      assert_eq!(
        at(&quadrants, x, y),
        color.map(|channel| (channel * 255.0) as u8)
      );
    }
  }

  #[test]
  fn an_ellipse_squashes_the_circle_at_its_center() {
    let size = Size::new(40, 20);
    let css = tile_pixels(&tile(
      "radial-gradient(ellipse 20px 10px at 50% 50%, red, blue)",
      size,
      false,
    ));
    let expected = shaded(
      GradientShape::Conical {
        start: Point::new(20.0, 10.0),
        start_radius: 0.0,
        end: Point::new(20.0, 10.0),
        end_radius: 20.0,
      },
      &[stop(0.0, RED), stop(1.0, BLUE)],
      Affine::translation(20.0, 10.0) * Affine::scale(1.0, 0.5) * Affine::translation(-20.0, -10.0),
      size,
    );

    assert_eq!(css, expected);
  }

  /// Blink's `ClampNegativeOffsets` gives a stop before the center of a non-repeating radial
  /// gradient the color halfway to the next stop, where Chrome paints `rgb(118, 0, 136)` at the
  /// center.
  #[test]
  fn a_radial_stop_before_the_center_takes_the_color_there() {
    let size = Size::new(40, 40);
    let css = tile_pixels(&tile(
      "radial-gradient(circle 20px, red -50%, blue 50%)",
      size,
      false,
    ));
    let center = css[20 * 40 + 20];

    for (channel, chrome) in center.into_iter().zip([118, 0, 136, 255]) {
      assert!(channel.abs_diff(chrome) <= 1, "{center:?}");
    }
  }

  /// A percentage stop keeps its fraction in a radial gradient with no area, so a repeating one
  /// averages its stops as Skia's degenerate gradient does.
  #[test]
  fn a_radial_gradient_with_no_area_keeps_its_percentages() {
    let css = tile_pixels(&tile(
      "repeating-radial-gradient(circle 0px, red 0%, blue 50%)",
      Size::new(8, 8),
      false,
    ));

    assert!(css.iter().all(|&pixel| pixel == [128, 0, 128, 255]));
  }

  /// Display P3 converts through skcms' curves and matrices, as Skia's `SkColorSpaceXformSteps`
  /// does, which matches pixels Chrome paints for the dithered gradient.
  #[test]
  fn display_p3_converts_through_skcms() {
    let css = tile_pixels(&tile(
      "linear-gradient(to right in display-p3, rgb(200 30 60), rgb(20 120 230))",
      Size::new(256, 1),
      true,
    ));

    for (x, chrome) in [
      (83, [153, 68, 118, 255]),
      (102, [141, 74, 130, 255]),
      (217, [65, 109, 205, 255]),
      (226, [57, 111, 211, 255]),
      (238, [45, 115, 218, 255]),
    ] {
      assert_eq!(css[x], chrome, "{x}");
    }
  }

  /// LCH turns its hue with the raster pipeline's polynomial `sin_` and `cos_`, which matches pixels
  /// Chrome paints for the dithered gradient.
  #[test]
  fn lch_turns_hue_with_the_pipeline_sine() {
    let css = tile_pixels(&tile(
      "linear-gradient(to right in lch, rgb(200 30 60), rgb(20 120 230))",
      Size::new(256, 1),
      true,
    ));

    for (x, chrome) in [
      (3, [201, 29, 64, 255]),
      (17, [204, 22, 76, 255]),
      (30, [205, 17, 86, 255]),
      (38, [205, 16, 94, 255]),
    ] {
      assert_eq!(css[x], chrome, "{x}");
    }
  }

  /// Blink's `InterpolateColors` leaves gray's hue missing below `kAchromaticChromaThresholdLch`, so
  /// a hint toward gray keeps the red's hue, as Chrome paints it.
  #[test]
  fn a_hint_toward_gray_keeps_the_other_hue() {
    let css = tile_pixels(&tile(
      "linear-gradient(to right in lch, rgb(200 30 60), 30%, gray)",
      Size::new(256, 1),
      true,
    ));

    for (x, chrome) in [
      (20, [188, 65, 73, 255]),
      (40, [180, 79, 81, 255]),
      (60, [175, 87, 88, 255]),
      (100, [164, 99, 98, 255]),
      (150, [153, 111, 109, 255]),
    ] {
      assert_eq!(css[x], chrome, "{x}");
    }
  }

  /// The constant-axis rows, filled once and copied, against shading every pixel.
  #[test]
  fn repeated_rows_match_a_full_shade() {
    let size = Size::new(29, 19);

    for css in [
      "linear-gradient(to right, red, blue)",
      "linear-gradient(to bottom, rgba(0, 128, 255, 0.9), transparent)",
      "linear-gradient(90deg, #101010, #131313)",
      "linear-gradient(180deg in oklch, #101010, #133313)",
      "repeating-linear-gradient(270deg, red 0 5px, blue 5px 10px)",
    ] {
      for dither in [false, true] {
        let tile = tile(css, size, dither);
        let Shader::Gradient(gradient) = &tile.shader else {
          panic!("{css} is not degenerate");
        };

        assert!(gradient.constant_axis().is_some(), "{css}");

        for (x_start, offset) in [(0, 0), (3, 0), (3, 4), (11, 9)] {
          let width = size.width - x_start;
          let rows = tile.rows(x_start, width);

          for y in 0..size.height {
            let mut copied = vec![[0; 4]; (width as usize) - offset];
            let mut full = copied.clone();

            rows.fill(y, offset, &mut copied);
            gradient.shade_row((x_start as usize + offset) as i32, y as i32, &mut full);
            assert_eq!(
              copied, full,
              "{css} dither {dither} from {x_start} + {offset} row {y}"
            );
          }
        }
      }
    }
  }

  #[test]
  fn clipped_draws_rasterize_only_up_to_their_sample_count() {
    let size = Size::new(60, 30);
    let tile = BackgroundTile::Gradient(tile("linear-gradient(red,blue)", size, false));
    let source = PaintSource::from(&tile);

    for (width, height, algorithm, cached) in [
      (60, 30, ImageScalingAlgorithm::Pixelated, true),
      (30, 15, ImageScalingAlgorithm::Pixelated, false),
      (30, 15, ImageScalingAlgorithm::Auto, true),
      (30, 14, ImageScalingAlgorithm::Auto, false),
    ] {
      let bounds = OverlayBounds::new(Size::new(width, height), Point::default(), size).unwrap();
      let mut raster = None;
      let resolved = source.resolve_for_sampling(|| bounds.area(), algorithm, &mut raster);

      assert_eq!(resolved.get_pixel(31, 4), tile.get_pixel(31, 4));
      assert_eq!(raster.is_some(), cached);
    }
  }

  #[test]
  fn cropped_gradients_match_sampling_at_the_original_coordinates() {
    let size = Size::new(117, 36);

    for css in [
      "linear-gradient(33deg, #b487, #123, transparent)",
      "linear-gradient(to right, #abc, #0125)",
      "radial-gradient(circle at 75% 0%, #6d38, #fff)",
      "conic-gradient(from 20deg, red, blue, #3f37)",
    ] {
      for dither in [false, true] {
        let tile = BackgroundTile::Gradient(placed_tile(css, size, Point::new(-3, 7), dither));

        for rect in [
          IntRect::from_size(0, 0, 117, 36),
          IntRect::from_size(9, 3, 101, 19),
        ] {
          let cut = tile.cut(rect).unwrap();

          for (i, &pixel) in cut.pixels().iter().enumerate() {
            let x = rect.left as u32 + i as u32 % rect.width();
            let y = rect.top as u32 + i as u32 / rect.width();

            assert_eq!(pixel, tile.get_pixel(x, y), "{css} ({x}, {y})");
          }
        }
      }
    }
  }

  #[test]
  fn clipped_opaque_rows_match_shading_one_device_pixel_at_a_time() {
    let size = Size::new(155, 19);
    let canvas = Size::new(143, 14);

    for css in [
      "linear-gradient(to right, #123, #abc)",
      "linear-gradient(to bottom, #aaa, #bbb)",
      "linear-gradient(63deg in oklab, red, lime, blue)",
      "radial-gradient(ellipse at 25% 55%, red, blue)",
      "conic-gradient(from 21deg, #234, #345, #aef)",
    ] {
      for dither in [false, true] {
        let tile = placed_tile(css, size, Point::new(-7, 13), dither);
        let mut pixmap = Pixmap::new(canvas).unwrap();

        assert!(tile.shader.is_opaque(), "{css}");
        pixmap.pixels_mut().fill([30, 10, 50, 71]);
        tile.overlay(
          &mut pixmap.as_mut(),
          Point::new(-3.0, -2.0),
          BlendMode::Normal,
          None,
        );

        for (y, row) in pixmap
          .pixels()
          .chunks_exact(canvas.width as usize)
          .enumerate()
        {
          for (x, &pixel) in row.iter().enumerate() {
            assert_eq!(
              pixel,
              tile.get_pixel(x as u32 + 3, y as u32 + 2),
              "{css} dither {dither} at {x},{y}"
            );
          }
        }
      }
    }
  }

  #[test]
  fn dithering_follows_the_option() {
    let size = Size::new(64, 16);
    let css = "linear-gradient(to right, #101010, #131313)";
    let plain = tile_pixels(&tile(css, size, false));
    let dithered = tile_pixels(&tile(css, size, true));

    assert_eq!(plain[..64], plain[64..128]);
    assert_ne!(dithered[..64], dithered[64..128]);
    assert_eq!(dithered[..64], dithered[8 * 64..9 * 64]);
  }

  /// A horizontal gradient's colors stay the same down each column, so only the dither tells the
  /// rows apart: a tile three device rows down starts on the pattern's fourth row.
  #[test]
  fn dithering_follows_the_device_pixels() {
    let size = Size::new(64, 16);
    let css = "linear-gradient(to right, #101010, #131313)";
    let at_top = tile_pixels(&tile(css, size, true));
    let lower = tile_pixels(&placed_tile(css, size, Point::new(0, 3), true));

    assert_ne!(at_top[..64], at_top[3 * 64..4 * 64]);
    assert_eq!(lower[..64], at_top[3 * 64..4 * 64]);
    assert_eq!(
      lower[..64],
      tile_pixels(&placed_tile(css, size, Point::new(0, 11), true))[..64]
    );
  }

  /// A dithered gradient blends its float colors, which matches pixels Chrome paints over an
  /// opaque backdrop, where blending the stored bytes missed 319 of these 512 pixels by a level.
  #[test]
  fn a_dithered_translucent_gradient_blends_before_it_rounds() {
    let size = Size::new(64, 8);
    let tile = tile(
      "linear-gradient(to right, rgba(255, 128, 0, 0.6), rgba(0, 90, 255, 0.25))",
      size,
      true,
    );
    let mut pixmap = Pixmap::new(size).unwrap();

    pixmap.pixels_mut().fill([30, 160, 90, 255]);
    tile.overlay(
      &mut pixmap.as_mut(),
      Point::default(),
      BlendMode::Normal,
      None,
    );

    for ((x, y), chrome) in [
      ((0, 0), [163, 140, 36, 255]),
      ((1, 0), [162, 141, 38, 255]),
      ((2, 0), [159, 141, 39, 255]),
      ((38, 2), [79, 141, 93, 255]),
      ((15, 5), [130, 141, 59, 255]),
      ((63, 7), [23, 142, 131, 255]),
    ] {
      assert_eq!(pixmap.pixels()[y * 64 + x], chrome, "({x}, {y})");
    }
  }

  /// Stops a step apart to within Skia's tolerance interpolate as evenly spaced ones, which matches
  /// pixels Chrome paints, where their written positions missed 34 of these 1024 pixels by a level.
  #[test]
  fn nearly_even_stops_interpolate_evenly() {
    let size = Size::new(128, 8);
    let tile = tile(
      "linear-gradient(to right, rgba(255, 0, 0, 0.7) 0%, rgba(0, 255, 0, 0.4) 33.34%, \
       rgba(0, 0, 255, 0.8) 66.67%, rgba(255, 255, 0, 0.5) 100%)",
      size,
      true,
    );
    let mut pixmap = Pixmap::new(size).unwrap();

    pixmap.pixels_mut().fill([40, 40, 120, 255]);
    tile.overlay(
      &mut pixmap.as_mut(),
      Point::default(),
      BlendMode::Normal,
      None,
    );

    for (x, chrome) in [
      (19, [115, 65, 53, 255]),
      (35, [52, 107, 66, 255]),
      (44, [23, 120, 78, 255]),
      (52, [20, 98, 108, 255]),
      (70, [14, 49, 174, 255]),
      (84, [8, 10, 225, 255]),
    ] {
      assert_eq!(pixmap.pixels()[x], chrome, "{x}");
    }
  }

  /// A stop's hue turns into degrees by Skia's float factor, where `f32::to_degrees` leaves the
  /// blue of the pixel at 785 a level higher.
  #[test]
  fn polar_hues_turn_into_degrees_as_skia_does() {
    let tile = placed_tile(
      "linear-gradient(to right in oklch longer hue, rgb(255, 0, 0), rgb(0, 0, 255))",
      Size::new(1200, 210),
      Point::new(0, 420),
      true,
    );

    assert_eq!(
      tile_pixels(&tile)[5 * 1200 + 782..5 * 1200 + 786],
      [
        [0, 146, 117, 255],
        [0, 146, 118, 255],
        [0, 146, 118, 255],
        [0, 145, 118, 255],
      ]
    );
  }

  /// The overlay against blending each pixel on its own: the stored bytes in `lowp`, and the
  /// unrounded colors in `highp`, which a dithered gradient runs in.
  #[test]
  fn the_overlay_blends_every_pixel() {
    let size = Size::new(23, 17);

    for css in [
      "linear-gradient(33deg, rgba(255, 0, 0, 0.5), rgba(0, 0, 255, 0.2))",
      "linear-gradient(to right, grey 1px, transparent 1px)",
      "radial-gradient(circle at 20% 30%, red, rgba(0, 0, 255, 0.25))",
      "conic-gradient(red, blue)",
    ] {
      for dither in [false, true] {
        let tile = tile(css, size, dither);
        let offset = Point::new(-3.0, 4.0);
        let canvas = Size::new(26, 25);
        let mut overlaid = Pixmap::new(canvas).unwrap();
        let mut reference = Pixmap::new(canvas).unwrap();

        for pixmap in [&mut overlaid, &mut reference] {
          for (index, pixel) in pixmap.pixels_mut().iter_mut().enumerate() {
            *pixel = [(index * 7) as u8 % 128, 40, 90, 200];
          }
        }

        tile.overlay(&mut overlaid.as_mut(), offset, BlendMode::Normal, None);
        assert_eq!(tile.shader.draws_in_highp(BlendMode::Normal), dither);

        for y in 0..size.height {
          for x in 0..size.width {
            let (dest_x, dest_y) = (x as i32 - 3, y as i32 + 4);

            if dest_x < 0 || dest_y >= canvas.height as i32 {
              continue;
            }

            let pixel = &mut reference.pixels_mut()[dest_y as usize * 26 + dest_x as usize];

            if dither {
              let mut color = [[0.0; 4]];

              tile.shader.shade_row_highp(x as i32, y as i32, &mut color);
              blend_highp_pixel(pixel, color[0], u8::MAX, BlendMode::Normal, true);
            } else {
              composite_premultiplied_over(pixel, tile.get_pixel(x, y));
            }
          }
        }

        assert_eq!(overlaid.data(), reference.data(), "{css} dither {dither}");
      }
    }
  }
}

//! Skia's blur mask filter,
//! [`SkBlurMaskFilterImpl`](https://skia.googlesource.com/skia/+/refs/heads/main/src/core/SkBlurMaskFilterImpl.cpp),
//! as cc's `DrawLooper` sets it on Blink's box and text shadows. Skia's bitmap device blurs a rect
//! or a rounded rect as a small nine-patch it stretches (`filterRectsToNine`,
//! `filterRRectToNine`) and anything else as a mask (`filterMask`).

mod mask_blur;
mod rect_blur;

use takumi_core::{
  geometry::{CoverageMask, Point, Rect, Size},
  layout::{border::BorderProperties, decoration::ClipBox},
  painter::{FillShape, ShadowShape},
  style::{Affine, BlurType, FillRule, Sides, SpacePair},
};

pub(crate) use self::mask_blur::MaskBlur;
use self::rect_blur::RectBlur;
use crate::{Placement, int_rect::IntRect, matrix::map_rect};

/// Skia's `kMaxBlurDeviceSigma`.
const MAX_DEVICE_SIGMA: f32 = 128.0;

/// The largest edge coordinate Skia's nine-patches take, `rect_exceeds` against `32767`.
const MAX_NINE_PATCH_COORDINATE: f32 = 32767.0;

/// Skia's `SkBlurMaskFilterImpl` in `kNormal_SkBlurStyle`, at a device sigma.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlurMaskFilter {
  sigma: f32,
}

impl BlurMaskFilter {
  /// The filter a shadow of device `blur_radius` sets, as Blink's `BlurRadiusToStdDev` halves it
  /// and `SkMaskFilter::MakeBlur` takes only a positive sigma, capped by
  /// `computeXformedDeviceSigma`.
  pub(crate) fn of_shadow(blur_radius: f32) -> Option<Self> {
    let sigma = BlurType::Shadow.to_sigma(blur_radius);

    (sigma.is_finite() && sigma > 0.0).then_some(Self {
      sigma: sigma.min(MAX_DEVICE_SIGMA),
    })
  }

  /// The blur `filterMask` runs, none where it leaves the mask as it is.
  pub(crate) fn mask_blur(self) -> Option<MaskBlur> {
    MaskBlur::new(self.sigma)
  }

  /// The nine-patch Skia's bitmap device draws `shape` under `device` through, or none where it
  /// blurs the shape's mask instead.
  ///
  /// Blink fills an outer shadow's rect with `drawRect` and its rounded rect with `drawRRect`, and
  /// an inset shadow's area around a rounded hole with `drawDRRect`, which is two nested rects
  /// when the hole is square. Approximate: a rounded rect flipped or turned by a quarter blurs its
  /// mask, where `SkRRect::transform` swaps its corners and keeps the nine-patch.
  pub(crate) fn shadow_nine_patch(self, shape: &ShadowShape, device: Affine) -> Option<NinePatch> {
    match *shape {
      ShadowShape::Inside(clip) => {
        let rrect = DeviceRRect::new(&clip, device)?;

        if rrect.is_rect() {
          return self.filter_rects(rrect.rect, None);
        }

        self.filter_rrect(&rrect)
      }
      ShadowShape::Outside { hole, bounds } => {
        let hole = DeviceRRect::new(&hole, device)?;

        if !hole.is_rect() {
          return None;
        }

        self.filter_rects(map_rect(device, bounds)?, Some(hole.rect))
      }
    }
  }

  /// `SkBlurMaskFilterImpl::filterRectsToNine`: `outer`, less `inner` when there is one, blurred
  /// as a nine-patch whose centre `inner` leaves empty, or none where the rects are too small or
  /// too far out for one.
  fn filter_rects(self, outer: Rect<f32>, inner: Option<Rect<f32>>) -> Option<NinePatch> {
    if exceeds_nine_patch(outer) {
      return None;
    }

    let source = IntRect::round_out(outer)?;
    let blur = match inner {
      None => NineBlur::Rect(RectBlur::new(self.sigma)?),
      Some(_) => NineBlur::Mask(self.mask_blur()?),
    };
    let outer_bounds = match &blur {
      NineBlur::Rect(blur) => blur.bounds(outer)?,
      NineBlur::Mask(blur) => source.outset(blur.border() as i32),
    };
    // One pixel each side covers a fractional edge.
    let mut small_width = outer_bounds.width() as i32 - source.width() as i32 + 2;
    let mut small_height = outer_bounds.height() as i32 - source.height() as i32 + 2;
    let (inner_bounds, center) = match inner {
      None => (source, Point::new(small_width, small_height)),
      // A hole under a pixel wide leaves no stretchable centre, as its negative width does in Skia.
      Some(inner) => {
        let inner_bounds = IntRect::round_in(inner)?;

        (
          inner_bounds,
          Point::new(
            small_width + inner_bounds.left - source.left,
            small_height + inner_bounds.top - source.top,
          ),
        )
      }
    };

    // One more for a stretchable centre row and column.
    small_width += 1;
    small_height += 1;

    let dx = inner_bounds.width() as i32 - small_width;
    let dy = inner_bounds.height() as i32 - small_height;

    if dx < 0 || dy < 0 {
      return None;
    }

    let shrink = |rect: Rect<f32>| Rect {
      right: rect.right - dx as f32,
      bottom: rect.bottom - dy as f32,
      ..rect
    };
    let small_outer = shrink(outer);

    if small_outer.right - small_outer.left < 2.0 || small_outer.bottom - small_outer.top < 2.0 {
      return None;
    }

    let mask = match blur {
      NineBlur::Rect(blur) => {
        let bounds = blur.bounds(small_outer)?;

        CoverageMask {
          alpha: blur.render(bounds),
          placement: bounds.placement()?,
        }
      }
      NineBlur::Mask(blur) => {
        let mut commands = Vec::with_capacity(BorderProperties::PATH_COMMANDS_AMOUNT * 2);

        for rect in [Some(small_outer), inner.map(shrink)].into_iter().flatten() {
          BorderProperties::default().append_mask_commands(
            &mut commands,
            Size::new(rect.right - rect.left, rect.bottom - rect.top),
            Point::new(rect.left, rect.top),
          );
        }

        blur.blur_fill(
          &commands,
          FillRule::EvenOdd,
          IntRect::round_out(small_outer)?.placement()?,
        )?
      }
    };

    Some(NinePatch {
      mask,
      outer: outer_bounds,
      center,
      fill_center: inner.is_none(),
    })
  }

  /// `SkBlurMaskFilterImpl::filterRRectToNine`: `rrect` blurred as a nine-patch cut from a rounded
  /// rect just wide enough for its corners and their blur, or none where `rrect` is an oval or
  /// too small for one.
  fn filter_rrect(self, rrect: &DeviceRRect) -> Option<NinePatch> {
    if rrect.is_oval() || exceeds_nine_patch(rrect.rect) {
      return None;
    }

    let blur = self.mask_blur()?;
    let margin = blur.border() as i32;
    let [top_left, top_right, bottom_right, bottom_left] = rrect.radii;
    let unstretched = |a: f32, b: f32| a.max(b).ceil() as i32 + margin;
    let left = unstretched(top_left.x, bottom_left.x);
    let right = unstretched(top_right.x, bottom_right.x);
    // One pixel between the corners stretches.
    let small_width = left + right + 1;

    if small_width as f32 >= rrect.rect.right - rrect.rect.left {
      return None;
    }

    let top = unstretched(top_left.y, top_right.y);
    let bottom = unstretched(bottom_left.y, bottom_right.y);
    let small_height = top + bottom + 1;

    if small_height as f32 >= rrect.rect.bottom - rrect.rect.top {
      return None;
    }

    let size = Size::new(small_width as f32, small_height as f32);
    let small = FillShape::RoundedRect {
      border: BorderProperties {
        radius: Sides(rrect.radii),
        ..BorderProperties::default()
      },
      size,
      offset: Point::ZERO,
    };
    let mask = blur.blur_fill(
      &small.to_commands(),
      FillRule::NonZero,
      Placement {
        left: 0,
        top: 0,
        width: small_width as u32,
        height: small_height as u32,
      },
    )?;

    Some(NinePatch {
      mask,
      outer: IntRect::round_out(rrect.rect)?.outset(margin),
      center: Point::new(margin + left, margin + top),
      fill_center: true,
    })
  }
}

/// The blur a nine-patch of rects runs: the analytic one for a lone rect, the mask blur for two.
enum NineBlur {
  Rect(RectBlur),
  Mask(MaskBlur),
}

/// A blurred mask Skia stretches over a shadow: its corners drawn as they are, the row and column
/// through `center` repeated along the edges, and the middle filled when `fill_center` is set.
pub(crate) struct NinePatch {
  /// The blurred mask, its top-left the patch's.
  mask: CoverageMask,
  /// The pixels the stretched mask covers.
  pub(crate) outer: IntRect,
  center: Point<i32>,
  fill_center: bool,
}

impl NinePatch {
  /// The coverage `draw_nine_clipped` blits in each pixel of `region`, row by row.
  pub(crate) fn render(&self, region: Placement) -> Vec<u8> {
    let Placement { width, height, .. } = self.mask.placement;
    let columns: Vec<_> = (region.left..region.right())
      .map(|x| Stretch::of(x, self.outer.left, self.outer.right, self.center.x, width))
      .collect();

    (region.top..region.bottom())
      .flat_map(|y| {
        let row = Stretch::of(y, self.outer.top, self.outer.bottom, self.center.y, height);

        columns.iter().map(move |&column| match (row, column) {
          (Stretch::Outside, _) | (_, Stretch::Outside) => 0,
          (Stretch::Center, Stretch::Center) => {
            if self.fill_center {
              u8::MAX
            } else {
              0
            }
          }
          (row, column) => {
            let x = column.index(self.center.x);
            let y = row.index(self.center.y);

            self.mask.alpha[y * width as usize + x]
          }
        })
      })
      .collect()
  }
}

/// Where a pixel lies along one axis of a nine-patch.
#[derive(Clone, Copy)]
enum Stretch {
  Outside,
  /// Between the corners, where the centre row or column repeats.
  Center,
  /// In a corner, at this index into the mask.
  Edge(usize),
}

impl Stretch {
  /// Where `at` lies along an axis whose stretched mask covers `start..end`, the mask being `size`
  /// long with its stretchable pixel at `center`.
  fn of(at: i32, start: i32, end: i32, center: i32, size: u32) -> Self {
    let far = size as i32 - center - 1;

    if at < start || at >= end {
      Self::Outside
    } else if at < start + center {
      Self::Edge((at - start) as usize)
    } else if at >= end - far {
      Self::Edge((size as i32 - (end - at)) as usize)
    } else {
      Self::Center
    }
  }

  /// The mask index the pixel reads, the centre's between the corners.
  fn index(self, center: i32) -> usize {
    match self {
      Self::Edge(index) => index,
      _ => center as usize,
    }
  }
}

/// A rounded rect in device pixels, its radii top-left, top-right, bottom-right, bottom-left.
struct DeviceRRect {
  rect: Rect<f32>,
  radii: [SpacePair<f32>; 4],
}

impl DeviceRRect {
  /// `clip` under `device`, or none where Blink fills `clip` as a path, `device` turns it off the
  /// axes, or a rounded `clip` is flipped or turned.
  fn new(clip: &ClipBox, device: Affine) -> Option<Self> {
    let corners = clip.round_radii()?;
    let rect = map_rect(device, clip.edges())?;
    // `SkRRect` squares a corner with either radius zero.
    let rounded = |corner: &SpacePair<f32>| corner.x > 0.0 && corner.y > 0.0;

    if corners.0.iter().any(rounded) && (device.a <= 0.0 || device.d <= 0.0) {
      return None;
    }

    Some(Self {
      rect,
      radii: corners.0.map(|corner| {
        if rounded(&corner) {
          SpacePair {
            x: corner.x * device.a,
            y: corner.y * device.d,
          }
        } else {
          SpacePair::from_single(0.0)
        }
      }),
    })
  }

  /// Whether every corner is square, `SkRRect::kRect_Type`.
  fn is_rect(&self) -> bool {
    self.radii.iter().all(|radius| radius.x == 0.0)
  }

  /// Whether the corners are all one radius reaching the middle of each side,
  /// `SkRRect::kOval_Type`.
  fn is_oval(&self) -> bool {
    let [first, ..] = self.radii;

    self.radii.iter().all(|radius| *radius == first)
      && first.x >= (self.rect.right - self.rect.left) / 2.0
      && first.y >= (self.rect.bottom - self.rect.top) / 2.0
  }
}

/// `rect_exceeds(rect, 32767)` in `SkBlurMaskFilterImpl.cpp`.
fn exceeds_nine_patch(rect: Rect<f32>) -> bool {
  let limit = MAX_NINE_PATCH_COORDINATE;

  rect.left < -limit
    || rect.top < -limit
    || rect.right > limit
    || rect.bottom > limit
    || rect.right - rect.left > limit
    || rect.bottom - rect.top > limit
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    geometry::{Point, Rect, Size},
    layout::{border::BorderProperties, decoration::ClipBox},
    painter::ShadowShape,
    style::{Affine, Sides, SpacePair},
  };

  use super::{BlurMaskFilter, NinePatch};
  use crate::render_mask;

  fn rounded_box(offset: Point<f32>, size: Size<f32>, radius: f32) -> ClipBox {
    ClipBox {
      border: BorderProperties {
        radius: Sides([SpacePair::from_single(radius); 4]),
        ..BorderProperties::default()
      },
      size,
      offset,
      origin: None,
    }
  }

  /// `shape` blurred whole as `filterPath` blurs a mask, over the nine-patch's pixels.
  fn blurred_whole(filter: BlurMaskFilter, shape: &ShadowShape, patch: &NinePatch) -> Vec<u8> {
    let fill = shape.fill_shape();
    let coverage = render_mask(&fill.to_commands(), None, Some(fill.rule().into()), None);
    let blur = filter
      .mask_blur()
      .unwrap_or_else(|| unreachable!("the test sigmas blur"));
    let region = patch
      .outer
      .placement()
      .unwrap_or_else(|| unreachable!("the patch covers pixels"));

    blur.blur_region(
      &coverage.alpha,
      coverage.placement,
      coverage.placement,
      region,
    )
  }

  /// A whole-pixel shape's nine-patch stretches only rows and columns its blur leaves the same, so
  /// it matches the whole mask blurred, joins included.
  #[test]
  fn a_rounded_rect_nine_patch_matches_its_whole_blur() {
    for (blur_radius, radius) in [(3.0, 8.0), (8.0, 5.5), (20.0, 12.0)] {
      let filter = BlurMaskFilter::of_shadow(blur_radius)
        .unwrap_or_else(|| unreachable!("{blur_radius} blurs"));
      let shape = ShadowShape::Inside(rounded_box(
        Point::new(10.0, 7.0),
        Size::new(120.0, 90.0),
        radius,
      ));
      let patch = filter
        .shadow_nine_patch(&shape, Affine::IDENTITY)
        .unwrap_or_else(|| unreachable!("the box is wide enough for a nine-patch"));
      let region = patch
        .outer
        .placement()
        .unwrap_or_else(|| unreachable!("the patch covers pixels"));

      assert!(
        patch.render(region) == blurred_whole(filter, &shape, &patch),
        "blur radius {blur_radius}, corner radius {radius}"
      );
    }
  }

  #[test]
  fn a_nested_rect_nine_patch_matches_its_whole_blur() {
    for blur_radius in [3.0, 9.0] {
      let filter = BlurMaskFilter::of_shadow(blur_radius)
        .unwrap_or_else(|| unreachable!("{blur_radius} blurs"));
      let shape = ShadowShape::Outside {
        hole: rounded_box(Point::new(30.0, 25.0), Size::new(90.0, 70.0), 0.0),
        bounds: Rect {
          left: 0.0,
          top: 0.0,
          right: 150.0,
          bottom: 120.0,
        },
      };
      let patch = filter
        .shadow_nine_patch(&shape, Affine::IDENTITY)
        .unwrap_or_else(|| unreachable!("the hole is wide enough for a nine-patch"));
      let region = patch
        .outer
        .placement()
        .unwrap_or_else(|| unreachable!("the patch covers pixels"));

      assert!(
        patch.render(region) == blurred_whole(filter, &shape, &patch),
        "blur radius {blur_radius}"
      );
    }
  }

  #[test]
  fn an_oval_or_a_flipped_rounded_rect_blurs_its_mask() {
    let filter = BlurMaskFilter::of_shadow(6.0).unwrap_or_else(|| unreachable!("6 blurs"));
    let oval = ShadowShape::Inside(rounded_box(Point::ZERO, Size::new(40.0, 40.0), 20.0));
    let rounded = ShadowShape::Inside(rounded_box(Point::ZERO, Size::new(80.0, 60.0), 6.0));
    let square = ShadowShape::Inside(rounded_box(Point::ZERO, Size::new(80.0, 60.0), 0.0));
    let flip = Affine::scale(-1.0, 1.0);

    assert!(filter.shadow_nine_patch(&oval, Affine::IDENTITY).is_none());
    assert!(filter.shadow_nine_patch(&rounded, flip).is_none());
    assert!(
      filter
        .shadow_nine_patch(&rounded, Affine::IDENTITY)
        .is_some()
    );
    assert!(filter.shadow_nine_patch(&square, flip).is_some());
  }
}

//! A box's background resolved for painting, after Blink's `BoxBackgroundPaintContext`
//! (`third_party/blink/renderer/core/paint/box_background_paint_context.cc`).

use crate::{
  context::RenderContext,
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{
    background_image_geometry::{BackgroundLayer, BoxBackgroundPaintContext, FillLayers},
    border::BorderProperties,
    decoration::{ClipBox, ContourOrigin},
    tree::StitchedFragment,
  },
  painter::{FillShape, SnappedBox},
  style::{AbsoluteColor, BackgroundClip, BackgroundImage, BorderStyle, Color, Sides},
};

/// The area a background paints into, from `background-clip`.
#[derive(Debug, Clone, Copy)]
pub enum BackgroundClipArea {
  /// The border box, its corners from the border.
  BorderBox(BorderProperties),
  /// The padding or content box.
  Inner(ClipBox),
  /// Where the border paints.
  BorderArea(BorderProperties),
  /// The box's glyphs.
  Text,
}

impl BackgroundClipArea {
  /// The area the box at `layout`, snapped to `snapped`, clips its background to, its corners
  /// from `border`, relative to the snapped box.
  pub fn new(
    context: &RenderContext,
    layout: ComputedLayout,
    border: BorderProperties,
    snapped: &SnappedBox,
  ) -> Self {
    let inner = |clip: ClipBox, insets: Rect<f32>| {
      let (offset, size) = if border.is_zero() {
        snapped.inset(insets)
      } else {
        snapped.contoured_inset(insets, true)
      };

      Self::Inner(ClipBox {
        offset,
        size,
        origin: clip.origin.map(|origin| ContourOrigin {
          size: snapped.size(),
          ..origin
        }),
        ..clip
      })
    };

    match context.style.background_data.background_clip {
      // Blink insets the pixel-snapped border box without snapping the inset again.
      BackgroundClip::BorderBox => match border.background_bleed_inset() {
        Some(insets) => Self::Inner(ClipBox::inset_border_box(border, snapped.size(), insets)),
        None => Self::BorderBox(border),
      },
      BackgroundClip::PaddingBox => inner(ClipBox::padding_box(border, layout), layout.border),
      BackgroundClip::ContentBox => inner(
        ClipBox::content_box(border, layout),
        Rect {
          top: layout.border.top + layout.padding.top,
          right: layout.border.right + layout.padding.right,
          bottom: layout.border.bottom + layout.padding.bottom,
          left: layout.border.left + layout.padding.left,
        },
      ),
      BackgroundClip::BorderArea => Self::BorderArea(border),
      BackgroundClip::Text => Self::Text,
    }
  }

  /// The mask of a `border-area` background whose border leaves gaps, after Blink's
  /// `AllBordersFillBorderArea`.
  pub fn border_mask(&self) -> Option<BorderProperties> {
    let Self::BorderArea(border) = self else {
      return None;
    };
    let gaps = border.sides().iter().any(|side| {
      side.width > 0.0
        && matches!(
          side.style,
          BorderStyle::Dotted | BorderStyle::Dashed | BorderStyle::Double
        )
    });

    gaps.then(|| BorderProperties {
      color: Sides([AbsoluteColor::BLACK; 4]).into(),
      ..*border
    })
  }

  /// The rectangle the clip region of a `size` border box lies in.
  pub fn bounds(&self, size: Size<f32>) -> Rect<f32> {
    let (offset, size) = match *self {
      Self::Inner(clip) => (clip.offset, clip.size),
      Self::BorderBox(_) | Self::BorderArea(_) | Self::Text => (Point::ZERO, size),
    };

    Rect {
      left: offset.x,
      top: offset.y,
      right: offset.x + size.width,
      bottom: offset.y + size.height,
    }
  }

  /// The clip region of a `size` border box, or `None` for `text` and an empty box.
  pub fn shape(&self, size: Size<f32>) -> Option<FillShape> {
    if size.width <= 0.0 || size.height <= 0.0 {
      return None;
    }

    match *self {
      Self::BorderBox(border) if border.is_zero() => Some(FillShape::Rect(size)),
      Self::BorderBox(border) => Some(FillShape::RoundedRect {
        border,
        size,
        offset: Point::ZERO,
      }),
      Self::Inner(clip) => Some(clip.into()),
      Self::BorderArea(border) => Some(FillShape::border_ring(&border, size)),
      Self::Text => None,
    }
  }
}

/// A box's background, resolved.
pub struct BoxBackground<'c> {
  /// `background-color`, when visible.
  pub color: Option<Color>,
  /// Where the background paints, relative to the snapped border box.
  pub clip: BackgroundClipArea,
  /// The snapped border box's top-left, relative to the border box.
  pub offset: Point<f32>,
  /// The snapped border box's size.
  pub size: Size<f32>,
  /// `background-image` layers, bottom first.
  pub layers: Vec<BackgroundLayer<'c>>,
  /// Whether the color and layers paint in one layer under the rounded border box, as Blink's
  /// `kBackgroundBleedClipLayer` has them, rather than each through its own rounded edge.
  pub clips_in_layer: bool,
}

/// Whether Blink's `BoxDecorationData::ComputeBleedAvoidance` picks `kBackgroundBleedClipLayer`
/// for a background clipped to `clip`. Its `kBackgroundBleedShrinkBackground` is the inset
/// [`BackgroundClipArea::Inner`] the border box shrinks to.
fn clips_in_layer(
  clip: &BackgroundClipArea,
  has_color: bool,
  images: &[BackgroundImage],
  fill_layers: &FillLayers,
  context: &RenderContext,
) -> bool {
  let BackgroundClipArea::BorderBox(border) = clip else {
    return false;
  };
  if border.is_zero() {
    return false;
  }
  if border.paints() {
    return true;
  }

  images.iter().any(BackgroundImage::paints)
    && (has_color || images.len() > 1)
    && !fill_layers.occludes_next_layers(0, &images[0], context)
}

impl<'c> BoxBackground<'c> {
  /// Resolves the background of the box at `layout`, its corners from `border`, its border box at
  /// `paint_offset` in the space its background snaps to pixels in.
  pub fn new(
    context: &'c RenderContext,
    layout: ComputedLayout,
    border: BorderProperties,
    paint_offset: Point<f32>,
  ) -> Self {
    Self::of_fragment(
      context,
      StitchedFragment::unbroken(layout),
      border,
      paint_offset,
    )
  }

  /// Resolves the background of `fragment`, its corners from `border`, its border box at
  /// `paint_offset` in the space its background snaps to pixels in.
  pub(crate) fn of_fragment(
    context: &'c RenderContext,
    fragment: StitchedFragment,
    border: BorderProperties,
    paint_offset: Point<f32>,
  ) -> Self {
    let layout = fragment.layout;
    let style = &context.style;
    let color = style
      .background_data
      .background_color
      .resolve(context.current_color);
    let snapped = SnappedBox::new(paint_offset, layout.size);
    let images = style
      .background_data
      .background_image
      .as_deref()
      .unwrap_or_default();
    let fill_layers = FillLayers::background(style);
    let color = (!color.is_fully_transparent()).then(|| color.to_rgba8());
    let clip = BackgroundClipArea::new(context, layout, border, &snapped);

    Self {
      color,
      clip,
      offset: snapped.offset(),
      size: snapped.size(),
      clips_in_layer: clips_in_layer(&clip, color.is_some(), images, &fill_layers, context),
      layers: fill_layers.resolve(
        images,
        &BoxBackgroundPaintContext::of_fragment(style, fragment, &border, paint_offset),
        context,
      ),
    }
  }

  /// The `mask-image` layers of the box at `layout`, painted over its border box inside the
  /// corners of `border`.
  pub fn mask(
    context: &'c RenderContext,
    layout: ComputedLayout,
    border: BorderProperties,
    paint_offset: Point<f32>,
  ) -> Self {
    let style = &context.style;
    let snapped = SnappedBox::new(paint_offset, layout.size);

    Self {
      color: None,
      clip: BackgroundClipArea::BorderBox(border),
      offset: snapped.offset(),
      size: snapped.size(),
      clips_in_layer: false,
      layers: FillLayers::mask(style).resolve(
        style.misc2_data.mask_image.as_deref().unwrap_or_default(),
        &BoxBackgroundPaintContext::mask(layout.size, paint_offset),
        context,
      ),
    }
  }

  /// The snapped border box, relative to the border box.
  pub fn border_box(&self) -> Rect<f32> {
    Rect {
      left: self.offset.x,
      top: self.offset.y,
      right: self.offset.x + self.size.width,
      bottom: self.offset.y + self.size.height,
    }
  }
}

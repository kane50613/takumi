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
  style::{
    AbsoluteColor, BackgroundClip, BackgroundImage, BackgroundOrigin, BlendMode, BorderStyle,
    Color, CompositeOperator, MaskBox, Sides,
  },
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
    match context.style.background_data.background_clip {
      // Blink insets the pixel-snapped border box without snapping the inset again.
      BackgroundClip::BorderBox => match border.background_bleed_inset() {
        Some(insets) => Self::Inner(ClipBox::inset_border_box(border, snapped.size(), insets)),
        None => Self::BorderBox(border),
      },
      BackgroundClip::PaddingBox => {
        Self::inset(BackgroundOrigin::PaddingBox, layout, border, snapped)
      }
      BackgroundClip::ContentBox => {
        Self::inset(BackgroundOrigin::ContentBox, layout, border, snapped)
      }
      BackgroundClip::BorderArea => Self::BorderArea(border),
      BackgroundClip::Text => Self::Text,
    }
  }

  /// The region a mask layer of `mask-clip: clip` paints in.
  pub fn mask(
    clip: MaskBox,
    layout: ComputedLayout,
    border: BorderProperties,
    paint_offset: Point<f32>,
  ) -> Self {
    Self::inset(
      clip.into(),
      layout,
      border,
      &SnappedBox::new(paint_offset, layout.size),
    )
  }

  fn inset(
    to: BackgroundOrigin,
    layout: ComputedLayout,
    border: BorderProperties,
    snapped: &SnappedBox,
  ) -> Self {
    let (clip, insets) = match to {
      BackgroundOrigin::BorderBox => return Self::BorderBox(border),
      BackgroundOrigin::PaddingBox => (ClipBox::padding_box(border, layout), layout.border),
      BackgroundOrigin::ContentBox => (
        ClipBox::content_box(border, layout),
        Rect {
          top: layout.border.top + layout.padding.top,
          right: layout.border.right + layout.padding.right,
          bottom: layout.border.bottom + layout.padding.bottom,
          left: layout.border.left + layout.padding.left,
        },
      ),
    };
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
    let paint_context =
      BoxBackgroundPaintContext::of_fragment(&context.style, fragment, &border, paint_offset);

    Self::positioned(
      context,
      fragment.layout,
      border,
      paint_offset,
      &paint_context,
    )
  }

  /// Resolves the background the `canvas` paints for `root`, the root element's box, both placed in
  /// the space the background snaps to pixels in.
  pub(crate) fn canvas(
    context: &'c RenderContext,
    canvas: ComputedLayout,
    root: StitchedFragment,
  ) -> Self {
    Self::positioned(
      context,
      canvas,
      BorderProperties::default(),
      canvas.location,
      &BoxBackgroundPaintContext::canvas(canvas, root),
    )
  }

  fn positioned(
    context: &'c RenderContext,
    layout: ComputedLayout,
    border: BorderProperties,
    paint_offset: Point<f32>,
    paint_context: &BoxBackgroundPaintContext,
  ) -> Self {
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
      layers: fill_layers.resolve(images, paint_context, context),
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
        &BoxBackgroundPaintContext::mask(layout, paint_offset),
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

/// What a [`MaskStroke`] paints over the layer's `mask-clip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskPaint {
  /// Black.
  Black,
  /// Black through the layer's alpha.
  BlackThroughLayer,
  /// White through the layer's alpha.
  WhiteThroughLayer,
  /// The layer's alpha as an opaque gray picture, drawn as one isolated group.
  Gray,
}

impl MaskPaint {
  /// The gray level of the fill.
  pub fn level(self) -> u8 {
    match self {
      Self::Black | Self::BlackThroughLayer => 0,
      Self::WhiteThroughLayer | Self::Gray => 255,
    }
  }
}

/// One fill of the luminance mask that composites mask layers, blended with the mask so far.
#[derive(Debug, Clone, Copy)]
pub struct MaskStroke {
  /// What the fill paints.
  pub paint: MaskPaint,
  /// How it meets the mask so far.
  pub blend_mode: BlendMode,
}

impl MaskStroke {
  /// The fills that turn the mask of the layers below, `d`, into the mask with this layer's alpha
  /// `s` on it. The mask must start opaque black.
  pub fn of(operator: CompositeOperator) -> &'static [Self] {
    const fn stroke(paint: MaskPaint, blend_mode: BlendMode) -> MaskStroke {
      MaskStroke { paint, blend_mode }
    }
    const CLEAR: MaskStroke = stroke(MaskPaint::Black, BlendMode::Normal);
    // `s + d - sd`.
    const ADD: MaskStroke = stroke(MaskPaint::WhiteThroughLayer, BlendMode::Normal);
    const COPY: MaskStroke = stroke(MaskPaint::Gray, BlendMode::Normal);
    // `sd`.
    const INTERSECT: MaskStroke = stroke(MaskPaint::Gray, BlendMode::Multiply);
    // `|s - d|`, which after `INTERSECT` is `s - sd`.
    const DIFFERENCE: MaskStroke = stroke(MaskPaint::Gray, BlendMode::Difference);
    // `d - sd`.
    const ERASE: MaskStroke = stroke(MaskPaint::BlackThroughLayer, BlendMode::Normal);
    // `s + d - 2sd`.
    const XOR: MaskStroke = stroke(MaskPaint::WhiteThroughLayer, BlendMode::Exclusion);

    match operator {
      // Approximate: `plus-lighter` sums alphas, and takes source-over here.
      CompositeOperator::SourceOver
      | CompositeOperator::DestinationOver
      | CompositeOperator::PlusLighter => &[ADD],
      CompositeOperator::Copy | CompositeOperator::DestinationAtop => &[COPY],
      CompositeOperator::SourceIn | CompositeOperator::DestinationIn => &[INTERSECT],
      CompositeOperator::SourceOut => &[INTERSECT, DIFFERENCE],
      CompositeOperator::DestinationOut => &[ERASE],
      CompositeOperator::Xor => &[XOR],
      CompositeOperator::Clear => &[CLEAR],
      CompositeOperator::SourceAtop => &[],
    }
  }
}

impl BackgroundLayer<'_> {
  /// Whether a mask layer needs nothing but drawing over the ones below, across the border box.
  pub fn is_plain_mask(&self) -> bool {
    self.composite == CompositeOperator::SourceOver && self.clip == MaskBox::BorderBox
  }
}

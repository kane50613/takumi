//! Where a `background-image` or `mask-image` layer paints: Blink's `BackgroundImageGeometry`
//! (`third_party/blink/renderer/core/paint/background_image_geometry.cc`) for a box, or a fragment
//! of a box broken across pages, the parts of `BoxBackgroundPaintContext` it reads, and the tiling
//! `DrawTiledBackground` (`box_painter_base.cc`) derives from it. Follows Blink under the notice in
//! LICENSE-CHROMIUM.

use std::ops::RangeInclusive;

use smallvec::SmallVec;

use crate::resources::image::ImageSource;
use crate::{
  context::ResolvedStyle,
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{border::BorderProperties, node::resolve_image, tree::StitchedFragment},
  layout_unit::{
    BoxStrut, LayoutUnit, UnitOffset, UnitRect, UnitSize, snap_size_to_pixel_allowing_zero,
  },
  style::{
    AbsoluteColor, BackgroundClip, BackgroundImage, BackgroundOrigin, BackgroundRepeat,
    BackgroundRepeatStyle, BackgroundSize, BlendMode, BorderCollapse, BorderStyle,
    BoxDecorationBreak, CompositeOperator, ComputedStyle, IntrinsicSizing, Length, MaskBox,
    PositionComponent, PositionValue, SizingContext, repeated_list_value,
  },
};

/// One `background-image` or `mask-image` layer, resolved.
pub struct BackgroundLayer<'i> {
  /// The image the layer draws.
  pub image: &'i BackgroundImage,
  /// Where its tiles land.
  pub tiling: ImageTiling,
  /// Its `background-blend-mode`.
  pub blend_mode: BlendMode,
  /// A mask layer's `mask-composite`, source-over for the bottom layer as Blink's
  /// `ShouldApplyBlendOperation` leaves it.
  pub composite: CompositeOperator,
  /// A mask layer's `mask-clip`.
  pub clip: MaskBox,
}

/// The box `values` names for the mask layer at `index`, the border box where they name none.
fn mask_box(values: &[MaskBox], index: usize) -> MaskBox {
  if values.is_empty() {
    return MaskBox::BorderBox;
  }
  values[index % values.len()]
}

/// Blink's `EFillLayerType`: whether a layer paints a background or a mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FillLayerType {
  Background,
  Mask,
}

/// Blink's `EFillBox`: the box `background-clip` or `background-origin` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FillBox {
  Border,
  Padding,
  Content,
  Text,
  BorderArea,
}

impl From<BackgroundClip> for FillBox {
  fn from(clip: BackgroundClip) -> Self {
    match clip {
      BackgroundClip::BorderBox => Self::Border,
      BackgroundClip::PaddingBox => Self::Padding,
      BackgroundClip::ContentBox => Self::Content,
      BackgroundClip::Text => Self::Text,
      BackgroundClip::BorderArea => Self::BorderArea,
    }
  }
}

impl From<BackgroundOrigin> for FillBox {
  fn from(origin: BackgroundOrigin) -> Self {
    match origin {
      BackgroundOrigin::BorderBox => Self::Border,
      BackgroundOrigin::PaddingBox => Self::Padding,
      BackgroundOrigin::ContentBox => Self::Content,
    }
  }
}

/// The `-size`, `-position`, `-repeat`, `-clip`, `-origin`, and `-blend-mode` values of
/// `background-*` or `mask-*`, Blink's `FillLayer` chain for one image list.
pub struct FillLayers<'s> {
  kind: FillLayerType,
  sizes: &'s [BackgroundSize],
  positions: &'s [PositionValue],
  repeats: &'s [BackgroundRepeat],
  blend_modes: &'s [BlendMode],
  clip: FillBox,
  origin: FillBox,
  mask_clips: &'s [MaskBox],
  mask_origins: &'s [MaskBox],
  composites: &'s [CompositeOperator],
}

impl<'s> FillLayers<'s> {
  /// The `background-*` lists.
  pub fn background(style: &'s ComputedStyle) -> Self {
    Self {
      kind: FillLayerType::Background,
      sizes: &style.background_data.background_size,
      positions: &style.background_data.background_position,
      repeats: &style.background_data.background_repeat,
      blend_modes: &style.background_data.background_blend_mode,
      clip: style.background_data.background_clip.into(),
      origin: style.background_data.background_origin.into(),
      mask_clips: &[],
      mask_origins: &[],
      composites: &[],
    }
  }

  /// The `mask-*` lists, which blend nothing.
  pub fn mask(style: &'s ComputedStyle) -> Self {
    Self {
      kind: FillLayerType::Mask,
      sizes: &style.misc2_data.mask_size,
      positions: &style.misc2_data.mask_position,
      repeats: &style.misc2_data.mask_repeat,
      blend_modes: &[],
      clip: FillBox::Border,
      origin: FillBox::Border,
      mask_clips: &style.misc2_data.mask_clip,
      mask_origins: &style.misc2_data.mask_origin,
      composites: &style.misc2_data.mask_composite,
    }
  }

  /// Every layer of `images` that paints over the box `paint_context` describes, bottom first.
  pub fn resolve<'i>(
    &self,
    images: &'i [BackgroundImage],
    paint_context: &BoxBackgroundPaintContext,
    context: &ResolvedStyle,
  ) -> Vec<BackgroundLayer<'i>> {
    images
      .iter()
      .enumerate()
      .rev()
      .filter(|(_, image)| image.paints())
      .filter_map(|(index, image)| {
        let layer = self.layer(index, image, context);
        let geometry = BackgroundImageGeometry::calculate(
          &layer,
          paint_context,
          paint_context.border_box,
          &context.sizing,
        );

        Some(BackgroundLayer {
          image,
          tiling: geometry.tiling(&layer.image)?.shifted(Point {
            x: -paint_context.paint_offset.x,
            y: -paint_context.paint_offset.y,
          }),
          blend_mode: repeated_list_value(self.blend_modes, index),
          composite: if index + 1 == images.len() {
            CompositeOperator::SourceOver
          } else {
            repeated_list_value(self.composites, index)
          },
          clip: mask_box(self.mask_clips, index),
        })
      })
      .collect()
  }

  /// Blink's `FillLayer::ImageOccludesNextLayers` for the source-over layer at `index`.
  pub(crate) fn occludes_next_layers(
    &self,
    index: usize,
    image: &BackgroundImage,
    context: &ResolvedStyle,
  ) -> bool {
    let tiles = |style| {
      matches!(
        style,
        BackgroundRepeatStyle::Repeat | BackgroundRepeatStyle::Round
      )
    };
    let BackgroundRepeat(x, y) = repeated_list_value(self.repeats, index);

    repeated_list_value(self.blend_modes, index) == BlendMode::Normal
      && tiles(x)
      && tiles(y)
      && image_is_opaque(image, context)
  }

  fn layer(&self, index: usize, image: &BackgroundImage, context: &ResolvedStyle) -> FillLayer {
    let (clip, origin) = match self.kind {
      FillLayerType::Background => (self.clip, self.origin),
      FillLayerType::Mask => (
        BackgroundOrigin::from(mask_box(self.mask_clips, index)).into(),
        BackgroundOrigin::from(mask_box(self.mask_origins, index)).into(),
      ),
    };

    FillLayer {
      kind: self.kind,
      image: LayerImage::of(image, context),
      size: repeated_list_value(self.sizes, index),
      position: repeated_list_value(self.positions, index),
      repeat: repeated_list_value(self.repeats, index),
      clip,
      origin,
    }
  }
}

/// Blink's `FillLayer::ImageIsOpaque`. A gradient asks for its size with an empty default object
/// size, so it never counts as opaque.
fn image_is_opaque(image: &BackgroundImage, context: &ResolvedStyle) -> bool {
  let BackgroundImage::Url(url) = image else {
    return false;
  };

  match resolve_image(url, &context.resources) {
    Ok(ImageSource::Bitmap(bitmap)) => {
      bitmap.width() > 0 && bitmap.height() > 0 && bitmap.is_opaque()
    }
    // Incomplete: an encoded or animated bitmap would have to decode here to tell, as Blink's
    // decoder does, whether its frame has alpha.
    _ => false,
  }
}

/// Blink's `FillLayer`: one layer's values.
struct FillLayer {
  kind: FillLayerType,
  image: LayerImage,
  size: BackgroundSize,
  position: PositionValue,
  repeat: BackgroundRepeat,
  clip: FillBox,
  origin: FillBox,
}

/// A position component as the length Blink stores, keywords as the percentages they compute to.
fn position_length(component: &PositionComponent) -> Length {
  match Length::from(component.clone()) {
    Length::Auto => Length::Percentage(50.0),
    length => length,
  }
}

/// Blink's `StyleImage`, as the geometry and the tiling read it.
struct LayerImage {
  /// Blink's `NaturalSizingInfo`, its dimensions zoomed to device px.
  natural: IntrinsicSizing,
  /// Blink's `Image::SizeAsFloat` for a bitmap: the pixels it decodes to.
  bitmap_size: Option<Size<f32>>,
}

impl LayerImage {
  /// A gradient has no natural sizing; a `url()` has its source's.
  fn of(image: &BackgroundImage, context: &ResolvedStyle) -> Self {
    let BackgroundImage::Url(url) = image else {
      return Self::generated();
    };
    let Ok(source) = resolve_image(url, &context.resources) else {
      return Self::generated();
    };
    let natural = source.intrinsic_sizing();
    let bitmap_size = match source {
      #[cfg(feature = "svg-sizing")]
      ImageSource::Svg(_) => None,
      _ => natural
        .width
        .zip(natural.height)
        .map(|(width, height)| Size { width, height }),
    };

    Self {
      natural: natural.scale(&context.sizing),
      bitmap_size,
    }
  }

  fn generated() -> Self {
    Self {
      natural: IntrinsicSizing::default(),
      bitmap_size: None,
    }
  }

  /// Blink's `HasIntrinsicSize`.
  fn has_intrinsic_size(&self) -> bool {
    !self.natural.is_none()
  }

  /// Blink's `ImageSize`: the concrete object size against `default_object_size`.
  fn image_size(&self, default_object_size: Size<f32>) -> Size<f32> {
    self.natural.concrete_object_size(default_object_size)
  }
}

/// Blink's `SnappedAndUnsnappedOutsets`.
#[derive(Debug, Clone, Copy, Default)]
struct SnappedAndUnsnappedOutsets {
  snapped: BoxStrut,
  unsnapped: BoxStrut,
}

/// Blink's `BoxBackgroundPaintContext` for a box, or a fragment of a box broken across pages.
#[derive(Debug, Clone, Copy)]
pub struct BoxBackgroundPaintContext {
  /// Where the border box sits in the space it snaps to pixels in.
  paint_offset: Point<f32>,
  border_box: UnitRect,
  border: BoxStrut,
  padding: BoxStrut,
  /// Blink's `BorderEdge::ObscuresBackground` per side.
  obscuring: Rect<bool>,
  /// Blink's `DisallowBorderDerivedAdjustment`.
  disallow_border_derived_adjustment: bool,
  /// Blink's `positioning_size_override_`: the size of the box's fragments stitched together, or of
  /// the root element's when the canvas paints its background.
  positioning_size_override: Option<UnitSize>,
  /// Blink's `element_positioning_area_offset_`: where the fragment starts in its stitched box
  /// when its decorations slice.
  element_positioning_area_offset: UnitOffset,
}

impl BoxBackgroundPaintContext {
  /// The context of `fragment` with `style`, its borders from `border`, its border box at
  /// `paint_offset` in the space Blink snaps it in, as Blink's
  /// `BoxBackgroundPaintContext(const PhysicalBoxFragment&)` sets it up.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_background_paint_context.cc>
  pub(crate) fn of_fragment(
    style: &ComputedStyle,
    fragment: StitchedFragment,
    border: &BorderProperties,
    paint_offset: Point<f32>,
  ) -> Self {
    let layout = fragment.layout;
    let box_has_multiple_fragments = fragment.has_multiple_fragments;
    // Blink's `OffsetInStitchedFragments`: the fragment's inline size by the stitched block size.
    let positioning_size_override = UnitSize {
      width: LayoutUnit::from_float_round(layout.size.width),
      height: LayoutUnit::from_float_round(fragment.stitched.size.height),
    };
    let element_positioning_area_offset =
      if style.box_data.box_decoration_break == BoxDecorationBreak::Slice {
        UnitOffset {
          left: LayoutUnit::ZERO,
          top: LayoutUnit::from_float_round(fragment.block_offset),
        }
      } else {
        UnitOffset::default()
      };
    let obscures = |width: f32, color: AbsoluteColor, style: BorderStyle| {
      obscures_background(width as i32, color.is_opaque(), style)
    };

    Self {
      obscuring: Rect {
        top: obscures(border.width.top, border.color.top, border.style.top),
        right: obscures(border.width.right, border.color.right, border.style.right),
        bottom: obscures(
          border.width.bottom,
          border.color.bottom,
          border.style.bottom,
        ),
        left: obscures(border.width.left, border.color.left, border.style.left),
      },
      disallow_border_derived_adjustment: box_has_multiple_fragments
        || style.inherited_data.border_collapse == BorderCollapse::Collapse,
      positioning_size_override: box_has_multiple_fragments.then_some(positioning_size_override),
      element_positioning_area_offset,
      ..Self::mask(layout, paint_offset)
    }
  }

  /// The context of the `canvas`, which paints a background positioned in `root`, the root
  /// element's box, as Blink's `BoxBackgroundPaintContext(const LayoutView&, …)` sets it up.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_background_paint_context.cc>
  pub(crate) fn canvas(canvas: ComputedLayout, root: StitchedFragment) -> Self {
    let positioning = root.stitched;

    Self {
      disallow_border_derived_adjustment: true,
      positioning_size_override: Some(UnitSize {
        width: LayoutUnit::from_float_round(positioning.size.width),
        height: LayoutUnit::from_float_round(positioning.size.height),
      }),
      element_positioning_area_offset: UnitOffset {
        left: LayoutUnit::from_float_round(canvas.location.x - root.layout.location.x),
        top: LayoutUnit::from_float_round(
          canvas.location.y - root.layout.location.y + root.block_offset,
        ),
      },
      ..Self::mask(
        ComputedLayout {
          border: positioning.border,
          padding: positioning.padding,
          ..canvas
        },
        canvas.location,
      )
    }
  }

  /// The context a mask layer of the box of `layout` at `paint_offset` sees.
  pub fn mask(layout: ComputedLayout, paint_offset: Point<f32>) -> Self {
    let strut = |sides: Rect<f32>| BoxStrut {
      top: LayoutUnit::from_float(sides.top),
      right: LayoutUnit::from_float(sides.right),
      bottom: LayoutUnit::from_float(sides.bottom),
      left: LayoutUnit::from_float(sides.left),
    };

    Self {
      paint_offset,
      border_box: UnitRect::nearest(paint_offset, layout.size),
      border: strut(layout.border),
      padding: strut(layout.padding),
      obscuring: Rect {
        top: false,
        right: false,
        bottom: false,
        left: false,
      },
      disallow_border_derived_adjustment: false,
      positioning_size_override: None,
      element_positioning_area_offset: UnitOffset::default(),
    }
  }

  /// Blink's `NormalPositioningArea`: a fragment of a broken box positions in the stitched box, and
  /// the canvas in the root element's.
  fn normal_positioning_area(&self, paint_rect: UnitRect) -> UnitRect {
    self
      .positioning_size_override
      .map_or(paint_rect, |size| UnitRect {
        offset: UnitOffset::default(),
        size,
      })
  }

  /// Blink's `ContouredBorderGeometry::PixelSnappedContouredInnerBorder(...).Rect()`.
  fn pixel_snapped_inner_border(&self, border_rect: UnitRect) -> UnitRect {
    let rect_with_outsets = border_rect
      .contract(self.border)
      .clamp_negative_size_to_zero();

    UnitRect {
      offset: UnitOffset {
        left: LayoutUnit::from_int(rect_with_outsets.x().round()),
        top: LayoutUnit::from_int(rect_with_outsets.y().round()),
      },
      size: UnitSize {
        width: LayoutUnit::from_int(snap_size_to_pixel_allowing_zero(
          rect_with_outsets.width(),
          rect_with_outsets.x(),
        )),
        height: LayoutUnit::from_int(snap_size_to_pixel_allowing_zero(
          rect_with_outsets.height(),
          rect_with_outsets.y(),
        )),
      },
    }
  }

  /// Blink's `InnerBorderOutsets`.
  fn inner_border_outsets(&self, dest_rect: UnitRect, positioning_area: UnitRect) -> BoxStrut {
    let inner_border_rect = self.pixel_snapped_inner_border(positioning_area);

    BoxStrut {
      left: inner_border_rect.x() - dest_rect.x(),
      top: inner_border_rect.y() - dest_rect.y(),
      right: dest_rect.right() - inner_border_rect.right(),
      bottom: dest_rect.bottom() - inner_border_rect.bottom(),
    }
  }

  /// Blink's `ObscuredBorderOutsets`.
  fn obscured_border_outsets(
    &self,
    dest_rect: UnitRect,
    positioning_area: UnitRect,
  ) -> SnappedAndUnsnappedOutsets {
    let inner_border_rect = self.pixel_snapped_inner_border(positioning_area);
    let mut adjust = SnappedAndUnsnappedOutsets::default();

    if self.obscuring.top {
      adjust.snapped.top = inner_border_rect.y() - dest_rect.y();
      adjust.unsnapped.top = self.border.top;
    }
    if self.obscuring.right {
      adjust.snapped.right = dest_rect.right() - inner_border_rect.right();
      adjust.unsnapped.right = self.border.right;
    }
    if self.obscuring.bottom {
      adjust.snapped.bottom = dest_rect.bottom() - inner_border_rect.bottom();
      adjust.unsnapped.bottom = self.border.bottom;
    }
    if self.obscuring.left {
      adjust.snapped.left = inner_border_rect.x() - dest_rect.x();
      adjust.unsnapped.left = self.border.left;
    }

    adjust
  }
}

/// Blink's `BorderEdge::ObscuresBackground` for a present edge.
fn obscures_background(width: i32, opaque: bool, style: BorderStyle) -> bool {
  // Blink's `BorderEdge::EffectiveStyle`.
  let style = match style {
    BorderStyle::Double if width < 3 => BorderStyle::Solid,
    BorderStyle::Ridge | BorderStyle::Groove if width <= 1 => BorderStyle::Solid,
    style => style,
  };

  opaque
    && !matches!(
      style,
      BorderStyle::Hidden | BorderStyle::Dotted | BorderStyle::Dashed | BorderStyle::Double
    )
}

/// Blink's `BackgroundImageGeometry`: where one layer paints, in layout units relative to the
/// border box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BackgroundImageGeometry {
  unsnapped_dest_rect: UnitRect,
  snapped_dest_rect: UnitRect,
  phase: UnitOffset,
  tile_size: UnitSize,
  repeat_spacing: UnitSize,
}

impl BackgroundImageGeometry {
  /// Blink's `Calculate` for a layer that is not `fixed` and a box with no `border-shape`.
  fn calculate(
    fill_layer: &FillLayer,
    paint_context: &BoxBackgroundPaintContext,
    paint_rect: UnitRect,
    sizing: &SizingContext,
  ) -> Self {
    let area = paint_context.normal_positioning_area(paint_rect);
    let adjust =
      fill_layer.kind != FillLayerType::Mask && !paint_context.disallow_border_derived_adjustment;
    let outsets = |kind, rect| {
      let border = paint_context.border;
      let padding = paint_context.padding;
      let (unsnapped, snapped) = match kind {
        FillBox::Content if !padding.is_zero() => (padding + border, padding + border),
        FillBox::Content | FillBox::Padding if adjust => {
          (border, paint_context.inner_border_outsets(rect, area))
        }
        FillBox::Content | FillBox::Padding => (border, border),
        _ => (BoxStrut::ZERO, BoxStrut::ZERO),
      };
      SnappedAndUnsnappedOutsets { unsnapped, snapped }
    };
    // Opaque borders can hide part of the destination, but never move the origin.
    let clip = if adjust && matches!(fill_layer.clip, FillBox::Border) {
      paint_context.obscured_border_outsets(paint_rect, area)
    } else {
      outsets(fill_layer.clip, paint_rect)
    };
    let origin = outsets(fill_layer.origin, area);
    let position = |dest: BoxStrut, inset: BoxStrut, snap: bool| {
      let contract = |rect: UnitRect, sides| {
        let inner = rect.contract(sides);
        let rect = if snap { inner.pixel_snapped() } else { inner };
        rect.clamp_negative_size_to_zero()
      };
      let relative = UnitRect {
        offset: inset.offset() - dest.offset(),
        size: contract(area, inset).size,
      };
      (contract(paint_rect, dest), relative)
    };
    let (unsnapped_dest_rect, layout) = position(clip.unsnapped, origin.unsnapped, false);
    let (snapped_dest_rect, pixels) = position(clip.snapped, origin.snapped, true);
    let mut geometry = Self {
      unsnapped_dest_rect,
      snapped_dest_rect,
      ..Self::default()
    };
    geometry.calculate_fill_tile_size(fill_layer, layout.size, pixels.size, sizing);
    geometry.calculate_repeat_and_position(
      fill_layer,
      paint_context.element_positioning_area_offset,
      layout,
      pixels,
      sizing,
    );
    geometry.unsnapped_dest_rect = geometry.unsnapped_dest_rect.intersect(paint_rect);
    geometry.snapped_dest_rect = geometry
      .snapped_dest_rect
      .intersect(paint_rect)
      .pixel_snapped();
    geometry
  }

  fn calculate_fill_tile_size(
    &mut self,
    fill_layer: &FillLayer,
    unsnapped_positioning_area_size: UnitSize,
    snapped_positioning_area_size: UnitSize,
    sizing: &SizingContext,
  ) {
    let image = &fill_layer.image;
    let sizing_info = image.natural;
    let image_aspect_ratio = sizing_info
      .aspect_ratio
      .map(UnitSize::from_size_floor)
      .unwrap_or_default();
    let positioning_area_size = if !image.has_intrinsic_size() {
      snapped_positioning_area_size
    } else {
      unsnapped_positioning_area_size
    };

    match &fill_layer.size {
      BackgroundSize::Explicit {
        width: layer_width,
        height: layer_height,
      } => {
        self.tile_size = positioning_area_size;

        if *layer_width != Length::Auto {
          self.tile_size.width = layer_width.value_for(sizing, positioning_area_size.width);
        }
        if *layer_height != Length::Auto {
          self.tile_size.height = layer_height.value_for(sizing, positioning_area_size.height);
        }

        match (*layer_width == Length::Auto, *layer_height == Length::Auto) {
          (true, false) => {
            self.tile_size.width = if !image_aspect_ratio.is_empty() {
              scaled_length(
                self.tile_size.height,
                image_aspect_ratio.width,
                image_aspect_ratio.height,
              )
            } else if let Some(width) = sizing_info.width {
              LayoutUnit::from_float_floor(width)
            } else {
              positioning_area_size.width
            };
          }
          (false, true) => {
            self.tile_size.height = if !image_aspect_ratio.is_empty() {
              scaled_length(
                self.tile_size.width,
                image_aspect_ratio.height,
                image_aspect_ratio.width,
              )
            } else if let Some(height) = sizing_info.height {
              LayoutUnit::from_float_floor(height)
            } else {
              positioning_area_size.height
            };
          }
          (true, true) => {
            self.tile_size =
              UnitSize::from_size_floor(image.image_size(positioning_area_size.to_size()));
          }
          (false, false) => {}
        }

        self.tile_size = self.tile_size.clamp_negative_to_zero();
      }
      BackgroundSize::Contain | BackgroundSize::Cover => {
        if image_aspect_ratio.is_empty() {
          self.tile_size = snapped_positioning_area_size;
          return;
        }

        let cover = fill_layer.size == BackgroundSize::Cover;

        self.tile_size =
          snapped_positioning_area_size.fit_to_aspect_ratio(image_aspect_ratio, cover);
        if !cover {
          if self.tile_size.width != snapped_positioning_area_size.width {
            self.tile_size.width = LayoutUnit::from_int(self.tile_size.width.round().max(1));
          }
          if self.tile_size.height != snapped_positioning_area_size.height {
            self.tile_size.height = LayoutUnit::from_int(self.tile_size.height.round().max(1));
          }
        } else {
          if self.tile_size.width != snapped_positioning_area_size.width {
            self.tile_size.width = self.tile_size.width.max(LayoutUnit::from_int(1));
          }
          if self.tile_size.height != snapped_positioning_area_size.height {
            self.tile_size.height = self.tile_size.height.max(LayoutUnit::from_int(1));
          }
        }
      }
    }
  }

  fn calculate_repeat_and_position(
    &mut self,
    layer: &FillLayer,
    origin: UnitOffset,
    area: UnitRect,
    snapped: UnitRect,
    sizing: &SizingContext,
  ) {
    let BackgroundRepeat(rx, ry) = layer.repeat;
    let initial = self.tile_size;
    let (auto_width, auto_height) = match &layer.size {
      BackgroundSize::Explicit { width, height } => {
        (*width == Length::Auto, *height == Length::Auto)
      }
      _ => (true, true),
    };

    // Round changes the other dimension only when it is auto and does not round independently.
    let round = |repeat, extent: LayoutUnit, tile: LayoutUnit| {
      (repeat == BackgroundRepeatStyle::Round
        && extent > LayoutUnit::ZERO
        && tile > LayoutUnit::ZERO)
        .then(|| extent / (extent / tile).round().max(1))
    };
    if let Some(width) = round(rx, snapped.width(), initial.width) {
      self.tile_size.width = width;
      if auto_height && ry != BackgroundRepeatStyle::Round {
        self.tile_size.height = scaled_length(width, initial.height, initial.width);
      }
    }
    if let Some(height) = round(ry, snapped.height(), initial.height) {
      self.tile_size.height = height;
      if auto_width && rx != BackgroundRepeatStyle::Round {
        self.tile_size.width = scaled_length(height, initial.width, initial.height);
      }
    }

    // Percentages refer to the space left by the original tile, even after rounding.
    let available = area.size - initial;
    let pixels = snapped.size - initial;
    let dest = &mut self.unsnapped_dest_rect;
    let aligned = &mut self.snapped_dest_rect;
    macro_rules! place {
      ($repeat:ident, $axis:ident, $side:ident, $extent:ident) => {{
        let tile = self.tile_size.$extent;
        let inset = area.offset.$side;
        let grid_inset = snapped.offset.$side;
        let extent = snapped.size.$extent;
        let position = position_length(&layer.position.0.$axis);
        let resolve = |free| position.minimum_value_for(sizing, free) - origin.$side;
        let spacing = if $repeat == BackgroundRepeatStyle::Space && tile > LayoutUnit::ZERO {
          get_space_between_image_tiles(extent, tile)
        } else {
          LayoutUnit::from_int(-1)
        };

        self.phase.$side = match $repeat {
          BackgroundRepeatStyle::Round if extent > LayoutUnit::ZERO && tile > LayoutUnit::ZERO => {
            compute_tile_phase(inset + resolve(pixels.$extent), tile)
          }
          BackgroundRepeatStyle::Round => LayoutUnit::ZERO,
          BackgroundRepeatStyle::Repeat => {
            compute_tile_phase(inset + resolve(available.$extent), tile)
          }
          BackgroundRepeatStyle::Space if tile <= LayoutUnit::ZERO => LayoutUnit::ZERO,
          BackgroundRepeatStyle::Space if spacing >= LayoutUnit::ZERO => {
            self.repeat_spacing.$extent = spacing;
            compute_tile_phase(grid_inset, tile + spacing)
          }
          BackgroundRepeatStyle::Space | BackgroundRepeatStyle::NoRepeat => {
            let shift = inset + resolve(available.$extent);
            if shift > LayoutUnit::ZERO {
              dest.offset.$side += shift;
              aligned.offset.$side = LayoutUnit::from_int(dest.offset.$side.round());
              dest.size.$extent = tile;
              aligned.size.$extent = tile;
              LayoutUnit::ZERO
            } else {
              dest.size.$extent = tile + shift;
              aligned.size.$extent = tile + (grid_inset + resolve(pixels.$extent));
              -shift
            }
          }
        };
      }};
    }

    place!(rx, x, left, width);
    place!(ry, y, top, height);
  }

  /// Blink's `ComputePhase`: the phase kept within one tile and its spacing.
  fn compute_phase(&self) -> UnitOffset {
    let step_per_tile = self.tile_size + self.repeat_spacing;

    UnitOffset {
      left: (-self.phase.left).int_mod(step_per_tile.width),
      top: (-self.phase.top).int_mod(step_per_tile.height),
    }
  }

  /// Where `DrawTiledBackground` and `OptimizeToSingleTileDraw` land the tiles of `image`, or
  /// `None` where `PaintFillLayerBackground` paints nothing.
  fn tiling(&self, image: &LayerImage) -> Option<ImageTiling> {
    if self.snapped_dest_rect.is_empty() || self.tile_size.is_empty() {
      return None;
    }

    let snapped_dest = self.snapped_dest_rect;
    let phase = snapped_dest.offset + self.compute_phase();
    let dest = snapped_dest.to_rect();
    let dest_rect_for_subset = UnitRect {
      offset: snapped_dest.offset,
      size: self.unsnapped_dest_rect.size,
    };
    let one_tile_rect = UnitRect {
      offset: phase,
      size: self.tile_size,
    };

    if one_tile_rect.contains(dest_rect_for_subset) {
      return Some(self.single_tile(image, one_tile_rect, dest_rect_for_subset, dest));
    }

    let tile_dest_diff = self.tile_size - snapped_dest.size;
    let half = LayoutUnit::from_raw_value(32);
    let ref_tile_width = if tile_dest_diff.width.abs() <= half {
      snapped_dest.width()
    } else {
      self.tile_size.width
    };
    let ref_tile_height = if tile_dest_diff.height.abs() <= half {
      snapped_dest.height()
    } else {
      self.tile_size.height
    };

    Some(ImageTiling {
      dest,
      phase: phase.to_point(),
      tile: Size {
        width: ref_tile_width.to_float(),
        height: ref_tile_height.to_float(),
      },
      image_size: self.tile_size.to_size(),
      spacing: self.repeat_spacing.to_size(),
    })
  }

  /// `OptimizeToSingleTileDraw`: the one tile `one_tile_rect` that covers `dest_rect`, drawn from
  /// the source subset under `dest_rect_for_subset` into `dest`.
  fn single_tile(
    &self,
    image: &LayerImage,
    one_tile_rect: UnitRect,
    dest_rect_for_subset: UnitRect,
    dest: Rect<f32>,
  ) -> ImageTiling {
    let offset_in_tile = dest_rect_for_subset.offset - one_tile_rect.offset;
    let tile_size = self.tile_size.to_size();

    if !image.has_intrinsic_size() {
      return ImageTiling {
        dest,
        phase: Point {
          x: dest.left - offset_in_tile.left.to_float(),
          y: dest.top - offset_in_tile.top.to_float(),
        },
        tile: tile_size,
        image_size: tile_size,
        spacing: Size::ZERO,
      };
    }

    let intrinsic_tile_size = image.bitmap_size.unwrap_or(tile_size);
    let scale = Size {
      width: tile_size.width / intrinsic_tile_size.width,
      height: tile_size.height / intrinsic_tile_size.height,
    };
    let visible_src_rect = snap_source_rect_if_near_integral(Rect {
      left: offset_in_tile.left.to_float() / scale.width,
      top: offset_in_tile.top.to_float() / scale.height,
      right: offset_in_tile.left.to_float() / scale.width
        + dest_rect_for_subset.width().to_float() / scale.width,
      bottom: offset_in_tile.top.to_float() / scale.height
        + dest_rect_for_subset.height().to_float() / scale.height,
    });
    let dest_per_source = Size {
      width: (dest.right - dest.left) / (visible_src_rect.right - visible_src_rect.left),
      height: (dest.bottom - dest.top) / (visible_src_rect.bottom - visible_src_rect.top),
    };

    ImageTiling {
      dest,
      phase: Point {
        x: dest.left - visible_src_rect.left * dest_per_source.width,
        y: dest.top - visible_src_rect.top * dest_per_source.height,
      },
      tile: Size {
        width: intrinsic_tile_size.width * dest_per_source.width,
        height: intrinsic_tile_size.height * dest_per_source.height,
      },
      image_size: tile_size,
      spacing: Size::ZERO,
    }
  }
}

/// Blink's `SnapSourceRectIfNearIntegral`.
fn snap_source_rect_if_near_integral(src_rect: Rect<f32>) -> Rect<f32> {
  let epsilon = 1.0 / 64.0;
  let near = |value: f32| (value.round() - value).abs() <= epsilon;

  if !(near(src_rect.left) && near(src_rect.top) && near(src_rect.right) && near(src_rect.bottom)) {
    return src_rect;
  }

  let rounded = Rect {
    left: src_rect.left.round(),
    top: src_rect.top.round(),
    right: src_rect.right.round(),
    bottom: src_rect.bottom.round(),
  };

  if rounded.right <= rounded.left || rounded.bottom <= rounded.top {
    return src_rect;
  }

  rounded
}

/// Blink's `GetSpaceBetweenImageTiles`.
fn get_space_between_image_tiles(area_size: LayoutUnit, tile_size: LayoutUnit) -> LayoutUnit {
  let number_of_tiles = (area_size / tile_size).to_int();

  if number_of_tiles > 1 {
    return (area_size - number_of_tiles * tile_size) / (number_of_tiles - 1);
  }

  LayoutUnit::from_int(-1)
}

/// Blink's `ComputeTilePhase`.
fn compute_tile_phase(position: LayoutUnit, tile_extent: LayoutUnit) -> LayoutUnit {
  if tile_extent == LayoutUnit::ZERO {
    return LayoutUnit::ZERO;
  }

  tile_extent - position.int_mod(tile_extent)
}

fn scaled_length(size: LayoutUnit, numerator: LayoutUnit, denominator: LayoutUnit) -> LayoutUnit {
  let length = size.mul_div(numerator, denominator);
  let one = LayoutUnit::from_int(1);
  if numerator >= one {
    length.max(one)
  } else {
    length
  }
}

/// Blink's `ImageTilingInfo`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageTiling {
  /// The rectangle the layer paints into, relative to the border box.
  pub dest: Rect<f32>,
  /// The top-left of one tile.
  pub phase: Point<f32>,
  /// The size one tile draws at.
  pub tile: Size<f32>,
  /// The size the image renders at before the tile snaps to device pixels, the container size
  /// Blink's `BoxPainterBase::PaintFillLayer` asks the image for.
  pub image_size: Size<f32>,
  /// The gap between neighbouring tiles.
  pub spacing: Size<f32>,
}

impl ImageTiling {
  /// Distance between the origins of neighbouring tiles.
  pub fn step(&self) -> Size<f32> {
    Size {
      width: self.tile.width + self.spacing.width,
      height: self.tile.height + self.spacing.height,
    }
  }

  /// The tiling moved by `offset`.
  fn shifted(self, offset: Point<f32>) -> Self {
    Self {
      dest: Rect {
        left: self.dest.left + offset.x,
        top: self.dest.top + offset.y,
        right: self.dest.right + offset.x,
        bottom: self.dest.bottom + offset.y,
      },
      phase: Point {
        x: self.phase.x + offset.x,
        y: self.phase.y + offset.y,
      },
      ..self
    }
  }

  /// Whether `dest` covers all of `area`, so the layer needs no clip of its own there.
  pub fn covers(&self, area: Rect<f32>) -> bool {
    self.dest.left <= area.left
      && self.dest.top <= area.top
      && self.dest.right >= area.right
      && self.dest.bottom >= area.bottom
  }

  /// The tile origins on each axis whose tiles meet `dest`.
  pub fn origins(&self) -> (SmallVec<[f32; 1]>, SmallVec<[f32; 1]>) {
    self.origins_within(self.dest)
  }

  /// The tile origins on each axis whose tiles meet the part of `dest` inside `area`.
  pub fn origins_within(&self, area: Rect<f32>) -> (SmallVec<[f32; 1]>, SmallVec<[f32; 1]>) {
    let (columns, rows) = self.tiles_within(area);
    let step = self.step();

    (
      axis_origins(self.phase.x, step.width, columns),
      axis_origins(self.phase.y, step.height, rows),
    )
  }

  /// The origin of the only tile that meets `dest`, or `None` when several do or none does.
  pub fn lone_origin(&self) -> Option<Point<f32>> {
    let (columns, rows) = self.tiles_within(self.dest);

    if columns.start() != columns.end() || rows.start() != rows.end() {
      return None;
    }

    let step = self.step();

    Some(Point {
      x: axis_origin(self.phase.x, step.width, *columns.start()),
      y: axis_origin(self.phase.y, step.height, *rows.start()),
    })
  }

  /// The columns and rows of tiles, counted from `phase`, that meet the part of `dest` inside
  /// `area`.
  fn tiles_within(&self, area: Rect<f32>) -> (RangeInclusive<i64>, RangeInclusive<i64>) {
    let step = self.step();

    (
      axis_tiles(
        self.phase.x,
        self.tile.width,
        step.width,
        self.dest.left.max(area.left),
        self.dest.right.min(area.right),
      ),
      axis_tiles(
        self.phase.y,
        self.tile.height,
        step.height,
        self.dest.top.max(area.top),
        self.dest.bottom.min(area.bottom),
      ),
    )
  }
}

/// Each `index` whose tile of `tile` at `phase + index * step` meets `start..end`.
fn axis_tiles(phase: f32, tile: f32, step: f32, start: f32, end: f32) -> RangeInclusive<i64> {
  if start >= end {
    return RangeInclusive::new(1, 0);
  }

  let phase = f64::from(phase);
  let step = f64::from(step);
  let first = ((f64::from(start) - f64::from(tile) - phase) / step).floor() as i64 + 1;
  let last = ((f64::from(end) - phase) / step).ceil() as i64 - 1;

  first..=last
}

fn axis_origins(phase: f32, step: f32, tiles: RangeInclusive<i64>) -> SmallVec<[f32; 1]> {
  tiles.map(|index| axis_origin(phase, step, index)).collect()
}

fn axis_origin(phase: f32, step: f32, index: i64) -> f32 {
  (f64::from(phase) + index as f64 * f64::from(step)) as f32
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    style::{BackgroundRepeats, BackgroundSizes, FromCssStr, PositionValues},
    viewport::Viewport,
  };

  fn layer(size: &str, position: &str, repeat: &str, natural: IntrinsicSizing) -> FillLayer {
    FillLayer {
      kind: FillLayerType::Background,
      image: LayerImage {
        natural,
        bitmap_size: None,
      },
      size: BackgroundSizes::from_css_str(size).unwrap()[0].clone(),
      position: PositionValues::from_css_str(position).unwrap()[0].clone(),
      repeat: BackgroundRepeats::from_css_str(repeat).unwrap()[0],
      clip: FillBox::Border,
      origin: FillBox::Padding,
    }
  }

  fn calculate(fill_layer: &FillLayer, size: Size<f32>) -> BackgroundImageGeometry {
    calculate_in(
      fill_layer,
      &BoxBackgroundPaintContext::mask(
        ComputedLayout {
          size,
          ..Default::default()
        },
        Point::ZERO,
      ),
    )
  }

  fn calculate_in(
    fill_layer: &FillLayer,
    paint_context: &BoxBackgroundPaintContext,
  ) -> BackgroundImageGeometry {
    BackgroundImageGeometry::calculate(
      fill_layer,
      paint_context,
      paint_context.border_box,
      &SizingContext::builder()
        .viewport(Viewport::new((1200, 630)))
        .build(),
    )
  }

  /// The block-axis tile origins of `fill_layer` on the last fragment, 100px tall, of a box 300px
  /// tall broken across pages, whose decorations break as `decoration_break` says.
  fn origins_in_last_fragment(
    fill_layer: &FillLayer,
    decoration_break: BoxDecorationBreak,
  ) -> Vec<f32> {
    let layout = ComputedLayout {
      size: Size {
        width: 100.0,
        height: 100.0,
      },
      ..ComputedLayout::default()
    };
    let fragment = StitchedFragment {
      layout,
      stitched: ComputedLayout {
        size: Size {
          width: 100.0,
          height: 300.0,
        },
        ..layout
      },
      block_offset: 200.0,
      has_multiple_fragments: true,
    };
    let mut style = ComputedStyle::default();

    style.box_data_mut().box_decoration_break = decoration_break;

    let paint_context = BoxBackgroundPaintContext::of_fragment(
      &style,
      fragment,
      &BorderProperties::default(),
      Point::ZERO,
    );
    let tiling = calculate_in(fill_layer, &paint_context)
      .tiling(&fill_layer.image)
      .unwrap();

    assert_eq!(tiling.image_size.height, 300.0);
    tiling.origins().1.to_vec()
  }

  /// A sliced fragment positions its layer in the box's fragments stitched together, so it shows
  /// the part of the layer below the fragments before it, as Blink's `OffsetInStitchedFragments`
  /// places it.
  #[test]
  fn a_sliced_fragment_continues_the_stitched_layer() {
    let fill_layer = layer("auto", "left top", "no-repeat", IntrinsicSizing::default());

    assert_eq!(
      origins_in_last_fragment(&fill_layer, BoxDecorationBreak::Slice),
      [-200.0]
    );
  }

  /// A cloned fragment sizes its layer to the stitched box too, but starts it at its own top.
  #[test]
  fn a_cloned_fragment_restarts_the_stitched_layer() {
    let fill_layer = layer("auto", "left top", "no-repeat", IntrinsicSizing::default());

    assert_eq!(
      origins_in_last_fragment(&fill_layer, BoxDecorationBreak::Clone),
      [0.0]
    );
  }

  /// `round` rescales the axis it applies to, and an `auto` axis follows the tile's own ratio.
  #[test]
  fn an_auto_axis_follows_the_rounded_one() {
    let geometry = calculate(
      &layer(
        "auto 80px",
        "left top",
        "no-repeat round",
        IntrinsicSizing::from_dimensions(512.0, 512.0),
      ),
      Size {
        width: 1200.0,
        height: 630.0,
      },
    );

    assert_eq!(geometry.tile_size.height, LayoutUnit::from_float(78.75));
    assert_eq!(geometry.tile_size.width, LayoutUnit::from_float(78.75));
  }

  /// A tile under one layout unit truncates to empty and paints nothing.
  #[test]
  fn a_tile_under_a_layout_unit_paints_nothing() {
    let fill_layer = layer(
      "0.001px 1px",
      "left top",
      "repeat",
      IntrinsicSizing::default(),
    );
    let geometry = calculate(
      &fill_layer,
      Size {
        width: 1000.0,
        height: 100.0,
      },
    );

    assert_eq!(geometry.tile_size.width, LayoutUnit::ZERO);
    assert_eq!(geometry.tiling(&fill_layer.image), None);
  }

  /// A repeating tile is placed by its phase, so the tile at the position lands exactly there.
  #[test]
  fn a_repeating_tile_lands_on_its_position() {
    let fill_layer = layer("30px 30px", "10px 0", "repeat", IntrinsicSizing::default());
    let tiling = calculate(
      &fill_layer,
      Size {
        width: 100.0,
        height: 30.0,
      },
    )
    .tiling(&fill_layer.image)
    .unwrap();
    let (xs, ys) = tiling.origins();

    assert_eq!(xs.as_slice(), [-20.0, 10.0, 40.0, 70.0]);
    assert_eq!(ys.as_slice(), [0.0]);
  }

  /// `space` spreads the leftover between whole tiles flush with both edges.
  #[test]
  fn space_spreads_the_leftover() {
    let fill_layer = layer(
      "30px 30px",
      "left top",
      "space no-repeat",
      IntrinsicSizing::default(),
    );
    let tiling = calculate(
      &fill_layer,
      Size {
        width: 100.0,
        height: 30.0,
      },
    )
    .tiling(&fill_layer.image)
    .unwrap();

    assert_eq!(tiling.origins().0.as_slice(), [0.0, 35.0, 70.0]);
  }

  /// A lone tile past the far edge shows nowhere.
  #[test]
  fn a_lone_tile_outside_the_box_paints_nothing() {
    let fill_layer = layer(
      "20px 20px",
      "150px 0",
      "no-repeat",
      IntrinsicSizing::default(),
    );
    let geometry = calculate(
      &fill_layer,
      Size {
        width: 100.0,
        height: 100.0,
      },
    );

    assert_eq!(geometry.tiling(&fill_layer.image), None);
  }

  fn tiling(dest_height: f32, spacing: f32) -> ImageTiling {
    ImageTiling {
      dest: Rect {
        left: 0.0,
        top: 0.0,
        right: 10.0,
        bottom: dest_height,
      },
      phase: Point { x: 0.0, y: -5.0 },
      tile: Size::new(10.0, 10.0),
      image_size: Size::new(10.0, 10.0),
      spacing: Size::new(0.0, spacing),
    }
  }

  #[test]
  fn origins_within_keeps_the_tiles_that_meet_the_area() {
    let area = Rect {
      left: -4.0,
      top: 30.0,
      right: 4.0,
      bottom: 50.0,
    };
    let (xs, ys) = tiling(1000.0, 0.0).origins_within(area);

    assert_eq!(xs.as_slice(), [0.0]);
    assert_eq!(ys.as_slice(), [25.0, 35.0, 45.0]);
    assert!(tiling(20.0, 0.0).origins_within(area).1.is_empty());

    let below = Rect {
      top: 21.0,
      bottom: 22.0,
      ..area
    };

    assert!(tiling(20.0, 0.0).origins_within(below).1.is_empty());
  }

  #[test]
  fn lone_origin_counts_every_tile_in_dest() {
    assert_eq!(
      tiling(5.0, 0.0).lone_origin(),
      Some(Point { x: 0.0, y: -5.0 })
    );
    assert_eq!(tiling(6.0, 0.0).lone_origin(), None);
    assert_eq!(
      tiling(6.0, 1.0).lone_origin(),
      Some(Point { x: 0.0, y: -5.0 })
    );
  }
}

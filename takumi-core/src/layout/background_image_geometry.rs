//! Where a `background-image` or `mask-image` layer paints: Blink's `BackgroundImageGeometry`
//! (`third_party/blink/renderer/core/paint/background_image_geometry.cc`) for a box, or a fragment
//! of a box broken across pages, the parts of `BoxBackgroundPaintContext` it reads, and the tiling
//! `DrawTiledBackground` (`box_painter_base.cc`) derives from it. Follows Blink under the notice in
//! LICENSE-CHROMIUM.

use std::ops::{Add, RangeInclusive};

use smallvec::SmallVec;

use crate::{
  context::ResolvedStyle,
  geometry::{ComputedLayout, Point, Rect, Size},
  layout::{border::BorderProperties, node::resolve_image, tree::StitchedFragment},
  layout_unit::{LayoutUnit, snap_size_to_pixel, snap_size_to_pixel_allowing_zero},
  resources::image::ImageSource,
  style::{
    AbsoluteColor, BackgroundImage, BackgroundOrigin, BackgroundRepeat, BackgroundRepeatStyle,
    BackgroundSize, BlendMode, BorderCollapse, BorderStyle, BoxDecorationBreak, CompositeOperator,
    ComputedStyle, IntrinsicSizing, Length, MaskBox, PositionValue, SizingContext,
    repeated_list_value,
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

/// Which boxes a [`FillLayers`] list clips to and positions in.
enum FillBoxes<'s> {
  Background {
    /// `None` for `text` and `border-area`, which clip to a shape and inset nothing.
    clip: Option<BackgroundOrigin>,
    origin: BackgroundOrigin,
  },
  Mask {
    clips: &'s [MaskBox],
    origins: &'s [MaskBox],
    composites: &'s [CompositeOperator],
  },
}

/// The `-size`, `-position`, `-repeat`, `-clip`, `-origin`, and `-blend-mode` values of
/// `background-*` or `mask-*`, Blink's `FillLayer` chain for one image list.
pub struct FillLayers<'s> {
  sizes: &'s [BackgroundSize],
  positions: &'s [PositionValue],
  repeats: &'s [BackgroundRepeat],
  blend_modes: &'s [BlendMode],
  boxes: FillBoxes<'s>,
}

impl<'s> FillLayers<'s> {
  /// The `background-*` lists.
  pub fn background(style: &'s ComputedStyle) -> Self {
    let data = &style.background_data;

    Self {
      sizes: &data.background_size,
      positions: &data.background_position,
      repeats: &data.background_repeat,
      blend_modes: &data.background_blend_mode,
      boxes: FillBoxes::Background {
        clip: data.background_clip.into(),
        origin: data.background_origin,
      },
    }
  }

  /// The `mask-*` lists, which blend nothing.
  pub fn mask(style: &'s ComputedStyle) -> Self {
    let data = &style.misc2_data;

    Self {
      sizes: &data.mask_size,
      positions: &data.mask_position,
      repeats: &data.mask_repeat,
      blend_modes: &[],
      boxes: FillBoxes::Mask {
        clips: &data.mask_clip,
        origins: &data.mask_origin,
        composites: &data.mask_composite,
      },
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
        let (clip, origin, mask_clip, composite) = match self.boxes {
          FillBoxes::Background { clip, origin } => (
            clip,
            origin,
            MaskBox::default(),
            CompositeOperator::SourceOver,
          ),
          FillBoxes::Mask {
            clips,
            origins,
            composites,
          } => {
            let clip = repeated_list_value(clips, index);
            let composite = if index + 1 == images.len() {
              CompositeOperator::SourceOver
            } else {
              repeated_list_value(composites, index)
            };

            (
              Some(clip.into()),
              repeated_list_value(origins, index).into(),
              clip,
              composite,
            )
          }
        };
        let layer = FillLayer {
          image: LayerImage::of(image, context),
          size: repeated_list_value(self.sizes, index),
          position: repeated_list_value(self.positions, index),
          repeat: repeated_list_value(self.repeats, index),
          clip,
          origin,
        };

        Some(BackgroundLayer {
          image,
          tiling: layer.tiling(paint_context, &context.sizing)?,
          blend_mode: repeated_list_value(self.blend_modes, index),
          composite,
          clip: mask_clip,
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

/// Blink's `StyleImage`, as the placement reads it.
#[derive(Default)]
struct LayerImage {
  /// Blink's `NaturalSizingInfo`, its dimensions zoomed to device px. A gradient has none.
  natural: IntrinsicSizing,
  /// Blink's `Image::SizeAsFloat` for a bitmap: the pixels it decodes to.
  bitmap_size: Option<Size<f32>>,
}

impl LayerImage {
  fn of(image: &BackgroundImage, context: &ResolvedStyle) -> Self {
    let BackgroundImage::Url(url) = image else {
      return Self::default();
    };
    let Ok(source) = resolve_image(url, &context.resources) else {
      return Self::default();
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
}

/// The start and end side of a box on one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Sides {
  start: LayoutUnit,
  end: LayoutUnit,
}

impl Add for Sides {
  type Output = Self;

  fn add(self, other: Self) -> Self {
    Self {
      start: self.start + other.start,
      end: self.end + other.end,
    }
  }
}

/// One axis of a rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Span {
  start: LayoutUnit,
  size: LayoutUnit,
}

impl Span {
  fn end(self) -> LayoutUnit {
    self.start + self.size
  }

  fn inset(self, sides: Sides) -> Self {
    Self {
      start: self.start + sides.start,
      size: (self.size - sides.start - sides.end).clamp_negative_to_zero(),
    }
  }

  fn snapped(self) -> Self {
    Self {
      start: LayoutUnit::from_int(self.start.round()),
      size: LayoutUnit::from_int(snap_size_to_pixel(self.size, self.start)),
    }
  }

  fn intersect(self, other: Self) -> Self {
    let start = self.start.max(other.start);

    Self {
      start,
      size: (self.end().min(other.end()) - start).clamp_negative_to_zero(),
    }
  }
}

/// What [`BoxBackgroundPaintContext`] holds for one axis.
#[derive(Debug, Clone, Copy, Default)]
struct BoxAxis {
  border_box: Span,
  /// Blink's `NormalPositioningArea`: the border box, the box's fragments stitched together, or
  /// the root element's box when the canvas paints its background.
  positioning_area: Span,
  /// Blink's `element_positioning_area_offset_`: where the fragment starts in its stitched box
  /// when its decorations slice.
  positioning_offset: LayoutUnit,
  border: Sides,
  padding: Sides,
  /// Blink's `BorderEdge::ObscuresBackground` at the start and the end.
  obscuring: [bool; 2],
}

impl BoxAxis {
  /// Blink's `InnerBorderOutsets`: the sides from the border box to its pixel-snapped inner
  /// border, which may snap to nothing.
  fn inner_border(&self) -> Sides {
    let inner = self.border_box.inset(self.border);
    let start = LayoutUnit::from_int(inner.start.round());
    let size = LayoutUnit::from_int(snap_size_to_pixel_allowing_zero(inner.size, inner.start));

    Sides {
      start: start - self.border_box.start,
      end: self.border_box.end() - start - size,
    }
  }
}

/// Sides a layer insets by, exact and for the pixel-snapped rectangle.
#[derive(Clone, Copy, Default)]
struct Insets {
  exact: Sides,
  snapped: Sides,
}

impl Insets {
  fn both(sides: Sides) -> Self {
    Self {
      exact: sides,
      snapped: sides,
    }
  }
}

/// Blink's `BoxBackgroundPaintContext` for a box, or a fragment of a box broken across pages.
#[derive(Debug, Clone, Copy)]
pub struct BoxBackgroundPaintContext {
  /// Where the border box sits in the space it snaps to pixels in.
  paint_offset: Point<f32>,
  /// The horizontal and the vertical axis.
  axes: [BoxAxis; 2],
  has_padding: bool,
  /// The opposite of Blink's `DisallowBorderDerivedAdjustment`, whose positioning area is always
  /// the border box.
  follows_border: bool,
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
    let mut context = Self::mask(fragment.layout, paint_offset);
    let [x, y] = &mut context.axes;
    let BorderProperties {
      width,
      color,
      style: line,
      ..
    } = border;

    x.obscuring = [
      obscures_background(width.left, color.left, line.left),
      obscures_background(width.right, color.right, line.right),
    ];
    y.obscuring = [
      obscures_background(width.top, color.top, line.top),
      obscures_background(width.bottom, color.bottom, line.bottom),
    ];
    if style.box_data.box_decoration_break == BoxDecorationBreak::Slice {
      y.positioning_offset = LayoutUnit::from_float_round(fragment.block_offset);
    }
    if fragment.has_multiple_fragments {
      // Blink's `OffsetInStitchedFragments`: the fragment's inline size by the stitched block size.
      context.position_in(Size {
        width: fragment.layout.size.width,
        height: fragment.stitched.size.height,
      });
    } else {
      context.follows_border = style.inherited_data.border_collapse != BorderCollapse::Collapse;
    }

    context
  }

  /// The context of the `canvas`, which paints a background positioned in `root`, the root
  /// element's box, as Blink's `BoxBackgroundPaintContext(const LayoutView&, …)` sets it up.
  /// <https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/paint/box_background_paint_context.cc>
  pub(crate) fn canvas(canvas: ComputedLayout, root: StitchedFragment) -> Self {
    let mut context = Self::mask(
      ComputedLayout {
        border: root.stitched.border,
        padding: root.stitched.padding,
        ..canvas
      },
      canvas.location,
    );
    let offset = canvas.location - root.layout.location;

    context.position_in(root.stitched.size);
    context.axes[0].positioning_offset = LayoutUnit::from_float_round(offset.x);
    context.axes[1].positioning_offset = LayoutUnit::from_float_round(offset.y + root.block_offset);
    context
  }

  /// The context a mask layer of the box of `layout` at `paint_offset` sees.
  pub fn mask(layout: ComputedLayout, paint_offset: Point<f32>) -> Self {
    let ComputedLayout {
      size,
      border,
      padding,
      ..
    } = layout;
    let sides = |start, end| Sides {
      start: LayoutUnit::from_float(start),
      end: LayoutUnit::from_float(end),
    };
    let axis = |offset, size, border, padding| {
      let border_box = Span {
        start: LayoutUnit::from_float_round(offset),
        size: LayoutUnit::from_float_round(size),
      };

      BoxAxis {
        border_box,
        positioning_area: border_box,
        border,
        padding,
        ..BoxAxis::default()
      }
    };
    let axes = [
      axis(
        paint_offset.x,
        size.width,
        sides(border.left, border.right),
        sides(padding.left, padding.right),
      ),
      axis(
        paint_offset.y,
        size.height,
        sides(border.top, border.bottom),
        sides(padding.top, padding.bottom),
      ),
    ];

    Self {
      paint_offset,
      axes,
      has_padding: axes.iter().any(|axis| axis.padding != Sides::default()),
      follows_border: false,
    }
  }

  /// Blink's `positioning_size_override_`.
  fn position_in(&mut self, size: Size<f32>) {
    for (axis, size) in self.axes.iter_mut().zip([size.width, size.height]) {
      axis.positioning_area = Span {
        start: LayoutUnit::ZERO,
        size: LayoutUnit::from_float_round(size),
      };
    }
  }

  /// How far `axis` of the box `area` names lies inside the border box.
  fn insets(&self, axis: &BoxAxis, area: BackgroundOrigin) -> Insets {
    match area {
      BackgroundOrigin::BorderBox => Insets::default(),
      BackgroundOrigin::ContentBox if self.has_padding => Insets::both(axis.border + axis.padding),
      _ if self.follows_border => Insets {
        exact: axis.border,
        snapped: axis.inner_border(),
      },
      _ => Insets::both(axis.border),
    }
  }

  /// How far `axis` of what a layer clipped to `clip` paints lies inside the border box, which
  /// leaves out what an opaque border covers.
  fn clip_insets(&self, axis: &BoxAxis, clip: Option<BackgroundOrigin>) -> Insets {
    match clip {
      None => Insets::default(),
      Some(BackgroundOrigin::BorderBox) if self.follows_border => {
        let [start, end] = axis.obscuring;
        let covered = |sides: Sides| Sides {
          start: if start { sides.start } else { LayoutUnit::ZERO },
          end: if end { sides.end } else { LayoutUnit::ZERO },
        };

        Insets {
          exact: covered(axis.border),
          snapped: covered(axis.inner_border()),
        }
      }
      Some(area) => self.insets(axis, area),
    }
  }
}

/// Blink's `BorderEdge::ObscuresBackground` for a present edge.
fn obscures_background(width: f32, color: AbsoluteColor, style: BorderStyle) -> bool {
  color.is_opaque()
    && match style {
      BorderStyle::Hidden | BorderStyle::Dotted | BorderStyle::Dashed => false,
      // Blink's `BorderEdge::EffectiveStyle` draws a thin double line solid.
      BorderStyle::Double => (width as i32) < 3,
      _ => true,
    }
}

/// `length` times `to / from`, at least 1px when `to` is, as Blink's `ResolveClampedWidthForRatio`
/// and `ResolveClampedHeightForRatio`.
fn scaled(length: LayoutUnit, to: LayoutUnit, from: LayoutUnit) -> LayoutUnit {
  let one = LayoutUnit::from_int(1);
  let resolved = length.mul_div(to, from);

  if to >= one {
    resolved.max(one)
  } else {
    resolved
  }
}

/// Where the tile that meets the start of the painted area starts, for tiles every `step` from
/// `offset`.
fn first_tile(offset: LayoutUnit, step: LayoutUnit) -> LayoutUnit {
  let past = offset.int_mod(step);

  if past > LayoutUnit::ZERO {
    past - step
  } else {
    past
  }
}

/// One axis of where a layer paints and of its tiles.
struct PlacedAxis {
  /// Blink's `SnappedDestRect`.
  dest: Span,
  /// The size of Blink's `UnsnappedDestRect`.
  exact_size: LayoutUnit,
  /// Where the first tile starts, zero or before the start of `dest`.
  offset: LayoutUnit,
  tile: LayoutUnit,
  spacing: LayoutUnit,
}

impl PlacedAxis {
  fn fits_one_tile(&self) -> bool {
    self.offset + self.tile >= self.exact_size
  }

  /// The phase, tile size and spacing of tiles that repeat, a tile within half a pixel of the
  /// painted size stretched to it.
  fn repeated(&self) -> [f32; 3] {
    let half = LayoutUnit::from_int(1) / 2;
    let tile = if (self.tile - self.dest.size).abs() <= half {
      self.dest.size
    } else {
      self.tile
    };

    [self.dest.start + self.offset, tile, self.spacing].map(LayoutUnit::to_float)
  }

  /// The start and end of what shows of the one tile of an image of `size` source pixels, in those
  /// pixels.
  fn source(&self, size: f32) -> [f32; 2] {
    let scale = self.tile.to_float() / size;
    let start = -self.offset.to_float() / scale;

    [start, start + self.exact_size.to_float() / scale]
  }

  /// The same as [`Self::repeated`] for that one tile, `source` stretched over the painted size.
  fn one_tile(&self, size: f32, [start, end]: [f32; 2]) -> [f32; 3] {
    let stretch = self.dest.size.to_float() / (end - start);

    [
      self.dest.start.to_float() - start * stretch,
      size * stretch,
      0.0,
    ]
  }
}

/// Blink's `SnapSourceRectIfNearIntegral`, or `None` for a source with no area.
fn snap_source_if_near_integral(source: [[f32; 2]; 2]) -> Option<[[f32; 2]; 2]> {
  let has_area = |axes: &[[f32; 2]; 2]| axes.iter().all(|[start, end]| end > start);
  let whole = source.map(|axis| axis.map(f32::round));
  let is_near = source
    .iter()
    .flatten()
    .zip(whole.iter().flatten())
    .all(|(value, whole)| (whole - value).abs() <= 1.0 / 64.0);

  if is_near && has_area(&whole) {
    Some(whole)
  } else {
    has_area(&source).then_some(source)
  }
}

/// Blink's `FillLayer`: one layer's values.
struct FillLayer {
  image: LayerImage,
  size: BackgroundSize,
  position: PositionValue,
  repeat: BackgroundRepeat,
  clip: Option<BackgroundOrigin>,
  origin: BackgroundOrigin,
}

impl FillLayer {
  /// Blink's `CalculateFillTileSize` in a positioning area of size `exact`, `snapped` to pixels.
  fn tile_size(
    &self,
    exact: [LayoutUnit; 2],
    snapped: [LayoutUnit; 2],
    sizing: &SizingContext,
  ) -> [LayoutUnit; 2] {
    let natural = self.image.natural;
    let ratio = natural
      .aspect_ratio
      .map(|ratio| [ratio.width, ratio.height].map(LayoutUnit::from_float_floor))
      .filter(|ratio| !ratio.contains(&LayoutUnit::ZERO));

    let BackgroundSize::Explicit { width, height } = &self.size else {
      let Some(ratio) = ratio else {
        return snapped;
      };
      let cover = self.size == BackgroundSize::Cover;
      let height = snapped[0].mul_div(ratio[1], ratio[0]);
      let fills_height = if cover {
        height < snapped[1]
      } else {
        height > snapped[1]
      };
      let (full, other) = if fills_height { (1, 0) } else { (0, 1) };
      let scaled = snapped[full].mul_div(ratio[other], ratio[full]);
      let mut tile = snapped;

      if scaled != snapped[other] {
        tile[other] = if cover {
          scaled.max(LayoutUnit::from_int(1))
        } else {
          LayoutUnit::from_int(scaled.round().max(1))
        };
      }
      return tile;
    };

    let area = if natural.is_none() { snapped } else { exact };
    let mut tile = [
      width.value_for(sizing, area[0]),
      height.value_for(sizing, area[1]),
    ];

    match self.auto_axes() {
      [false, false] => {}
      [true, true] => {
        let size = natural.concrete_object_size(Size {
          width: area[0].to_float(),
          height: area[1].to_float(),
        });

        tile = [size.width, size.height].map(LayoutUnit::from_float_floor);
      }
      [auto_width, _] => {
        let (auto, set) = if auto_width { (0, 1) } else { (1, 0) };

        if let Some(ratio) = ratio {
          tile[auto] = scaled(tile[set], ratio[auto], ratio[set]);
        } else if let Some(size) = [natural.width, natural.height][auto] {
          tile[auto] = LayoutUnit::from_float_floor(size);
        }
      }
    }

    tile.map(LayoutUnit::clamp_negative_to_zero)
  }

  /// Which axes of the size are `auto`, both for `cover` and `contain`.
  fn auto_axes(&self) -> [bool; 2] {
    match &self.size {
      BackgroundSize::Explicit { width, height } => {
        [width, height].map(|length| matches!(length, Length::Auto))
      }
      _ => [true, true],
    }
  }

  /// Blink's `BackgroundImageGeometry::Calculate` for a layer that is not `fixed` and a box with no
  /// `border-shape`, then the tiles `DrawTiledBackground` and `OptimizeToSingleTileDraw` draw, or
  /// `None` where nothing paints.
  fn tiling(
    &self,
    context: &BoxBackgroundPaintContext,
    sizing: &SizingContext,
  ) -> Option<ImageTiling> {
    let axes = &context.axes;
    let origins = axes
      .each_ref()
      .map(|axis| context.insets(axis, self.origin));
    let exact = [0, 1].map(|at| axes[at].positioning_area.inset(origins[at].exact).size);
    let snapped = [0, 1].map(|at| {
      axes[at]
        .positioning_area
        .inset(origins[at].snapped)
        .snapped()
        .size
    });
    let natural_tile = self.tile_size(exact, snapped, sizing);
    if natural_tile.contains(&LayoutUnit::ZERO) {
      return None;
    }

    // `round` changes the other axis only when that is `auto` and does not round itself.
    let repeat = [self.repeat.0, self.repeat.1];
    let auto = self.auto_axes();
    let mut tile = natural_tile;
    for (at, other) in [(0, 1), (1, 0)] {
      if repeat[at] == BackgroundRepeatStyle::Round && snapped[at] > LayoutUnit::ZERO {
        let count = (snapped[at] / natural_tile[at]).round().max(1);

        tile[at] = snapped[at] / count;
        if auto[other] && repeat[other] != BackgroundRepeatStyle::Round {
          tile[other] = scaled(tile[at], natural_tile[other], natural_tile[at]);
        }
      }
    }
    if tile.contains(&LayoutUnit::ZERO) {
      return None;
    }

    let positions = [&self.position.0.x, &self.position.0.y];
    let place = |at: usize| {
      let axis = &axes[at];
      let clip = context.clip_insets(axis, self.clip);
      let shift = origins[at].exact.start - clip.exact.start;
      let snapped_shift = origins[at].snapped.start - clip.snapped.start;
      // Percentages refer to the space the tile leaves before it rounds.
      let position = |area: LayoutUnit| {
        let free = area - natural_tile[at];

        match positions[at].as_length() {
          Length::Auto => &Length::Percentage(50.0),
          length => length,
        }
        .minimum_value_for(sizing, free)
          - axis.positioning_offset
      };
      let tile = tile[at];
      let count = (snapped[at] / tile).to_int();
      let mut exact_dest = axis.border_box.inset(clip.exact);
      let mut dest = axis.border_box.inset(clip.snapped).snapped();
      let mut spacing = LayoutUnit::ZERO;

      let offset = match repeat[at] {
        BackgroundRepeatStyle::Repeat => first_tile(shift + position(exact[at]), tile),
        BackgroundRepeatStyle::Round if snapped[at] == LayoutUnit::ZERO => LayoutUnit::ZERO,
        BackgroundRepeatStyle::Round => first_tile(shift + position(snapped[at]), tile),
        BackgroundRepeatStyle::Space if count > 1 => {
          spacing = (snapped[at] - count * tile) / (count - 1);
          first_tile(snapped_shift, tile + spacing)
        }
        BackgroundRepeatStyle::Space | BackgroundRepeatStyle::NoRepeat => {
          let offset = shift + position(exact[at]);

          if offset > LayoutUnit::ZERO {
            exact_dest.start += offset;
            exact_dest.size = tile;
            dest.start = LayoutUnit::from_int(exact_dest.start.round());
            dest.size = tile;
            LayoutUnit::ZERO
          } else {
            exact_dest.size = tile + offset;
            dest.size = tile + snapped_shift + position(snapped[at]);
            offset
          }
        }
      };

      PlacedAxis {
        dest: dest.intersect(axis.border_box).snapped(),
        exact_size: exact_dest.intersect(axis.border_box).size,
        offset,
        tile,
        spacing,
      }
    };
    let placed = [place(0), place(1)];
    if placed.iter().any(|axis| axis.dest.size <= LayoutUnit::ZERO) {
      return None;
    }
    let one_tile = placed.iter().all(PlacedAxis::fits_one_tile);
    let source = if one_tile && !self.image.natural.is_none() {
      let size = self.image.bitmap_size.map_or_else(
        || [0, 1].map(|at| tile[at].to_float()),
        |size| [size.width, size.height],
      );
      let source = [0, 1].map(|at| placed[at].source(size[at]));

      Some((size, snap_source_if_near_integral(source)?))
    } else {
      None
    };
    let [[x, width, column_gap], [y, height, row_gap]] = [0, 1].map(|at| {
      let axis = &placed[at];

      if let Some((size, source)) = source {
        axis.one_tile(size[at], source[at])
      } else if one_tile {
        [axis.dest.start + axis.offset, axis.tile, LayoutUnit::ZERO].map(LayoutUnit::to_float)
      } else {
        axis.repeated()
      }
    });
    let offset = context.paint_offset;
    let [columns, rows] = placed.map(|axis| axis.dest);

    Some(ImageTiling {
      dest: Rect {
        left: columns.start.to_float() - offset.x,
        top: rows.start.to_float() - offset.y,
        right: columns.end().to_float() - offset.x,
        bottom: rows.end().to_float() - offset.y,
      },
      phase: Point::new(x, y) - offset,
      tile: Size::new(width, height),
      image_size: Size::new(tile[0].to_float(), tile[1].to_float()),
      spacing: Size::new(column_gap, row_gap),
    })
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
      image: LayerImage {
        natural,
        bitmap_size: None,
      },
      size: BackgroundSizes::from_css_str(size).unwrap()[0].clone(),
      position: PositionValues::from_css_str(position).unwrap()[0].clone(),
      repeat: BackgroundRepeats::from_css_str(repeat).unwrap()[0],
      clip: Some(BackgroundOrigin::BorderBox),
      origin: BackgroundOrigin::PaddingBox,
    }
  }

  fn calculate(fill_layer: &FillLayer, size: Size<f32>) -> Option<ImageTiling> {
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
  ) -> Option<ImageTiling> {
    fill_layer.tiling(
      paint_context,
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
    let tiling = calculate_in(fill_layer, &paint_context).unwrap();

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
    let tiling = calculate(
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
    )
    .unwrap();

    assert_eq!(tiling.image_size, Size::new(78.75, 78.75));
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
    let tiling = calculate(
      &fill_layer,
      Size {
        width: 1000.0,
        height: 100.0,
      },
    );

    assert_eq!(tiling, None);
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
    let tiling = calculate(
      &fill_layer,
      Size {
        width: 100.0,
        height: 100.0,
      },
    );

    assert_eq!(tiling, None);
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

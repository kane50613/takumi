//! The drawing ops every backend draws an SVG image from.

use std::sync::Arc;

#[cfg(feature = "svg")]
use crate::resources::{cache::Allocation, image_decoder::decode_image};
#[cfg(feature = "svg-raster")]
use crate::svg::filter::SvgFilter;
use crate::{
  geometry::{PathCommand, Point, Rect},
  paint::SpreadMethod,
  path::{Stroke, StrokeDash},
  resources::{image::EncodedBitmap, image_buffer::ImageBuffer},
  style::{Affine, BlendMode, Color, ImageScalingAlgorithm, LineCap, LineJoin},
};

/// Draws an SVG's ops into pixels, which only a raster backend can.
pub trait SvgRasterizer {
  /// `ops` drawn under `transform` onto a transparent `width` by `height` premultiplied RGBA bitmap,
  /// or `None` when that bitmap cannot be allocated.
  fn rasterize(
    &self,
    ops: &[SvgOp],
    transform: Affine,
    width: u32,
    height: u32,
  ) -> Option<ImageBuffer>;
}

/// One flattened SVG drawing instruction, in SVG canvas coordinates.
#[derive(Debug, Clone)]
pub enum SvgOp {
  /// Applies an affine transform to nested ops.
  PushTransform(Affine),
  /// Clips nested ops to a path.
  PushClip {
    /// Clip outline.
    path: Vec<PathCommand>,
    /// `true` for the even-odd fill rule, `false` for nonzero.
    evenodd: bool,
    /// Conservative clip bounds in the clip's coordinate space.
    bounds: Option<Rect<f32>>,
  },
  /// Blends nested ops onto the backdrop with a blend mode.
  PushBlend {
    /// Blend mode to apply to the group.
    blend: BlendMode,
    /// Conservative bounds of the nested paint in the group's coordinate space.
    bounds: Option<Rect<f32>>,
  },
  /// Composites nested ops as one isolated group, so their blend modes stop at its backdrop.
  PushIsolation {
    /// Conservative bounds of the nested paint in the group's coordinate space.
    bounds: Option<Rect<f32>>,
  },
  /// Applies uniform opacity to nested ops as one isolated group.
  PushOpacity {
    /// Group opacity in `0..=1`.
    opacity: f32,
    /// Conservative bounds of the nested paint in the group's coordinate space.
    bounds: Option<Rect<f32>>,
  },
  /// Masks nested ops with the rendering of `ops` (an alpha or luminance soft mask).
  PushMask {
    /// Mask content, flattened recursively.
    ops: Vec<SvgOp>,
    /// `true` to mask by luminance, `false` by alpha.
    luminance: bool,
  },
  /// Filters nested ops as one layer, in the coordinate space the layer is pushed in.
  PushFilter(SvgFilters),
  /// Closes the innermost open `Push*` layer.
  Pop,
  /// Fills and/or strokes a path.
  Draw {
    /// Path outline in the current coordinate space.
    path: Vec<PathCommand>,
    /// Fill paint, if any.
    fill: Option<SvgFill>,
    /// Stroke paint, if any.
    stroke: Option<SvgStrokeStyle>,
    /// `false` for `shape-rendering: crispEdges` and `optimizeSpeed`.
    anti_alias: bool,
    /// Whether `path` outlines a `rect` without radii, which a backend fills as a rect, as Blink's
    /// `SVGShapePainter` does.
    rect: bool,
  },
  /// Draws a bitmap over `(0, 0, width, height)` in the current coordinate space.
  Image {
    /// Bitmap pixels.
    data: SvgImageData,
    /// Width in user units.
    width: f32,
    /// Height in user units.
    height: f32,
    /// How the bitmap resamples.
    rendering: ImageScalingAlgorithm,
  },
}

#[cfg(feature = "svg")]
impl SvgOp {
  /// The bytes `ops` retain, for cache budgeting.
  pub(crate) fn estimated_bytes(ops: &Vec<SvgOp>) -> usize {
    ops.allocated_bytes()
      + ops
        .iter()
        .map(|op| match op {
          Self::PushClip { path, .. } => path.allocated_bytes(),
          Self::PushMask { ops, .. } => Self::estimated_bytes(ops),
          Self::Draw {
            path, fill, stroke, ..
          } => {
            path.allocated_bytes()
              + fill.as_ref().map_or(0, |fill| fill.paint.estimated_bytes())
              + stroke.as_ref().map_or(0, |stroke| {
                stroke.paint.estimated_bytes()
                  + stroke
                    .dash
                    .as_ref()
                    .map_or(0, |(dashes, _)| dashes.allocated_bytes())
              })
          }
          Self::Image { data, .. } => match data {
            SvgImageData::Encoded(image) => size_of::<EncodedBitmap>() + image.bytes().len(),
            SvgImageData::Bitmap(buffer) => buffer.data().len(),
          },
          Self::PushFilter(filters) => filters.estimated_bytes(),
          _ => 0,
        })
        .sum::<usize>()
  }
}

#[cfg(feature = "svg")]
impl SvgOpPaint {
  /// The bytes the stops of a gradient or the ops of a pattern retain.
  fn estimated_bytes(&self) -> usize {
    match self {
      Self::Linear { gradient, .. }
      | Self::Radial { gradient, .. }
      | Self::Sweep { gradient, .. } => gradient.stops.allocated_bytes(),
      Self::Pattern { ops, .. } => SvgOp::estimated_bytes(ops),
      Self::Color(_) => 0,
    }
  }
}

/// The pixels of a bitmap inside an SVG.
#[derive(Debug, Clone)]
pub enum SvgImageData {
  /// PNG, JPEG or WebP bytes, as the SVG carries them.
  Encoded(Arc<EncodedBitmap>),
  /// Decoded pixels, for a GIF's first frame or a bitmap glyph.
  Bitmap(ImageBuffer),
}

impl SvgImageData {
  /// The decoded pixels, or `None` when the bytes do not decode.
  pub fn decode(&self) -> Option<ImageBuffer> {
    match self {
      #[cfg(feature = "svg")]
      Self::Encoded(image) => decode_image(image.bytes()).ok(),
      #[cfg(not(feature = "svg"))]
      Self::Encoded(_) => None,
      Self::Bitmap(buffer) => Some(buffer.clone()),
    }
  }
}

/// The SVG filters of one group, applied to its layer.
#[derive(Debug, Clone)]
pub struct SvgFilters(#[cfg(feature = "svg-raster")] Vec<Arc<SvgFilter>>);

#[cfg(feature = "svg")]
impl SvgFilters {
  /// The bytes the filters retain, for cache budgeting.
  fn estimated_bytes(&self) -> usize {
    #[cfg(feature = "svg-raster")]
    return self
      .0
      .iter()
      .map(|filter| size_of::<Arc<SvgFilter>>() + filter.estimated_bytes())
      .sum();
    #[cfg(not(feature = "svg-raster"))]
    0
  }
}

#[cfg(feature = "svg-raster")]
impl SvgFilters {
  pub(crate) fn new(filters: Vec<Arc<SvgFilter>>) -> Self {
    Self(filters)
  }

  /// The union of the filter regions in the group's coordinate space.
  pub fn region(&self) -> Option<Rect<f32>> {
    self
      .0
      .iter()
      .map(|filter| filter.region)
      .reduce(|union, region| union.union(&region))
      .and_then(|region| Rect::from_ltrb(region.left, region.top, region.right, region.bottom))
  }

  /// The filters, in the order they apply.
  pub fn filters(&self) -> &[Arc<SvgFilter>] {
    &self.0
  }
}

/// Fill style for [`SvgOp::Draw`].
#[derive(Debug, Clone)]
pub struct SvgFill {
  /// Fill paint.
  pub paint: SvgOpPaint,
  /// Fill opacity in `0..=1`.
  pub opacity: f32,
  /// `true` for the even-odd fill rule, `false` for nonzero.
  pub evenodd: bool,
}

/// Stroke style for [`SvgOp::Draw`].
#[derive(Debug, Clone)]
pub struct SvgStrokeStyle {
  /// Stroke paint.
  pub paint: SvgOpPaint,
  /// Stroke opacity in `0..=1`.
  pub opacity: f32,
  /// Stroke width in user units.
  pub width: f32,
  /// Miter limit.
  pub miter_limit: f32,
  /// Line cap.
  pub cap: LineCap,
  /// Line join.
  pub join: LineJoin,
  /// Dash pattern as `(array, offset)`.
  pub dash: Option<(Vec<f32>, f32)>,
}

/// The outline an SVG stroke draws, dashes included.
impl From<&SvgStrokeStyle> for Stroke {
  fn from(style: &SvgStrokeStyle) -> Self {
    Stroke {
      width: style.width,
      miter_limit: style.miter_limit,
      line_cap: style.cap,
      line_join: style.join,
      dash: style
        .dash
        .as_ref()
        .and_then(|(array, offset)| StrokeDash::new(array.clone(), *offset)),
    }
  }
}

/// Paint for fills and strokes.
#[derive(Debug, Clone)]
pub enum SvgOpPaint {
  /// Opaque sRGB color.
  Color(Color),
  /// Linear gradient from `start` to `end` in user space.
  Linear {
    /// Gradient line start.
    start: Point<f32>,
    /// Gradient line end.
    end: Point<f32>,
    /// Shared gradient parameters.
    gradient: SvgGradient,
  },
  /// Radial gradient with a focal circle.
  Radial {
    /// Center.
    center: Point<f32>,
    /// Radius.
    radius: f32,
    /// Focal point.
    focal: Point<f32>,
    /// Focal radius.
    focal_radius: f32,
    /// Shared gradient parameters.
    gradient: SvgGradient,
  },
  /// Sweep (conic) gradient around `center`, from `start_angle` to `end_angle` in degrees
  /// clockwise from the positive x-axis.
  Sweep {
    /// Center.
    center: Point<f32>,
    /// Start angle in degrees.
    start_angle: f32,
    /// End angle in degrees.
    end_angle: f32,
    /// Shared gradient parameters.
    gradient: SvgGradient,
  },
  /// Tiling pattern: `ops` draw one `width` x `height` tile placed by `transform`.
  Pattern {
    /// Tile content, flattened recursively.
    ops: Vec<SvgOp>,
    /// Pattern space transform.
    transform: Affine,
    /// Tile width.
    width: f32,
    /// Tile height.
    height: f32,
  },
}

/// Parameters shared by both gradient kinds.
#[derive(Debug, Clone)]
pub struct SvgGradient {
  /// Extra gradient transform.
  pub transform: Affine,
  /// How the gradient extends past its bounds.
  pub spread: SpreadMethod,
  /// Color stops, offsets ascending in `0..=1`.
  pub stops: Vec<SvgGradientStop>,
}

/// One gradient color stop.
#[derive(Debug, Clone)]
pub struct SvgGradientStop {
  /// Offset in `0..=1`.
  pub offset: f32,
  /// Opaque sRGB color.
  pub color: Color,
  /// Stop opacity in `0..=1`.
  pub opacity: f32,
}

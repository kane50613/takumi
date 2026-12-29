//! Paints that can be used for filling and stroking text or paths.

use std::sync::Arc;

use pdf_writer::types::{LineCapStyle, LineJoinStyle};
use takumi_core::{
  paint::SpreadMethod,
  path::Stroke as PathStroke,
  style::{Affine, FillRule, LineCap, LineJoin},
};

use crate::writer::{
  graphics::color::{Color, luma, rgb},
  num::NormalizedF32,
  stream::Stream,
};

/// A linear gradient.
#[derive(Debug, Clone)]
pub struct LinearGradient {
  /// The x coordinate of the first point.
  pub x1: f32,
  /// The y coordinate of the first point.
  pub y1: f32,
  /// The x coordinate of the second point.
  pub x2: f32,
  /// The y coordinate of the second point.
  pub y2: f32,
  /// A transform that should be applied to the linear gradient.
  pub transform: Affine,
  /// The spread method of the linear gradient.
  pub spread_method: SpreadMethod,
  /// The color stops of the linear gradient.
  ///
  /// Note that all stops need to be in the same color space.
  pub stops: Vec<Stop>,
}

/// A radial gradient.
#[derive(Debug, Clone)]
pub struct RadialGradient {
  /// The x coordinate of the start circle.
  pub fx: f32,
  /// The y coordinate of the start circle.
  pub fy: f32,
  /// The radius of the start circle.
  pub fr: f32,
  /// The x coordinate of the end circle.
  pub cx: f32,
  /// The y coordinate of the end circle.
  pub cy: f32,
  /// The radius of the end circle.
  pub cr: f32,
  /// A transform that should be applied to the radial gradient.
  pub transform: Affine,

  /// The color stops of the radial gradient.
  ///
  /// Note that all stops need to be in the same color space.
  pub stops: Vec<Stop>,
}

/// A sweep gradient.
///
/// Angles start from the right and go counter-clockwise with increasing values.
#[derive(Debug, Clone)]
pub struct SweepGradient {
  /// The x coordinate of the center.
  pub cx: f32,
  /// The y coordinate of the center.
  pub cy: f32,
  /// The start angle.
  pub start_angle: f32,
  /// The end angle.
  pub end_angle: f32,
  /// A transform that should be applied to the sweep gradient.
  pub transform: Affine,
  /// The spread method of the sweep gradient.
  pub spread_method: SpreadMethod,
  /// The color stops of the sweep gradient.
  ///
  /// Note that all stops need to be in the same color space.
  pub stops: Vec<Stop>,
}

/// A pattern.
///
/// IMPORTANT: Note that you must only use a mask in the document that you created it with!
/// If you use it in a different document, you will end up with an invalid PDF file.
#[derive(Debug)]
pub struct Pattern {
  /// The stream of the pattern.
  pub stream: Stream,
  /// A transform that should be applied to the pattern.
  pub transform: Affine,
  /// The width of the pattern.
  pub width: f32,
  /// The height of the pattern.
  pub height: f32,
}

#[derive(Debug, Clone)]
pub enum Paint {
  Color(Color),
  LinearGradient(LinearGradient),
  RadialGradient(RadialGradient),
  SweepGradient(SweepGradient),
  Pattern(Arc<Pattern>),
}

impl Paint {
  pub(crate) fn as_rgb(&self) -> Option<rgb::Color> {
    match self {
      Paint::Color(c) => Some(c.as_rgb()),
      _ => None,
    }
  }
}

impl From<rgb::Color> for Paint {
  fn from(value: rgb::Color) -> Self {
    Paint::Color(value.into())
  }
}

impl From<luma::Color> for Paint {
  fn from(value: luma::Color) -> Self {
    Paint::Color(value.into())
  }
}

impl From<Color> for Paint {
  fn from(value: Color) -> Self {
    Paint::Color(value)
  }
}

impl From<LinearGradient> for Paint {
  fn from(value: LinearGradient) -> Self {
    Paint::LinearGradient(value)
  }
}

impl From<RadialGradient> for Paint {
  fn from(value: RadialGradient) -> Self {
    Paint::RadialGradient(value)
  }
}

impl From<SweepGradient> for Paint {
  fn from(value: SweepGradient) -> Self {
    Paint::SweepGradient(value)
  }
}

impl From<Pattern> for Paint {
  fn from(value: Pattern) -> Self {
    Paint::Pattern(Arc::new(value))
  }
}

/// A color stop in a gradient.
#[derive(Debug, Hash, Eq, PartialEq, Clone, Copy)]
pub struct Stop {
  /// The normalized offset of the stop.
  pub offset: NormalizedF32,
  /// The color of the stop.
  pub color: Color,
  /// The opacity of the stop.
  pub opacity: NormalizedF32,
}

/// The PDF line cap a stroke's cap writes as.
pub(crate) fn line_cap_style(cap: LineCap) -> LineCapStyle {
  match cap {
    LineCap::Butt => LineCapStyle::ButtCap,
    LineCap::Round => LineCapStyle::RoundCap,
    LineCap::Square => LineCapStyle::ProjectingSquareCap,
  }
}

/// The PDF line join a stroke's join writes as.
pub(crate) fn line_join_style(join: LineJoin) -> LineJoinStyle {
  match join {
    LineJoin::Miter => LineJoinStyle::MiterJoin,
    LineJoin::Round => LineJoinStyle::RoundJoin,
    LineJoin::Bevel => LineJoinStyle::BevelJoin,
  }
}

/// The miter limit PDF assumes when a content stream sets none.
pub(crate) const PDF_MITER_LIMIT: f32 = 10.0;

/// A stroke: its paint and opacity, and the outline it draws.
#[derive(Debug, Clone)]
pub struct Stroke {
  /// The paint of the stroke.
  pub paint: Paint,
  /// The opacity of the stroke.
  pub opacity: NormalizedF32,
  /// The width, caps, joins, miter limit, and dashes.
  pub outline: PathStroke,
}

impl Stroke {
  /// A solid stroke of `width` with PDF's default miter limit.
  pub(crate) fn solid(paint: Paint, opacity: NormalizedF32, width: f32) -> Self {
    Self {
      paint,
      opacity,
      outline: PathStroke {
        width,
        miter_limit: PDF_MITER_LIMIT,
        ..PathStroke::default()
      },
    }
  }
}

/// A fill.
#[derive(Debug, Clone)]
pub struct Fill {
  /// The paint of the fill.
  pub paint: Paint,
  /// The opacity of the fill.
  pub opacity: NormalizedF32,
  /// The fill rule that should be used when applying the fill.
  pub rule: FillRule,
}

impl Default for Fill {
  fn default() -> Self {
    Fill {
      paint: luma::Color::black().into(),
      opacity: NormalizedF32::ONE,
      rule: FillRule::default(),
    }
  }
}

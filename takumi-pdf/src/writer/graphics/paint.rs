//! Paints that can be used for filling and stroking text or paths.

use std::sync::Arc;

use pdf_writer::types::{LineCapStyle, LineJoinStyle};
use takumi_core::{
  geometry::Point,
  paint::SpreadMethod,
  path::Stroke as PathStroke,
  style::{Affine, FillRule, LineCap, LineJoin},
};

use crate::writer::{graphics::color::Color, num::NormalizedF32, stream::Stream};

/// A gradient, with its line and stops in the space `transform` maps from.
#[derive(Debug, Clone)]
pub struct Gradient {
  /// Where the stops lie.
  pub line: GradientLine,
  /// What goes on past the ends of the line. A radial gradient always pads.
  pub spread: SpreadMethod,
  /// From the space of the line to that of the paint.
  pub transform: Affine,
  /// The colors along the line.
  pub stops: Vec<Stop>,
}

/// Where the stops of a [`Gradient`] lie.
#[derive(Debug, Clone, Copy)]
pub enum GradientLine {
  /// Along a line.
  Linear {
    /// Where the first stop lies.
    start: Point<f32>,
    /// Where the last stop lies.
    end: Point<f32>,
  },
  /// From one circle to another.
  Radial {
    /// The center of the first circle.
    focal: Point<f32>,
    /// The radius of the first circle.
    focal_radius: f32,
    /// The center of the last circle.
    center: Point<f32>,
    /// The radius of the last circle.
    radius: f32,
  },
  /// Around a point, counter-clockwise from the right.
  Sweep {
    /// The point.
    center: Point<f32>,
    /// The degrees of the first and the last stop.
    angles: [f32; 2],
  },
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

/// What a fill or a stroke is drawn in.
#[derive(Debug, Clone)]
pub enum Paint {
  /// One color.
  Color(Color),
  /// A gradient.
  Gradient(Gradient),
  /// A tile that repeats.
  Pattern(Arc<Pattern>),
}

impl Paint {
  pub(crate) fn as_color(&self) -> Option<Color> {
    match self {
      Self::Color(color) => Some(*color),
      Self::Gradient(_) | Self::Pattern(_) => None,
    }
  }

  /// Whether the stops of a gradient let through what is below.
  pub(crate) fn has_opacity(&self) -> bool {
    matches!(self, Self::Gradient(gradient) if gradient.has_opacity())
  }
}

impl Gradient {
  pub(crate) fn has_opacity(&self) -> bool {
    self
      .stops
      .iter()
      .any(|stop| stop.opacity != NormalizedF32::ONE)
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

impl Stop {
  /// The same color at `offset`.
  pub(crate) fn at(self, offset: NormalizedF32) -> Self {
    Self { offset, ..self }
  }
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
      paint: Paint::Color(Color::default()),
      opacity: NormalizedF32::ONE,
      rule: FillRule::default(),
    }
  }
}

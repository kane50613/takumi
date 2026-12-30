//! A CSS gradient resolved over one tile, which every output reads.

use smallvec::SmallVec;

use crate::{
  geometry::{Point, Size},
  style::{
    AbsoluteColor, BackgroundImage, Color, ColorInterpolationMethod, ColorSpace,
    ResolvedGradientItem, SizingContext,
  },
};

/// How a gradient continues past its ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpreadMethod {
  /// The end colors fill what lies past them.
  Pad,
  /// The gradient runs back and forth.
  Reflect,
  /// The gradient starts again.
  Repeat,
}

/// What a gradient's stops run along, in pixels of its tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientLine {
  /// From `start` to `end`.
  Linear {
    /// Where the line starts.
    start: Point<f32>,
    /// Where the line ends.
    end: Point<f32>,
  },
  /// From `center` out to an ellipse.
  Radial {
    /// The center of the ellipse.
    center: Point<f32>,
    /// Its horizontal and vertical radius.
    radii: Size<f32>,
  },
  /// Once clockwise around `center`.
  Conic {
    /// The center of the turn.
    center: Point<f32>,
    /// Where the turn starts, in degrees clockwise from the top.
    from: f32,
  },
}

/// A color on a gradient line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorStop {
  /// The place as a fraction of the line.
  pub offset: f32,
  /// The unpremultiplied color.
  pub color: Color,
}

/// Stops whose unpremultiplied sRGB colors mix evenly between neighbours, from 0 to 1 over a part of
/// the gradient line.
#[derive(Debug, Clone, PartialEq)]
pub struct EvenStops {
  /// Where the stops start, as a fraction of the gradient line.
  pub start: f32,
  /// Where they end.
  pub end: f32,
  /// Whether they repeat past the ends.
  pub spread: SpreadMethod,
  /// The stops in order.
  pub stops: Vec<ColorStop>,
}

/// A CSS gradient with its line in pixels and its stops placed.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedGradient {
  /// What the stops run along.
  pub line: GradientLine,
  /// Whether the stops repeat.
  pub repeating: bool,
  /// How colors mix between stops.
  pub interpolation: ColorInterpolationMethod,
  /// Offsets as fractions of the line, which may leave 0 to 1, with unpremultiplied sRGB colors.
  pub stops: SmallVec<[(f32, [f32; 4]); 4]>,
}

impl ResolvedGradient {
  /// The gradient `image` paints over a tile of `size`, none for any other image.
  pub fn new(
    image: &BackgroundImage,
    size: Size<f32>,
    sizing: &SizingContext,
    current_color: AbsoluteColor,
  ) -> Option<Self> {
    let (line, repeating, interpolation, stops) = match image {
      BackgroundImage::Linear(gradient) => {
        let (start, end) = gradient.end_points(size.width, size.height);

        (
          GradientLine::Linear { start, end },
          gradient.repeating,
          gradient.interpolation,
          &gradient.stops,
        )
      }
      BackgroundImage::Radial(gradient) => {
        let (center, radii) = gradient.ellipse(size, sizing);

        (
          GradientLine::Radial { center, radii },
          gradient.repeating,
          gradient.interpolation,
          &gradient.stops,
        )
      }
      BackgroundImage::Conic(gradient) => {
        let (x, y) = gradient.resolve_center(size.width, size.height, sizing);

        (
          GradientLine::Conic {
            center: Point::new(x, y),
            from: gradient.from_angle.normalized(),
          },
          gradient.repeating,
          gradient.interpolation,
          &gradient.stops,
        )
      }
      BackgroundImage::Url(_) | BackgroundImage::None => return None,
    };
    let items = ResolvedGradientItem::resolve(stops, line.length(), sizing, current_color);
    let mut stops = ResolvedGradientItem::replace_hints(&items, interpolation);

    // A radius cannot be negative, so stops before the center move onto it.
    if matches!(line, GradientLine::Radial { .. }) && !repeating {
      ResolvedGradientItem::clamp_negative_offsets(&mut stops, interpolation);
    }

    (!stops.is_empty()).then_some(Self {
      line,
      repeating,
      interpolation,
      stops,
    })
  }

  /// The first and last offset of a period, none where the stops do not repeat or coincide.
  fn period(&self) -> Option<(f32, f32)> {
    let (first, last) = (self.stops.first()?.0, self.stops.last()?.0);

    (self.repeating && last - first > 1e-6).then_some((first, last))
  }

  /// The color at `offset` along the line.
  pub fn color_at(&self, offset: f32) -> Color {
    let offset = match self.period() {
      Some((first, last)) => first + (offset - first).rem_euclid(last - first),
      // Coincident repeating stops paint the last color, as Blink's `NormalizeAndAddStops` has it.
      None if self.repeating => f32::INFINITY,
      None => offset,
    };
    let after = self.stops.partition_point(|stop| stop.0 <= offset);
    let color = match (after.checked_sub(1), self.stops.get(after)) {
      (Some(before), Some(&(end, to))) => {
        let (start, from) = self.stops[before];

        self.mix(from, to, (offset - start) / (end - start))
      }
      (Some(before), None) => self.stops[before].1,
      (None, _) => self.stops[0].1,
    };

    Color::from_color4f(color)
  }

  fn mix(&self, from: [f32; 4], to: [f32; 4], weight: f32) -> [f32; 4] {
    if from == to {
      return from;
    }

    self.interpolation.mix(from, to, weight)
  }

  /// The stops for a format that repeats a gradient itself, each period once. A radial gradient
  /// starts at its center, since a radius cannot be negative.
  pub fn even_stops(&self) -> EvenStops {
    let (start, end, spread) = match (self.period(), self.line) {
      (Some((first, last)), GradientLine::Radial { .. }) => {
        (0.0, last - first, SpreadMethod::Repeat)
      }
      (Some((first, last)), _) => (first, last, SpreadMethod::Repeat),
      (None, _) => (0.0, 1.0, SpreadMethod::Pad),
    };

    EvenStops {
      start,
      end,
      spread,
      stops: self.stops_between(start, end),
    }
  }

  /// The stops from `start` to `end` of the line as fractions of that part, with every period in
  /// it written out.
  pub fn stops_between(&self, start: f32, end: f32) -> Vec<ColorStop> {
    // Periods past these limits are too narrow to see apart.
    const MAX_PERIODS: f32 = 512.0;
    const MAX_STOPS: usize = 1 << 16;

    if self.repeating && self.period().is_none() {
      return vec![ColorStop {
        offset: 0.0,
        color: self.color_at(0.0),
      }];
    }

    let stops = self.evened();
    let mut part: Vec<ColorStop> = Vec::new();

    match self.period() {
      Some((first, last)) => {
        let length = last - first;
        let skipped = ((start - first) / length).floor();
        let count = ((end - first) / length).ceil() - skipped;
        let most = MAX_PERIODS.min((MAX_STOPS / stops.len()) as f32).max(1.0);
        // Too many periods stretch to reach the end.
        let stretch = (count / most).max(1.0);

        for period in 0..count.clamp(1.0, most) as usize {
          let base = first + (skipped + period as f32 * stretch) * length;

          part.extend(stops.iter().map(|stop| ColorStop {
            offset: base + (stop.offset - first) * stretch,
            ..*stop
          }));
        }
      }
      None => part.extend(&stops),
    }

    // What lies past the ends is cut there.
    let [before, after] = [start, end].map(|offset| ColorStop {
      offset,
      color: self.color_at(offset),
    });
    let starts_before = part.first().is_some_and(|stop| stop.offset < start);
    let ends_after = part.last().is_some_and(|stop| stop.offset > end);

    part.retain(|stop| (start..=end).contains(&stop.offset));
    if starts_before && part.first().is_none_or(|stop| stop.offset > start) {
      part.insert(0, before);
    }
    if ends_after && part.last().is_none_or(|stop| stop.offset < end) {
      part.push(after);
    }
    for stop in &mut part {
      stop.offset = (stop.offset - start) / (end - start);
    }

    part
  }

  /// The stops with others between them wherever an even mix of two colors would miss.
  fn evened(&self) -> Vec<ColorStop> {
    let mut evened: Vec<ColorStop> = Vec::with_capacity(self.stops.len());
    let mut push = |offset: f32, color: [f32; 4]| {
      let stop = ColorStop {
        offset,
        color: Color::from_color4f(color),
      };

      if evened.last() != Some(&stop) {
        evened.push(stop);
      }
    };

    if let [(offset, color)] = *self.stops {
      push(offset, color);
    }
    for pair in self.stops.windows(2) {
      let ((start, from), (end, to)) = (pair[0], pair[1]);

      if end <= start {
        push(start, from);
        push(end, to);
        continue;
      }

      // Colors mix premultiplied, so a transparent end has the color its neighbour fades to.
      let from = self.beside(from, to, 0.0);
      let to = self.beside(to, from, 1.0);

      push(start, from);
      if from != to {
        // A mix in another space can bend both ways, so it starts in quarters.
        let quarters = if self.interpolation.color_space() == ColorSpace::Srgb {
          1
        } else {
          4
        };
        let at = |weight: f32| match weight {
          0.0 => from,
          1.0 => to,
          _ => self.mix(from, to, weight),
        };

        for quarter in 0..quarters {
          let [low, high] = [quarter, quarter + 1].map(|step| step as f32 / quarters as f32);

          bend(&at, [low, high], 6, &mut |weight, color| {
            push(start + (end - start) * weight, color);
          });
        }
      }
      push(end, to);
    }

    evened
  }

  /// `color` at `weight` in the mix with `other`, with the color it fades to where it is
  /// transparent.
  fn beside(&self, color: [f32; 4], other: [f32; 4], weight: f32) -> [f32; 4] {
    if color[3] != 0.0 || other[3] == 0.0 {
      return color;
    }

    let near = if weight == 0.0 {
      self.mix(color, other, 1.0 / 256.0)
    } else {
      self.mix(other, color, 255.0 / 256.0)
    };

    [near[0], near[1], near[2], 0.0]
  }
}

/// Hands `push` the stops inside `span` and at its end, short of the last, that bring an even mix
/// within one and a half steps of 255 of `at`.
fn bend(
  at: &impl Fn(f32) -> [f32; 4],
  [start, end]: [f32; 2],
  depth: u32,
  push: &mut impl FnMut(f32, [f32; 4]),
) {
  let middle = (start + end) * 0.5;
  let (low, exact, high) = (at(start), at(middle), at(end));
  let straight = (0..4).all(|channel| {
    ((low[channel] + high[channel]) * 0.5 - exact[channel]).abs() * exact[3] <= 1.5 / 255.0
  });

  if depth > 0 && !straight {
    bend(at, [start, middle], depth - 1, push);
    bend(at, [middle, end], depth - 1, push);
  } else if end < 1.0 {
    push(end, high);
  }
}

impl GradientLine {
  /// The length percentages and pixels of stops measure, a full turn in degrees for a conic
  /// gradient.
  pub fn length(&self) -> f32 {
    match self {
      Self::Linear { start, end } => start.distance(*end),
      Self::Radial { radii, .. } if radii.height == 0.0 => 0.0,
      Self::Radial { radii, .. } => radii.width,
      Self::Conic { .. } => 360.0,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{style::FromCssStr, viewport::Viewport};

  fn resolved(css: &str, size: Size<f32>) -> ResolvedGradient {
    let image = BackgroundImage::from_css_str(css).unwrap_or_else(|_| panic!("{css}"));
    let sizing = SizingContext::builder()
      .viewport(Viewport::new((100, 100)))
      .build();

    ResolvedGradient::new(&image, size, &sizing, Color::black().into())
      .unwrap_or_else(|| panic!("{css} has no stops"))
  }

  fn stops(css: &str) -> Vec<(f32, [u8; 4])> {
    resolved(css, Size::new(100.0, 100.0))
      .even_stops()
      .stops
      .into_iter()
      .map(|stop| (stop.offset, stop.color.0))
      .collect()
  }

  #[test]
  fn an_opaque_srgb_gradient_keeps_its_own_stops() {
    assert_eq!(
      stops("linear-gradient(to right, red, lime 25%, blue)"),
      [
        (0.0, [255, 0, 0, 255]),
        (0.25, [0, 255, 0, 255]),
        (1.0, [0, 0, 255, 255])
      ]
    );
  }

  #[test]
  fn a_transparent_stop_has_the_colors_on_both_sides() {
    assert_eq!(
      stops("linear-gradient(red, transparent 50%, blue)"),
      [
        (0.0, [255, 0, 0, 255]),
        (0.5, [255, 0, 0, 0]),
        (0.5, [0, 0, 255, 0]),
        (1.0, [0, 0, 255, 255])
      ]
    );
  }

  /// An even mix of the stops stays near the color itself, in every space and across alpha.
  #[test]
  fn the_stops_follow_the_curve_of_the_mix() {
    for css in [
      "linear-gradient(in oklab, red, blue)",
      "linear-gradient(in hsl longer hue, red, lime)",
      "linear-gradient(rgb(255 0 0 / 0.1), blue)",
      "repeating-linear-gradient(in oklch, red 10px, blue 35px)",
    ] {
      let gradient = resolved(css, Size::new(100.0, 100.0));
      let stops = gradient.stops_between(0.0, 1.0);

      for step in 0..500 {
        let offset = (step as f32 + 0.5) / 500.0;
        let after = stops.partition_point(|stop| stop.offset <= offset);
        let (from, to) = (
          stops[after.saturating_sub(1)],
          stops[after.min(stops.len() - 1)],
        );
        let weight = if to.offset > from.offset {
          (offset - from.offset) / (to.offset - from.offset)
        } else {
          0.0
        };
        let exact = gradient.color_at(offset).0;

        for channel in 0..4 {
          let mixed = f32::from(from.color.0[channel]) * (1.0 - weight)
            + f32::from(to.color.0[channel]) * weight;
          let seen = (mixed - f32::from(exact[channel])).abs()
            * if channel < 3 {
              f32::from(exact[3]) / 255.0
            } else {
              1.0
            };

          assert!(seen <= 3.0, "{css} at {offset}: {seen}");
        }
      }
    }
  }

  #[test]
  fn periods_cover_the_line_within_the_stop_limit() {
    let narrow = resolved(
      "repeating-radial-gradient(circle 100px, red 0, blue 0.01px)",
      Size::new(100.0, 100.0),
    );
    let stops = narrow.stops_between(0.0, 1.0);

    assert!(stops.len() <= 1026);
    assert!(stops.last().is_some_and(|stop| stop.offset > 0.99));
  }

  #[test]
  fn a_radial_gradient_measures_pixels_along_its_horizontal_radius() {
    let tall = resolved(
      "radial-gradient(50px 100px, red 25px, blue)",
      Size::new(100.0, 200.0),
    );

    assert_eq!(tall.stops[0].0, 0.5);
  }
}

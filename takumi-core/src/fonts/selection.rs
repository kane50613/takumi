//! What a style asks of a family's faces, what a face can give, and how far apart the two are, by
//! [CSS Fonts 4 §5.2](https://drafts.csswg.org/css-fonts-4/#font-style-matching).

use std::hash::{Hash, Hasher};

use harfrust::font::Variation;

use super::settings_list::SettingsList;

/// The weight from which a face counts as bold, Blink's `kBoldThreshold`.
pub(crate) const BOLD: f32 = 600.0;
/// The slope of `italic` in degrees, Blink's `kItalicSlopeValue`.
pub(crate) const ITALIC: f32 = 14.0;

/// The steps a degree, percent, or unit of weight splits into.
const STEPS: f32 = 4.0;

/// `value` rounded toward zero to a quarter, as Blink's `FontSelectionValue` keeps it.
fn quarters(value: f32) -> f32 {
  f32::from((value * STEPS) as i16) / STEPS
}

/// The values a face covers on one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Range {
  pub(crate) minimum: f32,
  pub(crate) maximum: f32,
}

impl Range {
  /// From one bound to the other, in either order.
  pub(crate) fn new(from: f32, to: f32) -> Self {
    let (from, to) = (quarters(from), quarters(to));

    Self {
      minimum: from.min(to),
      maximum: from.max(to),
    }
  }

  pub(crate) fn single(value: f32) -> Self {
    Self::new(value, value)
  }

  pub(crate) fn clamp(self, value: f32) -> f32 {
    value.max(self.minimum).min(self.maximum)
  }

  /// This range widened to hold `other`.
  pub(crate) fn union(self, other: Self) -> Self {
    Self {
      minimum: self.minimum.min(other.minimum),
      maximum: self.maximum.max(other.maximum),
    }
  }

  /// The pass that reaches this range from `value`, and the gap between them in quarters. The
  /// first pass looks up or down as far as `limit`, the second the other way, and the third past
  /// `limit`.
  fn distance(self, value: f32, up_first: bool, limit: Option<f32>) -> (u8, u32) {
    let (is_up, gap) = if self.minimum > value {
      (true, self.minimum - value)
    } else if self.maximum < value {
      (false, value - self.maximum)
    } else {
      return (0, 0);
    };
    let pass = if is_up != up_first {
      1
    } else if limit.is_none_or(|limit| gap <= (limit - value).abs()) {
      0
    } else {
      2
    };

    (pass, (gap * STEPS) as u32)
  }
}

/// The widths, slopes, and weights a face covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Capabilities {
  pub(crate) width: Range,
  pub(crate) slope: Range,
  pub(crate) weight: Range,
}

impl Capabilities {
  /// The bounds of each range, alike for equal capabilities.
  pub(crate) fn to_bits(self) -> [u32; 6] {
    let Self {
      width,
      slope,
      weight,
    } = self;

    [
      width.minimum,
      width.maximum,
      slope.minimum,
      slope.maximum,
      weight.minimum,
      weight.maximum,
    ]
    .map(f32::to_bits)
  }

  /// What a face without descriptors covers before its data loads.
  pub(crate) const NORMAL: Self = Self {
    width: Range {
      minimum: 100.0,
      maximum: 100.0,
    },
    slope: Range {
      minimum: 0.0,
      maximum: 0.0,
    },
    weight: Range {
      minimum: 400.0,
      maximum: 400.0,
    },
  };
}

/// What font matching reads of a style, apart from the families.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FontSelection {
  weight: f32,
  width: f32,
  slope: f32,
  /// Whether `font-style` is the `italic` keyword.
  pub(crate) is_italic_keyword: bool,
  pub(crate) synthetic_bold_allowed: bool,
  pub(crate) synthetic_italic_allowed: bool,
  /// The size an automatic `opsz` takes, none when `font-optical-sizing` turns it off.
  pub(crate) optical_size: Option<f32>,
  /// `font-variation-settings`.
  pub(crate) variation_settings: SettingsList<Variation>,
}

impl FontSelection {
  /// A request that allows synthesis and sets no axis of its own.
  pub(crate) fn new(weight: f32, width: f32, slope: f32) -> Self {
    Self {
      weight: quarters(weight),
      width: quarters(width),
      slope: quarters(slope),
      is_italic_keyword: false,
      synthetic_bold_allowed: true,
      synthetic_italic_allowed: true,
      optical_size: None,
      variation_settings: SettingsList::default(),
    }
  }

  pub(crate) fn weight(&self) -> f32 {
    self.weight
  }

  pub(crate) fn width(&self) -> f32 {
    self.width
  }

  pub(crate) fn slope(&self) -> f32 {
    self.slope
  }

  /// How far `face` is from the request, by width, then slope, then weight, the nearest least.
  pub(crate) fn distance(&self, face: &Capabilities) -> [(u8, u32); 3] {
    let Self {
      weight,
      width,
      slope,
      ..
    } = *self;
    let is_shallow = slope.abs() < ITALIC;

    [
      face.width.distance(width, width > 100.0, None),
      face.slope.distance(
        slope,
        slope >= ITALIC || (is_shallow && slope < 0.0),
        is_shallow.then_some(0.0),
      ),
      face.weight.distance(
        weight,
        weight >= 400.0,
        (400.0..=500.0).contains(&weight).then_some(500.0),
      ),
    ]
  }

  pub(crate) fn request(&self) -> [u32; 3] {
    [self.weight, self.width, self.slope].map(f32::to_bits)
  }

  /// Feeds `hasher` the request, which tells most selections apart.
  pub(crate) fn hash_request(&self, hasher: &mut impl Hasher) {
    self.request().hash(hasher);
    self.variation_settings.hash(hasher);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn face(width: f32, slope: f32, weight: f32) -> Capabilities {
    Capabilities {
      width: Range::single(width),
      slope: Range::single(slope),
      weight: Range::single(weight),
    }
  }

  /// The position of the face nearest to `selection`.
  fn best(faces: &[Capabilities], selection: &FontSelection) -> usize {
    (0..faces.len())
      .min_by_key(|&index| selection.distance(&faces[index]))
      .unwrap()
  }

  /// The weight of `weights` a request for `weight` takes.
  fn nearest_weight(weights: &[f32], weight: f32) -> f32 {
    let faces: Vec<_> = weights.iter().map(|&each| face(100.0, 0.0, each)).collect();

    weights[best(&faces, &FontSelection::new(weight, 100.0, 0.0))]
  }

  /// The slope of `slopes` a request for `slope` takes.
  fn nearest_slope(slopes: &[f32], slope: f32) -> f32 {
    let faces: Vec<_> = slopes
      .iter()
      .map(|&each| face(100.0, each, 400.0))
      .collect();

    slopes[best(&faces, &FontSelection::new(400.0, 100.0, slope))]
  }

  #[test]
  fn weights_search_up_to_500_then_down_then_up() {
    assert_eq!(nearest_weight(&[300.0, 500.0, 600.0], 400.0), 500.0);
    assert_eq!(nearest_weight(&[300.0, 600.0], 450.0), 300.0);
    assert_eq!(nearest_weight(&[600.0, 900.0], 450.0), 600.0);
    assert_eq!(nearest_weight(&[200.0, 400.0], 300.0), 200.0);
    assert_eq!(nearest_weight(&[400.0, 800.0], 600.0), 800.0);
    assert_eq!(nearest_weight(&[400.0, 800.0], 900.0), 800.0);
    assert_eq!(nearest_weight(&[400.0, 501.0], 500.0), 400.0);
  }

  #[test]
  fn slopes_search_their_own_sign_first() {
    assert_eq!(nearest_slope(&[0.0, 8.0, 20.0], ITALIC), 20.0);
    assert_eq!(nearest_slope(&[0.0, 8.0], ITALIC), 8.0);
    assert_eq!(nearest_slope(&[-10.0, 10.0], 0.0), 10.0);
    assert_eq!(nearest_slope(&[0.0, 12.0], 10.0), 0.0);
    assert_eq!(nearest_slope(&[-1.0, 40.0], 10.0), 40.0);
    assert_eq!(nearest_slope(&[1.0, -40.0], -10.0), -40.0);
    assert_eq!(nearest_slope(&[0.0, -40.0], -10.0), 0.0);
    assert_eq!(nearest_slope(&[0.0, -40.0], -20.0), -40.0);
  }

  #[test]
  fn width_outranks_slope_and_weight() {
    let faces = [face(75.0, 14.0, 700.0), face(125.0, 0.0, 400.0)];

    assert_eq!(best(&faces, &FontSelection::new(400.0, 125.0, 0.0)), 1);
    assert_eq!(best(&faces, &FontSelection::new(400.0, 75.0, 0.0)), 0);
    assert_eq!(best(&faces, &FontSelection::new(400.0, 100.0, 0.0)), 0);
    assert_eq!(best(&faces, &FontSelection::new(400.0, 101.0, 0.0)), 1);
  }

  #[test]
  fn a_range_is_reached_at_its_near_end() {
    let selection = FontSelection::new(700.0, 105.0, 0.0);
    let ranged = |width, weight| Capabilities {
      width,
      weight,
      ..Capabilities::NORMAL
    };
    let light = Range::new(100.0, 200.0);
    let heavy = Range::new(800.0, 700.0);
    let faces = [
      ranged(Range::new(65.0, 70.0), heavy),
      ranged(Range::new(110.0, 120.0), light),
      ranged(Range::new(110.0, 120.0), heavy),
    ];

    assert_eq!(best(&faces, &selection), 2);
    assert_eq!(selection.distance(&faces[2])[2], (0, 0));
  }

  #[test]
  fn values_round_toward_zero_and_saturate() {
    assert_eq!(quarters(-0.3), -0.25);
    assert_eq!(quarters(-0.0).to_bits(), 0.0_f32.to_bits());
    assert_eq!(quarters(1e9), 8191.75);
    assert_eq!(quarters(f32::NAN), 0.0);
  }
}

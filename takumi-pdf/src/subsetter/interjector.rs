use std::marker::PhantomData;

pub(crate) enum Interjector<'a> {
  Dummy(PhantomData<&'a ()>),
  Skrifa(skrifa::SkrifaInterjector<'a>),
}

impl Interjector<'_> {
  pub fn is_skrifa(&self) -> bool {
    match self {
      Self::Dummy(_) => false,
      Self::Skrifa(_) => true,
    }
  }
}

pub(crate) mod skrifa {
  use crate::subsetter::{
    MaxpData, Tag,
    simple_glyph::{OutlinePoint, SimpleGlyph},
  };
  use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{Location, LocationRef},
    outline::{DrawSettings, OutlinePen},
    prelude::Size,
  };
  use takumi_core::{geometry::Point, resources::glyph::draw_outline};

  pub(crate) struct SkrifaInterjector<'a> {
    font_ref: FontRef<'a>,
    location: Location,
  }

  impl<'a> SkrifaInterjector<'a> {
    pub(crate) fn new(data: &'a [u8], index: u32, location: &[(Tag, f32)]) -> Option<Self> {
      let font_ref = FontRef::from_index(data, index).ok()?;
      let location = font_ref
        .axes()
        .location(location.iter().map(|i| (skrifa::Tag::new(i.0.get()), i.1)));

      Some(Self { font_ref, location })
    }

    pub(crate) fn is_default_location(&self) -> bool {
      LocationRef::from(&self.location).is_default()
    }
  }

  impl<'a> SkrifaInterjector<'a> {
    /// Return the glyph description in the `glyf` outline format.
    pub(crate) fn interject<'b>(
      &'b self,
      maxp_data: &'b mut MaxpData,
      glyph: u16,
    ) -> Option<(u16, i16, Vec<u8>)> {
      let outlines = self.font_ref.outline_glyphs();
      let metrics = self
        .font_ref
        .glyph_metrics(Size::unscaled(), &self.location);

      let mut outline_builder = OutlinePath::default();
      let glyph_id = GlyphId::new(glyph as u32);

      if let Some(outline_glyph) = outlines.get(glyph_id) {
        draw_outline(
          &outline_glyph,
          DrawSettings::unhinted(Size::unscaled(), &self.location),
          &mut outline_builder,
        )
        .ok()?;
      }

      let glyph = SimpleGlyph::new(&outline_builder.contours);
      let advance = metrics.advance_width(glyph_id)?.round() as u16;

      // We derive the LSB from the resulting bounding box rather than
      // from the font's metrics, because the latter does not always agree
      // with the `xMin` of the fresh outline we've generated.
      //
      // The OpenType spec heavily advises xMin and LSB to match (it
      // actually requires it for variable fonts or when `head.flags` bit
      // 1 is set).
      //
      // If `LSB != xMin`, glyphs get repositioned by PDF readers and the
      // kerning gets very wonky.
      let lsb = glyph.x_min();

      if outline_builder.contours.is_empty() {
        return Some((advance, lsb, vec![]));
      }

      // `glyf` stores the number of contours as an `i16` and the index of a point as a `u16`.
      // <https://learn.microsoft.com/en-us/typography/opentype/spec/glyf>
      let contours = i16::try_from(glyph.contours()).ok()?;
      let points = u16::try_from(glyph.points()).ok()?;

      maxp_data.max_points = maxp_data.max_points.max(points);
      maxp_data.max_contours = maxp_data.max_contours.max(contours.unsigned_abs());

      Some((advance, lsb, glyph.to_bytes()))
    }
  }

  /// The control and end points of the quadratics that follow `cubic` within a fortieth of a unit.
  ///
  /// The distance to one quadratic falls with the cube of the number of even pieces.
  /// <http://caffeineowl.com/graphics/2d/vectorial/cubic2quad01.html>
  fn cubic_to_quads(cubic: [Point<f64>; 4]) -> impl Iterator<Item = [Point<f64>; 2]> {
    const ACCURACY: f64 = 0.025;

    let axes = [cubic.map(|point| point.x), cubic.map(|point| point.y)];
    let error: f64 = axes
      .iter()
      .map(|[p0, p1, p2, p3]| ((3.0 * p2 - p3) - (3.0 * p1 - p0)).powi(2))
      .sum();
    let pieces = (error / (432.0 * ACCURACY * ACCURACY))
      .powf(1.0 / 6.0)
      .ceil()
      .max(1.0) as usize;

    (0..pieces).map(move |piece| {
      let start = piece as f64 / pieces as f64;
      let end = (piece + 1) as f64 / pieces as f64;
      let [x, y] = axes.map(|axis| quad_between(axis, start, end));

      [Point::new(x[0], y[0]), Point::new(x[1], y[1])]
    })
  }

  /// One axis of the control and end points of the quadratic nearest `cubic` from `start` to `end`.
  fn quad_between([p0, p1, p2, p3]: [f64; 4], start: f64, end: f64) -> [f64; 2] {
    let position = |t: f64| {
      let s = 1.0 - t;
      p0 * (s * s * s) + (p1 * (s * s * 3.0) + (p2 * (s * 3.0) + p3 * t) * t) * t
    };
    let slope = |t: f64| {
      let s = 1.0 - t;
      3.0 * (p1 - p0) * (s * s) + (3.0 * (p2 - p1) * (s * 2.0) + 3.0 * (p3 - p2) * t) * t
    };
    let third = (end - start) * (1.0 / 3.0);
    let (from, to) = (position(start), position(end));
    let first = from + third * slope(start);
    let second = to - third * slope(end);

    [((3.0 * first - from) + (3.0 * second - to)) / 4.0, to]
  }

  #[derive(Default)]
  struct OutlinePath {
    contours: Vec<Vec<OutlinePoint>>,
    last_point: Point<f64>,
  }

  impl OutlinePath {
    fn push(&mut self, x: f32, y: f32, on_curve: bool) {
      let point = Point::new(x.into(), y.into());

      if let Some(contour) = self.contours.last_mut() {
        contour.push(OutlinePoint { point, on_curve });
      }
      self.last_point = point;
    }
  }

  impl OutlinePen for OutlinePath {
    fn move_to(&mut self, x: f32, y: f32) {
      self.contours.push(Vec::new());
      self.push(x, y, true);
    }

    fn line_to(&mut self, x: f32, y: f32) {
      self.push(x, y, true);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
      // Only called by TrueType fonts.
      self.push(cx, cy, false);
      self.push(x, y, true);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
      // Only called by CFF2 fonts.
      let cubic = [
        self.last_point,
        Point::new(cx0.into(), cy0.into()),
        Point::new(cx1.into(), cy1.into()),
        Point::new(x.into(), y.into()),
      ];

      for [control, to] in cubic_to_quads(cubic) {
        self.quad_to(control.x as f32, control.y as f32, to.x as f32, to.y as f32);
      }
    }

    fn close(&mut self) {
      // A `glyf` contour closes itself, so a last point on the first one is not written.
      if let Some(contour) = self.contours.last_mut()
        && contour.len() > 1
        && contour.first() == contour.last()
      {
        contour.pop();
      }
    }
  }
}

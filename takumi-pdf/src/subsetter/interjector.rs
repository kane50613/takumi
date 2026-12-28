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
  use kurbo::{CubicBez, Point};
  use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{Location, LocationRef},
    outline::{DrawSettings, OutlinePen},
    prelude::Size,
  };
  use takumi_core::resources::glyph::draw_outline;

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

  #[derive(Default)]
  struct OutlinePath {
    contours: Vec<Vec<OutlinePoint>>,
    last_point: Point,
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
      let cubic = CubicBez::new(
        self.last_point,
        Point::new(cx0.into(), cy0.into()),
        Point::new(cx1.into(), cy1.into()),
        Point::new(x.into(), y.into()),
      );

      // It is not entirely clear how small the `accuracy` parameter needs to be
      // to produce sensible results. In `vello_cpu`, a value of around 0.025 is used
      // (0.25 for the flattening accuracy and * 0.1 in the flattening code, so we choose
      // the same value here.
      for (_, _, quad) in cubic.to_quads(0.025) {
        // Note that `quad.p2` is the same as `quad.p0` of the next point in the iterator.
        self.quad_to(
          quad.p1.x as f32,
          quad.p1.y as f32,
          quad.p2.x as f32,
          quad.p2.y as f32,
        );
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

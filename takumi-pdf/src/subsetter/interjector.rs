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
  use crate::subsetter::{MaxpData, Tag, write::Writer};
  use kurbo::{BezPath, CubicBez};
  use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{Location, LocationRef},
    outline::{DrawSettings, OutlinePen},
    prelude::Size,
    raw::tables::glyf::SimpleGlyphFlags,
  };
  use takumi_core::resources::glyph::draw_outline;
  use write_fonts::tables::glyf::{Contour, SimpleGlyph};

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

      let mut outline_builder = OutlinePath::new();
      let glyph_id = GlyphId::new(glyph as u32);

      if let Some(outline_glyph) = outlines.get(glyph_id) {
        draw_outline(
          &outline_glyph,
          DrawSettings::unhinted(Size::unscaled(), &self.location),
          &mut outline_builder,
        )
        .ok()?;
      }

      let path = outline_builder.path;

      let simple_glyph = SimpleGlyph::from_bezpath(&path).ok()?;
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
      let lsb = simple_glyph.bbox.x_min;

      if path.is_empty() {
        return Some((advance, lsb, vec![]));
      }

      maxp_data.max_points = maxp_data
        .max_points
        .max(simple_glyph.contours.iter().map(|c| c.len() as u16).sum());
      maxp_data.max_contours = maxp_data
        .max_contours
        .max(simple_glyph.contours.len() as u16);

      Some((advance, lsb, glyph_data(&simple_glyph)))
    }
  }

  /// `glyph` in the `glyf` table's simple glyph format, as write-fonts' `dump_table` writes it,
  /// without the offset graph packing a table with no offsets never needs.
  fn glyph_data(glyph: &SimpleGlyph) -> Vec<u8> {
    if glyph.contours.is_empty() {
      return Vec::new();
    }

    let mut data = Writer::new();

    data.write(glyph.contours.len() as i16);
    data.write([
      glyph.bbox.x_min,
      glyph.bbox.y_min,
      glyph.bbox.x_max,
      glyph.bbox.y_max,
    ]);

    let mut end = 0;

    for contour in &glyph.contours {
      end += contour.len();
      data.write((end - 1) as u16);
    }

    data.write(glyph.instructions.len() as u16);
    data.extend(&glyph.instructions);

    let mut flags = Vec::new();
    let mut xs = Writer::new();
    let mut ys = Writer::new();
    let (mut last_x, mut last_y) = (0, 0);

    for point in glyph.contours.iter().flat_map(Contour::iter) {
      let mut flag = SimpleGlyphFlags::empty();

      if point.on_curve {
        flag |= SimpleGlyphFlags::ON_CURVE_POINT;
      }

      flag |= coordinate_delta(
        point.x - last_x,
        SimpleGlyphFlags::X_SHORT_VECTOR,
        SimpleGlyphFlags::X_IS_SAME_OR_POSITIVE_X_SHORT_VECTOR,
        &mut xs,
      );
      flag |= coordinate_delta(
        point.y - last_y,
        SimpleGlyphFlags::Y_SHORT_VECTOR,
        SimpleGlyphFlags::Y_IS_SAME_OR_POSITIVE_Y_SHORT_VECTOR,
        &mut ys,
      );
      (last_x, last_y) = (point.x, point.y);
      flags.push(flag);
    }

    if glyph.overlaps
      && let Some(first) = flags.first_mut()
    {
      *first |= SimpleGlyphFlags::OVERLAP_SIMPLE;
    }

    // A run of one repeat writes its flag twice, as fontmake does, which costs the same bytes.
    for run in flags.chunk_by(|a, b| a == b) {
      for piece in run.chunks(usize::from(u8::MAX) + 1) {
        if piece.len() < 3 {
          piece.iter().for_each(|flag| data.write(flag.bits()));
        } else {
          data.write((piece[0] | SimpleGlyphFlags::REPEAT_FLAG).bits());
          data.write((piece.len() - 1) as u8);
        }
      }
    }

    data.extend(&xs.finish());
    data.extend(&ys.finish());
    data.align(2);
    data.finish()
  }

  /// Writes the change in one coordinate to `deltas` in the shortest form, and returns the flags
  /// that read it back: `short` for one byte, and `same_or_positive` for its sign or for no change.
  fn coordinate_delta(
    delta: i16,
    short: SimpleGlyphFlags,
    same_or_positive: SimpleGlyphFlags,
    deltas: &mut Writer,
  ) -> SimpleGlyphFlags {
    match delta {
      0 => same_or_positive,
      -255..=-1 => {
        deltas.write(delta.unsigned_abs() as u8);
        short
      }
      1..=255 => {
        deltas.write(delta as u8);
        short | same_or_positive
      }
      _ => {
        deltas.write(delta);
        SimpleGlyphFlags::empty()
      }
    }
  }

  #[cfg(test)]
  mod tests {
    use std::fs;

    use skrifa::raw::TableProvider;

    use super::*;

    #[test]
    fn glyph_data_matches_write_fonts() {
      let font = fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf"
      ))
      .unwrap();
      let font_ref = FontRef::new(&font).unwrap();
      let location = font_ref.axes().location([("wght", 640.0), ("wdth", 80.0)]);
      let outlines = font_ref.outline_glyphs();
      let mut compared = 0;

      for glyph in 0..font_ref.maxp().unwrap().num_glyphs() {
        let mut pen = OutlinePath::new();

        if let Some(outline) = outlines.get(GlyphId::new(glyph.into())) {
          let _ = outline.draw(
            DrawSettings::unhinted(Size::unscaled(), &location),
            &mut pen,
          );
        }

        let Ok(simple_glyph) = SimpleGlyph::from_bezpath(&pen.path) else {
          continue;
        };

        assert_eq!(
          glyph_data(&simple_glyph),
          write_fonts::dump_table(&simple_glyph).unwrap(),
          "glyph {glyph}"
        );
        compared += 1;
      }

      assert!(compared > 500);
    }
  }

  struct OutlinePath {
    last_move_to: (f32, f32),
    last_point: (f32, f32),
    path: BezPath,
  }

  impl OutlinePath {
    fn new() -> Self {
      Self {
        last_move_to: (0.0, 0.0),
        last_point: (0.0, 0.0),
        path: BezPath::new(),
      }
    }
  }

  impl OutlinePen for OutlinePath {
    #[inline]
    fn move_to(&mut self, x: f32, y: f32) {
      self.path.move_to((x, y));
      self.last_move_to = (x, y);
      self.last_point = (x, y);
    }

    #[inline]
    fn line_to(&mut self, x: f32, y: f32) {
      self.path.line_to((x, y));
      self.last_point = (x, y);
    }

    #[inline]
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
      // Only called by TrueType fonts.
      self.path.quad_to((cx, cy), (x, y));
      self.last_point = (x, y);
    }

    #[inline]
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
      // Only called by CFF2 fonts.
      let cubic = CubicBez::new(
        (self.last_point.0 as f64, self.last_point.1 as f64),
        (cx0 as f64, cy0 as f64),
        (cx1 as f64, cy1 as f64),
        (x as f64, y as f64),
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

    #[inline]
    fn close(&mut self) {
      self.path.close_path();
      self.last_point = self.last_move_to;
    }
  }
}

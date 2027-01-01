use super::{StreamState, Surface, is_solid};
use crate::glyph::PdfGlyph;
use crate::writer::{
  color::Color,
  configure::ValidationError,
  geom::UNIT_RECT,
  graphics::paint::{Fill, Paint, Stroke},
  resource::Resource,
  serialize::STR_LEN,
  text::{Font, FontSlot, GlyphId, PDF_UNITS_PER_EM, PDFGlyph, group::Mapped},
};
use pdf_writer::Finish;
use pdf_writer::{Name, Ref, Str, TextStr, types::TextRenderingMode};
use std::fmt::NumBuffer;
use takumi_core::geometry::{Point, Rect};
use takumi_core::style::Affine;

/// Glyphs sit within a twentieth of a thousandth of an em. What rounding leaves goes to the next
/// glyph, so it never adds up.
const STEPS_PER_UNIT: f32 = 10.0;

impl Surface<'_, '_> {
  #[allow(clippy::too_many_arguments)]
  pub(super) fn draw_glyphs_with(
    &mut self,
    start: Point<f32>,
    fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    context_color: Color,
    glyphs: &[PdfGlyph],
    font: &Font,
    text: &str,
    font_size: f32,
  ) {
    if glyphs.is_empty() {
      return;
    }

    let mode = match (fill, stroke) {
      (Some(_), Some(_)) => TextRenderingMode::FillStroke,
      (Some(_), None) => TextRenderingMode::Fill,
      (None, Some(_)) => TextRenderingMode::Stroke,
      (None, None) => TextRenderingMode::Invisible,
    };

    let bounds = if (fill.is_some() || stroke.is_some()) && self.stream.bbox_important
      || fill.is_some_and(|f| !is_solid(f))
      || stroke.is_some_and(|s| !matches!(s.paint, Paint::Color(_)))
    {
      let bounds = get_glyphs_bbox(glyphs, start.x, start.y, font_size, font);
      self.stream.expand_bbox(bounds);
      bounds
    } else {
      UNIT_RECT
    };
    let shared = self.begin_paint(fill, stroke, bounds, bounds, true);
    let x = start.x;
    let ys = start.y;
    let reversed = matches!(glyphs, [first, .., last]
          if first.range.start != 0 && last.range.start == 0)
      && glyphs
        .iter()
        .map(|glyph| glyph.range.start)
        .is_sorted_by(|a, b| a >= b);

    self
      .stream
      .content
      .begin_run(ys - glyphs[0].y_offset * font_size);
    if reversed {
      self
        .stream
        .content
        .begin_marked_content(Name(b"ReversedChars"));
    }

    let (font_container, next) = self.sc.font(font);
    let mapped = font_container.map_run(glyphs, text, context_color, reversed);
    let mut rest = mapped.as_slice();
    while let Some(first) = rest.first() {
      let mut count = 1;
      for item in &rest[1..] {
        if first.actual {
          if item.glyph.range != first.glyph.range {
            break;
          }
        } else if item.actual {
          break;
        }
        count += 1;
        // Reversed strings cannot contain an interior space (PDF 1.7, 14.8.2.3.3).
        if reversed && &text[item.glyph.range.start..item.glyph.range.end] == " " {
          break;
        }
      }
      let span = &rest[..count];
      rest = &rest[count..];
      if first.actual {
        self
          .stream
          .content
          .begin_marked_content_with_properties(Name(b"Span"))
          .properties()
          .actual_text(TextStr(
            &text[first.glyph.range.start..first.glyph.range.end],
          ));
      }
      let closing = first
        .actual
        .then(|| closing_spacing(span, font, x, font_size))
        .flatten();
      let mut groups = span
        .chunk_by(|a, b| a.code.slot() == b.code.slot() && a.glyph.y_offset == b.glyph.y_offset)
        .peekable();
      while let Some(group) = groups.next() {
        let slot = group[0].code.slot();
        let reference = font_container.reference(slot, next);
        let group_mode = if slot != FontSlot::Cid && mode != TextRenderingMode::Invisible {
          TextRenderingMode::Fill
        } else {
          mode
        };
        if group_mode != self.stream.written.text_mode {
          self.stream.content.set_text_rendering_mode(group_mode);
          self.stream.written.text_mode = group_mode;
        }
        let position = Point::new(x, ys - group[0].glyph.y_offset * font_size);
        let show = |sb: &mut StreamState, items: &[Mapped]| {
          sb.show_glyphs(position, reference, font, font_size, items, text)
        };
        if let Some(spacing) = closing.filter(|_| groups.peek().is_none()) {
          let (body, last) = group.split_at(group.len() - 1);
          if !body.is_empty() {
            show(&mut self.stream, body);
          }
          self.stream.content.set_char_spacing(spacing);
          show(&mut self.stream, last);
          self.stream.content.set_char_spacing(0.0);
        } else {
          show(&mut self.stream, group);
        }
      }
      if first.actual {
        self.stream.content.end_marked_content();
      }
    }
    if reversed {
      self.stream.content.end_marked_content();
    }
    self
      .stream
      .content
      .end_run(ys - glyphs[glyphs.len() - 1].y_offset * font_size);
    self.stream.end(shared);
  }
}

impl StreamState {
  fn show_glyphs(
    &mut self,
    position: Point<f32>,
    reference: Ref,
    font: &Font,
    size: f32,
    glyphs: &[Mapped],
    text: &str,
  ) {
    if self.written.font != Some((reference, size)) {
      let name = self.rd_builder.register(Resource::Font, reference);
      self.content.set_font(name.to_pdf_name(), size);
      self.written.font = Some((reference, size));
    }
    self
      .content
      .set_text_matrix([1.0, 0.0, 0.0, -1.0, position.x, position.y]);
    let fallback = font.is_last_resort();
    for item in glyphs {
      let g = item.glyph;
      if g.id == GlyphId::new(0) || fallback {
        self.record_validation_error(ValidationError::ContainsNotDefGlyph(
          text[g.range.start..g.range.end].to_string(),
        ));
      }
    }
    let encoded = &mut self.scratch;
    encoded.clear();
    // A single unshifted glyph uses Tj to keep the final ActualText character selectable.
    if let [item] = glyphs
      && item.glyph.x_offset.abs() <= 0.001
    {
      item.code.encode_into(encoded);
      self.content.show(Str(encoded));
      return;
    }
    let positions = positioned_codes(glyphs, font.units_per_em());
    if glyphs.len() <= STR_LEN / 2
      && let Some(op) = cid_operation(positions.clone(), encoded)
    {
      self.content.op(op);
      return;
    }
    encoded.clear();
    let mut positioned = self.content.show_positioned();
    let mut items = positioned.items();
    for (code, step) in positions {
      if step != 0.0 {
        if !encoded.is_empty() {
          items.show(Str(encoded));
          encoded.clear();
        }
        items.adjust(step / STEPS_PER_UNIT);
      }
      code.encode_into(encoded);
    }
    if !encoded.is_empty() {
      items.show(Str(encoded));
    }
    items.finish();
    positioned.finish();
  }
}

/// The adjustment before each glyph, in tenths of a thousandth of an em.
fn positioned_codes(
  glyphs: &[Mapped<'_>],
  upem: f32,
) -> impl Iterator<Item = (PDFGlyph, f32)> + Clone {
  let mut adjustment = 0.0;
  glyphs.iter().map(move |item| {
    let offset = item.glyph.x_offset * PDF_UNITS_PER_EM;
    adjustment += offset;
    let scaled = adjustment * STEPS_PER_UNIT;
    let step = if scaled.abs() >= 0.5 {
      let steps = scaled.round();
      adjustment -= steps / STEPS_PER_UNIT;
      -steps
    } else {
      0.0
    };
    adjustment -= item.width / upem * PDF_UNITS_PER_EM;
    adjustment -= offset;
    (item.code, step)
  })
}

/// A PDF literal string can carry the zero high byte of a CID directly. Only delimiters and
/// line endings need escaping. Other encodings use the writer's general string representation.
fn cid_operation(codes: impl Iterator<Item = (PDFGlyph, f32)>, out: &mut Vec<u8>) -> Option<&str> {
  out.push(b'[');
  let mut open = false;
  for (code, steps) in codes {
    let PDFGlyph::Cid(cid @ 0..=127) = code else {
      return None;
    };
    if steps != 0.0 {
      // Use the writer's float formatting when the spacing between floats can exceed a tenth.
      if !steps.is_finite() || steps.abs() >= (1u32 << (f32::MANTISSA_DIGITS - 1)) as f32 {
        return None;
      }
      if open {
        out.push(b')');
        open = false;
      }
      if steps < 0.0 {
        out.push(b'-');
      }
      let n = steps.abs() as u32;
      out.extend_from_slice((n / 10).format_into(&mut NumBuffer::new()).as_bytes());
      if !n.is_multiple_of(10) {
        out.extend_from_slice(&[b'.', b'0' + (n % 10) as u8]);
      }
    }
    if !open {
      out.push(b'(');
      open = true;
    }
    out.push(0);
    match cid as u8 {
      b'\r' => out.extend_from_slice(br"\r"),
      b'\n' => out.extend_from_slice(br"\n"),
      byte @ (b'(' | b')' | b'\\') => out.extend_from_slice(&[b'\\', byte]),
      byte => out.push(byte),
    }
  }
  if !open {
    return None;
  }
  out.extend_from_slice(b")]TJ");
  std::str::from_utf8(out).ok()
}

/// The character spacing that carries the last glyph's advance to the end of the furthest glyph.
///
/// Poppler ends an `/ActualText` span at its last glyph's advance, so a cluster closing on a
/// positioned mark measures short and the gap after it reads as a word break:
/// <https://gitlab.freedesktop.org/poppler/poppler/-/blob/master/poppler/TextOutputDev.cc>
fn closing_spacing(glyphs: &[Mapped], font: &Font, x: f32, size: f32) -> Option<f32> {
  let mut furthest = f32::MIN;
  let mut last = x;

  for item in glyphs {
    let glyph = item.glyph;
    let advance = item.width / font.units_per_em();

    last = x + glyph.x_offset * size + advance * size;
    furthest = furthest.max(last);
  }

  let spacing = furthest - last;

  (spacing > 0.001).then_some(spacing)
}

// The font's bounding box at every glyph's origin: it can overestimate, but it covers every glyph
// whatever the advances, which takumi's glyphs leave at zero and carry in their offsets instead.
fn get_glyphs_bbox(glyphs: &[PdfGlyph], x: f32, y: f32, size: f32, font: &Font) -> Rect<f32> {
  let (fl, ft, fr, fb) = font
    .bbox()
    .transformed(Affine::scale(
      size / font.units_per_em(),
      -size / font.units_per_em(),
    ))
    .map(|b| (b.left, b.top, b.right, b.bottom))
    .unwrap_or((0.0, 0.0, 1.0, 1.0));
  let (mut bl, mut bt, mut br, mut bb) = (x + fl, y + ft, x + fr, y + fb);

  for glyph in glyphs {
    let gx = x + glyph.x_offset * size;
    let gy = y - glyph.y_offset * size;

    bl = bl.min(gx + fl);
    br = br.max(gx + fr);
    bt = bt.min(gy + ft);
    bb = bb.max(gy + fb);
  }

  Rect::from_ltrb(bl, bt, br, bb).unwrap_or(UNIT_RECT)
}

#[cfg(test)]
mod tests {
  use super::{PDFGlyph, cid_operation};

  #[test]
  fn cid_literals_keep_zero_bytes_and_escape_delimiters_and_line_endings() {
    let mut buf = Vec::new();
    let codes = [
      (40, -3.0),
      (41, 0.0),
      (92, 0.0),
      (10, 10.0),
      (13, 0.0),
      (0, 0.0),
    ];
    let op = cid_operation(
      codes.into_iter().map(|(id, n)| (PDFGlyph::Cid(id), n)),
      &mut buf,
    );
    assert_eq!(op, Some("[-0.3(\0\\(\0\\)\0\\\\)1(\0\\n\0\\r\0\0)]TJ"));
  }

  #[test]
  fn cid_literal_falls_back_for_other_codes_and_large_adjustments() {
    for pair in [
      (PDFGlyph::Type3(1), 0.0),
      (PDFGlyph::Cid(128), 0.0),
      (PDFGlyph::Cid(1), f32::MAX),
    ] {
      assert!(cid_operation([pair].into_iter(), &mut Vec::new()).is_none());
    }
  }
}

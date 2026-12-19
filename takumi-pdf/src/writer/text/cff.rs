//! The font program a CID font embeds: a CID-keyed CFF written from the outlines `skrifa` draws, so
//! TrueType, CFF, and variable fonts embed one way, as `/FontFile3` of subtype `CIDFontType0C`.
//!
//! The layout follows Adobe's Technical Note #5176, "The Compact Font Format Specification", and
//! the glyphs Technical Note #5177, "The Type 2 Charstring Format".
//! <https://adobe-type-tools.github.io/font-tech-notes/pdfs/5176.CFF.pdf>
//! <https://adobe-type-tools.github.io/font-tech-notes/pdfs/5177.Type2.pdf>

use skrifa::{
  GlyphId, MetadataProvider,
  outline::{DrawSettings, OutlinePen},
  prelude::Size,
  string::StringId,
};
use takumi_core::resources::glyph::draw_outline;

use crate::writer::text::{Font, cid::most_common_width, remapper::GlyphRemapper};

/// The first string id past the standard strings.
const FIRST_CUSTOM_SID: i32 = 391;

/// Two-byte DICT operators, escaped with 12.
const ROS: [u8; 2] = [12, 30];
const COPYRIGHT: [u8; 2] = [12, 0];
const FONT_MATRIX: [u8; 2] = [12, 7];
const CID_COUNT: [u8; 2] = [12, 34];
const FD_ARRAY: [u8; 2] = [12, 36];
const FD_SELECT: [u8; 2] = [12, 37];
/// One-byte DICT operators.
const FONT_BBOX: u8 = 5;
const CHARSET: u8 = 15;
const CHAR_STRINGS: u8 = 17;
const PRIVATE: u8 = 18;
const DEFAULT_WIDTH_X: u8 = 20;
const NOMINAL_WIDTH_X: u8 = 21;

/// Charstring operators.
const VMOVETO: u8 = 4;
const RLINETO: u8 = 5;
const HLINETO: u8 = 6;
const VLINETO: u8 = 7;
const RRCURVETO: u8 = 8;
const ENDCHAR: u8 = 14;
const RMOVETO: u8 = 21;
const HMOVETO: u8 = 22;
const VVCURVETO: u8 = 26;
const HHCURVETO: u8 = 27;
const VHCURVETO: u8 = 30;
const HVCURVETO: u8 = 31;

/// The CFF font program of `font`'s `glyphs`, named `name`, whose CIDs are the glyphs' new ids and
/// advance by `widths` in font units, indexed by CID, or `None` when a glyph fails to draw.
pub(crate) fn font_program(
  font: &Font,
  glyphs: &GlyphRemapper,
  widths: &[f32],
  name: &str,
) -> Option<Vec<u8>> {
  let font_ref = font.font_ref();
  let outlines = font_ref.outline_glyphs();
  let widths: Vec<f32> = widths.iter().map(|width| width.round()).collect();
  // PDF/A requires the font program's widths to match `/W`, so each glyph states its own unless it
  // has the width most glyphs share.
  let nominal_width = most_common_width(&widths) as i32;
  let mut char_strings = Vec::with_capacity(usize::from(glyphs.num_gids()));
  let bbox = font.bbox();
  // A variation instance can draw past the default instance's `head` bounds, so the box also
  // covers every point the charstrings draw.
  let mut bbox = [bbox.left, bbox.top, bbox.right, bbox.bottom].map(|v| v.round() as i32);

  for (cid, gid) in glyphs.remapped_gids().enumerate() {
    let mut pen = Charstring::default();
    let width = widths.get(cid).map_or(nominal_width, |&width| width as i32);

    if width != nominal_width {
      number(&mut pen.data, width - nominal_width);
    }

    if let Some(outline) = outlines.get(GlyphId::new(gid.into())) {
      draw_outline(
        &outline,
        DrawSettings::unhinted(Size::unscaled(), font.location_ref()),
        &mut pen,
      )
      .ok()?;
    }

    if let Some([left, bottom, right, top]) = pen.bounds {
      bbox = [
        bbox[0].min(left),
        bbox[1].min(bottom),
        bbox[2].max(right),
        bbox[3].max(top),
      ];
    }

    char_strings.push(pen.finish());
  }

  let count = glyphs.num_gids();
  let units_per_em = font.units_per_em();
  let copyright = font_ref
    .localized_strings(StringId::COPYRIGHT_NOTICE)
    .english_or_first()
    .map(|string| string.to_string());
  let mut strings = vec![b"Adobe".to_vec(), b"Identity".to_vec()];

  strings.extend(copyright.map(String::into_bytes));

  let name_index = index(&[name.as_bytes().to_vec()]);
  let string_index = index(&strings);
  let charset = if count > 1 {
    let mut charset = vec![2];

    charset.extend(1u16.to_be_bytes());
    charset.extend((count - 2).to_be_bytes());
    charset
  } else {
    vec![0]
  };
  let mut fd_select = vec![3];

  fd_select.extend(1u16.to_be_bytes());
  fd_select.extend(0u16.to_be_bytes());
  fd_select.push(0);
  fd_select.extend(count.to_be_bytes());

  let private = {
    let mut dict = Dict::default();

    dict.int(nominal_width);
    dict.op(&[DEFAULT_WIDTH_X]);
    dict.int(nominal_width);
    dict.op(&[NOMINAL_WIDTH_X]);
    dict.0
  };
  let font_dict = |private_offset: usize| {
    let mut dict = Dict::default();

    for value in [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
      dict.real(value);
    }
    dict.op(&FONT_MATRIX);
    dict.offset(private.len());
    dict.offset(private_offset);
    dict.op(&[PRIVATE]);
    dict.0
  };
  let top_dict = |offsets: [usize; 4]| {
    let [charset, char_strings, fd_array, fd_select] = offsets;
    let mut dict = Dict::default();

    dict.int(FIRST_CUSTOM_SID);
    dict.int(FIRST_CUSTOM_SID + 1);
    dict.int(0);
    dict.op(&ROS);

    if strings.len() > 2 {
      dict.int(FIRST_CUSTOM_SID + 2);
      dict.op(&COPYRIGHT);
    }

    // Ghostscript and some printers read the glyph space from the Top DICT, so the scale lives
    // there and every Font DICT holds the identity.
    // <https://bugs.ghostscript.com/show_bug.cgi?id=690724#c12>
    let scale = 1.0 / f64::from(units_per_em);

    for value in [scale, 0.0, 0.0, scale, 0.0, 0.0] {
      dict.real(value);
    }
    dict.op(&FONT_MATRIX);

    for value in bbox {
      dict.int(value);
    }
    dict.op(&[FONT_BBOX]);
    dict.offset(charset);
    dict.op(&[CHARSET]);
    dict.offset(char_strings);
    dict.op(&[CHAR_STRINGS]);
    dict.int(i32::from(count));
    dict.op(&CID_COUNT);
    dict.offset(fd_array);
    dict.op(&FD_ARRAY);
    dict.offset(fd_select);
    dict.op(&FD_SELECT);
    dict.0
  };

  // Every offset takes five bytes, so the dictionaries keep their length once the offsets are
  // known, and the layout settles in one pass.
  let header = [1u8, 0, 4, 4];
  let top_index_len = index(&[top_dict([0; 4])]).len();
  let charset_offset =
    header.len() + name_index.len() + top_index_len + string_index.len() + EMPTY_INDEX.len();
  let fd_select_offset = charset_offset + charset.len();
  let fd_array_offset = fd_select_offset + fd_select.len();
  let private_offset = fd_array_offset + index(&[font_dict(0)]).len();
  let char_strings_offset = private_offset + private.len();
  let char_strings = index(&char_strings);

  let mut program = Vec::with_capacity(char_strings_offset + char_strings.len());

  program.extend(header);
  program.extend(name_index);
  program.extend(index(&[top_dict([
    charset_offset,
    char_strings_offset,
    fd_array_offset,
    fd_select_offset,
  ])]));
  program.extend(string_index);
  program.extend(EMPTY_INDEX);
  program.extend(charset);
  program.extend(fd_select);
  program.extend(index(&[font_dict(private_offset)]));
  program.extend(private);
  program.extend(char_strings);

  Some(program)
}

/// An INDEX with no entries, as the global subroutines are.
const EMPTY_INDEX: [u8; 2] = [0, 0];

/// The INDEX of `items`, with the smallest offset size that holds them.
fn index(items: &[Vec<u8>]) -> Vec<u8> {
  if items.is_empty() {
    return EMPTY_INDEX.to_vec();
  }

  let end = items.iter().map(Vec::len).sum::<usize>() + 1;
  let offset_size = match end {
    0..=0xFF => 1,
    0x100..=0xFFFF => 2,
    0x1_0000..=0xFF_FFFF => 3,
    _ => 4,
  };
  let mut index = Vec::with_capacity(3 + (items.len() + 1) * offset_size + end);

  index.extend((items.len() as u16).to_be_bytes());
  index.push(offset_size as u8);

  let mut offset = 1;

  for item in items.iter().map(Vec::len).chain([0]) {
    index.extend(&(offset as u32).to_be_bytes()[4 - offset_size..]);
    offset += item;
  }

  for item in items {
    index.extend(item);
  }

  index
}

/// A DICT's operands and operators.
#[derive(Default)]
struct Dict(Vec<u8>);

impl Dict {
  fn op(&mut self, op: &[u8]) {
    self.0.extend(op);
  }

  fn int(&mut self, value: i32) {
    match value {
      -107..=107 => self.0.push((value + 139) as u8),
      108..=1131 => {
        let value = value - 108;

        self.0.extend([(value >> 8) as u8 + 247, value as u8]);
      }
      -1131..=-108 => {
        let value = -value - 108;

        self.0.extend([(value >> 8) as u8 + 251, value as u8]);
      }
      -32768..=32767 => {
        self.0.push(28);
        self.0.extend((value as i16).to_be_bytes());
      }
      _ => {
        self.0.push(29);
        self.0.extend(value.to_be_bytes());
      }
    }
  }

  /// An offset in five bytes, which keeps the DICT's length whatever the offset.
  fn offset(&mut self, value: usize) {
    self.0.push(29);
    self.0.extend((value as i32).to_be_bytes());
  }

  /// A real number in nibbles, from its shortest decimal form.
  fn real(&mut self, value: f64) {
    let text = format!("{value:e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let mut nibbles = Vec::with_capacity(mantissa.len() + exponent.len() + 2);

    for byte in mantissa.bytes() {
      nibbles.push(match byte {
        b'.' => 0xa,
        b'-' => 0xe,
        digit => digit - b'0',
      });
    }

    if exponent != "0" {
      match exponent.strip_prefix('-') {
        Some(digits) => {
          nibbles.push(0xc);
          nibbles.extend(digits.bytes().map(|digit| digit - b'0'));
        }
        None => {
          nibbles.push(0xb);
          nibbles.extend(exponent.bytes().map(|digit| digit - b'0'));
        }
      }
    }

    nibbles.push(0xf);

    if nibbles.len() % 2 == 1 {
      nibbles.push(0xf);
    }

    self.0.push(30);
    self
      .0
      .extend(nibbles.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]));
  }
}

/// A glyph's Type 2 charstring, drawn in whole font units.
///
/// A TrueType quadratic becomes the cubic that traces it exactly, with its control points rounded
/// to the unit grid as fontTools' charstring pen rounds them. Each contour's segments then take the
/// shortest operators that draw them, as fontTools' specializer picks: a run of segments shares one
/// operator, an axis-aligned line drops its zero, and a curve that leaves or meets the axes drops
/// its zero control deltas.
#[derive(Default)]
struct Charstring {
  data: Vec<u8>,
  /// The last point drawn, unrounded, which a quadratic's cubic control points start from.
  last: (f32, f32),
  /// The last point written, rounded, which the next delta is relative to.
  written: (i32, i32),
  /// The contour's segments not yet written.
  segments: Vec<Segment>,
  /// The left, bottom, right, and top of the points written, once there is one.
  bounds: Option<[i32; 4]>,
}

/// A segment's deltas in whole font units.
enum Segment {
  Line([i32; 2]),
  Curve([i32; 6]),
}

/// The operator a run of segments shares, and the operands it takes.
struct Run {
  kind: RunKind,
  operands: Vec<i32>,
}

#[derive(PartialEq)]
enum RunKind {
  Lines,
  /// Axis-aligned lines that alternate direction, the next one horizontal when `true`.
  AxisLines {
    first: bool,
    next: bool,
  },
  Curves,
  HorizontalCurves,
  VerticalCurves,
  /// Curves that alternate between leaving horizontally and leaving vertically, the next one
  /// leaving horizontally when `true`.
  AxisCurves {
    first: bool,
    next: bool,
  },
}

/// The most operands a Type 2 charstring's argument stack holds.
const MAX_OPERANDS: usize = 48;

impl Charstring {
  /// The rounded delta from the last point written to `(x, y)`, which it then is.
  fn delta(&mut self, x: f32, y: f32) -> [i32; 2] {
    let point = (x.round() as i32, y.round() as i32);
    let delta = [point.0 - self.written.0, point.1 - self.written.1];
    let [left, bottom, right, top] = self
      .bounds
      .get_or_insert([point.0, point.1, point.0, point.1]);

    *left = (*left).min(point.0);
    *bottom = (*bottom).min(point.1);
    *right = (*right).max(point.0);
    *top = (*top).max(point.1);
    self.written = point;
    self.last = (x, y);
    delta
  }

  /// Whether the deltas from the last point written through `points`, rounded, all fit the 16-bit
  /// operands a charstring holds, where a longer one must be drawn in parts.
  fn fits(&self, points: &[(f32, f32)]) -> bool {
    let mut from = self.written;

    points.iter().all(|&(x, y)| {
      let to = (x.round() as i32, y.round() as i32);
      let fits = i16::try_from(to.0 - from.0).is_ok() && i16::try_from(to.1 - from.1).is_ok();

      from = to;
      fits
    })
  }

  /// Writes the contour's segments with the shortest operators.
  fn flush(&mut self) {
    let mut run: Option<Run> = None;

    for segment in std::mem::take(&mut self.segments) {
      let kind = run.as_ref().map(|run| &run.kind);
      // The segment's kind and operands, and whether it carries on the run under way.
      let (next, operands, chains) = match segment {
        Segment::Line([dx, dy]) if dx == 0 || dy == 0 => {
          let horizontal = dy == 0;
          let operand = vec![if horizontal { dx } else { dy }];

          match kind {
            Some(&RunKind::AxisLines { first, next }) if next == horizontal => (
              RunKind::AxisLines {
                first,
                next: !horizontal,
              },
              operand,
              true,
            ),
            _ => (
              RunKind::AxisLines {
                first: horizontal,
                next: !horizontal,
              },
              operand,
              false,
            ),
          }
        }
        Segment::Line([dx, dy]) => (RunKind::Lines, vec![dx, dy], kind == Some(&RunKind::Lines)),
        Segment::Curve([dx1, dy1, dx2, dy2, dx3, dy3]) => {
          let leaves_horizontally = dy1 == 0 && dx3 == 0;
          let leaves_vertically = dx1 == 0 && dy3 == 0;
          let horizontal = vec![dx1, dx2, dy2, dy3];
          let vertical = vec![dy1, dx2, dy2, dx3];

          match kind {
            Some(&RunKind::AxisCurves { first, next: true }) if leaves_horizontally => {
              (RunKind::AxisCurves { first, next: false }, horizontal, true)
            }
            Some(&RunKind::AxisCurves { first, next: false }) if leaves_vertically => {
              (RunKind::AxisCurves { first, next: true }, vertical, true)
            }
            _ if leaves_horizontally => (
              RunKind::AxisCurves {
                first: true,
                next: false,
              },
              horizontal,
              false,
            ),
            _ if leaves_vertically => (
              RunKind::AxisCurves {
                first: false,
                next: true,
              },
              vertical,
              false,
            ),
            _ if dy1 == 0 && dy3 == 0 => (
              RunKind::HorizontalCurves,
              vec![dx1, dx2, dy2, dx3],
              kind == Some(&RunKind::HorizontalCurves),
            ),
            _ if dx1 == 0 && dx3 == 0 => (
              RunKind::VerticalCurves,
              vec![dy1, dx2, dy2, dy3],
              kind == Some(&RunKind::VerticalCurves),
            ),
            _ => (
              RunKind::Curves,
              vec![dx1, dy1, dx2, dy2, dx3, dy3],
              kind == Some(&RunKind::Curves),
            ),
          }
        }
      };

      match &mut run {
        Some(current) if chains && current.operands.len() + operands.len() <= MAX_OPERANDS => {
          current.kind = next;
          current.operands.extend(operands);
        }
        _ => {
          let next = match next {
            RunKind::AxisLines {
              next: following, ..
            } if chains => RunKind::AxisLines {
              first: !following,
              next: following,
            },
            RunKind::AxisCurves {
              next: following, ..
            } if chains => RunKind::AxisCurves {
              first: !following,
              next: following,
            },
            next => next,
          };

          if let Some(done) = run.replace(Run {
            kind: next,
            operands,
          }) {
            self.write(done);
          }
        }
      }
    }

    if let Some(done) = run {
      self.write(done);
    }
  }

  fn write(&mut self, run: Run) {
    for operand in run.operands {
      number(&mut self.data, operand);
    }

    self.data.push(match run.kind {
      RunKind::Lines => RLINETO,
      RunKind::AxisLines { first: true, .. } => HLINETO,
      RunKind::AxisLines { first: false, .. } => VLINETO,
      RunKind::Curves => RRCURVETO,
      RunKind::HorizontalCurves => HHCURVETO,
      RunKind::VerticalCurves => VVCURVETO,
      RunKind::AxisCurves { first: true, .. } => HVCURVETO,
      RunKind::AxisCurves { first: false, .. } => VHCURVETO,
    });
  }

  fn finish(mut self) -> Vec<u8> {
    self.flush();
    self.data.push(ENDCHAR);
    self.data
  }
}

impl OutlinePen for Charstring {
  fn move_to(&mut self, x: f32, y: f32) {
    self.flush();

    if !self.fits(&[(x, y)]) {
      let (from_x, from_y) = (self.written.0 as f32, self.written.1 as f32);

      self.move_to((from_x + x) / 2.0, (from_y + y) / 2.0);

      return self.move_to(x, y);
    }

    match self.delta(x, y) {
      [dx, 0] => {
        number(&mut self.data, dx);
        self.data.push(HMOVETO);
      }
      [0, dy] => {
        number(&mut self.data, dy);
        self.data.push(VMOVETO);
      }
      [dx, dy] => {
        number(&mut self.data, dx);
        number(&mut self.data, dy);
        self.data.push(RMOVETO);
      }
    }
  }

  fn line_to(&mut self, x: f32, y: f32) {
    if !self.fits(&[(x, y)]) {
      let (x0, y0) = self.last;

      self.line_to((x0 + x) / 2.0, (y0 + y) / 2.0);

      return self.line_to(x, y);
    }

    let delta = self.delta(x, y);

    self.segments.push(Segment::Line(delta));
  }

  fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
    let (x0, y0) = self.last;

    self.curve_to(
      x0 + 2.0 / 3.0 * (cx - x0),
      y0 + 2.0 / 3.0 * (cy - y0),
      x + 2.0 / 3.0 * (cx - x),
      y + 2.0 / 3.0 * (cy - y),
      x,
      y,
    );
  }

  fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
    if !self.fits(&[(cx0, cy0), (cx1, cy1), (x, y)]) {
      let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
      let (m01, m12, m23) = (
        mid(self.last, (cx0, cy0)),
        mid((cx0, cy0), (cx1, cy1)),
        mid((cx1, cy1), (x, y)),
      );
      let (a, b) = (mid(m01, m12), mid(m12, m23));
      let m = mid(a, b);

      self.curve_to(m01.0, m01.1, a.0, a.1, m.0, m.1);

      return self.curve_to(b.0, b.1, m23.0, m23.1, x, y);
    }

    let [dx1, dy1] = self.delta(cx0, cy0);
    let [dx2, dy2] = self.delta(cx1, cy1);
    let [dx3, dy3] = self.delta(x, y);

    self
      .segments
      .push(Segment::Curve([dx1, dy1, dx2, dy2, dx3, dy3]));
  }

  /// A Type 2 contour closes itself.
  fn close(&mut self) {}
}

/// Writes `value` as a Type 2 charstring operand.
fn number(data: &mut Vec<u8>, value: i32) {
  match value {
    -107..=107 => data.push((value + 139) as u8),
    108..=1131 => {
      let value = value - 108;

      data.extend([(value >> 8) as u8 + 247, value as u8]);
    }
    -1131..=-108 => {
      let value = -value - 108;

      data.extend([(value >> 8) as u8 + 251, value as u8]);
    }
    _ => {
      data.push(28);
      data.extend((value.clamp(-32768, 32767) as i16).to_be_bytes());
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn draws_deltas_past_16_bits_in_parts() {
    let mut pen = Charstring::default();

    pen.move_to(-20000.0, 0.0);
    pen.line_to(20000.0, 1.0);
    pen.curve_to(-20000.0, 5.0, 20000.0, 9.0, -20000.0, 12.0);

    let mut end = pen.written;

    for segment in &pen.segments {
      let deltas: &[i32] = match segment {
        Segment::Line(deltas) => deltas,
        Segment::Curve(deltas) => deltas,
      };

      assert!(deltas.iter().all(|&delta| i16::try_from(delta).is_ok()));
    }

    assert_eq!(end, (-20000, 12));
    assert_eq!(pen.bounds, Some([-20000, 0, 20000, 12]));

    pen.move_to(20000.0, -20000.0);
    end = pen.written;
    assert_eq!(end, (20000, -20000));
  }

  #[test]
  fn reals_encode_in_nibbles() {
    let mut dict = Dict::default();

    dict.real(0.001);
    dict.real(1.0 / 2048.0);
    dict.real(1.0);

    assert_eq!(
      dict.0,
      [
        30, 0x1c, 0x3f, // 1e-3
        30, 0x4a, 0x88, 0x28, 0x12, 0x5c, 0x4f, // 4.8828125e-4
        30, 0x1f, // 1
      ]
    );
  }

  #[test]
  fn an_index_holds_its_items_after_their_offsets() {
    assert_eq!(index(&[]), [0, 0]);
    assert_eq!(
      index(&[b"ab".to_vec(), b"c".to_vec()]),
      [0, 2, 1, 1, 3, 4, b'a', b'b', b'c']
    );
  }
}

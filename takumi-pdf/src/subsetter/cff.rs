//! Writes a [CFF](https://adobe-type-tools.github.io/font-tech-notes/pdfs/5176.CFF.pdf) font as a
//! CID-keyed one, with every subroutine copied into the glyphs that call it.

use std::collections::BTreeSet;

use skrifa::{
  GlyphId,
  raw::{
    ps::cff::{CffFontRef, index::Index},
    tables::cff::Cff,
  },
};
use takumi_core::style::number;

use super::GlyphRemapper;

/// How many strings every font shares and leaves out.
const STANDARD_STRINGS: usize = 391;

const NOTICE: u16 = 1;
const FONT_BBOX: u16 = 5;
const CHARSET: u16 = 15;
const CHAR_STRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const SUBRS: u16 = 19;
const COPYRIGHT: u16 = 0x0c00;
const FONT_MATRIX: u16 = 0x0c07;
const ROS: u16 = 0x0c1e;
const CID_COUNT: u16 = 0x0c22;
const FD_ARRAY: u16 = 0x0c24;
const FD_SELECT: u16 = 0x0c25;
const FONT_NAME: u16 = 0x0c26;

pub(super) fn subset(cff: &Cff<'_>, glyphs: &GlyphRemapper) -> Option<Vec<u8>> {
  let data = cff.offset_data().as_bytes();
  let font = CffFontRef::new_cff(data, 0, None).ok()?;
  let top = Dict::read(cff.top_dicts().get(0)?);

  let font_dicts = if font.is_cid() {
    let index = Index::new(data.get(top.offset(FD_ARRAY)?..)?, false).ok()?;

    (0..index.count() as usize)
      .map(|at| Some(FontDict::new(data, Dict::read(index.get(at)?))))
      .collect::<Option<Vec<_>>>()?
  } else {
    // The names and the matrix of such a font stay in the top dictionary.
    let private = top.0.iter().filter(|(operator, _)| *operator == PRIVATE);

    vec![FontDict::new(data, Dict(private.cloned().collect()))]
  };

  let mut char_strings = Vec::with_capacity(glyphs.old_ids().len());
  let mut selected = Vec::with_capacity(glyphs.old_ids().len());

  for &id in glyphs.old_ids() {
    let font_dict = if font.is_cid() {
      usize::from(font.subfont_index(GlyphId::from(id))?)
    } else {
      0
    };
    let mut inliner = Inliner {
      global: font.global_subrs(),
      local: &font_dicts.get(font_dict)?.subrs,
      out: Vec::new(),
      operands: Vec::new(),
      hints: 0,
      mask_len: 0,
    };

    inliner.run(font.charstrings().get(id.into())?, 1)?;
    char_strings.push(inliner.out);
    selected.push(font_dict);
  }

  let used = BTreeSet::from_iter(selected.iter().copied());
  let mut strings = Strings {
    old: Index::Format1(cff.strings()),
    new: vec![b"Adobe", b"Identity"],
  };
  let copyright = strings.keep(top.integer(COPYRIGHT));
  let font_name = strings.keep(top.integer(FONT_NAME));
  let notice = strings.keep(top.integer(NOTICE));
  let font_dict_names: Vec<_> = used
    .iter()
    .map(|&font_dict| strings.keep(font_dicts[font_dict].dict.integer(FONT_NAME)))
    .collect();

  let write_top = |[charset, char_strings, fd_array, fd_select]: [usize; 4]| {
    let mut dict = Vec::new();
    write_entry(
      &mut dict,
      ROS,
      &[
        Number::Integer(STANDARD_STRINGS as i32),
        Number::Integer(STANDARD_STRINGS as i32 + 1),
        Number::Integer(0),
      ],
    );

    for (operator, string) in [
      (COPYRIGHT, copyright),
      (NOTICE, notice),
      (FONT_NAME, font_name),
    ] {
      if let Some(string) = string {
        write_entry(&mut dict, operator, &[string]);
      }
    }

    write_entry(
      &mut dict,
      FONT_MATRIX,
      top.get(FONT_MATRIX).unwrap_or(&scale(Number::Real(0.001))),
    );
    write_entry(
      &mut dict,
      FONT_BBOX,
      top.get(FONT_BBOX).unwrap_or(&[Number::Integer(0); 4]),
    );
    write_entry(&mut dict, CHARSET, &[Number::offset(charset)?]);
    write_entry(&mut dict, CHAR_STRINGS, &[Number::offset(char_strings)?]);
    write_entry(&mut dict, CID_COUNT, &[Number::Integer(u16::MAX.into())]);
    write_entry(&mut dict, FD_ARRAY, &[Number::offset(fd_array)?]);
    write_entry(&mut dict, FD_SELECT, &[Number::offset(fd_select)?]);

    write_index(&[dict])
  };

  let names_start = usize::from(cff.header().hdr_size());
  let names_len = cff.names().size_in_bytes()?;
  let mut out = vec![1, 0, 4, 4];
  out.extend_from_slice(data.get(names_start..names_start + names_len)?);

  // An offset takes five bytes whatever it is, so the length is known before the offsets are.
  let top_start = out.len();
  out.extend(write_top([0; 4])?);
  let top_end = out.len();

  out.extend(write_index(&strings.new)?);
  // No global subroutines.
  out.extend([0, 0]);

  let charset = out.len();
  match glyphs.num_gids() {
    1 => out.push(0),
    count => {
      out.extend([2, 0, 1]);
      out.extend((count - 2).to_be_bytes());
    }
  }

  let mut font_dict_index = Vec::with_capacity(used.len());

  for (&font_dict, name) in used.iter().zip(font_dict_names) {
    let FontDict { dict, private, .. } = &font_dicts[font_dict];
    let private_start = out.len();

    for (operator, operands) in &private.0 {
      if *operator != SUBRS {
        write_entry(&mut out, *operator, operands);
      }
    }

    let matrix = match dict.get(FONT_MATRIX) {
      // The matrix of the top dictionary defaults to a thousandth, which this one then undoes.
      Some(&[a, b, c, d, e, f]) if top.get(FONT_MATRIX).is_none() => {
        let scaled = |number: Number| Number::Real((number.value() * 1000.0) as f32);
        let moved = |number: Number| Number::Real(number.value() as f32);

        [
          scaled(a),
          scaled(b),
          scaled(c),
          scaled(d),
          moved(e),
          moved(f),
        ]
      }
      Some(&[a, b, c, d, e, f]) => [a, b, c, d, e, f],
      _ => scale(Number::Integer(1)),
    };

    let mut written = Vec::new();
    write_entry(&mut written, FONT_MATRIX, &matrix);
    write_entry(
      &mut written,
      PRIVATE,
      &[
        Number::offset(out.len() - private_start)?,
        Number::offset(private_start)?,
      ],
    );

    if let Some(name) = name {
      write_entry(&mut written, FONT_NAME, &[name]);
    }

    font_dict_index.push(written);
  }

  let fd_select = out.len();
  if font.is_cid() {
    out.push(0);

    for font_dict in &selected {
      out.push(u8::try_from(used.range(..font_dict).count()).ok()?);
    }
  } else {
    out.extend([3, 0, 1, 0, 0, 0]);
    out.extend(glyphs.num_gids().to_be_bytes());
  }

  let fd_array = out.len();
  out.extend(write_index(&font_dict_index)?);

  let char_strings_start = out.len();
  out.extend(write_index(&char_strings)?);

  let top = write_top([charset, char_strings_start, fd_array, fd_select])?;
  out[top_start..top_end].copy_from_slice(&top);

  Some(out)
}

fn scale(factor: Number) -> [Number; 6] {
  let zero = Number::Integer(0);

  [factor, zero, zero, factor, zero, zero]
}

struct Strings<'a> {
  old: Index<'a>,
  new: Vec<&'a [u8]>,
}

impl Strings<'_> {
  /// The new ID of a string of the font's own.
  fn keep(&mut self, id: Option<i32>) -> Option<Number> {
    let old = usize::try_from(id?).ok()?.checked_sub(STANDARD_STRINGS)?;
    let string = self.old.get(old)?;
    let new = self
      .new
      .iter()
      .position(|kept| *kept == string)
      .unwrap_or_else(|| {
        self.new.push(string);
        self.new.len() - 1
      });

    Some(Number::Integer((STANDARD_STRINGS + new) as i32))
  }
}

struct FontDict<'a> {
  dict: Dict,
  private: Dict,
  subrs: Index<'a>,
}

impl<'a> FontDict<'a> {
  fn new(data: &'a [u8], dict: Dict) -> Self {
    let private = match dict.get(PRIVATE) {
      Some([len, start]) => len
        .integer()
        .zip(start.integer())
        .and_then(|(len, start)| Some((usize::try_from(len).ok()?, usize::try_from(start).ok()?)))
        .and_then(|(len, start)| {
          data
            .get(start..)?
            .split_at_checked(len)
            .map(|(it, _)| (it, start))
        }),
      _ => None,
    };
    let (private, start) = private.unwrap_or_default();
    let private = Dict::read(private);
    let subrs = private
      .offset(SUBRS)
      .and_then(|offset| data.get(start.checked_add(offset)?..))
      .and_then(|data| Index::new(data, false).ok())
      .unwrap_or(Index::Empty);

    Self {
      dict,
      private,
      subrs,
    }
  }
}

/// Operators with their operands. A two-byte operator has its first byte in the upper half.
struct Dict(Vec<(u16, Vec<Number>)>);

impl Dict {
  /// Reads up to the first entry that is malformed.
  fn read(mut data: &[u8]) -> Self {
    let mut entries = Vec::new();
    let mut operands = Vec::new();

    while let Some([first]) = take(&mut data) {
      if matches!(first, 28..=30 | 32..=254) {
        let Some(number) = Number::read(first, &mut data) else {
          break;
        };
        operands.push(number);
      } else if first != 12 {
        entries.push((first.into(), std::mem::take(&mut operands)));
      } else if let Some([second]) = take(&mut data) {
        entries.push((
          u16::from_be_bytes([first, second]),
          std::mem::take(&mut operands),
        ));
      }
    }

    Self(entries)
  }

  fn get(&self, operator: u16) -> Option<&[Number]> {
    self
      .0
      .iter()
      .rev()
      .find(|entry| entry.0 == operator)
      .map(|(_, operands)| operands.as_slice())
  }

  fn integer(&self, operator: u16) -> Option<i32> {
    match self.get(operator)? {
      [number] => number.integer(),
      _ => None,
    }
  }

  fn offset(&self, operator: u16) -> Option<usize> {
    self.integer(operator)?.try_into().ok()
  }
}

#[derive(Clone, Copy)]
enum Number {
  Integer(i32),
  Real(f32),
  /// An integer that always takes five bytes.
  Offset(i32),
}

impl Number {
  fn offset(offset: usize) -> Option<Self> {
    Some(Self::Offset(offset.try_into().ok()?))
  }

  fn read(first: u8, data: &mut &[u8]) -> Option<Self> {
    if first != 30 {
      return read_integer(first, data).map(Self::Integer);
    }

    let mut text = String::new();

    loop {
      let [byte] = take(data)?;

      for nibble in [byte >> 4, byte & 15] {
        match nibble {
          0..=9 => text.push((b'0' + nibble).into()),
          10 => text.push('.'),
          11 => text.push('E'),
          12 => text.push_str("E-"),
          14 => text.push('-'),
          15 => return number::parse(&text).map(|real| Self::Real(real as f32)),
          _ => return None,
        }
      }
    }
  }

  fn write(self, out: &mut Vec<u8>) {
    match self {
      Self::Integer(value) => write_integer(value, out),
      Self::Offset(value) => {
        out.push(29);
        out.extend(value.to_be_bytes());
      }
      Self::Real(value) => {
        let value = if value.is_finite() { value } else { 0.0 };
        let mut nibbles: Vec<u8> = value
          .to_string()
          .bytes()
          .map(|byte| match byte {
            b'.' => 10,
            b'-' => 14,
            digit => digit - b'0',
          })
          .collect();
        nibbles.push(15);

        out.push(30);
        out.extend(
          nibbles
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair.get(1).unwrap_or(&15)),
        );
      }
    }
  }

  fn value(self) -> f64 {
    match self {
      Self::Integer(value) | Self::Offset(value) => value.into(),
      Self::Real(value) => value.into(),
    }
  }

  fn integer(self) -> Option<i32> {
    match self {
      Self::Integer(value) | Self::Offset(value) => Some(value),
      Self::Real(value) => (value.fract() == 0.0).then_some(value as i32),
    }
  }
}

fn read_integer(first: u8, data: &mut &[u8]) -> Option<i32> {
  let first = i32::from(first);

  Some(match first {
    28 => i16::from_be_bytes(take(data)?).into(),
    29 => i32::from_be_bytes(take(data)?),
    32..=246 => first - 139,
    247..=250 => (first - 247) * 256 + i32::from(take::<1>(data)?[0]) + 108,
    251..=254 => (251 - first) * 256 - i32::from(take::<1>(data)?[0]) - 108,
    _ => return None,
  })
}

fn write_integer(value: i32, out: &mut Vec<u8>) {
  match value {
    -107..=107 => out.push((value + 139) as u8),
    108..=1131 => out.extend([((value - 108) / 256 + 247) as u8, (value - 108) as u8]),
    -1131..=-108 => out.extend([((-value - 108) / 256 + 251) as u8, (-value - 108) as u8]),
    -32768..=32767 => {
      out.push(28);
      out.extend((value as i16).to_be_bytes());
    }
    _ => Number::Offset(value).write(out),
  }
}

fn write_entry(out: &mut Vec<u8>, operator: u16, operands: &[Number]) {
  for operand in operands {
    operand.write(out);
  }

  match operator.to_be_bytes() {
    [0, operator] => out.push(operator),
    operator => out.extend(operator),
  }
}

fn write_index(items: &[impl AsRef<[u8]>]) -> Option<Vec<u8>> {
  let mut index = u16::try_from(items.len()).ok()?.to_be_bytes().to_vec();

  if items.is_empty() {
    return Some(index);
  }

  let lens = items.iter().map(|item| item.as_ref().len());
  let end = u32::try_from(lens.clone().sum::<usize>() + 1).ok()?;
  let unused = end.leading_zeros() as usize / 8;
  let mut offset = 1_u32;

  index.push(4 - unused as u8);
  index.extend_from_slice(&offset.to_be_bytes()[unused..]);

  for len in lens {
    offset += len as u32;
    index.extend_from_slice(&offset.to_be_bytes()[unused..]);
  }

  for item in items {
    index.extend_from_slice(item.as_ref());
  }

  Some(index)
}

/// Copies a glyph's program with its subroutines in the places that call them.
struct Inliner<'a> {
  global: &'a Index<'a>,
  local: &'a Index<'a>,
  out: Vec<u8>,
  /// Where each operand starts in `out`, and its value if it is an integer.
  operands: Vec<(usize, Option<i32>)>,
  hints: usize,
  mask_len: usize,
}

impl Inliner<'_> {
  /// Copies one program and returns whether the glyph ends with it.
  fn run(&mut self, mut program: &[u8], depth: usize) -> Option<bool> {
    const MAX_DEPTH: usize = 64;
    const MAX_OPERANDS: usize = 48;

    if depth > MAX_DEPTH {
      return None;
    }

    while let Some([operator]) = take(&mut program) {
      match operator {
        28 | 32..=255 => {
          if self.operands.len() == MAX_OPERANDS {
            return None;
          }

          let start = self.out.len();
          let value = if operator == 255 {
            let fixed = i32::from_be_bytes(take(&mut program)?);
            self.out.push(operator);
            self.out.extend(fixed.to_be_bytes());
            (fixed & 0xffff == 0).then_some(fixed >> 16)
          } else {
            let value = read_integer(operator, &mut program)?;
            write_integer(value, &mut self.out);
            Some(value)
          };

          self.operands.push((start, value));
        }
        // `callsubr` and `callgsubr`
        10 | 29 => {
          let subrs = if operator == 10 {
            self.local
          } else {
            self.global
          };
          let (start, index) = self.operands.pop()?;
          let index = index?.checked_add(subrs.subr_bias())?;
          self.out.truncate(start);

          if self.run(subrs.get(index.try_into().ok()?)?, depth + 1)? {
            return Some(true);
          }
        }
        // `return`
        11 => return Some(false),
        // `endchar`, which with four operands draws an accented character from two others
        14 => {
          self.out.push(operator);
          return (self.operands.len() < 4).then_some(true);
        }
        // `hstem`, `vstem`, `hstemhm` and `vstemhm`
        1 | 3 | 18 | 23 => {
          self.out.push(operator);
          self.count_hints();
        }
        // `hintmask` and `cntrmask`
        19 | 20 => {
          self.out.push(operator);

          if self.mask_len == 0 {
            self.count_hints();
            self.mask_len = self.hints.div_ceil(8);
          }

          let (mask, rest) = program.split_at_checked(self.mask_len)?;
          self.out.extend_from_slice(mask);
          program = rest;
        }
        // Lines, curves and moves.
        4..=8 | 21 | 22 | 24..=27 | 30 | 31 => {
          self.out.push(operator);
          self.operands.clear();
        }
        // The four kinds of `flex`.
        12 => {
          let [flex @ 34..=37] = take(&mut program)? else {
            return None;
          };
          self.out.extend([operator, flex]);
          self.operands.clear();
        }
        _ => return None,
      }
    }

    Some(false)
  }

  /// Counts a pair of operands as a hint. An odd one is the glyph's width.
  fn count_hints(&mut self) {
    self.hints += self.operands.len() / 2;
    self.operands.clear();
  }
}

fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
  let (head, tail) = data.split_first_chunk()?;
  *data = tail;

  Some(*head)
}

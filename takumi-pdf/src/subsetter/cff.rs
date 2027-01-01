//! Writes a [CFF](https://adobe-type-tools.github.io/font-tech-notes/pdfs/5176.CFF.pdf) font as a
//! CID-keyed one, with every subroutine copied into the glyphs that call it.

use std::{iter, mem};

use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  instance::LocationRef,
  outline::{DrawSettings, OutlinePen},
  prelude::Size,
  raw::{
    TableProvider,
    ps::cff::{CffFontRef, index::Index},
    tables::cff::Cff,
  },
};
use takumi_core::{bytes::Bytes, resources::glyph::draw_outline, style::number};

use super::{Budget, GlyphRemapper};

/// How many strings every font shares and leaves out.
const STANDARD_STRINGS: usize = 391;

/// The most operands an operator takes, in a dictionary and in a glyph's program.
const MAX_OPERANDS: usize = 48;

const NOTICE: u16 = 1;
const FONT_BBOX: u16 = 5;
const CHARSET: u16 = 15;
const CHAR_STRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const SUBRS: u16 = 19;
const NOMINAL_WIDTH: u16 = 21;
const COPYRIGHT: u16 = 0x0c00;
const FONT_MATRIX: u16 = 0x0c07;
const ROS: u16 = 0x0c1e;
const CID_COUNT: u16 = 0x0c22;
const FD_ARRAY: u16 = 0x0c24;
const FD_SELECT: u16 = 0x0c25;
const FONT_NAME: u16 = 0x0c26;

const RETURN: u8 = 11;
const END_CHAR: u8 = 14;
const CALL_LOCAL_SUBR: u8 = 10;
const CALL_GLOBAL_SUBR: u8 = 29;

pub(super) fn subset(
  font: &FontRef<'_>,
  table: &Cff<'_>,
  glyphs: &GlyphRemapper,
) -> Option<Vec<u8>> {
  let data = table.offset_data().as_bytes();
  let cff = CffFontRef::new_cff(data, 0, None).ok()?;
  let top = Dict(table.top_dicts().get(0)?);
  let fd_array = if cff.is_cid() {
    Some(
      Index::new(
        Bytes::new(data)
          .at(top.offset(FD_ARRAY)?.try_into().ok()?)
          .ok()?
          .rest(),
        false,
      )
      .ok()?,
    )
  } else {
    None
  };

  // An OpenType font without a matrix is as large as `head` tells.
  let units_per_em = font
    .head()
    .map(|head| f32::from(head.units_per_em()))
    .ok()
    .filter(|&units| units > 0.0)
    .unwrap_or(1000.0);

  let mut budget = Budget::new(data.len());
  let mut font_dicts: Vec<(u16, FontDict<'_>)> = Vec::new();
  // By new ID. A glyph kept again has the program of the first one.
  let mut programs = Vec::with_capacity(glyphs.old_ids().len());
  let mut repeated = Vec::new();
  let mut selected = Vec::with_capacity(glyphs.old_ids().len());

  for (new, (id, first)) in glyphs.with_first().enumerate() {
    let id = GlyphId::from(id);
    let at = cff.subfont_index(id)?;
    let index = match font_dicts.binary_search_by_key(&at, |&(key, _)| key) {
      Ok(index) => index,
      Err(index) => {
        let font_dict = match &fd_array {
          Some(fd_array) => {
            let dict = Dict(budget.read(fd_array.get(at.into())?)?);

            FontDict::new(data, dict, &dict, &mut budget)?
          }
          // The names and the matrix of such a font stay in the top dictionary.
          None => FontDict::new(data, Dict(&[]), &top, &mut budget)?,
        };
        font_dicts.insert(index, (at, font_dict));
        index
      }
    };
    let font_dict = &font_dicts.get(index)?.1;

    selected.push(at);

    if new != usize::from(first) {
      programs.push(Vec::new());
      repeated.push(first);
      continue;
    }

    let mut inliner = Inliner {
      global: cff.global_subrs(),
      local: &font_dict.subrs,
      budget: &mut budget,
      out: Vec::new(),
      operands: Vec::new(),
      hints: 0,
      is_drawn: false,
    };

    match cff
      .charstrings()
      .get(id.to_u32() as usize)
      .and_then(|program| inliner.run(program, 0))
    {
      Some(true) => {}
      Some(false) => inliner.end(),
      None => inliner.leave_to_outline(),
    }

    let is_drawn = inliner.is_drawn;
    let mut program = inliner.out;

    // What is drawn went through the matrix, which the PDF would apply again.
    if is_drawn && !keeps_units(&top, &font_dict.dict, units_per_em) {
      return None;
    }

    if is_drawn && let Some(drawn) = OutlineProgram::draw(font, id, &font_dict.private) {
      budget.read(&drawn)?;
      program = drawn;
    }

    // A glyph that cannot be read is empty, as on the screen, unless the budget ended it.
    if program.is_empty() {
      program = budget.read(&[END_CHAR])?.to_vec();
    }

    programs.push(program);
  }

  // Glyphs kept more than once are global subroutines that each of them calls.
  repeated.sort_unstable();
  repeated.dedup();
  let shared: Vec<_> = repeated
    .iter()
    .map(|&first| programs.get_mut(usize::from(first)).map(mem::take))
    .collect::<Option<_>>()?;

  for (program, (_, first)) in programs.iter_mut().zip(glyphs.with_first()) {
    if let Ok(index) = repeated.binary_search(&first) {
      write_integer(index as i32 - subr_bias(shared.len()), program);
      program.push(CALL_GLOBAL_SUBR);
    }
  }

  let mut strings = Strings {
    old: Index::Format1(table.strings()),
    ids: Vec::new(),
    new: vec![b"Adobe", b"Identity"],
  };
  let copyright = strings.keep(top.integer(COPYRIGHT), &mut budget);
  let font_name = strings.keep(top.integer(FONT_NAME), &mut budget);
  let notice = strings.keep(top.integer(NOTICE), &mut budget);
  let font_dict_names: Vec<_> = font_dicts
    .iter()
    .map(|(_, font_dict)| strings.keep(font_dict.dict.integer(FONT_NAME), &mut budget))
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
      &top
        .get(FONT_MATRIX)
        .unwrap_or_else(|| scale(Number::Real(1.0 / units_per_em)).to_vec()),
    );
    write_entry(
      &mut dict,
      FONT_BBOX,
      &top
        .get(FONT_BBOX)
        .unwrap_or_else(|| vec![Number::Integer(0); 4]),
    );
    write_entry(&mut dict, CHARSET, &[Number::offset(charset)?]);
    write_entry(&mut dict, CHAR_STRINGS, &[Number::offset(char_strings)?]);
    write_entry(&mut dict, CID_COUNT, &[Number::Integer(u16::MAX.into())]);
    write_entry(&mut dict, FD_ARRAY, &[Number::offset(fd_array)?]);
    write_entry(&mut dict, FD_SELECT, &[Number::offset(fd_select)?]);

    write_index(&[dict])
  };

  let names_start = usize::from(table.header().hdr_size());
  let names_len = table.names().size_in_bytes()?;
  let mut out = vec![1, 0, 4, 4];
  out.extend_from_slice(
    Bytes::new(data)
      .range(names_start..names_start.checked_add(names_len)?)
      .ok()?,
  );

  // An offset takes five bytes whatever it is, so the length is known before the offsets are.
  let top_start = out.len();
  out.extend(write_top([0; 4])?);
  let top_end = out.len();

  out.extend(write_index(&strings.new)?);
  out.extend(write_index(&shared)?);

  let charset = out.len();
  match glyphs.num_gids() {
    1 => out.push(0),
    count => {
      out.extend([2, 0, 1]);
      out.extend((count - 2).to_be_bytes());
    }
  }

  let mut font_dict_index = Vec::with_capacity(font_dicts.len());

  for ((_, FontDict { dict, private, .. }), name) in font_dicts.iter().zip(font_dict_names) {
    let private_start = out.len();

    for (operator, operands) in private.entries() {
      if operator != SUBRS {
        write_entry(&mut out, operator, &operands);
      }
    }

    let matrix = match dict.get(FONT_MATRIX).as_deref() {
      // The matrix written for the top dictionary, which this one then undoes.
      Some(&[a, b, c, d, e, f]) if top.get(FONT_MATRIX).is_none() => {
        let scaled =
          |number: Number| Number::Real((number.value() * f64::from(units_per_em)) as f32);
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
  if fd_array.is_some() {
    out.push(0);

    for at in &selected {
      let index = font_dicts.binary_search_by_key(at, |&(key, _)| key).ok()?;
      out.push(u8::try_from(index).ok()?);
    }
  } else {
    out.extend([3, 0, 1, 0, 0, 0]);
    out.extend(glyphs.num_gids().to_be_bytes());
  }

  let fd_array_start = out.len();
  out.extend(write_index(&font_dict_index)?);

  let char_strings_start = out.len();
  out.extend(write_index(&programs)?);

  let top = write_top([charset, char_strings_start, fd_array_start, fd_select])?;
  out.get_mut(top_start..top_end)?.copy_from_slice(&top);

  Some(out)
}

fn scale(factor: Number) -> [Number; 6] {
  let zero = Number::Integer(0);

  [factor, zero, zero, factor, zero, zero]
}

struct Strings<'a> {
  old: Index<'a>,
  /// The strings kept after the first two of `new`.
  ids: Vec<usize>,
  new: Vec<&'a [u8]>,
}

impl Strings<'_> {
  /// The new ID of a string of the font's own.
  fn keep(&mut self, id: Option<i32>, budget: &mut Budget) -> Option<Number> {
    let old = usize::try_from(id?).ok()?.checked_sub(STANDARD_STRINGS)?;
    let kept = match self.ids.iter().position(|&kept| kept == old) {
      Some(kept) => kept,
      None => {
        self.new.push(budget.read(self.old.get(old)?)?);
        self.ids.push(old);
        self.ids.len() - 1
      }
    };

    Some(Number::Integer((STANDARD_STRINGS + 2 + kept) as i32))
  }
}

struct FontDict<'a> {
  dict: Dict<'a>,
  private: Dict<'a>,
  subrs: Index<'a>,
}

impl<'a> FontDict<'a> {
  /// A font dictionary, with the private one that `owner` names.
  fn new(data: &'a [u8], dict: Dict<'a>, owner: &Dict<'a>, budget: &mut Budget) -> Option<Self> {
    let private = match owner.get(PRIVATE).as_deref() {
      Some([len, start]) => len
        .integer()
        .zip(start.integer())
        .and_then(|(len, start)| Some((usize::try_from(len).ok()?, usize::try_from(start).ok()?)))
        .and_then(|(len, start)| {
          Some((
            Bytes::new(data)
              .range(start..start.checked_add(len)?)
              .ok()?,
            start,
          ))
        }),
      _ => None,
    };
    let (private, start) = private.unwrap_or_default();
    let private = Dict(budget.read(private)?);
    let subrs = private
      .offset(SUBRS)
      .and_then(|offset| {
        Bytes::new(data)
          .at(start.checked_add(offset)?.try_into().ok()?)
          .ok()
          .map(Bytes::rest)
      })
      .and_then(|data| Index::new(data, false).ok())
      .unwrap_or(Index::Empty);

    Some(Self {
      dict,
      private,
      subrs,
    })
  }
}

/// A dictionary as the font has it.
#[derive(Clone, Copy)]
struct Dict<'a>(&'a [u8]);

impl Dict<'_> {
  /// The operators with their operands, up to the first entry that is malformed. A two-byte
  /// operator has its first byte in the upper half.
  fn entries(&self) -> impl Iterator<Item = (u16, Vec<Number>)> {
    let mut data = Bytes::new(self.0);

    iter::from_fn(move || {
      let mut operands = Vec::new();

      loop {
        let first = data.u8().ok()?;

        match first {
          28..=30 | 32..=254 if operands.len() < MAX_OPERANDS => {
            operands.push(Number::read(first, &mut data)?);
          }
          28..=30 | 32..=254 => return None,
          12 => {
            let second = data.u8().ok()?;

            return Some(((u16::from(first) << 8) | u16::from(second), operands));
          }
          _ => return Some((first.into(), operands)),
        }
      }
    })
    .fuse()
  }

  fn get(&self, operator: u16) -> Option<Vec<Number>> {
    self
      .entries()
      .filter(|entry| entry.0 == operator)
      .last()
      .map(|(_, operands)| operands)
  }

  fn integer(&self, operator: u16) -> Option<i32> {
    match self.get(operator)?.as_slice() {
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

  fn read(first: u8, data: &mut Bytes<'_>) -> Option<Self> {
    if first != 30 {
      return read_integer(first, data).map(Self::Integer);
    }

    let mut text = String::new();

    loop {
      let byte = data.u8().ok()?;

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
        out.extend(nibbles.chunks(2).filter_map(|pair| {
          pair
            .first()
            .map(|first| first << 4 | pair.get(1).unwrap_or(&15))
        }));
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

fn read_integer(first: u8, data: &mut Bytes<'_>) -> Option<i32> {
  let first = i32::from(first);

  Some(match first {
    28 => data.u16_be().ok()?.cast_signed().into(),
    29 => data.u32_be().ok()?.cast_signed(),
    32..=246 => first - 139,
    247..=250 => (first - 247) * 256 + i32::from(data.u8().ok()?) + 108,
    251..=254 => (251 - first) * 256 - i32::from(data.u8().ok()?) - 108,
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
  let end = u32::try_from(lens.clone().try_fold(1usize, usize::checked_add)?).ok()?;
  let unused = end.leading_zeros() as usize / 8;
  let mut offset = 1_u32;

  index.push(4 - unused as u8);
  index.extend(offset.to_be_bytes().into_iter().skip(unused));

  for len in lens {
    offset += len as u32;
    index.extend(offset.to_be_bytes().into_iter().skip(unused));
  }

  for item in items {
    index.extend_from_slice(item.as_ref());
  }

  Some(index)
}

/// Whether the matrices of a font do nothing but bring its units to one em.
fn keeps_units(top: &Dict<'_>, font_dict: &Dict<'_>, units_per_em: f32) -> bool {
  let mut scale = None;

  for matrix in [top, font_dict]
    .into_iter()
    .filter_map(|dict| dict.get(FONT_MATRIX))
  {
    let &[a, b, c, d, e, f] = &matrix[..] else {
      return false;
    };
    let [a, b, c, d, e, f] = [a, b, c, d, e, f].map(Number::value);

    if a != d || [b, c, e, f] != [0.0; 4] {
      return false;
    }
    scale = Some(scale.unwrap_or(1.0) * a);
  }

  scale.is_none_or(|scale| (scale * f64::from(units_per_em) - 1.0).abs() < 1e-3)
}

/// Copies a glyph's program with its subroutines in the places that call them, within the
/// [limits](https://adobe-type-tools.github.io/font-tech-notes/pdfs/5177.Type2.pdf#page=33) of the
/// format.
struct Inliner<'a> {
  global: &'a Index<'a>,
  local: &'a Index<'a>,
  budget: &'a mut Budget,
  out: Vec<u8>,
  /// Where each operand starts in `out`, and its value if it is an integer.
  operands: Vec<(usize, Option<i32>)>,
  hints: usize,
  /// Whether `out` lacks what only the outline shows: a letter with its accent, or in an empty
  /// `out` what the font computes or breaks the rules with.
  is_drawn: bool,
}

impl Inliner<'_> {
  /// Copies one program and returns whether the glyph ends with it.
  fn run(&mut self, program: &[u8], depth: usize) -> Option<bool> {
    const MAX_DEPTH: usize = 10;

    if depth > MAX_DEPTH {
      return None;
    }

    let mut program = Bytes::new(self.budget.read(program)?);

    while let Ok(operator) = program.u8() {
      match operator {
        28 | 32..=255 => {
          if self.operands.len() == MAX_OPERANDS {
            return None;
          }

          let start = self.out.len();
          let value = if operator == 255 {
            let fixed = program.u32_be().ok()?.cast_signed();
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
        CALL_LOCAL_SUBR | CALL_GLOBAL_SUBR => {
          let subrs = if operator == CALL_LOCAL_SUBR {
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
        RETURN => return Some(false),
        END_CHAR => {
          self.is_drawn = self.operands.len() >= 4;
          self.end();
          return Some(true);
        }
        // `hstem`, `vstem`, `hstemhm` and `vstemhm`
        1 | 3 | 18 | 23 => {
          self.out.push(operator);
          self.count_hints();
        }
        // `hintmask` and `cntrmask`
        19 | 20 => {
          self.out.push(operator);

          self.count_hints();

          let mask = program.take(self.hints.div_ceil(8).try_into().ok()?).ok()?;
          self.out.extend_from_slice(mask);
        }
        // Lines, curves and moves.
        4..=8 | 21 | 22 | 24..=27 | 30 | 31 => {
          self.out.push(operator);
          self.operands.clear();
        }
        12 => match program.array::<1>().ok()? {
          // `dotsection`, which does nothing.
          [0] => {}
          // `div`
          [12] => {
            self.operands.pop()?;
            self.operands.last_mut()?.1 = None;
            self.out.extend([operator, 12]);
          }
          // The four kinds of `flex`.
          [flex @ 34..=37] => {
            self.out.extend([operator, flex]);
            self.operands.clear();
          }
          // Arithmetic, storage and conditions.
          [3..=5 | 9..=11 | 14 | 15 | 18 | 20..=24 | 26..=30] => {
            self.leave_to_outline();
            return Some(true);
          }
          _ => self.leave_out_operands(),
        },
        // Reserved operators do nothing.
        _ => self.leave_out_operands(),
      }
    }

    Some(false)
  }

  /// Ends the glyph. Four operands would draw an accented letter from two other glyphs, and one
  /// before them is the glyph's width.
  fn end(&mut self) {
    if let Some(accent) = self.operands.len().checked_sub(4)
      && let Some(&(start, _)) = self.operands.get(accent.min(1))
    {
      self.out.truncate(start);
    }

    self.out.push(END_CHAR);
  }

  fn leave_to_outline(&mut self) {
    self.out.clear();
    self.is_drawn = true;
  }

  fn leave_out_operands(&mut self) {
    if let Some(&(start, _)) = self.operands.first() {
      self.out.truncate(start);
    }

    self.operands.clear();
  }

  /// Counts a pair of operands as a hint. An odd one is the glyph's width.
  fn count_hints(&mut self) {
    self.hints += self.operands.len() / 2;
    self.operands.clear();
  }
}

/// What a subroutine's index is written without, in a font that has `count` of them.
fn subr_bias(count: usize) -> i32 {
  match count {
    0..1240 => 107,
    1240..33900 => 1131,
    _ => 32768,
  }
}

/// A glyph's program written from its outline, without hints.
struct OutlineProgram {
  out: Vec<u8>,
  last_point: [f32; 2],
}

impl OutlineProgram {
  /// Draws the glyph `id`, whose width is relative to that in the `private` dictionary.
  fn draw(font: &FontRef<'_>, id: GlyphId, private: &Dict<'_>) -> Option<Vec<u8>> {
    let nominal = private
      .get(NOMINAL_WIDTH)
      .and_then(|width| width.first().map(|width| width.value()))
      .unwrap_or_default();
    let width = font
      .glyph_metrics(Size::unscaled(), LocationRef::default())
      .advance_width(id)?;
    let mut program = Self {
      out: Vec::new(),
      last_point: [0.0; 2],
    };

    program.write(width - nominal as f32);
    draw_outline(
      &font.outline_glyphs().get(id)?,
      DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
      &mut program,
    )
    .ok()?;
    program.out.push(END_CHAR);

    Some(program.out)
  }

  /// Writes a number of up to 16 bits after the point.
  fn write(&mut self, value: f32) {
    // Past 16 bits before the point it wraps, as the sums of whoever reads it do.
    let fixed = (f64::from(value) * 65536.0).round() as i64 as i32;

    if fixed & 0xffff == 0 {
      write_integer(fixed >> 16, &mut self.out);
    } else {
      self.out.push(255);
      self.out.extend(fixed.to_be_bytes());
    }
  }

  /// Writes the way through `points`, and the operator it is for.
  fn push<const N: usize>(&mut self, points: [[f32; 2]; N], operator: u8) {
    for [x, y] in points {
      self.write(x - self.last_point[0]);
      self.write(y - self.last_point[1]);
      self.last_point = [x, y];
    }

    self.out.push(operator);
  }
}

impl OutlinePen for OutlineProgram {
  fn move_to(&mut self, x: f32, y: f32) {
    self.push([[x, y]], 21);
  }

  fn line_to(&mut self, x: f32, y: f32) {
    self.push([[x, y]], 5);
  }

  fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
    let [from_x, from_y] = self.last_point;
    let control = |end: f32, control: f32| end + (control - end) * 2.0 / 3.0;

    self.curve_to(
      control(from_x, cx),
      control(from_y, cy),
      control(x, cx),
      control(y, cy),
      x,
      y,
    );
  }

  fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
    self.push([[cx0, cy0], [cx1, cy1], [x, y]], 8);
  }

  /// A move or the end closes a contour.
  fn close(&mut self) {}
}

#[cfg(test)]
mod tests {
  use std::slice;

  use super::{super::tests, *};

  /// A font whose glyphs are the empty `.notdef` and `programs`, named by `strings`.
  fn font(strings: &[u16], programs: &[Vec<u8>], subrs: &[Vec<u8>]) -> Vec<u8> {
    font_with_matrix(None, strings, programs, subrs)
  }

  fn font_with_matrix(
    matrix: Option<[f32; 6]>,
    strings: &[u16],
    programs: &[Vec<u8>],
    subrs: &[Vec<u8>],
  ) -> Vec<u8> {
    let mut programs = programs.to_vec();
    programs.insert(0, vec![END_CHAR]);

    let charset: Vec<u8> = [0]
      .into_iter()
      .chain(strings.iter().flat_map(|string| string.to_be_bytes()))
      .collect();
    let mut private = Vec::new();
    write_entry(&mut private, NOMINAL_WIDTH, &[Number::Integer(400)]);

    let index = |items: &[Vec<u8>]| write_index(items).unwrap();
    let write = |starts: [usize; 3]| {
      let [charset, programs, private_start] = starts.map(|it| Number::offset(it).unwrap());
      let mut top = Vec::new();
      if let Some(matrix) = matrix {
        write_entry(&mut top, FONT_MATRIX, &matrix.map(Number::Real));
      }
      write_entry(&mut top, CHARSET, &[charset]);
      write_entry(&mut top, CHAR_STRINGS, &[programs]);
      write_entry(
        &mut top,
        PRIVATE,
        &[Number::Integer(private.len() as i32), private_start],
      );

      [
        vec![1, 0, 4, 4],
        index(&[b"Font".to_vec()]),
        index(&[top]),
        index(&[]),
        index(subrs),
      ]
      .concat()
    };
    let start = write([0; 3]).len();
    let written = index(&programs);
    let mut table = write([
      start,
      start + charset.len(),
      start + charset.len() + written.len(),
    ]);
    table.extend([charset, written, private].concat());

    tests::font(programs.len() as u16, vec![(*b"CFF ", table.into())])
  }

  /// A program of numbers and, as `Err`, operators.
  fn program(parts: &[Result<i32, u8>]) -> Vec<u8> {
    let mut program = Vec::new();

    for part in parts {
      match *part {
        Ok(number) => write_integer(number, &mut program),
        Err(operator) => program.push(operator),
      }
    }
    program
  }

  /// Subsets a font to its glyphs `ids`, and returns the outlines it had and the ones it has.
  fn outlines(data: &[u8], ids: &[u16]) -> (Vec<String>, Vec<String>) {
    let font = FontRef::new(data).unwrap();
    let mut glyphs = GlyphRemapper::new();

    for &id in ids {
      if glyphs.get(id).is_some() {
        glyphs.duplicate(id);
      } else {
        glyphs.remap(id);
      }
    }

    let table = super::super::subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = tests::font(ids.len() as u16 + 1, vec![(*b"CFF ", table.into())]);
    let subset = FontRef::new(&subset).unwrap();

    (
      ids.iter().map(|&id| tests::outline(&font, id)).collect(),
      (1..=ids.len() as u16)
        .map(|id| tests::outline(&subset, id))
        .collect(),
    )
  }

  const MOVE: Result<i32, u8> = Err(21);
  const LINE: Result<i32, u8> = Err(5);
  const END: Result<i32, u8> = Err(END_CHAR);

  /// A triangle at `x` and `y`.
  fn triangle(x: i32, y: i32) -> Vec<u8> {
    program(&[
      Ok(x),
      Ok(y),
      MOVE,
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ])
  }

  #[test]
  fn division_and_dotsection_are_kept() {
    let data = font(
      &[34],
      &[program(&[
        Ok(100),
        Ok(4),
        Err(12),
        Err(12),
        Ok(20),
        MOVE,
        Err(12),
        Err(0),
        Ok(300),
        Ok(0),
        LINE,
        Ok(0),
        Ok(200),
        LINE,
        END,
      ])],
      &[],
    );
    let (old, new) = outlines(&data, &[1]);

    assert!(old[0].starts_with("M25 20"), "{}", old[0]);
    assert_eq!(new, old);
  }

  #[test]
  fn a_reserved_operator_is_left_out() {
    let program = program(&[
      Ok(10),
      Ok(20),
      MOVE,
      Ok(7),
      Err(2),
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ]);
    let (old, new) = outlines(&font(&[34], &[program], &[]), &[1]);

    assert!(old[0].starts_with("M10 20L310 20"), "{}", old[0]);
    assert_eq!(new, old);
  }

  #[test]
  fn a_glyph_that_computes_its_points_is_drawn() {
    // 40 and 60 are added.
    let program = program(&[
      Ok(40),
      Ok(60),
      Err(12),
      Err(10),
      Ok(20),
      MOVE,
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ]);
    let data = font(&[34], &[program], &[]);
    let (old, new) = outlines(&data, &[1]);

    assert!(old[0].starts_with("M100 20L400 20"), "{}", old[0]);
    assert_eq!(new, old);
  }

  #[test]
  fn a_glyph_that_divides_one_operand_is_drawn() {
    let program = program(&[
      Ok(5),
      Err(12),
      Err(12),
      Ok(10),
      Ok(20),
      MOVE,
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ]);
    let (old, new) = outlines(&font(&[34], &[program], &[]), &[1]);

    assert!(old[0].starts_with("M10 20"), "{}", old[0]);
    assert_eq!(new, old);
  }

  #[test]
  fn a_font_without_a_matrix_is_scaled_by_its_units() {
    let mut data = font(&[34], &[program(&[Ok(10), Ok(20), MOVE, END])], &[]);
    let head = FontRef::new(&data)
      .unwrap()
      .table_directory
      .table_records()
      .iter()
      .find(|record| record.tag() == skrifa::Tag::new(b"head"))
      .unwrap()
      .offset() as usize;
    data[head + 18..head + 20].copy_from_slice(&2048_u16.to_be_bytes());

    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    let font = FontRef::new(&data).unwrap();
    let table = super::super::subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = tests::font(2, vec![(*b"CFF ", table.into())]);
    let cff = FontRef::new(&subset).unwrap().cff().unwrap();
    let matrix = Dict(cff.top_dicts().get(0).unwrap())
      .get(FONT_MATRIX)
      .unwrap();

    assert!((matrix[0].value() * 2048.0 - 1.0).abs() < 1e-3);
  }

  #[test]
  fn a_glyph_is_not_drawn_through_a_matrix_that_slants() {
    // 40 and 60 are added, so that the glyph is drawn.
    let program = program(&[
      Ok(40),
      Ok(60),
      Err(12),
      Err(10),
      Ok(20),
      MOVE,
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ]);
    let is_subset = |matrix| {
      let data = font_with_matrix(Some(matrix), &[34], slice::from_ref(&program), &[]);
      let mut glyphs = GlyphRemapper::new();
      glyphs.remap(1);

      super::super::subset(
        &FontRef::new(&data).unwrap(),
        LocationRef::default(),
        glyphs,
      )
      .is_some()
    };

    assert!(is_subset([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]));
    assert!(!is_subset([0.001, 0.0, 0.0002, 0.001, 0.0, 0.0]));
    assert!(!is_subset([0.002, 0.0, 0.0, 0.002, 0.0, 0.0]));
  }

  #[test]
  fn a_glyph_whose_place_is_damaged_is_empty() {
    let glyph = program(&[
      Ok(10),
      Ok(20),
      MOVE,
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ]);
    let len = glyph.len() as u8;
    let mut data = font(&[34, 35, 36], &[glyph.clone(), glyph.clone(), glyph], &[]);
    // The offsets of the four programs, of one byte each. The first triangle ends before it starts.
    let offsets = [0, 4, 1, 1, 2, 2 + len, 2 + 2 * len, 2 + 3 * len];
    let at = data
      .windows(offsets.len())
      .position(|bytes| bytes == offsets)
      .unwrap();
    data[at + 5] = 1;

    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    glyphs.remap(3);

    assert!(
      super::super::subset(
        &FontRef::new(&data).unwrap(),
        LocationRef::default(),
        glyphs
      )
      .is_some()
    );
  }

  #[test]
  fn a_glyph_that_cannot_be_read_is_empty() {
    // There is no subroutine to call.
    let broken = [Ok(10), Ok(20), MOVE, Ok(0), Err(CALL_LOCAL_SUBR), END];
    let whole = program(&[
      Ok(10),
      Ok(20),
      MOVE,
      Ok(300),
      Ok(0),
      LINE,
      Ok(0),
      Ok(200),
      LINE,
      END,
    ]);
    let data = font(&[34, 35], &[program(&broken), whole], &[]);
    let font = FontRef::new(&data).unwrap();
    let mut glyphs = GlyphRemapper::new();
    glyphs.remap(1);
    glyphs.remap(2);
    let table = super::super::subset(&font, LocationRef::default(), glyphs).unwrap();
    let subset = tests::font(3, vec![(*b"CFF ", table.into())]);
    let subset = FontRef::new(&subset).unwrap();

    assert_eq!(tests::outline(&subset, 1), "");
    assert_eq!(tests::outline(&subset, 2), tests::outline(&font, 2));
  }

  #[test]
  fn an_accented_letter_is_drawn_from_its_parts() {
    // `A` and `acute`, by the codes they have in the standard encoding.
    let accented = program(&[Ok(50), Ok(120), Ok(400), Ok(65), Ok(194), END]);
    let data = font(
      &[34, 125, 171],
      &[triangle(10, 0), triangle(5, 5), accented],
      &[],
    );
    let (old, new) = outlines(&data, &[3]);

    assert!(old[0].contains("M125 405"), "{}", old[0]);
    assert!(old[0].contains("M10 0"), "{}", old[0]);
    assert_eq!(new, old);
  }

  #[test]
  fn a_glyph_kept_twice_is_stored_once() {
    let subr = program(&[Ok(300), Ok(0), LINE, Ok(0), Ok(200), LINE, Err(RETURN)]);
    let shared = program(&[Ok(10), Ok(20), MOVE, Ok(-107), Err(CALL_GLOBAL_SUBR), END]);
    let data = font(&[34, 35], &[shared, triangle(1, 2)], &[subr]);
    let (old, new) = outlines(&data, &[1, 2, 1, 1]);

    assert!(old[0].starts_with("M10 20L310 20"), "{}", old[0]);
    assert_eq!(new, old);
  }
}

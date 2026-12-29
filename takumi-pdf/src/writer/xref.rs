//! The cross-reference stream, indexed by object number (ISO 32000-2, 7.5.8).

use pdf_writer::{Filter, Finish, Name, Ref, Str};
use std::iter::once;

use crate::writer::serialize::SerializeContext;

#[derive(Clone, Copy)]
enum Entry {
  Free,
  Offset(u64),
  Packed(Ref, u16),
}

#[derive(Default)]
pub(crate) struct Xref(Vec<Entry>);

impl Xref {
  fn insert(&mut self, id: Ref, entry: Entry) {
    let index = id.get() as usize;
    if self.0.len() <= index {
      self.0.resize(index + 1, Entry::Free);
    }
    debug_assert!(matches!(self.0[index], Entry::Free));
    self.0[index] = entry;
  }

  pub(crate) fn offset(&mut self, id: Ref, pos: u64) {
    self.insert(id, Entry::Offset(pos));
  }

  pub(crate) fn packed(&mut self, id: Ref, stream: Ref, index: u16) {
    self.insert(id, Entry::Packed(stream, index));
  }

  fn rows(&self, width: usize, offset: u64) -> Vec<u8> {
    let mut rows = Vec::with_capacity((self.0.len() + 1) * (width + 3));
    for (i, entry) in self
      .0
      .iter()
      .copied()
      .chain(once(Entry::Offset(offset)))
      .enumerate()
    {
      let (kind, value, generation) = match entry {
        Entry::Free => {
          debug_assert_eq!(i, 0);
          (0, 0, u16::MAX)
        }
        Entry::Offset(pos) => (1, pos, 0),
        Entry::Packed(stream, index) => (2, stream.get() as u64, index),
      };
      rows.push(kind);
      rows.extend_from_slice(&value.to_be_bytes()[8 - width..]);
      rows.extend_from_slice(&generation.to_be_bytes());
    }
    rows
  }
}

impl SerializeContext<'_> {
  pub(super) fn trailer(&mut self, root: Ref, info: Option<Ref>, document: &str, instance: &str) {
    let id = self.new_ref();
    let offset = self.output.position;
    debug_assert_eq!(self.output.xref.0.len(), id.get() as usize);
    let width = (offset.max(id.get() as u64).ilog2() / 8 + 1) as usize;
    let columns = width + 3;
    let rows = self.output.xref.rows(width, offset);
    let plain = self.compress(&rows);
    let predicted = self.compress(&subtract_row_above(&rows, columns));
    let params = format!("/DecodeParms<</Predictor 12/Columns {columns}>>");
    let use_predictor = predicted.len() + params.len() < plain.len();
    let data = if use_predictor { predicted } else { plain };
    let mut chunk = self.new_chunk();
    let mut stream = chunk.stream(id, &[]);
    stream.pair(Name(b"Type"), Name(b"XRef"));
    stream.filter(Filter::FlateDecode);
    if use_predictor {
      let mut dict = stream.insert(Name(b"DecodeParms")).dict();
      dict
        .pair(Name(b"Predictor"), 12)
        .pair(Name(b"Columns"), columns as i32);
    }
    stream
      .pair(Name(b"Size"), id.get() + 1)
      .pair(Name(b"Root"), root);
    if let Some(info) = info {
      stream.pair(Name(b"Info"), info);
    }
    stream
      .insert(Name(b"ID"))
      .array()
      .items([Str(document.as_bytes()), Str(instance.as_bytes())]);
    stream
      .insert(Name(b"W"))
      .array()
      .items([1, width as i32, 2]);
    stream.finish();
    self.output.stream(chunk, &data);
    self
      .output
      .bytes(format!("startxref\n{offset}\n%%EOF").as_bytes());
  }
}
/// `rows` with each byte less the one above it, and the PNG filter type in front of each row.
fn subtract_row_above(rows: &[u8], columns: usize) -> Vec<u8> {
  const UP: u8 = 2;

  let mut above = vec![0; columns];
  let mut out = Vec::with_capacity(rows.len() + rows.len() / columns);

  for row in rows.chunks_exact(columns) {
    out.push(UP);
    out.extend(
      row
        .iter()
        .zip(&above)
        .map(|(byte, above)| byte.wrapping_sub(*above)),
    );
    above.copy_from_slice(row);
  }

  out
}

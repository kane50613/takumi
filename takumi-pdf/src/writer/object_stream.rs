//! Packs the structure tree's dictionaries into object streams.
//!
//! A tagged document writes one small dictionary per structure element, and on
//! a text-heavy page they outweigh everything else: a third of an invoice, one
//! uncompressed indirect object each, all nearly identical. Object streams
//! hold them compressed instead.
//!
//! Their cross-reference rows have to say so, and `pdf-writer` writes only free
//! and occupied rows. [`ObjectStreams::patch_xref`] rewrites the rows afterwards,
//! which the fixed row layout of a cross-reference stream makes exact.

use std::mem::take;

use pdf_writer::{Chunk, Filter, Finish, Name, Ref};

/// The most objects one stream holds: a cross-reference row gives the index
/// two bytes.
const STREAM_CAPACITY: usize = 1 << 16;

/// The objects the object streams hold: each one's number, its stream's
/// number, and its index there.
pub(crate) struct ObjectStreams {
  entries: Vec<(i32, i32, u16)>,
}

/// One object stream: its number, how many objects it holds, where their bodies start, and its
/// data before deflating.
pub(crate) struct ObjectStream {
  stream_ref: Ref,
  len: usize,
  first: usize,
  data: Vec<u8>,
}

impl ObjectStream {
  /// Writes the stream to `chunk` with its data deflated to `deflated`.
  pub(crate) fn write(&self, deflated: &[u8], chunk: &mut Chunk) {
    let mut stream = chunk.stream(self.stream_ref, deflated);

    stream.pair(Name(b"Type"), Name(b"ObjStm"));
    stream.pair(Name(b"N"), self.len as i32);
    stream.pair(Name(b"First"), self.first as i32);
    stream.filter(Filter::FlateDecode);
    stream.finish();
  }

  /// The data the stream deflates.
  pub(crate) fn take_data(&mut self) -> Vec<u8> {
    take(&mut self.data)
  }
}

/// Moves a chunk's objects into object streams, numbered from `next_ref`.
///
/// Returns `None` when the chunk holds nothing to pack, or when its bytes do
/// not read back as the plain sequence of dictionaries this expects, in which
/// case the caller writes the chunk as it stands.
pub(crate) fn pack(
  chunk: &Chunk,
  next_ref: &mut Ref,
) -> Option<(Vec<ObjectStream>, ObjectStreams)> {
  let objects = split(chunk)?;

  if objects.len() < 2 {
    return None;
  }

  let mut entries = Vec::with_capacity(objects.len());
  let mut streams = Vec::new();

  for batch in objects.chunks(STREAM_CAPACITY) {
    let stream_ref = next_ref.bump();
    let bodies_cap: usize = batch.iter().map(|(_, body)| body.len() + 1).sum();
    let mut header = Vec::with_capacity(batch.len() * 14 + bodies_cap);
    let mut bodies = Vec::with_capacity(bodies_cap);

    for (index, (id, body)) in batch.iter().enumerate() {
      push_decimal(&mut header, id.get());
      header.push(b' ');
      push_decimal(&mut header, bodies.len());
      header.push(b' ');
      bodies.extend_from_slice(body);
      bodies.push(b'\n');
      entries.push((id.get(), stream_ref.get(), index as u16));
    }

    let first = header.len();

    header.extend_from_slice(&bodies);
    streams.push(ObjectStream {
      stream_ref,
      len: batch.len(),
      first,
      data: header,
    });
  }

  Some((streams, ObjectStreams { entries }))
}

impl ObjectStreams {
  /// Rewrites the cross-reference rows of the packed objects.
  ///
  /// A cross-reference stream is a table of fixed-width rows indexed by object
  /// number, so a row is found by arithmetic. Each packed object gets a type-2
  /// row naming the stream and its index. The head of the free list, which
  /// pointed at the object numbers this took over, is emptied.
  pub(crate) fn patch_xref(&self, rows: &mut [u8], xref_len: usize) {
    if xref_len == 0 || rows.len() % xref_len != 0 {
      return;
    }

    let row = rows.len() / xref_len;
    // A row is a type byte, then the offset field, then a two-byte field. The
    // offset field holds a byte count, so it never outgrows a `u64`.
    let Some(offset_width) = row.checked_sub(3).filter(|width| *width <= 8) else {
      return;
    };

    let mut write = |number: i32, second: u64, third: u16| {
      let Ok(number) = usize::try_from(number) else {
        return;
      };
      let Some(cells) = rows.get_mut(number * row..(number + 1) * row) else {
        return;
      };

      cells[0] = 2;
      cells[1..1 + offset_width].copy_from_slice(&second.to_be_bytes()[8 - offset_width..]);
      cells[1 + offset_width..].copy_from_slice(&third.to_be_bytes());
    };

    for (number, stream, index) in &self.entries {
      write(*number, *stream as u64, *index);
    }

    // Object 0 heads the free list, which now runs through numbers that are no
    // longer free. Nothing else is free, so the list ends at itself.
    if let Some(cells) = rows.get_mut(..row) {
      cells[0] = 0;
      cells[1..1 + offset_width].fill(0);
    }
  }
}

/// Reads a chunk back as the objects it was written from.
///
/// The objects sit one after another as `<id> 0 obj … endobj`. A text string
/// inside a dictionary can spell `endobj` too, so a candidate end is only
/// accepted when the next object's header follows it.
fn split(chunk: &Chunk) -> Option<Vec<(Ref, &[u8])>> {
  let bytes = chunk.as_bytes();
  let ids = chunk.refs().collect::<Vec<_>>();
  let mut objects = Vec::with_capacity(ids.len());
  let mut pos = 0;
  let mut header_buf = [0u8; 20];
  let mut next_header_buf = [0u8; 20];

  for (i, id) in ids.iter().enumerate() {
    let header = format_obj_header(id.get(), &mut header_buf);

    if !bytes[pos..].starts_with(header) {
      return None;
    }

    let next_header = ids
      .get(i + 1)
      .map(|next| format_obj_header(next.get(), &mut next_header_buf));
    let body_start = pos + header.len();
    let mut search = body_start;

    let (end, next) = loop {
      let found = search + find_endobj(&bytes[search..])?;
      let after = skip_whitespace(bytes, found + b"endobj".len());

      let matches = match next_header {
        Some(next_header) => bytes[after..].starts_with(next_header),
        None => after == bytes.len(),
      };

      if matches {
        break (found, after);
      }

      search = found + 1;
    };

    objects.push((*id, bytes[body_start..end].trim_ascii()));
    pos = next;
  }

  Some(objects)
}

/// `value` in decimal ASCII, appended to `out`.
fn push_decimal(out: &mut Vec<u8>, value: impl itoa::Integer) {
  out.extend_from_slice(itoa::Buffer::new().format(value).as_bytes());
}

/// `<id> 0 obj`, the header an object in a chunk opens with, written into `buf`.
fn format_obj_header(id: i32, buf: &mut [u8; 20]) -> &[u8] {
  let mut number = itoa::Buffer::new();
  let digits = number.format(id).as_bytes();
  let len = digits.len() + b" 0 obj".len();

  buf[..digits.len()].copy_from_slice(digits);
  buf[digits.len()..len].copy_from_slice(b" 0 obj");
  &buf[..len]
}

fn find_endobj(haystack: &[u8]) -> Option<usize> {
  const NEEDLE: &[u8; 6] = b"endobj";
  if haystack.len() < NEEDLE.len() {
    return None;
  }
  let mut pos = 0;
  // Scan for the rare terminal `'j'` so LLVM auto-vectorizes across 16 bytes/step and avoids
  // matching frequent `'e'` bytes in PDF names (`/Type`, `/Parent`, ...).
  while let Some(offset) = haystack[pos + 5..].iter().position(|&b| b == b'j') {
    let start = pos + offset;
    if &haystack[start..start + 6] == NEEDLE {
      return Some(start);
    }
    pos = start + 1;
  }
  None
}

fn skip_whitespace(bytes: &[u8], from: usize) -> usize {
  let mut at = from;

  while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
    at += 1;
  }

  at
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn packs_past_one_stream_capacity() {
    let count = STREAM_CAPACITY as i32 + 1;
    let mut chunk = Chunk::new();

    for id in 1..=count {
      chunk.indirect(Ref::new(id)).primitive(0);
    }

    let mut next_ref = Ref::new(count + 1);
    let (written, streams) = pack(&chunk, &mut next_ref).unwrap();

    assert_eq!(next_ref.get(), count + 3);
    assert_eq!(written.len(), 2);
    assert_eq!(streams.entries.len(), count as usize);
    assert_eq!(streams.entries[0], (1, count + 1, 0));
    assert_eq!(streams.entries.last(), Some(&(count, count + 2, 0)));
  }
}

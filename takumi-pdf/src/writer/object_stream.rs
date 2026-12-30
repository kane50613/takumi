//! Compressed resource and structure dictionaries (ISO 32000-2, 7.5.7).

use std::fmt::NumBuffer;

use super::stream::Compressor;
use takumi_core::resources::deflate::compress_segmented;

use pdf_writer::{Chunk, Filter, Finish, Name, Obj, Ref};

use crate::writer::serialize::{COMPACT, SerializeContext};

// The index in a type-2 cross-reference entry fits in two bytes.
const STREAM_CAPACITY: usize = 1 << 16;
// Aligned offsets in long tables compress better.
const BODY_STEP: usize = 50;

pub(crate) struct ObjectStream {
  chunk: Chunk,
  offsets: Vec<usize>,
}

impl Default for ObjectStream {
  fn default() -> Self {
    Self {
      chunk: Chunk::with_settings_and_capacity(COMPACT, 0),
      offsets: Vec::new(),
    }
  }
}

impl ObjectStream {
  pub(super) fn reserve(&mut self, count: usize) {
    self.offsets.reserve(count);
  }

  pub(crate) fn indirect(&mut self, id: Ref) -> Obj<'_> {
    self.offsets.push(self.chunk.len());
    self.chunk.indirect(id)
  }

  fn objects(&self) -> impl Iterator<Item = (Ref, &[u8])> {
    self
      .chunk
      .refs()
      .zip(self.offsets.iter().enumerate())
      .map(|(id, (index, &start))| {
        let end = self
          .offsets
          .get(index + 1)
          .copied()
          .unwrap_or(self.chunk.len());
        let header = id.get().format_into(&mut NumBuffer::new()).len() + b" 0 obj\n".len();
        (
          id,
          &self.chunk.as_bytes()[start + header..end - b"\nendobj\n".len()],
        )
      })
  }

  pub(super) fn unpacked(self, sc: &mut SerializeContext) {
    sc.output.objects(self.chunk, &self.offsets);
  }

  fn compress<'a>(
    sc: &mut SerializeContext,
    header: Vec<u8>,
    body_size: usize,
    parts: impl Iterator<Item = &'a [u8]>,
  ) -> Vec<u8> {
    if header.len() + body_size > Compressor::BATCH {
      let mut data = header;
      data.reserve(body_size);
      for part in parts {
        data.extend_from_slice(part);
      }
      return compress_segmented(
        data.len(),
        1,
        Compressor::SEARCH,
        data.len().div_ceil(Compressor::BATCH),
        |range, out| out.extend_from_slice(&data[range]),
      );
    }
    let compressor = sc.compressor();
    compressor.push(&header);
    for part in parts {
      compressor.push(part);
    }
    compressor.complete(&[])
  }

  pub(crate) fn write(self, children: Self, sc: &mut SerializeContext) {
    sc.register_limits(self.chunk.limits());
    sc.register_limits(children.chunk.limits());
    let mut ordered = Vec::with_capacity(self.offsets.len() + children.offsets.len());
    ordered.extend(self.objects().chain(children.objects()));
    ordered.sort_unstable_by_key(|(id, _)| id.get());
    for batch in ordered.chunks(STREAM_CAPACITY) {
      let id = sc.new_ref();
      let mut data = Vec::with_capacity(batch.len() * BODY_STEP);
      let mut size = 0usize;
      for (index, &(object, body)) in batch.iter().enumerate() {
        sc.output.xref.packed(object, id, index as u16);
        data.extend_from_slice(object.get().format_into(&mut NumBuffer::new()).as_bytes());
        data.push(b' ');
        data.extend_from_slice(size.format_into(&mut NumBuffer::new()).as_bytes());
        data.push(b' ');
        size += body.len() + BODY_STEP - body.len() % BODY_STEP;
      }
      const SPACES: [u8; BODY_STEP] = [b' '; BODY_STEP];
      let first = data.len();
      let parts = batch
        .iter()
        .flat_map(|&(_, body)| [body, &SPACES[body.len() % BODY_STEP..]]);
      let compressed = Self::compress(sc, data, size, parts);
      let mut chunk = sc.new_chunk();
      let mut stream = chunk.stream(id, &[]);
      stream
        .pair(Name(b"Type"), Name(b"ObjStm"))
        .pair(Name(b"N"), batch.len() as i32)
        .pair(Name(b"First"), first as i32);
      stream.filter(Filter::FlateDecode);
      stream.finish();
      sc.output.stream(chunk, &compressed);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  #[test]
  fn packs_past_one_stream_capacity() {
    let mut bytes = Vec::new();
    let mut sc = SerializeContext::new(Default::default(), &mut bytes).unwrap();
    let mut objects = ObjectStream::default();
    for _ in 0..=STREAM_CAPACITY {
      objects.indirect(sc.new_ref()).primitive(0);
    }
    let next = sc.cur_ref.get();
    objects.write(ObjectStream::default(), &mut sc);
    assert_eq!(sc.cur_ref.get(), next + 2);
    drop(sc);
    assert_eq!(bytes.windows(7).filter(|w| *w == b"/ObjStm").count(), 2);
  }
}

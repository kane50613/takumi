//! The offset table and directory shared by both web font containers.

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]

use crate::bytes::Truncated;

pub(super) fn directory_len(count: usize) -> usize {
  12 + count * 16
}

pub(super) fn directory(
  out: &mut [u8],
  flavor: [u8; 4],
  count: usize,
) -> Result<&mut [[u8; 16]], Truncated> {
  let count = u16::try_from(count).map_err(|_| Truncated)?;
  let selector = count.checked_ilog2().ok_or(Truncated)? as u16;
  let search = (1u16 << selector).wrapping_mul(16);
  let shift = count.wrapping_mul(16).wrapping_sub(search);
  let (header, body) = out.split_first_chunk_mut::<12>().ok_or(Truncated)?;
  let (tag, fields) = header.split_at_mut(4);
  tag.copy_from_slice(&flavor);
  for (slot, value) in fields
    .as_chunks_mut::<2>()
    .0
    .iter_mut()
    .zip([count, search, selector, shift])
  {
    *slot = value.to_be_bytes();
  }
  body
    .as_chunks_mut()
    .0
    .get_mut(..usize::from(count))
    .ok_or(Truncated)
}

pub(super) fn record(out: &mut [u8; 16], tag: [u8; 4], checksum: u32, offset: usize, len: usize) {
  out.as_chunks_mut::<4>().0.copy_from_slice(&[
    tag,
    checksum.to_be_bytes(),
    (offset as u32).to_be_bytes(),
    (len as u32).to_be_bytes(),
  ]);
}

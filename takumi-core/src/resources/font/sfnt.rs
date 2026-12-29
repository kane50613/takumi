//! The offset table and directory shared by both web font containers.

pub(super) fn directory_len(count: usize) -> usize {
  12 + count * 16
}

pub(super) fn directory(out: &mut [u8], flavor: [u8; 4], count: usize) -> &mut [[u8; 16]] {
  let count = count as u16;
  let selector = count.ilog2() as u16;
  let search = (1u16 << selector).wrapping_mul(16);
  let shift = count.wrapping_mul(16).wrapping_sub(search);
  out[..4].copy_from_slice(&flavor);
  for (slot, value) in out[4..12]
    .as_chunks_mut::<2>()
    .0
    .iter_mut()
    .zip([count, search, selector, shift])
  {
    *slot = value.to_be_bytes();
  }
  out[12..directory_len(count as usize)].as_chunks_mut().0
}

pub(super) fn record(out: &mut [u8; 16], tag: [u8; 4], checksum: u32, offset: usize, len: usize) {
  out[..4].copy_from_slice(&tag);
  out[4..8].copy_from_slice(&checksum.to_be_bytes());
  out[8..12].copy_from_slice(&(offset as u32).to_be_bytes());
  out[12..].copy_from_slice(&(len as u32).to_be_bytes());
}

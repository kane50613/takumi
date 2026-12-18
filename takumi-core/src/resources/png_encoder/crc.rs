//! The CRC-32 of a PNG chunk, from `crc32fast`, which the PNG decoder already links.

use crc32fast::Hasher;

/// The CRC a chunk of type `id` holding `data` carries.
pub(crate) fn chunk_crc(id: &[u8; 4], data: &[u8]) -> u32 {
  let mut hasher = Hasher::new();

  hasher.update(id);
  hasher.update(data);
  hasher.finalize()
}

#[cfg(test)]
mod tests {
  use super::chunk_crc;

  #[test]
  fn matches_the_check_value() {
    assert_eq!(chunk_crc(b"1234", b"56789"), 0xCBF4_3926);
    assert_eq!(chunk_crc(b"IEND", &[]), 0xAE42_6082);
  }
}

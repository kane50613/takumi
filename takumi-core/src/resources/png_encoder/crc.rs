//! The CRC-32 of a PNG chunk, from the PNG decoder's own.

use png::Crc32;

/// The CRC a chunk of type `id` holding `data` carries.
pub fn chunk_crc(id: &[u8; 4], data: &[u8]) -> u32 {
  let mut crc = Crc32::new();

  crc.update(id);
  crc.update(data);
  crc.sum()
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

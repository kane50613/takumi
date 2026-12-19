//! The CRC-32 a PNG chunk carries. <https://www.w3.org/TR/png-3/#5CRC-algorithm>
//!
//! WebAssembly has no CRC instruction, so there it folds 16 bytes at a time as `crc32fast`'s
//! baseline does, from tables built on first use instead of 16 KiB of tables in the binary.
//! Elsewhere it is `crc32fast`, which runs on CRC instructions.

/// The CRC a chunk of type `id` holding `data` carries.
pub fn chunk_crc(id: &[u8; 4], data: &[u8]) -> u32 {
  #[cfg(not(target_arch = "wasm32"))]
  {
    let mut hasher = crc32fast::Hasher::new();

    hasher.update(id);
    hasher.update(data);
    hasher.finalize()
  }

  #[cfg(target_arch = "wasm32")]
  {
    !folded::update(folded::update(!0, id), data)
  }
}

#[cfg(any(target_arch = "wasm32", test))]
mod folded {
  use std::sync::OnceLock;

  /// The CRC-32 polynomial, bit-reversed.
  const POLYNOMIAL: u32 = 0xedb8_8320;

  /// `crc`, inverted as the running value is, updated with `bytes`.
  pub(super) fn update(mut crc: u32, bytes: &[u8]) -> u32 {
    let tables = tables();
    let (blocks, remainder) = bytes.as_chunks::<16>();

    for block in blocks {
      let first =
        (u32::from_le_bytes([block[0], block[1], block[2], block[3]]) ^ crc).to_le_bytes();
      let mut folded = 0;

      for (index, &byte) in first.iter().enumerate() {
        folded ^= tables[15 - index][usize::from(byte)];
      }

      for (index, &byte) in block[4..].iter().enumerate() {
        folded ^= tables[11 - index][usize::from(byte)];
      }

      crc = folded;
    }

    for &byte in remainder {
      crc = tables[0][usize::from(crc as u8 ^ byte)] ^ (crc >> 8);
    }

    crc
  }

  /// `tables[k][byte]` is the CRC of `byte` followed by `k` zero bytes.
  fn tables() -> &'static [[u32; 256]; 16] {
    static TABLES: OnceLock<[[u32; 256]; 16]> = OnceLock::new();

    TABLES.get_or_init(|| {
      let mut tables = [[0; 256]; 16];

      for (byte, entry) in tables[0].iter_mut().enumerate() {
        let mut crc = byte as u32;

        for _ in 0..8 {
          crc = (crc >> 1) ^ (POLYNOMIAL & (crc & 1).wrapping_neg());
        }

        *entry = crc;
      }

      for k in 1..16 {
        for byte in 0..256 {
          let previous = tables[k - 1][byte];

          tables[k][byte] = (previous >> 8) ^ tables[0][(previous & 0xff) as usize];
        }
      }

      tables
    })
  }
}

#[cfg(test)]
mod tests {
  use super::{chunk_crc, folded};

  #[test]
  fn matches_the_check_value() {
    assert_eq!(chunk_crc(b"1234", b"56789"), 0xCBF4_3926);
    assert_eq!(chunk_crc(b"IEND", &[]), 0xAE42_6082);
  }

  #[test]
  fn folded_matches_crc32fast_at_every_length_and_split() {
    let bytes: Vec<u8> = (0..600_u32)
      .map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8)
      .collect();

    for length in 0..bytes.len() {
      let split = length / 3;
      let folded = !folded::update(folded::update(!0, &bytes[..split]), &bytes[split..length]);

      assert_eq!(folded, crc32fast::hash(&bytes[..length]), "length {length}");
    }
  }
}

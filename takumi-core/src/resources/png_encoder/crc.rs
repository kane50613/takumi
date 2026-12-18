//! The CRC-32 a PNG chunk carries. <https://www.w3.org/TR/png-3/#5CRC-algorithm>

/// The reflected CRC-32 polynomial.
const POLYNOMIAL: u32 = 0xEDB8_8320;

/// Slice-by-8 tables: the CRC of each byte, then of each byte followed by one to seven zero bytes.
const TABLES: [[u32; 256]; 8] = tables();

const fn tables() -> [[u32; 256]; 8] {
  let mut tables = [[0; 256]; 8];
  let mut byte = 0;

  while byte < 256 {
    let mut crc = byte as u32;
    let mut bit = 0;

    while bit < 8 {
      crc = if crc & 1 == 0 {
        crc >> 1
      } else {
        POLYNOMIAL ^ (crc >> 1)
      };
      bit += 1;
    }
    tables[0][byte] = crc;
    byte += 1;
  }

  let mut byte = 0;

  while byte < 256 {
    let mut table = 1;

    while table < 8 {
      let crc = tables[table - 1][byte];

      tables[table][byte] = (crc >> 8) ^ tables[0][(crc & 0xFF) as usize];
      table += 1;
    }
    byte += 1;
  }
  tables
}

/// The CRC of `crc`'s data followed by `data`.
fn update(crc: u32, data: &[u8]) -> u32 {
  let mut crc = !crc;
  let (blocks, rest) = data.as_chunks::<8>();

  for block in blocks {
    let [a, b, c, d, e, f, g, h] = *block;
    let low = u32::from_le_bytes([a, b, c, d]) ^ crc;

    crc = TABLES[7][(low & 0xFF) as usize]
      ^ TABLES[6][((low >> 8) & 0xFF) as usize]
      ^ TABLES[5][((low >> 16) & 0xFF) as usize]
      ^ TABLES[4][(low >> 24) as usize]
      ^ TABLES[3][usize::from(e)]
      ^ TABLES[2][usize::from(f)]
      ^ TABLES[1][usize::from(g)]
      ^ TABLES[0][usize::from(h)];
  }
  for &byte in rest {
    crc = TABLES[0][((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8);
  }
  !crc
}

/// The CRC a chunk of type `id` holding `data` carries.
pub(crate) fn chunk_crc(id: &[u8; 4], data: &[u8]) -> u32 {
  update(update(0, id), data)
}

#[cfg(test)]
mod tests {
  #[cfg(feature = "zlib")]
  use zlib_rs::crc32::crc32;

  use super::{chunk_crc, update};

  #[test]
  fn matches_the_check_value() {
    assert_eq!(update(0, b"123456789"), 0xCBF4_3926);
    assert_eq!(chunk_crc(b"IEND", &[]), 0xAE42_6082);
  }

  #[cfg(feature = "zlib")]
  #[test]
  fn matches_zlib_over_every_alignment() {
    let data: Vec<u8> = (0..1000_u32)
      .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8)
      .collect();

    for start in 0..9 {
      for end in [start, start + 1, start + 15, 517, 1000] {
        let data = &data[start..end];

        assert_eq!(update(0, data), crc32(0, data));
      }
    }
  }
}

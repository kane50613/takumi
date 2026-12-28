//! What a PDF says about the JPEG it embeds, read from the segments ahead of its first scan.

/// The frame of a JPEG that `DCTDecode` reads.
pub(super) struct JpegHeader {
  pub(super) size: (u32, u32),
  pub(super) components: u8,
  pub(super) icc_profile: Option<Vec<u8>>,
}

impl JpegHeader {
  pub(super) fn read(data: &[u8]) -> Result<Self, String> {
    let mut rest = data.strip_prefix(&[0xFF, 0xD8]).ok_or("not a jpeg image")?;
    let mut frame = None;
    let mut icc_chunks: Vec<(u8, u8, &[u8])> = Vec::new();

    loop {
      // Skips what lies before the next marker, and the fill bytes ahead of its code.
      while let [byte, tail @ ..] = rest
        && *byte != 0xFF
      {
        rest = tail;
      }
      while let [0xFF, tail @ ..] = rest {
        rest = tail;
      }

      let (marker, segment) = match rest {
        [0x00 | 0x01 | 0xD0..=0xD8, tail @ ..] => {
          rest = tail;
          continue;
        }
        [marker, high, low, tail @ ..] => {
          let length = usize::from(u16::from_be_bytes([*high, *low]));
          let (segment, tail) = length
            .checked_sub(2)
            .and_then(|length| tail.split_at_checked(length))
            .ok_or("a jpeg segment is cut short")?;

          rest = tail;
          (*marker, segment)
        }
        _ => return Err("the jpeg image ends before its first scan".to_string()),
      };

      match (marker, segment) {
        (
          0xC0..=0xC2,
          [
            8,
            height_high,
            height_low,
            width_high,
            width_low,
            components,
            ..,
          ],
        ) => {
          let height = u16::from_be_bytes([*height_high, *height_low]);
          let width = u16::from_be_bytes([*width_high, *width_low]);

          if width == 0 || height == 0 {
            return Err("the jpeg image has no size".to_string());
          }
          frame = Some(((width.into(), height.into()), *components));
        }
        // 0xC4 holds Huffman tables, 0xC8 is reserved, and 0xCC sets arithmetic coding up.
        (0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF, _) => {
          return Err("the jpeg image is not an 8-bit baseline or progressive one".to_string());
        }
        // https://www.color.org/ICC1v43_2010-12.pdf, annex B.4
        (0xE2, segment) => {
          if let Some([index, count, chunk @ ..]) = segment.strip_prefix(b"ICC_PROFILE\0") {
            icc_chunks.push((*index, *count, chunk));
          }
        }
        (0xD9 | 0xDA, _) => break,
        _ => {}
      }
    }

    let (size, components) = frame.ok_or("the jpeg image has no frame")?;

    icc_chunks.sort_by_key(|&(index, ..)| index);

    // A profile that lacks a chunk is left out, as in `jpeg_read_icc_profile`.
    let is_whole = !icc_chunks.is_empty()
      && (1..).zip(&icc_chunks).all(|(place, &(index, count, _))| {
        usize::from(index) == place && usize::from(count) == icc_chunks.len()
      });

    Ok(Self {
      size,
      components,
      icc_profile: is_whole.then(|| {
        icc_chunks
          .iter()
          .flat_map(|(.., chunk)| *chunk)
          .copied()
          .collect()
      }),
    })
  }
}

#[cfg(test)]
mod tests {
  use super::JpegHeader;

  #[test]
  fn an_icc_profile_needs_every_chunk() {
    let jpeg = include_bytes!("../../../../../takumi-core/tests/jpeg/420.jpg");
    let profile = |chunks: &[(u8, u8, u8)]| {
      let mut bytes = jpeg[..2].to_vec();

      for &(index, count, byte) in chunks {
        bytes.extend(b"\xFF\xE2\0\x11ICC_PROFILE\0");
        bytes.extend([index, count, byte]);
      }
      bytes.extend(&jpeg[2..]);
      JpegHeader::read(&bytes).unwrap().icc_profile
    };

    assert_eq!(profile(&[(2, 2, 8), (1, 2, 7)]), Some(vec![7, 8]));
    assert_eq!(profile(&[]), None);
    assert_eq!(profile(&[(1, 2, 7)]), None, "a missing chunk");
    assert_eq!(profile(&[(1, 2, 7), (1, 2, 7)]), None, "a chunk twice");
    assert_eq!(profile(&[(1, 2, 7), (2, 3, 8)]), None, "counts that differ");
  }
}

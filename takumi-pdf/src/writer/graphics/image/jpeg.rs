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
    let mut icc_chunks: Vec<(u8, &[u8])> = Vec::new();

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
        (
          0xE2,
          [
            b'I',
            b'C',
            b'C',
            b'_',
            b'P',
            b'R',
            b'O',
            b'F',
            b'I',
            b'L',
            b'E',
            0,
            index,
            _,
            chunk @ ..,
          ],
        ) => {
          icc_chunks.push((*index, chunk));
        }
        (0xD9 | 0xDA, _) => break,
        _ => {}
      }
    }

    let (size, components) = frame.ok_or("the jpeg image has no frame")?;

    icc_chunks.sort_by_key(|&(index, _)| index);

    Ok(Self {
      size,
      components,
      icc_profile: (!icc_chunks.is_empty()).then(|| {
        icc_chunks
          .iter()
          .flat_map(|(_, chunk)| *chunk)
          .copied()
          .collect()
      }),
    })
  }
}

//! Reads a PNG's chunks to decide whether its IDAT stream can be embedded as
//! is. See the PNG spec: https://www.libpng.org/pub/png/spec/1.2/PNG-Chunks.html

use takumi_core::resources::png_reader::{ColorType, Header};

pub(super) struct PngData {
  pub(super) idat: Vec<u8>,
  pub(super) header: Header,
  pub(super) palette: Option<Vec<u8>>,
}

impl PngData {
  pub(super) fn new(data: &[u8]) -> Option<Self> {
    let (header, chunks) = Header::read(data).ok()?;

    if header.interlaced
      || !matches!(
        header.color_type,
        ColorType::Grayscale | ColorType::Rgb | ColorType::Indexed
      )
    {
      return None;
    }

    let mut idat = None;
    let mut palette = None;
    let mut palette_seen = false;
    let mut reached_iend = false;

    for chunk in chunks {
      if chunk.is_critical() && !chunk.is_intact() {
        return None;
      }

      match &chunk.id {
        b"IHDR" | b"tRNS" => return None,
        b"PLTE" => {
          let max_len = match header.color_type {
            ColorType::Indexed => 3 * (1 << header.bit_depth),
            ColorType::Rgb => 3 * 256,
            _ => return None,
          };

          if palette_seen
            || idat.is_some()
            || chunk.data.is_empty()
            || !chunk.data.len().is_multiple_of(3)
            || chunk.data.len() > max_len
          {
            return None;
          }

          palette_seen = true;

          // See 4.1.2: https://www.libpng.org/pub/png/spec/1.2/PNG-Chunks.html
          // For RGB images, we can safely ignore it.
          if header.color_type == ColorType::Indexed {
            palette = Some(chunk.data.to_vec());
          }
        }
        b"IDAT" => {
          idat
            .get_or_insert_with(Vec::new)
            .extend_from_slice(chunk.data);
        }
        b"IEND" => {
          reached_iend = true;
          break;
        }
        _ if chunk.is_critical() => return None,
        _ => {}
      }
    }

    if header.color_type == ColorType::Indexed && palette.is_none() {
      return None;
    }

    reached_iend.then_some(Self {
      // Note: For performance reasons we don't inflate and validate whether
      // the actual length of the data is correct. This does mean that
      // invalid data might be embedded in case the original PNG was
      // corrupted.
      idat: idat?,
      header,
      palette,
    })
  }
}

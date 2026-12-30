//! EXIF orientation, which CSS `image-orientation: from-image` applies to a picture and to its
//! natural size.

use super::{
  DecodeError, DecodeResult, DecodeTarget, DetectedImageFormat, detect_image_format,
  next_png_chunk, webp_chunks,
};
use crate::{resources::image_buffer::ImageBuffer, style::Affine};

/// How the stored pixels turn into the upright picture: rows and columns swap first, then either
/// axis mirrors.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Orientation {
  transpose: bool,
  mirror_x: bool,
  mirror_y: bool,
}

impl Orientation {
  /// The orientation the EXIF data of a JPEG, PNG or WebP names, read where Blink's decoders
  /// read it.
  pub fn read(bytes: &[u8]) -> Self {
    let exif = match detect_image_format(bytes) {
      Some(DetectedImageFormat::Jpeg) => jpeg_exif(bytes),
      Some(DetectedImageFormat::Png) => png_exif(bytes),
      Some(DetectedImageFormat::WebP) => webp_exif(bytes),
      _ => None,
    };

    exif.and_then(Self::from_exif).unwrap_or_default()
  }

  /// The `Orientation` tag in the first directory of the TIFF structure `exif`, among the entries
  /// that are whole, as Skia reads it.
  fn from_exif(exif: &[u8]) -> Option<Self> {
    let big_endian = match exif.get(..4)? {
      b"II*\0" => false,
      b"MM\0*" => true,
      _ => return None,
    };
    let short = |bytes: &[u8]| {
      let bytes = *bytes.first_chunk()?;
      Some(if big_endian {
        u16::from_be_bytes(bytes)
      } else {
        u16::from_le_bytes(bytes)
      })
    };
    let long = |bytes: &[u8]| {
      let bytes = *bytes.first_chunk()?;
      Some(if big_endian {
        u32::from_be_bytes(bytes)
      } else {
        u32::from_le_bytes(bytes)
      })
    };
    let directory = exif.get(usize::try_from(long(&exif[4..])?).ok()?..)?;
    let count = usize::from(short(directory)?);
    let value = directory[2..]
      .as_chunks::<12>()
      .0
      .iter()
      .take(count)
      .filter(|entry| {
        short(&entry[..]) == Some(0x0112)
          && short(&entry[2..]) == Some(3)
          && long(&entry[4..]) == Some(1)
      })
      .find_map(|entry| short(&entry[8..]).filter(|value| (1..=8).contains(value)))?;

    Some(Self {
      transpose: value >= 5,
      mirror_x: matches!(value, 2 | 3 | 6 | 7),
      mirror_y: matches!(value, 3 | 4 | 7 | 8),
    })
  }

  /// The upright size of a picture stored at `size`, or the stored size of an upright one.
  pub(crate) fn orient(self, (width, height): (u32, u32)) -> (u32, u32) {
    if self.transpose {
      (height, width)
    } else {
      (width, height)
    }
  }

  /// Maps the stored picture's unit square onto the upright one's, both with the first row at
  /// y = 0.
  pub fn unit_transform(self) -> Affine {
    let flip = |mirrored: bool| if mirrored { (-1.0, 1.0) } else { (1.0, 0.0) };
    let ((scale_x, x), (scale_y, y)) = (flip(self.mirror_x), flip(self.mirror_y));

    if self.transpose {
      Affine {
        a: 0.0,
        b: scale_y,
        c: scale_x,
        d: 0.0,
        x,
        y,
      }
    } else {
      Affine {
        a: scale_x,
        b: 0.0,
        c: 0.0,
        d: scale_y,
        x,
        y,
      }
    }
  }

  /// `target`, a size of the upright picture, as a size of the stored one.
  pub(crate) fn stored_target(self, target: DecodeTarget) -> DecodeTarget {
    let (width, height) = self.orient((target.width, target.height));

    DecodeTarget {
      width,
      height,
      ..target
    }
  }

  /// The stored pixels of `buffer`, upright.
  pub(crate) fn apply(self, buffer: ImageBuffer) -> DecodeResult<ImageBuffer> {
    if self == Self::default() {
      return Ok(buffer);
    }

    let stored_width = buffer.width() as usize;
    let (width, height) = self.orient((buffer.width(), buffer.height()));
    let pixels = buffer.data().as_chunks::<4>().0;
    let mut data = Vec::with_capacity(buffer.data().len());

    for row in 0..height {
      let row = if self.mirror_y { height - 1 - row } else { row };

      for column in 0..width {
        let column = if self.mirror_x {
          width - 1 - column
        } else {
          column
        };
        let (x, y) = if self.transpose {
          (row, column)
        } else {
          (column, row)
        };

        data.extend_from_slice(&pixels[y as usize * stored_width + x as usize]);
      }
    }

    ImageBuffer::from_premultiplied_rgba(data, width, height).ok_or(DecodeError::InvalidBuffer)
  }
}

/// The payload of the first `APP1` segment that holds EXIF data.
fn jpeg_exif(bytes: &[u8]) -> Option<&[u8]> {
  let mut rest = bytes.get(2..)?;

  loop {
    while rest.starts_with(&[0xFF, 0xFF]) {
      rest = &rest[1..];
    }

    let &[0xFF, marker, ref after @ ..] = rest else {
      return None;
    };

    rest = match marker {
      // Start of scan or end of image: the headers are over.
      0xDA | 0xD9 => return None,
      0x01 | 0xD0..=0xD7 => after,
      _ => {
        let length = usize::from(u16::from_be_bytes(*after.first_chunk()?));
        let payload = after.get(2..length)?;

        if marker == 0xE1
          && let Some(exif) = payload.strip_prefix(b"Exif\0\0")
        {
          return Some(exif);
        }

        &after[length..]
      }
    };
  }
}

/// The `eXIf` chunk, which counts only ahead of the pixels.
fn png_exif(bytes: &[u8]) -> Option<&[u8]> {
  let mut rest = bytes.strip_prefix(&super::PNG_SIGNATURE)?;
  std::iter::from_fn(|| next_png_chunk(&mut rest))
    .take_while(|(id, ..)| id != b"IDAT")
    .find_map(|(id, data, _)| (&id == b"eXIf").then_some(data))
}

/// The `EXIF` chunk of an extended WebP whose header says it has one.
fn webp_exif(bytes: &[u8]) -> Option<&[u8]> {
  let (id, header) = webp_chunks(bytes).next()?;

  if &id != b"VP8X" || header.first()? & 0b0000_1000 == 0 {
    return None;
  }

  webp_chunks(bytes).find_map(|(id, payload)| (&id == b"EXIF").then_some(payload))
}

#[cfg(test)]
mod tests {
  use super::Orientation;

  /// A little-endian TIFF structure whose directory names one entry and holds `entry`.
  fn exif(entry: &[u8]) -> Vec<u8> {
    [b"II*\0\x08\0\0\0\x01\0", entry].concat()
  }

  #[test]
  fn reads_a_whole_entry_with_one_value() {
    let turned = Orientation::from_exif(&exif(&[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]));

    assert_eq!(turned.map(|turned| turned.orient((4, 3))), Some((3, 4)));
  }

  #[test]
  fn ignores_a_malformed_entry() {
    let no_values = [0x12, 1, 3, 0, 0, 0, 0, 0, 6, 0, 0, 0];
    let cut_short = [0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0];
    let out_of_range = [0x12, 1, 3, 0, 1, 0, 0, 0, 9, 0, 0, 0];

    for entry in [&no_values[..], &cut_short, &out_of_range] {
      assert_eq!(Orientation::from_exif(&exif(entry)), None);
    }
  }
}

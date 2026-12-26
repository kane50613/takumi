//! EXIF orientation of the bytes an image embeds, which the PDF draws upright.

use takumi_core::style::Affine;

/// The `Orientation` tag's value, 1 to 8.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Orientation(u16);

impl Orientation {
  pub(crate) const UPRIGHT: Self = Self(1);

  /// The tag in the first directory of the TIFF structure `exif`.
  pub(super) fn from_exif(exif: Option<&[u8]>) -> Self {
    exif.and_then(Self::tag).unwrap_or(Self::UPRIGHT)
  }

  fn tag(exif: &[u8]) -> Option<Self> {
    let big_endian = match exif.get(..4)? {
      b"II*\0" => false,
      b"MM\0*" => true,
      _ => return None,
    };
    let short = |at: usize| {
      let bytes = *exif.get(at..)?.first_chunk()?;
      Some(if big_endian {
        u16::from_be_bytes(bytes)
      } else {
        u16::from_le_bytes(bytes)
      })
    };
    let long = |at: usize| {
      let bytes = *exif.get(at..)?.first_chunk()?;
      Some(if big_endian {
        u32::from_be_bytes(bytes)
      } else {
        u32::from_le_bytes(bytes)
      })
    };
    let directory = usize::try_from(long(4)?).ok()?;
    let entry = (0..usize::from(short(directory)?))
      .map(|index| directory.saturating_add(2 + index * 12))
      .find(|&entry| short(entry) == Some(0x0112) && short(entry + 2) == Some(3))?;
    let value = short(entry + 8)?;

    (1..=8).contains(&value).then_some(Self(value))
  }

  /// Maps the stored picture's unit square onto the upright one's, both with the first row at
  /// y = 0.
  pub(crate) fn unit_transform(self) -> Affine {
    let [a, b, c, d, x, y] = match self.0 {
      2 => [-1.0, 0.0, 0.0, 1.0, 1.0, 0.0],
      3 => [-1.0, 0.0, 0.0, -1.0, 1.0, 1.0],
      4 => [1.0, 0.0, 0.0, -1.0, 0.0, 1.0],
      5 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
      6 => [0.0, 1.0, -1.0, 0.0, 1.0, 0.0],
      7 => [0.0, -1.0, -1.0, 0.0, 1.0, 1.0],
      8 => [0.0, -1.0, 1.0, 0.0, 0.0, 1.0],
      _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    Affine { a, b, c, d, x, y }
  }
}

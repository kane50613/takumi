//! ICC profiles.

#![cfg_attr(
  not(test),
  deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
  )
)]

use std::hash::{Hash, Hasher};

use pdf_writer::{Filter, Finish, Name, Ref};
use takumi_core::bytes::Bytes;

use crate::writer::{
  color::ColorSpace,
  serialize::{Cacheable, SerializeContext},
  stream::deflate_encode,
  util::cache_key,
};

/// An ICC profile for the colors of `space`.
pub(crate) struct ICCProfile {
  key: u128,
  space: ColorSpace,
  /// The major and minor version it is written in.
  pub(crate) version: (u8, u8),
  deflated: Vec<u8>,
}

impl ICCProfile {
  /// The profile `data` holds, `None` when it does not read or is for another number of channels.
  pub(crate) fn new(data: &[u8], space: ColorSpace) -> Option<Self> {
    let mut header = Bytes::new(data).at(8).ok()?;
    let [major, minor] = header.array().ok()?;
    header.skip(6).ok()?;
    let channels = match header.take(4).ok()? {
      b"GRAY" | b"1CLR" => 1,
      b"CMYK" | b"4CLR" => 4,
      b"XYZ " | b"Lab " | b"Luv " | b"YCbr" | b"Yxy " | b"LMS " | b"RGB " | b"HSV " | b"HLS "
      | b"CMY " | b"3CLR" => 3,
      _ => return None,
    };

    (channels == space.components()).then(|| Self {
      key: cache_key(&data),
      space,
      version: (major, minor >> 4),
      deflated: deflate_encode(data),
    })
  }

  pub(crate) fn heap_bytes(&self) -> usize {
    self.deflated.capacity()
  }
}

impl Hash for ICCProfile {
  fn hash<H: Hasher>(&self, state: &mut H) {
    self.key.hash(state);
  }
}

impl Cacheable for &ICCProfile {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let channels = self.space.components();
    let mut chunk = sc.new_chunk();
    let mut profile = chunk.icc_profile(root_ref, &[]);

    profile
      .n(i32::from(channels))
      .range([0.0, 1.0].repeat(usize::from(channels)));
    profile.filter(Filter::FlateDecode);
    profile.finish();
    sc.output.stream(chunk, &self.deflated);
  }
}

/// The color space a profile describes.
#[derive(Hash)]
pub(crate) struct ICCBasedColorSpace<'a>(pub(crate) &'a ICCProfile);

impl Cacheable for ICCBasedColorSpace<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let profile = sc.register_cacheable(self.0);
    let mut chunk = sc.new_chunk();

    chunk
      .indirect(root_ref)
      .array()
      .item(Name(b"ICCBased"))
      .item(profile);
    sc.output.object(chunk);
  }
}

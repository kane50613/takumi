//! Using ICC profiles.

use pdf_writer::{Filter, Finish, Name, Ref};

use crate::writer::{
  serialize::{Cacheable, SerializeContext},
  stream::deflate_encode,
  util::{Prehashed, SipHashable, typed_hash},
};

/// An ICC profile.
pub(crate) struct ICCProfile(Prehashed<Repr>);
impl ICCProfile {
  /// Create a new ICC profile.
  ///
  /// Returns `None` if the metadata of the profile couldn't be read or if the
  /// number of channels of the underlying data does not correspond to the one
  /// indicated in the constant parameter.
  pub fn new(data: &[u8], expected: u8) -> Option<Self> {
    let metadata = ICCMetadata::from_data(data)?;

    let channels = match data.get(16..20)? {
      b"GRAY" | b"1CLR" => 1,
      b"CMYK" | b"4CLR" => 4,
      b"XYZ " | b"Lab " | b"Luv " | b"YCbr" | b"Yxy " | b"LMS " | b"RGB " | b"HSV " | b"HLS "
      | b"CMY " | b"3CLR" => 3,
      _ => return None,
    };
    if channels != expected {
      return None;
    }

    Some(Self(Prehashed::new(Repr {
      channels,
      data: deflate_encode(data),
      metadata,
    })))
  }

  pub(crate) fn metadata(&self) -> &ICCMetadata {
    &self.0.metadata
  }
}

impl SipHashable for &ICCProfile {
  fn sip_hash(&self) -> u128 {
    self.0.fingerprint()
  }
}
impl Cacheable for &ICCProfile {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let mut chunk = sc.new_chunk();
    let icc_stream = &self.0.data;

    let mut icc_profile = chunk.icc_profile(root_ref, &[]);
    icc_profile
      .n(self.0.channels as i32)
      .range([0.0, 1.0].repeat(self.0.channels as usize));
    icc_profile.filter(Filter::FlateDecode);
    icc_profile.finish();
    sc.output.stream(chunk, icc_stream);
  }
}

pub(crate) struct ICCBasedColorSpace<'a>(pub(crate) &'a ICCProfile);
impl SipHashable for ICCBasedColorSpace<'_> {
  fn sip_hash(&self) -> u128 {
    typed_hash::<ICCBasedColorSpace<'static>>(&self.0.0)
  }
}
impl Cacheable for ICCBasedColorSpace<'_> {
  fn serialize(self, sc: &mut SerializeContext, root_ref: Ref) {
    let icc_ref = sc.register_cacheable(self.0);

    let mut chunk = sc.new_chunk();

    let mut array = chunk.indirect(root_ref).array();
    array.item(Name(b"ICCBased"));
    array.item(icc_ref);
    array.finish();
    sc.output.object(chunk);
  }
}

#[derive(Clone, Hash, Debug, Eq, PartialEq)]
pub(crate) struct ICCMetadata {
  pub(crate) major: u8,
  pub(crate) minor: u8,
}

impl ICCMetadata {
  pub(crate) fn from_data(data: &[u8]) -> Option<Self> {
    let major = *data.get(8)?;
    let minor = *data.get(9)? >> 4;
    Some(Self { major, minor })
  }
}

#[derive(Clone, Hash, Debug)]
struct Repr {
  channels: u8,
  data: Vec<u8>,
  metadata: ICCMetadata,
}

use crate::subsetter::{
  GlyphRemapper,
  cff::{
    dict::{private_dict::parse_subr_offset, top_dict::TopDictData},
    index::{Index, parse_index},
  },
  read::Reader,
  write::Writer,
};
use std::ops::Range;

/// Metadata required for handling SID-keyed fonts.
#[derive(Clone, Copy, Default, Debug)]
pub struct SIDMetadata<'a> {
  pub local_subrs: Index<'a>,
  pub private_dict_data: &'a [u8],
}

// The parsing logic was taken from ttf-parser.
pub fn parse_sid_metadata<'a>(data: &'a [u8], top_dict: &TopDictData) -> SIDMetadata<'a> {
  top_dict
    .private
    .as_ref()
    .and_then(|range| parse_private(data, range))
    .unwrap_or_default()
}
pub(crate) fn parse_private<'a>(data: &'a [u8], range: &Range<usize>) -> Option<SIDMetadata<'a>> {
  let tail = data.get(range.start..)?;
  let private_dict_data = tail.get(..range.len())?;
  let local_subrs = match parse_subr_offset(private_dict_data) {
    Some(offset) => parse_index::<u16>(&mut Reader::new(tail.get(offset..)?))?,
    None => Index::default(),
  };
  Some(SIDMetadata {
    local_subrs,
    private_dict_data,
  })
}

/// Write the FD INDEX for SID-keyed fonts.
/// They all get mapped to the font DICT 0.
pub fn generate_fd_index(
  gid_remapper: &GlyphRemapper,
  w: &mut Writer,
) -> crate::subsetter::Result<()> {
  // Format
  w.write::<u8>(3);
  // nRanges
  w.write::<u16>(1);
  // first
  w.write::<u16>(0);
  // fd index
  w.write::<u8>(0);
  // sentinel
  w.write::<u16>(gid_remapper.num_gids());
  Ok(())
}

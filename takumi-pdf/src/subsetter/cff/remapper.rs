use crate::subsetter::{cff::number::StringId, remapper::Remapper};
use std::{borrow::Cow, collections::HashMap};

use indexmap::IndexSet;
pub type FontDictRemapper = Remapper<u8, u8>;

/// Remap old SIDs to new SIDs, and also allow the insertion of
/// new strings.
pub struct SidRemapper<'a> {
  strings: IndexSet<Cow<'a, [u8]>>,
  /// A map from old SIDs to new SIDs.
  old_sid_to_new_sid: HashMap<StringId, StringId>,
}

impl<'a> SidRemapper<'a> {
  pub fn new() -> Self {
    Self {
      strings: IndexSet::new(),
      old_sid_to_new_sid: HashMap::new(),
    }
  }

  pub fn get(&self, string: &[u8]) -> Option<StringId> {
    self.strings.get_index_of(string).map(Self::sid)
  }

  /// Get the new SID to a correpsonding old SID.
  pub fn get_new_sid(&self, sid: StringId) -> Option<StringId> {
    self.old_sid_to_new_sid.get(&sid).copied()
  }

  /// Remap a string.
  pub fn remap(&mut self, string: impl Into<Cow<'a, [u8]>>) -> StringId {
    let (index, _) = self.strings.insert_full(string.into());
    Self::sid(index)
  }
  fn sid(index: usize) -> StringId {
    StringId(StringId::STANDARD_STRING_LEN.saturating_add(u16::try_from(index).unwrap_or(u16::MAX)))
  }

  /// Remap an old SID and its corresponding string.
  pub fn remap_with_old_sid(
    &mut self,
    sid: StringId,
    string: impl Into<Cow<'a, [u8]>>,
  ) -> StringId {
    if let Some(new_sid) = self.old_sid_to_new_sid.get(&sid) {
      *new_sid
    } else {
      let new_sid = self.remap(string);
      self.old_sid_to_new_sid.insert(sid, new_sid);
      new_sid
    }
  }

  /// Returns an iterator over the strings, ordered by their new SID.
  pub fn sorted_strings(&self) -> impl Iterator<Item = &Cow<'_, [u8]>> + '_ {
    self
      .strings
      .iter()
      .take(usize::from(u16::MAX - StringId::STANDARD_STRING_LEN) + 1)
  }
}

#[cfg(test)]
mod tests {
  use crate::subsetter::cff::{number::StringId, remapper::SidRemapper};
  use std::borrow::Cow;

  #[test]
  fn test_remap_1() {
    let mut sid_remapper = SidRemapper::new();
    assert_eq!(sid_remapper.remap(b"hi".to_vec()), StringId(391));
    assert_eq!(sid_remapper.remap(b"there".to_vec()), StringId(392));
    assert_eq!(sid_remapper.remap(b"hi".to_vec()), StringId(391));
    assert_eq!(sid_remapper.remap(b"test".to_vec()), StringId(393));

    assert_eq!(
      sid_remapper.sorted_strings().cloned().collect::<Vec<_>>(),
      vec![
        Cow::<[u8]>::Owned(b"hi".to_vec()),
        Cow::Owned(b"there".to_vec()),
        Cow::Owned(b"test".to_vec())
      ]
    )
  }
}

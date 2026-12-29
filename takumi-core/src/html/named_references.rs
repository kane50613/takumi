//! HTML character references, front-coded by the build script in blocks of names.

use std::cmp::Ordering;

include!(concat!(env!("OUT_DIR"), "/entities.rs"));
static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/entities.bin"));

/// Looks up a name without its delimiters, checking whether it requires a semicolon.
pub(super) fn get(name: &str, terminated: bool) -> Option<&'static str> {
  let target = name.as_bytes();
  let block_count = OFFSETS.len().checked_sub(1)?;
  let block_index = OFFSETS.get(..block_count)?.partition_point(|&offset| {
    let start = usize::from(offset);
    let first_name = first_name(start).unwrap_or_default();

    first_name <= target
  });
  let block = block_index.checked_sub(1)?;
  let start = usize::from(*OFFSETS.get(block)?);
  let end = usize::from(*OFFSETS.get(block + 1)?);
  let mut cursor = start;
  let mut current = [0_u8; LONGEST_NAME];

  while cursor < end {
    let header = *PACKED.get(cursor)?;
    let suffix = *PACKED.get(cursor + 1)?;
    let suffix_len = usize::from(suffix & 0x7f);
    let prefix_len = usize::from(header >> 3);
    let chars_len = usize::from(header & 0x07) + 1;
    let suffix_start = cursor + 2;
    let chars_start = suffix_start + suffix_len;
    let next = chars_start + chars_len;
    let name_len = prefix_len + suffix_len;

    current
      .get_mut(prefix_len..name_len)?
      .copy_from_slice(PACKED.get(suffix_start..chars_start)?);

    match current.get(..name_len)?.cmp(target) {
      Ordering::Equal if !terminated && suffix & 0x80 != 0 => return None,
      Ordering::Equal => return str::from_utf8(PACKED.get(chars_start..next)?).ok(),
      Ordering::Greater => return None,
      Ordering::Less => cursor = next,
    }
  }

  None
}

fn first_name(start: usize) -> Option<&'static [u8]> {
  let suffix_len = usize::from(*PACKED.get(start + 1)? & 0x7f);

  PACKED.get(start + 2..start + 2 + suffix_len)
}

#[cfg(test)]
mod tests {
  use super::get;

  #[test]
  fn every_name_finds_its_own_characters() {
    let mut count = 0;
    for line in include_str!("entities.txt").lines() {
      let (spelling, codes) = line.split_once(' ').unwrap();
      let chars: String = codes
        .split(' ')
        .map(|hex| char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap())
        .collect();
      let name = spelling.trim_end_matches(';');
      let optional = name == spelling;
      assert_eq!(get(name, true), Some(chars.as_str()), "{name};");
      assert_eq!(
        get(name, false),
        optional.then_some(chars.as_str()),
        "{name}"
      );
      count += 1 + usize::from(optional);
    }
    assert_eq!(count, 2231);
    assert_eq!(get("notaname", true), None);
    assert_eq!(get("AEli", false), None);
  }
}

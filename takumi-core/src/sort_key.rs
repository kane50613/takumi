//! Stable sorting through a shared permutation of indices.

use std::cmp::Ordering;

use smallvec::SmallVec;

/// Stable-sorts `items` by `key`.
pub(crate) fn sort_by_key<T, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
  sort_by(items, |left, right| key(left).cmp(&key(right)));
}

/// Stable-sorts `items` by `compare`.
pub(crate) fn sort_by<T>(items: &mut [T], compare: impl Fn(&T, &T) -> Ordering) {
  let mut order = sort_order(items.len(), &|left, right| {
    compare(&items[left], &items[right])
  });

  permute(&mut order, &mut |left, right| items.swap(left, right));
}

/// The index that belongs at each position, or nothing when the items are already in order.
pub(crate) fn sort_order(
  len: usize,
  compare: &dyn Fn(usize, usize) -> Ordering,
) -> SmallVec<[usize; 8]> {
  if (1..len).all(|i| compare(i - 1, i).is_le()) {
    return SmallVec::new();
  }

  let mut order: SmallVec<[usize; 8]> = (0..len).collect();

  order.sort_by(|&left, &right| compare(left, right));
  order
}

/// Moves the item at `order[i]` to `i` by walking each cycle once.
fn permute(order: &mut [usize], swap: &mut dyn FnMut(usize, usize)) {
  for start in 0..order.len() {
    let mut at = start;

    while order[at] != at {
      let from = order[at];

      order[at] = at;
      if from == start {
        break;
      }
      swap(at, from);
      at = from;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::sort_by_key;

  #[test]
  fn permutations_match_stable_sort_across_inline_and_heap_storage() {
    for len in 0..=128 {
      for modulus in [1, 7, 19, 131] {
        let mut items: Vec<_> = (0..len).map(|i| ((len - i) * 17 % modulus, i)).collect();
        let mut expected = items.clone();

        expected.sort_by_key(|&(key, _)| key);
        sort_by_key(&mut items, |&(key, _)| key);
        assert_eq!(items, expected);
      }
    }
  }

  /// Verifies that elements with equal keys maintain their relative original input order.
  #[test]
  fn ties_keep_their_order() {
    let mut items = [(2, 'a'), (1, 'b'), (2, 'c'), (1, 'd'), (0, 'e')];

    sort_by_key(&mut items, |&(key, _)| key as u32);
    assert_eq!(items, [(0, 'e'), (1, 'b'), (1, 'd'), (2, 'a'), (2, 'c')]);
  }
}

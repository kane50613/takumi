//! Stable sorting through a shared permutation of indices.

use std::cmp::Ordering;

use smallvec::SmallVec;

/// Stable-sorts `items` by `key`.
pub(crate) fn sort_by_key<T, K: Ord>(items: &mut [T], key: impl Fn(&T) -> K) {
  sort_by(items, |left, right| key(left).cmp(&key(right)));
}

/// Stable-sorts `items` by `compare`.
pub(crate) fn sort_by<T>(items: &mut [T], compare: impl Fn(&T, &T) -> Ordering) {
  if items.len() < 2 {
    return;
  }

  let mut order = sort_order(items.len(), &|left, right| {
    compare(&items[left], &items[right])
  });

  permute(&mut order, &mut |left, right| items.swap(left, right));
}

/// Empty when the items are already in order.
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
  use super::{sort_by, sort_by_key};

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

  /// Verifies that two-element slices are sorted correctly and maintain stability on ties.
  #[test]
  fn two_items_sort_and_keep_ties() {
    let mut items = [(2, 'a'), (1, 'b')];
    sort_by_key(&mut items, |&(key, _)| key as u32);
    assert_eq!(items, [(1, 'b'), (2, 'a')]);

    let mut items = [(1, 'a'), (2, 'b')];
    sort_by_key(&mut items, |&(key, _)| key as u32);
    assert_eq!(items, [(1, 'a'), (2, 'b')]);

    let mut items = [(1, 'a'), (1, 'b')];
    sort_by_key(&mut items, |&(key, _)| key as u32);
    assert_eq!(items, [(1, 'a'), (1, 'b')]);
  }

  /// Verifies that signed integer keys (i8, i16, i64) sort according to standard numerical ordering.
  #[test]
  fn signed_integers_sort_in_order() {
    let mut items = [10i8, -5, 0, i8::MIN, i8::MAX, -128, -1];
    let mut expected = items;
    expected.sort();
    sort_by_key(&mut items, |&item| item);
    assert_eq!(items, expected);

    let mut items = [1000i16, -500, 0, i16::MIN, i16::MAX, -1];
    let mut expected = items;
    expected.sort();
    sort_by_key(&mut items, |&item| item);
    assert_eq!(items, expected);

    let mut items = [1000i64, -500, 0, i64::MIN, i64::MAX, -1];
    let mut expected = items;
    expected.sort();
    sort_by_key(&mut items, |&item| item);
    assert_eq!(items, expected);
  }

  /// Verifies that floating point values sort matching `f32::total_cmp`.
  #[test]
  fn floats_sort_as_total_cmp_does() {
    let mut items = [
      3.0f32,
      -0.0,
      f32::NEG_INFINITY,
      0.0,
      -2.5,
      f32::INFINITY,
      f32::NAN,
      -f32::NAN,
      1.0,
    ];
    let mut expected = items;

    expected.sort_by(f32::total_cmp);
    sort_by(&mut items, f32::total_cmp);
    assert_eq!(items.map(f32::to_bits), expected.map(f32::to_bits));
  }

  /// Verifies that tuple keys sort lexicographically field by field.
  #[test]
  fn tuples_sort_field_by_field() {
    let mut items = [(1i32, 5usize), (-3, 9), (1, 2), (-3, 1)];
    let mut expected = items;

    expected.sort();
    sort_by_key(&mut items, |&item| item);
    assert_eq!(items, expected);
  }
}

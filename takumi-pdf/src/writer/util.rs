use std::{
  any::TypeId,
  fmt,
  fmt::Debug,
  hash::{Hash, Hasher},
  ops::Deref,
};

use pdf_writer::Name;
use siphasher::sip128::{Hasher128, SipHasher13};
use takumi_core::{
  geometry::{Point, Rect},
  path::{Path, PathVerb, Stroke as PathStroke},
  style::LineCap,
};

use crate::writer::graphics::paint::Stroke;

pub(crate) trait NameExt {
  fn to_pdf_name(&self) -> Name<'_>;
}

impl NameExt for String {
  fn to_pdf_name(&self) -> Name<'_> {
    Name(self.as_bytes())
  }
}

impl NameExt for &str {
  fn to_pdf_name(&self) -> Name<'_> {
    Name(self.as_bytes())
  }
}

/// Dash bodies and joins lie within the solid stroke. Only their caps can extend past a join.
pub(crate) fn calculate_stroke_bbox(stroke: &Stroke, path: &Path) -> Option<Rect<f32>> {
  let outline = &stroke.outline;
  let Some(dash) = &outline.dash else {
    return path.stroke(outline, 1.0, None)?.compute_tight_bounds();
  };
  let solid = PathStroke {
    dash: None,
    ..*outline
  };
  let mut bounds = path.stroke(&solid, 1.0, None)?.compute_tight_bounds()?;
  if solid.line_cap == LineCap::Butt || matches!(path.verbs(), [PathVerb::Move, PathVerb::Line]) {
    return Some(bounds);
  }
  let Some(dashed) = path.dash(dash, 1.0) else {
    return Some(bounds);
  };
  let radius = solid.width * 0.5;
  let mut cap = |p: Point<f32>, q: Point<f32>| {
    let reach = if solid.line_cap == LineCap::Square {
      let dx = (p.x - q.x).abs();
      let dy = (p.y - q.y).abs();
      let length = dx.hypot(dy);
      if length == 0.0 {
        return;
      }
      radius * ((dx + dy) / length)
    } else {
      radius
    };
    bounds.left = bounds.left.min(p.x - reach);
    bounds.right = bounds.right.max(p.x + reach);
    bounds.top = bounds.top.min(p.y - reach);
    bounds.bottom = bounds.bottom.max(p.y + reach);
  };
  let mut points = dashed.points();
  for verbs in dashed.verbs().split(|v| *v == PathVerb::Move).skip(1) {
    let count = 1
      + verbs
        .iter()
        .map(|v| match v {
          PathVerb::Line => 1,
          PathVerb::Quad => 2,
          PathVerb::Cubic => 3,
          _ => 0,
        })
        .sum::<usize>();
    let (contour, rest) = points.split_at(count);
    points = rest;
    let first = contour[0];
    let last = contour[count - 1];
    cap(
      first,
      contour
        .iter()
        .copied()
        .find(|&p| p != first)
        .unwrap_or(first),
    );
    cap(
      last,
      contour
        .iter()
        .rev()
        .copied()
        .find(|&p| p != last)
        .unwrap_or(last),
    );
  }
  Some(bounds)
}

pub(crate) struct Prehashed<T: ?Sized> {
  hash: u128,
  value: T,
}

impl<T: Hash + 'static> Prehashed<T> {
  #[inline]
  pub(crate) fn fingerprint(&self) -> u128 {
    self.hash
  }
  pub fn new(value: T) -> Self {
    let hash = value.sip_hash();
    Self { hash, value }
  }
}

impl<T: Hash + ?Sized + 'static> Eq for Prehashed<T> {}

impl<T: Hash + ?Sized + 'static> PartialEq for Prehashed<T> {
  #[inline]
  fn eq(&self, other: &Self) -> bool {
    self.hash == other.hash
  }
}

impl<T: ?Sized> Deref for Prehashed<T> {
  type Target = T;

  #[inline]
  fn deref(&self) -> &Self::Target {
    &self.value
  }
}

impl<T: Debug> Debug for Prehashed<T> {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    self.value.fmt(f)
  }
}

impl<T: Hash + ?Sized + 'static> Hash for Prehashed<T> {
  #[inline]
  fn hash<H: Hasher>(&self, state: &mut H) {
    state.write_u128(self.hash);
  }
}

/// Extra methods for [`[T]`](slice).
pub(crate) trait SliceExt<T> {
  /// Split a slice into consecutive runs with the same key and yield for
  /// each such run the key and the slice of elements with that key.
  fn group_by_key<K, F>(&self, f: F) -> GroupByKey<'_, T, F>
  where
    F: FnMut(&T) -> K,
    K: PartialEq;
}

impl<T> SliceExt<T> for [T] {
  fn group_by_key<K, F>(&self, f: F) -> GroupByKey<'_, T, F> {
    GroupByKey { slice: self, f }
  }
}

/// This struct is created by [`SliceExt::group_by_key`].
pub(crate) struct GroupByKey<'a, T, F> {
  slice: &'a [T],
  f: F,
}

impl<'a, T, K, F> Iterator for GroupByKey<'a, T, F>
where
  F: FnMut(&T) -> K,
  K: PartialEq,
{
  type Item = (K, &'a [T]);

  fn next(&mut self) -> Option<Self::Item> {
    let mut iter = self.slice.iter();
    let key = (self.f)(iter.next()?);
    let count = 1 + iter.take_while(|t| (self.f)(t) == key).count();
    let (head, tail) = self.slice.split_at(count);
    self.slice = tail;
    Some((key, head))
  }
}

pub(crate) trait SipHashable {
  fn sip_hash(&self) -> u128;
}

impl<T> SipHashable for T
where
  T: Hash + ?Sized + 'static,
{
  fn sip_hash(&self) -> u128 {
    typed_hash::<Self>(self)
  }
}

pub(crate) fn typed_hash<T: ?Sized + 'static>(value: &(impl Hash + ?Sized)) -> u128 {
  let mut state = SipHasher13::new();
  TypeId::of::<T>().hash(&mut state);
  value.hash(&mut state);
  state.finish128().as_u128()
}

/// The hash of `value` as 32 hex digits.
pub(crate) fn stable_hash_hex<T: Hash + ?Sized>(value: &T) -> String {
  format!("{:032x}", stable_hash128(value))
}

/// Calculate a 128-bit siphash of a value.
pub(crate) fn stable_hash128<T: Hash + ?Sized>(value: &T) -> u128 {
  /// A hasher that hashes usize as u64 to produce stable hashes between
  /// 32-bit and 64-bit architectures.
  struct StableHasher(SipHasher13);

  impl Hasher for StableHasher {
    fn finish(&self) -> u64 {
      self.0.finish()
    }

    fn write(&mut self, bytes: &[u8]) {
      self.0.write(bytes);
    }

    fn write_usize(&mut self, i: usize) {
      self.0.write_u64(i as u64);
    }
  }

  let mut state = StableHasher(SipHasher13::new());
  value.hash(&mut state);
  state.0.finish128().as_u128()
}

#[cfg(test)]
mod tests {
  use takumi_core::{
    path::{PathBuilder, StrokeDash},
    style::{LineCap, LineJoin},
  };

  use crate::writer::{graphics::paint::Paint, num::NormalizedF32};

  use super::*;

  #[test]
  fn a_dashed_stroke_is_bounded_by_its_whole_outline() {
    let mut builder = PathBuilder::new();

    builder.move_to(0.0, 0.0);
    builder.line_to(100.0, 0.0);

    let path = builder.finish().unwrap();
    let mut stroke = Stroke::solid(Paint::Color(Default::default()), NormalizedF32::ONE, 1.0);

    stroke.outline.dash = StrokeDash::new(vec![5.0, 95.0], 0.0);

    let bounds = calculate_stroke_bbox(&stroke, &path).unwrap();

    assert_eq!((bounds.left, bounds.right), (0.0, 100.0));
  }

  #[test]
  fn a_square_capped_dash_past_a_bevel_widens_the_bounds() {
    let mut builder = PathBuilder::new();

    builder.move_to(0.0, 0.0);
    builder.line_to(100.0, 0.0);
    builder.line_to(0.0, 10.0);

    let path = builder.finish().unwrap();
    let mut stroke = Stroke::solid(Paint::Color(Default::default()), NormalizedF32::ONE, 10.0);

    stroke.outline.line_cap = LineCap::Square;
    stroke.outline.line_join = LineJoin::Bevel;
    stroke.outline.dash = StrokeDash::new(vec![99.0, 1000.0], 0.0);

    let bounds = calculate_stroke_bbox(&stroke, &path).unwrap();

    assert_eq!(bounds.right, 104.0);
  }
}

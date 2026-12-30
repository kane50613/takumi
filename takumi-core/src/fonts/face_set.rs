//! The faces a renderer draws text with, family by family, and the ones that serve a request.

use std::{cmp::Reverse, sync::Arc};

use rustc_hash::FxHashMap;

use super::{font_face::FontFace, selection::FontSelection};
use crate::{resources::font::RegisteredSource, sort_key::sort_by_key};

/// The key a family name looks up under.
pub(crate) fn fold_family_name(family: &str) -> String {
  if family.is_ascii() {
    return family.to_ascii_lowercase();
  }

  family.chars().flat_map(char::to_lowercase).collect()
}

/// The faces of one family, each in the place its last registration gave it.
#[derive(Clone, Debug)]
struct Family {
  /// The name by [`fold_family_name`].
  key: Arc<str>,
  /// The name as it was first registered.
  name: Arc<str>,
  faces: Vec<Arc<FontFace>>,
}

/// Families in the order they were first registered. A clone is a render's snapshot, which keeps
/// every face it holds, and the bytes behind it, alive after the registry lets go.
#[derive(Clone, Debug, Default)]
pub(crate) struct FaceSet {
  families: Vec<Family>,
  /// Each generic keyword with a family that serves it, in registration order.
  generics: Vec<(&'static str, Arc<str>)>,
}

impl FaceSet {
  /// Adds `face` after every other face of its family. The same face registered before moves there.
  pub(crate) fn add(&mut self, face: Arc<FontFace>) {
    self.add_all(&[face]);
  }

  /// Adds the faces of one font, no two of them the same, as [`Self::add`] adds each.
  pub(crate) fn add_all(&mut self, faces: &[Arc<FontFace>]) {
    let added: FxHashMap<_, _> = faces
      .iter()
      .filter_map(|face| Some((face.typeface()?.key(), (face, face.family_key()))))
      .collect();
    let mut positions: FxHashMap<Arc<str>, usize> = FxHashMap::default();

    for (position, family) in self.families.iter_mut().enumerate() {
      family.faces.retain(|other| {
        !other
          .typeface()
          .and_then(|typeface| added.get(&typeface.key()))
          .is_some_and(|(face, key)| other.is_same(face) && *key == family.key)
      });
      positions.insert(Arc::clone(&family.key), position);
    }

    for face in faces {
      let position = *positions
        .entry(face.family_key())
        .or_insert_with_key(|key| {
          self.families.push(Family {
            key: Arc::clone(key),
            name: Arc::clone(&face.family),
            faces: Vec::new(),
          });
          self.families.len() - 1
        });

      self.families[position].faces.push(Arc::clone(face));
    }
  }

  /// Lets `family` serve the generic `keyword`, after the families that serve it already.
  pub(crate) fn add_generic(&mut self, keyword: &'static str, family: &Arc<str>) {
    let key = fold_family_name(family);

    if !self
      .generics
      .iter()
      .any(|(each, name)| *each == keyword && fold_family_name(name) == key)
    {
      self.generics.push((keyword, Arc::clone(family)));
    }
  }

  /// The families that serve the generic `keyword`.
  pub(crate) fn generic_families(&self, keyword: &str) -> impl Iterator<Item = &Arc<str>> {
    self
      .generics
      .iter()
      .filter(move |(each, _)| *each == keyword)
      .map(|(_, family)| family)
  }

  /// Every face of `family`, none when no face has it.
  pub(crate) fn family(&self, family: &str) -> &[Arc<FontFace>] {
    let key = fold_family_name(family);

    self
      .families
      .iter()
      .find(|family| *family.key == *key)
      .map_or(&[], |family| &family.faces)
  }

  /// The families fallback walks, each with its faces. A family only `@font-face` rules make is
  /// left out, as a browser's fallback skips web fonts.
  pub(crate) fn fallback_families(&self) -> impl Iterator<Item = (&Arc<str>, &[Arc<FontFace>])> {
    self
      .families
      .iter()
      .filter(|family| family.faces.iter().any(|face| !face.css_connected))
      .map(|family| (&family.name, family.faces.as_slice()))
  }

  /// Every face, family by family.
  pub(crate) fn faces(&self) -> impl Iterator<Item = &Arc<FontFace>> {
    self.families.iter().flat_map(|family| &family.faces)
  }

  /// Removes the faces of `family`, only the ones from `source` when it is given; false when there
  /// are none.
  pub(crate) fn remove(&mut self, family: &str, source: Option<&RegisteredSource>) -> bool {
    let key = fold_family_name(family);
    let Some(position) = self.families.iter().position(|each| *each.key == *key) else {
      return false;
    };
    let faces = &mut self.families[position].faces;
    let count = faces.len();

    faces.retain(|face| source.is_some_and(|source| !face.is_from(source)));

    let is_changed = faces.len() < count;

    if faces.is_empty() {
      self.families.remove(position);
      self
        .generics
        .retain(|(_, family)| fold_family_name(family) != key);
    }

    is_changed
  }
}

/// The `faces` of a family that serve `selection`, the first to try first. Faces that cover the
/// same widths, slopes, and weights belong together, the last one added first and the ones
/// `@font-face` rules made behind the others. The groups further from the request follow only
/// when a `unicode-range` limits the nearest one, since subsets of a family can differ in what
/// their `auto` descriptors read.
pub(crate) fn matching_faces<'f>(
  faces: &'f [Arc<FontFace>],
  selection: &FontSelection,
) -> Vec<&'f Arc<FontFace>> {
  let Some(nearest) = faces
    .iter()
    .map(|face| &face.capabilities)
    .min_by_key(|capabilities| selection.distance(capabilities))
  else {
    return Vec::new();
  };
  let group = |css_connected: bool| {
    faces
      .iter()
      .rev()
      .filter(move |face| face.css_connected == css_connected && face.capabilities == *nearest)
  };
  let group: Vec<_> = group(false).chain(group(true)).collect();

  if group.iter().all(|face| face.range().is_entire_range()) {
    return group;
  }

  let mut groups = FxHashMap::default();
  let mut ranked: Vec<_> = faces
    .iter()
    .enumerate()
    .map(|(index, face)| {
      (
        selection.distance(&face.capabilities),
        *groups.entry(face.capabilities.to_bits()).or_insert(index),
        face.css_connected,
        Reverse(index),
      )
    })
    .collect();

  sort_by_key(&mut ranked, |rank| *rank);
  ranked
    .into_iter()
    .map(|(.., Reverse(index))| &faces[index])
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    fonts::{
      font_face::{FaceSource, FontFaceDescriptors, PendingSource},
      selection::ITALIC,
      typeface::Typeface,
    },
    resources::unicode_range::{UnicodeRange, UnicodeRangeSet},
  };

  const GEIST: &str = "../assets/fonts/geist/Geist[wght].woff2";
  const GEIST_DUO: &str = "../assets/fonts/geist/GeistDuo.ttc";

  /// A face told apart by `id`, whose descriptors give all that matching reads.
  fn face(id: usize, family: &str, weight: f32, slope: f32) -> FontFace {
    ranged(id, family, weight, slope, UnicodeRangeSet::default())
  }

  fn ranged(id: usize, family: &str, weight: f32, slope: f32, range: UnicodeRangeSet) -> FontFace {
    FontFace::new(
      family.into(),
      FontFaceDescriptors {
        weight: Some((weight, weight)),
        slope: Some((slope, slope)),
        unicode_range: range,
        ..Default::default()
      },
      FaceSource::Pending(PendingSource::Listed(id)),
      false,
    )
  }

  fn latin() -> UnicodeRangeSet {
    UnicodeRangeSet::from_iter([UnicodeRange::new(0x20, 0x7E)])
  }

  /// The ids of the faces of `family` that serve a request, in order.
  fn matched(set: &FaceSet, family: &str, weight: f32, slope: f32) -> Vec<usize> {
    matching_faces(
      set.family(family),
      &FontSelection::new(weight, 100.0, slope),
    )
    .into_iter()
    .map(|face| match &face.source {
      FaceSource::Pending(PendingSource::Listed(id)) => *id,
      _ => panic!("every face here is pending"),
    })
    .collect()
  }

  fn set(faces: impl IntoIterator<Item = FontFace>) -> FaceSet {
    let mut set = FaceSet::default();

    for face in faces {
      set.add(Arc::new(face));
    }

    set
  }

  #[test]
  fn families_match_regardless_of_case() {
    let set = set([face(0, "Ärial", 400.0, 0.0), face(1, "ärIAL", 700.0, 0.0)]);

    assert_eq!(set.fallback_families().count(), 1);
    assert_eq!(matched(&set, "ÄRIAL", 700.0, 0.0), [1]);
    assert!(set.family("Helvetica").is_empty());
  }

  #[test]
  fn only_the_nearest_whole_faces_serve() {
    let set = set([
      face(0, "A", 400.0, 0.0),
      face(1, "A", 700.0, 0.0),
      face(2, "A", 400.0, ITALIC),
      face(3, "A", 400.0, 0.0),
    ]);

    assert_eq!(matched(&set, "A", 400.0, 0.0), [3, 0]);
    assert_eq!(matched(&set, "A", 700.0, ITALIC), [2]);
  }

  #[test]
  fn ranged_faces_leave_the_rest_to_the_others() {
    let set = set([
      ranged(0, "A", 400.0, 0.0, latin()),
      face(1, "A", 500.0, 0.0),
      ranged(2, "A", 400.0, 0.0, latin()),
      face(3, "A", 300.0, 0.0),
    ]);

    assert_eq!(matched(&set, "A", 400.0, 0.0), [2, 0, 1, 3]);
    assert_eq!(matched(&set, "A", 500.0, 0.0), [1]);
  }

  #[test]
  fn registered_faces_come_before_the_ones_rules_make() {
    let mut rule = face(1, "A", 400.0, 0.0);

    rule.css_connected = true;

    let mut set = set([rule, face(0, "A", 400.0, 0.0)]);

    assert_eq!(matched(&set, "A", 400.0, 0.0), [0, 1]);

    let mut rule = face(2, "Web", 400.0, 0.0);

    rule.css_connected = true;
    set.add(Arc::new(rule));

    assert_eq!(set.fallback_families().count(), 1);
    assert_eq!(matched(&set, "Web", 400.0, 0.0), [2]);
  }

  #[test]
  fn a_family_without_faces_is_gone_from_its_generics() {
    let mut set = set([face(0, "Code", 400.0, 0.0), face(1, "Kept", 400.0, 0.0)]);

    for family in ["Code", "code", "Kept"] {
      set.add_generic("monospace", &family.into());
    }

    let generics = |set: &FaceSet| -> Vec<String> {
      set
        .generic_families("monospace")
        .map(ToString::to_string)
        .collect()
    };

    assert_eq!(generics(&set), ["Code", "Kept"]);
    assert!(set.remove("CODE", None));
    assert!(!set.remove("code", None));
    assert_eq!(generics(&set), ["Kept"]);
    assert_eq!(set.faces().count(), 1);
  }

  #[test]
  fn a_collection_registers_each_family_in_face_order() {
    let (data, id) = Typeface::read_asset(GEIST_DUO);
    let set = set(FontFace::from_data(
      &data,
      id,
      &FontFaceDescriptors::default(),
      |_| None,
    ));
    let families: Vec<&str> = set.fallback_families().map(|(name, _)| &**name).collect();

    assert_eq!(families, ["Geist", "Geist Mono"]);
  }

  #[test]
  fn register_and_remove_cycles_release_every_byte() {
    let mut set = FaceSet::default();

    for _ in 0..3 {
      let (data, id) = Typeface::read_asset(GEIST);

      for _ in 0..2 {
        for face in FontFace::from_data(&data, id, &FontFaceDescriptors::default(), |_| None) {
          set.add(Arc::new(face));
        }
      }

      assert_eq!(set.faces().count(), 1, "the same face registers once");
      assert!(set.remove("geist", None));
      assert_eq!(Arc::strong_count(&data), 1);
    }
  }

  #[test]
  fn a_family_of_many_groups_ranks_them_by_distance() {
    let mut set = FaceSet::default();
    let ids = 0..30_000;
    let faces: Vec<_> = ids
      .clone()
      .map(|id| {
        let (slope, weight) = (id / 3_996, id % 3_996);

        Arc::new(ranged(
          id,
          "Many",
          1.0 + weight as f32 / 4.0,
          slope as f32,
          latin(),
        ))
      })
      .collect();

    set.add_all(&faces);
    assert_eq!(matched(&set, "Many", 1.0, 0.0), ids.collect::<Vec<_>>());
  }
}

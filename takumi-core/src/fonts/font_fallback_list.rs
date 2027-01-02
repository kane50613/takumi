//! The faces a style's text is drawn with, in the order a character tries them.

use std::{cell::RefCell, hash::Hasher, rc::Rc, sync::Arc};

use harfrust::Buffer;
use rustc_hash::{FxHashMap, FxHasher};

use super::{
  face_set::matching_faces, font_description::FontFallbackKey, font_face::FontFace,
  font_face::PendingSource, font_fallback_iterator::FontFallbackIterator,
  font_fallback_priority::FontFallbackPriority, shaping::shape_cache::ShapeCache,
  simple_font_data::SimpleFontData,
};
use crate::{
  resources::font::Fonts,
  style::{FontFamily, FontFamilyToken, GenericFamilyType},
};

/// A face in the list, at the list's size.
#[derive(Debug)]
pub(crate) struct ListedFace {
  /// The place in `font-family` it comes from.
  family: usize,
  pub(crate) face: Arc<FontFace>,
  /// The font it draws with, none while its source loads.
  pub(crate) font: Option<Rc<SimpleFontData>>,
}

impl ListedFace {
  /// Whether the face's `unicode-range` holds `character`.
  pub(crate) fn contains(&self, character: char) -> bool {
    self.face.range().contains(u32::from(character))
  }

  /// Whether the text decides if the face is worth a try.
  pub(crate) fn needs_hint(&self) -> bool {
    self.font.is_none() || !self.face.range().is_entire_range()
  }
}

/// The face font fallback reaches for a character.
pub(crate) enum ReachedFace {
  /// A face still loading from its source.
  Pending(PendingSource),
  /// A loaded face, by the `@font-face` URL its data came from, none for any other face.
  Loaded(Option<Arc<str>>),
}

/// The faces `font-family` names, then every face the registry falls back to.
#[derive(Debug, Default)]
pub(crate) struct FontFallbackList {
  pub(crate) faces: Vec<ListedFace>,
  fallback: Vec<ListedFace>,
  /// The place in `fallback` of the loaded face for a character, by whether color comes first.
  answers: RefCell<FxHashMap<(char, bool), Option<usize>>>,
  pub(crate) shape_cache: ShapeCache,
  /// The font metrics come from.
  primary_with_space: Option<Rc<SimpleFontData>>,
  /// The font `ch` measures.
  primary_with_digit_zero: Option<Rc<SimpleFontData>>,
  /// A preset and an explicit request can share the list. Only the latter should warn.
  pub(crate) missing_monospace: bool,
  /// The first family the key names, when no loaded face has it.
  pub(crate) missing_family: Option<String>,
}

impl FontFallbackList {
  fn listed<'a>(
    family: usize,
    faces: impl IntoIterator<Item = &'a Arc<FontFace>>,
    key: &FontFallbackKey,
  ) -> Vec<ListedFace> {
    faces
      .into_iter()
      .filter_map(|face| {
        let font = match face.typeface() {
          Some(typeface) => Some(Rc::new(SimpleFontData::new(face, typeface, key)?)),
          None => None,
        };

        Some(ListedFace {
          family,
          face: Arc::clone(face),
          font,
        })
      })
      .collect()
  }

  #[cfg(feature = "font-face")]
  pub(crate) fn for_family(faces: Vec<&Arc<FontFace>>, key: &FontFallbackKey) -> Self {
    Self {
      faces: Self::listed(0, faces, key),
      ..Self::default()
    }
  }

  fn new(fonts: &Fonts, key: &FontFallbackKey, ranks: &mut FaceRanks) -> Self {
    let mut listed = |(family, faces): (usize, &[Arc<FontFace>])| {
      let ordered = match faces {
        [] | [_] => faces,
        _ => ranks
          .entry((faces.as_ptr(), key.selection.request()))
          .or_insert_with(|| {
            matching_faces(faces, &key.selection)
              .into_iter()
              .cloned()
              .collect()
          })
          .as_slice(),
      };
      Self::listed(family, ordered, key)
    };
    let tokens = key.family.tokens();
    let serif = FontFamilyToken::Generic(GenericFamilyType::Serif);
    let mut faces: Vec<_> = fonts
      .font_group(tokens)
      .enumerate()
      .flat_map(&mut listed)
      .collect();
    let fallback = fonts
      .fallback_faces()
      .flat_map(|faces| listed((0, faces)))
      .collect::<Vec<_>>();
    let standard = listed((tokens.len(), fonts.all_faces(&serif)));

    // Without a serif family the first face text can fall back to stands for it.
    if standard.is_empty() {
      faces.extend(
        fallback
          .iter()
          .find(|face| face.font.is_some())
          .map(|last_resort| ListedFace {
            family: tokens.len(),
            face: Arc::clone(&last_resort.face),
            font: last_resort.font.clone(),
          }),
      );
    } else {
      faces.extend(standard);
    }

    let asks_for_monospace = tokens.iter().any(|token| {
      matches!(
        token,
        FontFamilyToken::Generic(GenericFamilyType::Monospace | GenericFamilyType::UiMonospace)
      )
    });
    let mut list = Self {
      faces,
      fallback,
      missing_monospace: asks_for_monospace
        && fonts
          .all_faces(&FontFamilyToken::Generic(GenericFamilyType::Monospace))
          .is_empty()
        && key
          .family
          .tokens()
          .iter()
          .take_while(|family| fonts.all_faces(family).is_empty())
          .any(|family| {
            matches!(
              family,
              FontFamilyToken::Generic(
                GenericFamilyType::Monospace | GenericFamilyType::UiMonospace
              )
            )
          }),
      ..Self::default()
    };

    list.primary_with_space = list.primary_for(' ').cloned();
    list.primary_with_digit_zero = list.primary_for('0').cloned();
    list.missing_family = Self::missing_family(fonts, key, list.primary_with_space.as_deref());

    list
  }

  /// The first family `key` names, the one the style asks for, when no loaded face has it. Logs
  /// the later ones that miss at debug level with the family text falls back to.
  fn missing_family(
    fonts: &Fonts,
    key: &FontFallbackKey,
    primary: Option<&SimpleFontData>,
  ) -> Option<String> {
    let missing: Vec<&str> = fonts.missing_families(&key.family).collect();
    // Blink reads `-apple-system` and `BlinkMacSystemFont` as `system-ui`, a generic family.
    // Quoted CSS generic family names (e.g. `"monospace"`, `"sans-serif"`, `"ui-monospace"`)
    // should not tell the author to check the name in font-family either.
    let asks_for_first = matches!(
      key.family.tokens().first(),
      Some(FontFamilyToken::Owned(name))
        if missing.first() == Some(&name.as_str())
          && GenericFamilyType::parse(name).is_none()
          && !["-apple-system", "BlinkMacSystemFont"]
            .iter()
            .any(|alias| name.eq_ignore_ascii_case(alias))
    );
    let (first, later) = missing.split_at(usize::from(asks_for_first));
    let first = first.first().map(|&family| family.to_owned());

    if later.is_empty() || !log::log_enabled!(target: "takumi::font", log::Level::Debug) {
      return first;
    }

    let used = primary
      .and_then(|font_data| {
        let typeface = &font_data.typeface;

        fonts.face_family(typeface.id, typeface.index)
      })
      .unwrap_or("no font");
    let later: Vec<String> = later.iter().map(|name| format!("\"{name}\"")).collect();

    log::debug!(
      target: "takumi::font",
      "no face is loaded for font-family {}, so text uses {used}",
      later.join(", ")
    );
    first
  }

  /// The fallback face for `character`, color faces first when `prefers_color`. Pending faces count
  /// as text faces with every codepoint of their `unicode-range` when `with_pending`.
  fn find_fallback(
    &self,
    character: char,
    prefers_color: bool,
    with_pending: bool,
  ) -> Option<usize> {
    let find = |is_color: bool| {
      self.fallback.iter().position(|face| match &face.font {
        Some(font) => font.typeface.is_color == is_color && font.has_glyph(character),
        None => with_pending && !is_color && face.contains(character),
      })
    };

    find(prefers_color).or_else(|| find(!prefers_color))
  }

  /// The loaded face fallback picks for `character`.
  pub(crate) fn fallback_font(
    &self,
    character: char,
    prefers_color: bool,
  ) -> Option<&Rc<SimpleFontData>> {
    let index = *self
      .answers
      .borrow_mut()
      .entry((character, prefers_color))
      .or_insert_with(|| self.find_fallback(character, prefers_color, false));

    self.fallback[index?].font.as_ref()
  }

  /// The pending face fallback would pick for `character`, unless a loaded one comes first.
  pub(crate) fn pending_fallback(
    &self,
    character: char,
    prefers_color: bool,
  ) -> Option<&Arc<FontFace>> {
    if self.fallback.iter().all(|face| face.font.is_some()) {
      return None;
    }

    let face = &self.fallback[self.find_fallback(character, prefers_color, true)?];

    face.font.is_none().then_some(&face.face)
  }

  /// The font drawn with when no other has a glyph.
  pub(crate) fn last_resort(&self) -> Option<&Rc<SimpleFontData>> {
    self.fallback.iter().find_map(|face| face.font.as_ref())
  }

  /// The font metrics come from.
  pub(crate) fn primary_simple_font_data(&self) -> Option<&Rc<SimpleFontData>> {
    self.primary_with_space.as_ref()
  }

  /// The font `ch` measures.
  pub(crate) fn primary_simple_font_data_with_digit_zero(&self) -> Option<&Rc<SimpleFontData>> {
    self.primary_with_digit_zero.as_ref()
  }

  /// The font of the first family whose ranges hold `character`: the face that holds it, or while
  /// that one loads, the family's first loaded face.
  fn primary_for(&self, character: char) -> Option<&Rc<SimpleFontData>> {
    self
      .faces
      .chunk_by(|face, next| face.family == next.family)
      .find_map(|family| {
        let holding = family.iter().find(|face| face.contains(character))?;

        holding
          .font
          .as_ref()
          .or_else(|| family.iter().find_map(|face| face.font.as_ref()))
      })
      .or_else(|| self.last_resort())
  }

  /// The `@font-face` URL of the face whose metrics lay text out.
  pub(crate) fn primary_face_url(&self) -> Option<Arc<str>> {
    self.primary_simple_font_data()?.face.url.clone()
  }

  /// The `@font-face` URL of every loaded face the list reaches for `character`, a superset of the
  /// one shaping picks when a variation selector follows it, since a later face may hold the
  /// sequence.
  pub(crate) fn face_urls_for_sequence(
    &self,
    character: char,
    priority: FontFallbackPriority,
  ) -> Vec<Arc<str>> {
    let mut iterator = FontFallbackIterator::new(self, priority);
    let mut urls = Vec::new();

    while iterator.has_next() {
      urls.extend(
        iterator
          .next(&[character])
          .and_then(|font| font.face.url.clone()),
      );
    }

    urls
  }

  /// The face shaping reaches for `character`; approximate, hinting with `character` alone.
  pub(crate) fn face_for_character(
    &self,
    character: char,
    priority: FontFallbackPriority,
  ) -> Option<ReachedFace> {
    let mut iterator = FontFallbackIterator::new(self, priority);

    while iterator.has_next() {
      let font = iterator.next(&[character]);

      if let Some(source) = iterator.first_pending() {
        return Some(ReachedFace::Pending(source.clone()));
      }

      if let Some(font) = font.filter(|font| font.has_glyph(character)) {
        return Some(ReachedFace::Loaded(font.face.url.clone()));
      }
    }

    None
  }
}

/// The keys that share a digest, with their lists.
type Bucket = Vec<(FontFallbackKey, Rc<FontFallbackList>)>;

/// Each family is an immutable slice in the registry for the lifetime of this render.
type FaceRanks = FxHashMap<(*const Arc<FontFace>, [u32; 3]), Vec<Arc<FontFace>>>;

/// One fallback list per [`FontFallbackKey`], shared by every style that has it.
#[derive(Default)]
pub(crate) struct FontFallbackMap {
  /// The lists by a digest of their key, each bucket searched by equality, as the key's sizes
  /// are floats.
  lists: FxHashMap<u64, Bucket>,
  /// One detached copy of each distinct family stack, shared across sizes and styles so styles stay
  /// the sole holders of theirs.
  families: FxHashMap<u64, Vec<FontFamily>>,
  ranks: FaceRanks,
  buffer: Rc<RefCell<Buffer>>,
}

impl FontFallbackMap {
  pub(crate) fn get(&mut self, fonts: &Fonts, key: &FontFallbackKey) -> Rc<FontFallbackList> {
    let mut hasher = FxHasher::default();

    hasher.write_u64(key.family.digest());
    key.selection.hash_request(&mut hasher);
    hasher.write_u32(key.computed_size.to_bits());

    let bucket = self.lists.entry(hasher.finish()).or_default();

    if let Some((_, list)) = bucket.iter().find(|(cached, _)| cached == key) {
      return Rc::clone(list);
    }

    let mut list = FontFallbackList::new(fonts, key, &mut self.ranks);
    list.shape_cache.buffer = Rc::clone(&self.buffer);
    let list = Rc::new(list);

    let families = self.families.entry(key.family.digest()).or_default();
    let family = match families
      .iter()
      .find(|cached| cached.names_same(&key.family))
    {
      Some(cached) => cached.clone(),
      None => {
        let detached = key.family.detached();
        families.push(detached.clone());
        detached
      }
    };
    let kept = FontFallbackKey {
      family,
      ..key.clone()
    };

    bucket.push((kept, Rc::clone(&list)));
    list
  }
}

#[cfg(test)]
mod tests {
  use std::iter;

  use harfrust::{Tag, font::Variation};

  use super::*;
  use crate::fonts::shaping::testing::geist;
  use crate::{
    fonts::{font_face::FaceSource, selection::FontSelection},
    resources::{
      font::PendingFontFace,
      unicode_range::{UnicodeRange, UnicodeRangeSet},
    },
    style::{FontFamily, FromCssStr},
  };

  #[test]
  fn requests_that_differ_in_one_variation_each_keep_a_list() {
    let (fonts, font) = geist();
    let mut key = font.description.fallback;
    let mut map = FontFallbackMap::default();
    let setting = |value| Variation {
      tag: Tag::new(b"TEST"),
      value,
    };

    let mut lists = |value: u16| {
      let shared = iter::repeat_n(setting(0.0), 2_000);

      key.selection.variation_settings = shared.chain([setting(value.into())]).collect();
      map.get(&fonts, &key)
    };
    let first: Vec<_> = (0..1_000).map(&mut lists).collect();

    for (value, list) in (0..).zip(&first) {
      assert!(Rc::ptr_eq(list, &lists(value)));
    }
    assert!(!Rc::ptr_eq(&first[0], &first[1]));
  }

  #[test]
  fn sizes_share_the_order_of_a_family_split_by_range() {
    let mut fonts = Fonts::default();
    for id in 0..120 {
      let start = 0x4e00 + id as u32 * 64;
      let weight = if id % 2 == 0 { 400.0 } else { 700.0 };
      fonts.register_pending(
        PendingFontFace::new(id, "Han")
          .weight(weight, weight)
          .unicode_range(UnicodeRangeSet::from_iter([UnicodeRange::new(
            start,
            start + 63,
          )])),
      );
    }
    let mut map = FontFallbackMap::default();
    for weight in [400.0, 700.0] {
      for size in [12.0, 16.0, 24.0, 32.0] {
        let mut selection = FontSelection::new(weight, 100.0, 0.0);
        selection.optical_size = Some(size);
        let key = FontFallbackKey {
          family: FontFamily::from_css_str("Han").unwrap(),
          selection,
          computed_size: size,
          specified_size: size,
        };
        let list = map.get(&fonts, &key);
        let ids: Vec<_> = list
          .faces
          .iter()
          .filter_map(|listed| match listed.face.source {
            FaceSource::Pending(PendingSource::Listed(id)) => Some(id),
            _ => None,
          })
          .collect();
        let mut expected: Vec<_> = (0..120).rev().collect();
        expected.sort_by_key(|id| (id % 2 == 0) != (weight == 400.0));
        assert_eq!(ids, expected);
      }
    }
    assert_eq!(map.ranks.len(), 2);
  }

  #[test]
  fn different_sizes_share_one_detached_family_copy() {
    let (fonts, font) = geist();
    let mut key = font.description.fallback;
    key.family = FontFamily::from_css_str("'CustomFamily'").expect("family parses");
    let style_ptr = key.family.tokens().as_ptr();
    let mut map = FontFallbackMap::default();

    for size in [12.0, 14.0, 16.0, 18.0, 20.0] {
      key.computed_size = size;
      key.specified_size = size;
      map.get(&fonts, &key);
    }

    let cached_ptrs: std::collections::HashSet<_> = map
      .lists
      .values()
      .flat_map(|bucket| bucket.iter())
      .map(|(cached, _)| cached.family.tokens().as_ptr())
      .collect();

    assert_eq!(cached_ptrs.len(), 1);
    assert!(!cached_ptrs.contains(&style_ptr));
  }
}

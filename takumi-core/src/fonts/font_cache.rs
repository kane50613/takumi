//! Approximate stand-in for the fallback half of Blink's `FontCache`, searching registered fonts; see #2001.
//! Unlike Blink, system fallback also picks pending faces, as if they had every codepoint of their `unicode-range`.

use std::{
  cell::{OnceCell, RefCell},
  collections::hash_map::Entry,
  rc::Rc,
};

use rustc_hash::FxHashMap;

use super::{
  font_face::{FaceData, PendingFace},
  font_fallback_priority::FontFallbackPriority,
  simple_font_data::SimpleFontData,
};
use crate::resources::font::MatchedFace;

/// A fallback answer by character and whether color faces come first.
type FallbackAnswers = FxHashMap<(char, bool), Option<Rc<SimpleFontData>>>;

#[derive(Debug)]
enum LazyFallbackFace {
  Loaded {
    face: MatchedFace,
    data: OnceCell<Option<Rc<SimpleFontData>>>,
  },
  Pending(PendingFace),
}

impl LazyFallbackFace {
  fn from_face_data(face: FaceData<MatchedFace>) -> Self {
    match face {
      FaceData::Loaded(face) => Self::Loaded {
        face,
        data: OnceCell::new(),
      },
      FaceData::Pending(face) => Self::Pending(face),
    }
  }

  fn resolve(&self, computed_size: f32, specified_size: f32) -> Option<&Rc<SimpleFontData>> {
    match self {
      Self::Loaded { face, data } => data
        .get_or_init(|| {
          SimpleFontData::new(face.clone(), computed_size, specified_size).map(Rc::new)
        })
        .as_ref(),
      Self::Pending(_) => None,
    }
  }
}

/// The registered faces at one size, in fallback order.
#[derive(Debug)]
pub(crate) struct FontCache {
  fallback_fonts: Vec<LazyFallbackFace>,
  computed_size: f32,
  specified_size: f32,
  fallbacks: RefCell<FallbackAnswers>,
}

impl FontCache {
  pub(crate) fn new(
    fallback_fonts: Vec<FaceData<MatchedFace>>,
    computed_size: f32,
    specified_size: f32,
  ) -> Self {
    Self {
      fallback_fonts: fallback_fonts
        .into_iter()
        .map(LazyFallbackFace::from_face_data)
        .collect(),
      computed_size,
      specified_size,
      fallbacks: RefCell::default(),
    }
  }

  /// Whether color faces come first for `font_fallback_priority`.
  fn prefers_color(font_fallback_priority: FontFallbackPriority) -> bool {
    matches!(
      font_fallback_priority,
      FontFallbackPriority::Emoji | FontFallbackPriority::EmojiBySelector
    )
  }

  /// Blink's `FallbackFontForCharacter`.
  pub(crate) fn fallback_font_for_character(
    &self,
    hint: char,
    font_fallback_priority: FontFallbackPriority,
  ) -> Option<Rc<SimpleFontData>> {
    let with_glyph = |is_color: bool| {
      self.fallback_fonts.iter().find_map(|entry| match entry {
        LazyFallbackFace::Loaded { face, .. } if face.typeface.is_color == is_color => entry
          .resolve(self.computed_size, self.specified_size)
          .filter(|font| font.has_glyph(hint)),
        _ => None,
      })
    };
    let preferred = Self::prefers_color(font_fallback_priority);

    match self.fallbacks.borrow_mut().entry((hint, preferred)) {
      Entry::Occupied(entry) => entry.get().clone(),
      Entry::Vacant(entry) => entry
        .insert(
          with_glyph(preferred)
            .or_else(|| with_glyph(!preferred))
            .cloned(),
        )
        .clone(),
    }
  }

  /// The pending face [`Self::fallback_font_for_character`] would pick for `hint`, unless a loaded one comes first.
  pub(crate) fn pending_fallback_font_for_character(
    &self,
    hint: char,
    font_fallback_priority: FontFallbackPriority,
  ) -> Option<&PendingFace> {
    let first_with_glyph = |is_color: bool| {
      self.fallback_fonts.iter().find(|entry| match entry {
        LazyFallbackFace::Loaded { face, .. } => {
          face.typeface.is_color == is_color
            && entry
              .resolve(self.computed_size, self.specified_size)
              .is_some_and(|font| font.has_glyph(hint))
        }
        LazyFallbackFace::Pending(face) => !is_color && face.range_set.contains(u32::from(hint)),
      })
    };
    let preferred = Self::prefers_color(font_fallback_priority);

    match first_with_glyph(preferred).or_else(|| first_with_glyph(!preferred))? {
      LazyFallbackFace::Loaded { .. } => None,
      LazyFallbackFace::Pending(face) => Some(face),
    }
  }

  /// Blink's `GetLastResortFallbackFont`.
  pub(crate) fn last_resort_fallback_font(&self) -> Option<Rc<SimpleFontData>> {
    self
      .fallback_fonts
      .iter()
      .find_map(|entry| entry.resolve(self.computed_size, self.specified_size))
      .cloned()
  }
}

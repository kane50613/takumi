//! The order in which the fonts of a [`FontFallbackList`] are tried on a segment of text.

use std::{rc::Rc, sync::Arc};

use rustc_hash::FxHashSet;
use smallvec::SmallVec;

use super::{
  font_face::{FaceSource, FontFace, PendingSource},
  font_fallback_list::{FontFallbackList, ListedFace},
  font_fallback_priority::FontFallbackPriority,
  simple_font_data::SimpleFontData,
};
use crate::{content_key::ContentKey, text::character::has_likely_script};

/// The characters still without a glyph.
pub(crate) type HintCharList = SmallVec<[char; 16]>;

/// Where the next font comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
  /// The list's face at an index.
  Listed(usize),
  /// The fallback face for the first hint, color or text as the segment's priority asks.
  Priority,
  /// The fallback face for the hint that tells the most about its script.
  Fallback,
  /// The fallback faces for every other hint, which a browser leaves out.
  OtherHints,
  /// The first font again, for its missing glyph.
  Notdef,
  Done,
}

/// Walks the fonts for one segment, each whole face once.
pub(crate) struct FontFallbackIterator<'a> {
  list: &'a FontFallbackList,
  priority: FontFallbackPriority,
  stage: Stage,
  asked: FxHashSet<char>,
  /// The faces returned with their entire range, by font file and index.
  returned: Vec<(ContentKey, u32)>,
  first: Option<&'a Rc<SimpleFontData>>,
  /// The pending faces passed, in the order they were met.
  pending: Vec<&'a Arc<FontFace>>,
}

impl<'a> FontFallbackIterator<'a> {
  pub(crate) fn new(list: &'a FontFallbackList, priority: FontFallbackPriority) -> Self {
    Self {
      list,
      priority,
      stage: Stage::Listed(0),
      asked: FxHashSet::default(),
      returned: Vec::new(),
      first: None,
      pending: Vec::new(),
    }
  }

  /// Back to the first font, for the pass that ignores variation selectors.
  pub(crate) fn reset(&mut self) {
    *self = Self::new(self.list, self.priority);
  }

  /// What the first pending face passed loads from.
  pub(crate) fn first_pending(&self) -> Option<&'a PendingSource> {
    match &self.pending.first()?.source {
      FaceSource::Pending(source) => Some(source),
      FaceSource::Loaded(_) => None,
    }
  }

  pub(crate) fn has_next(&self) -> bool {
    self.stage != Stage::Done
  }

  /// Whether [`Self::next`] reads every hint, and not only the first that tells a script.
  pub(crate) fn needs_hint_list(&self) -> bool {
    match self.stage {
      Stage::Listed(index) => self
        .list
        .faces
        .get(index)
        .is_some_and(ListedFace::needs_hint),
      stage => stage == Stage::OtherHints,
    }
  }

  /// Whether a pending face passed before may serve `hint`.
  fn awaits(&self, hint: char) -> bool {
    self
      .pending
      .iter()
      .any(|face| face.range().contains(u32::from(hint)))
  }

  /// The fallback font for `hint`, noting a pending face that comes before it.
  fn fallback_font(&mut self, hint: char, prefers_color: bool) -> Option<&'a Rc<SimpleFontData>> {
    if !self.awaits(hint) {
      self
        .pending
        .extend(self.list.pending_fallback(hint, prefers_color));
    }

    self.list.fallback_font(hint, prefers_color)
  }

  /// The text font fallback picks for `hint`, none when it was asked for before.
  fn font_for_hint(&mut self, hint: char) -> Option<&'a Rc<SimpleFontData>> {
    if hint == '\0' || !self.asked.insert(hint) {
      return None;
    }

    self.fallback_font(hint, false)
  }

  fn was_returned(&self, font: &SimpleFontData) -> bool {
    self
      .returned
      .contains(&(font.typeface.id, font.typeface.index))
  }

  /// The next font to try on `hints`. No font while [`Self::has_next`] holds asks for a new hint
  /// list.
  pub(crate) fn next(&mut self, hints: &[char]) -> Option<&'a Rc<SimpleFontData>> {
    let list = self.list;

    loop {
      let candidate = match self.stage {
        Stage::Listed(index) => {
          let Some(listed) = list.faces.get(index) else {
            self.stage = if self.priority.is_non_text() {
              Stage::Priority
            } else {
              Stage::Fallback
            };

            continue;
          };

          self.stage = Stage::Listed(index + 1);

          let serves = !listed.needs_hint()
            || hints
              .iter()
              .any(|&hint| listed.contains(hint) && (listed.font.is_some() || !self.awaits(hint)));

          if serves && listed.font.is_none() {
            self.pending.push(&listed.face);
          }

          listed.font.as_ref().filter(|_| serves)
        }
        Stage::Priority => {
          self.stage = Stage::Fallback;
          hints
            .first()
            .and_then(|&hint| self.fallback_font(hint, self.priority.is_emoji()))
        }
        Stage::Fallback => {
          let hint = hints
            .iter()
            .skip(1)
            .find(|&&hint| has_likely_script(hint))
            .or(hints.first());
          let font = hint.and_then(|&hint| self.font_for_hint(hint));

          if font.is_none() {
            self.stage = Stage::OtherHints;

            return None;
          }

          font
        }
        Stage::OtherHints => {
          let font = hints.iter().find_map(|&hint| {
            self
              .font_for_hint(hint)
              .filter(|font| !self.was_returned(font))
          });

          if font.is_none() {
            self.stage = Stage::Notdef;
          }

          font.or_else(|| list.last_resort())
        }
        Stage::Notdef => {
          self.stage = Stage::Done;

          return self.first;
        }
        Stage::Done => return None,
      };
      let Some(font) = candidate.filter(|font| !self.was_returned(font)) else {
        continue;
      };

      if font.face.range().is_entire_range() {
        self.returned.push((font.typeface.id, font.typeface.index));
      }

      self.first.get_or_insert(font);

      return Some(font);
    }
  }
}

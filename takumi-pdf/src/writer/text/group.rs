use std::{cell::RefCell, ops::Range, rc::Rc};

use icu_normalizer::DecomposingNormalizerBorrowed;

use crate::writer::{
  color::rgb,
  text::{Font, FontContainer, FontSlot, Glyph, cid::Cid, type3::ColoredGlyph},
};

pub(crate) enum GlyphSpan<'a, T>
where
  T: Glyph,
{
  Unspanned(&'a [T]),
  /// Glyphs that read as one text, with the [`GlyphSpanner::aliases`] of each.
  Spanned(&'a [T], &'a str, Vec<Option<Cid>>),
}

impl<T> GlyphSpan<'_, T>
where
  T: Glyph,
{
  pub(crate) fn glyphs(&self) -> &[T] {
    match self {
      GlyphSpan::Unspanned(glyphs) => glyphs,
      GlyphSpan::Spanned(glyphs, ..) => glyphs,
    }
  }

  pub(crate) fn actual_text(&self) -> Option<&str> {
    match self {
      GlyphSpan::Unspanned(_) => None,
      GlyphSpan::Spanned(_, text, _) => Some(text),
    }
  }

  /// The CID each glyph shows under in place of its own, or nothing when all show under
  /// their own.
  pub(crate) fn aliases(&self) -> &[Option<Cid>] {
    match self {
      GlyphSpan::Unspanned(_) => &[],
      GlyphSpan::Spanned(.., aliases) => aliases,
    }
  }
}

/// In PDF, correspondences between glyphs and Unicode codepoints are expressed
/// via a CMAP. In a CMAP, you can assign a sequence of Unicode codepoints to each
/// glyph. There are two issues with this approach:
/// - How to deal with the fact that the same glyph might be assigned two different codepoints
///   in different contexts (i.e. space and NZWJ).
/// - How to deal with complex shaping scenarios, where there is not a one-to-one or
///   one-to-many correspondence between glyphs and codepoints, but instead a many-to-one
///   or many-to-many mapping.
///
/// The answer to this is the `ActualText` feature of PDF, which allows to define some custom
/// actual text for a number of glyphs, which overrides anything else. Unfortunately, this
/// is seemingly only supported in Acrobat and Chrome, but it's the only proper way of addressing
/// this issue.
///
/// This is the task of the `TextSpanner`. Given a sequence of glyphs, it segments the
/// sequence into subruns of glyphs that either do need to be wrapped in an actual text
/// attribute, or not.
pub(crate) struct GlyphSpanner<'a, T>
where
  T: Glyph,
{
  slice: &'a [T],
  context_color: rgb::Color,
  reversed: bool,
  forbid_invalid_codepoints: bool,
  font_container: Rc<RefCell<FontContainer>>,
  text: &'a str,
  /// The [`cluster_unicode`] of the whole run.
  unicode: Vec<Option<String>>,
  /// The CIDs of [`cluster_aliases`], one per glyph of the run.
  aliases: Vec<Option<Cid>>,
  /// How many glyphs of the run earlier fragments took.
  offset: usize,
}

impl<'a, T> GlyphSpanner<'a, T>
where
  T: Glyph,
{
  pub(crate) fn new(
    slice: &'a [T],
    text: &'a str,
    reversed: bool,
    forbid_invalid_codepoints: bool,
    context_color: rgb::Color,
    font_container: Rc<RefCell<FontContainer>>,
  ) -> Self {
    let (unicode, reordered) =
      cluster_unicode(slice, text, font_container.borrow().cid_font().font());
    let aliases = cluster_aliases(
      slice,
      &unicode,
      &reordered,
      &mut font_container.borrow_mut(),
    );

    Self {
      slice,
      context_color,
      reversed,
      forbid_invalid_codepoints,
      text,
      font_container,
      unicode,
      aliases,
      offset: 0,
    }
  }
}

impl<'a, T> Iterator for GlyphSpanner<'a, T>
where
  T: Glyph,
{
  type Item = GlyphSpan<'a, T>;

  #[inline]
  fn next(&mut self) -> Option<Self::Item> {
    fn func<U>(
      g: &U,
      context_color: rgb::Color,
      previous_range: Option<&Range<usize>>,
      unicode: Option<&str>,
      forbid_invalid_codepoints: bool,
      font_container: &mut FontContainer,
      text: &str,
    ) -> (Range<usize>, bool)
    where
      U: Glyph,
    {
      let range = g.text_range();
      let (slot, pdf_glyph) =
        font_container.add_glyph_slot(ColoredGlyph::new(g.glyph_id(), context_color));
      let Some(pdf_font) = font_container.get_slot_mut(slot) else {
        return (range, false);
      };
      let text = unicode.unwrap_or(text.get(range.clone()).unwrap_or_default());
      let codepoints = pdf_font.get_codepoints(pdf_glyph);
      // Check if the glyph has already been assigned codepoints that don't match the
      // one we are seeing right now.
      let incompatible_codepoint = codepoints.is_some_and(|c| c != text);

      // Only set the codepoint if there isn't a previous, different mapping.
      //
      // A glyph with its own share of the cluster's characters always takes it, so a viewer
      // that ignores `ActualText` reads each of them once: `S` and U+0301 for `Ś`. Any other
      // glyph of a cluster would repeat the whole cluster's text, so only the first one takes
      // it, unless the export (PDF/UA, for example) requires every glyph to map to Unicode,
      // at the cost of that repetition.
      if !incompatible_codepoint
        && (previous_range != Some(&range) || forbid_invalid_codepoints || unicode.is_some())
        && codepoints != Some(text)
      {
        pdf_font.set_codepoints(pdf_glyph, text.to_string(), g.location());
      }

      (range, incompatible_codepoint)
    }

    let first_glyph = self.slice.first()?;
    let mut font_container = self.font_container.borrow_mut();
    let mut use_span = None;
    let mut count = 1;
    let aliases = self.aliases.get(self.offset..).unwrap_or_default();
    let aliased = |index: usize| aliases.get(index).is_some_and(Option::is_some);

    let unicode = if self.unicode.is_empty() {
      &[][..]
    } else {
      &self.unicode[self.offset..]
    };

    // Get the range of the first glyph, as well as whether it's
    // incompatible.
    // An aliased glyph has its text already, and its own CID stays untouched.
    let (first_range, first_incompatible) = if aliased(0) {
      (first_glyph.text_range(), false)
    } else {
      func(
        first_glyph,
        self.context_color,
        None,
        unicode.first().and_then(Option::as_deref),
        self.forbid_invalid_codepoints,
        &mut font_container,
        self.text,
      )
    };

    let mut prev_range = first_range.clone();

    for (index, next) in self.slice.iter().enumerate().skip(1) {
      let (next_range, next_incompatible) = if aliased(index) {
        (next.text_range(), false)
      } else {
        func(
          next,
          self.context_color,
          Some(&prev_range),
          unicode.get(index).and_then(Option::as_deref),
          self.forbid_invalid_codepoints,
          &mut font_container,
          self.text,
        )
      };

      match use_span {
        // In this case, we just started and we are looking at the first two glyphs.
        // This decides whether the current run will be spanned, or not.
        None => {
          if prev_range == next_range {
            // The two glyphs are in the same range, so we definitely want this run
            // to be spanned, and also want to include both glyphs in that run.
            use_span = Some(true);
          } else {
            // Else, whether we use a span depends on whether the first glyph
            // is incompatible.
            use_span = Some(first_incompatible);

            // If either the first glyph or the second glyph are incompatible, they
            // need to be in separate runs, since they are not part of the same cluster.
            if first_incompatible || next_incompatible {
              break;
            }

            // If none are incompatible, then `use_span` is false, and we can also
            // include the next glyph in that unspanned run.
          }
        }
        // We are currently building a spanned range, and all glyphs
        // are part of the same cluster.
        Some(true) => {
          // If the next glyph is not part of the same cluster, terminate the current
          // span and don't include the next one.
          if prev_range != next_range {
            break;
          }
        }
        // We are currently building an unspanned range, meaning the
        // glyphs are not part of the same cluster.
        Some(false) => {
          // If the previous and next glyph are part of the same range this means
          // that they are part of the same cluster. This means that the previous
          // AND the next glyph should be part of the upcoming spanned range, not
          // the current one. To exclude the next glyph, we need to do
          // `count -= 1` before terminating.
          if prev_range == next_range {
            count -= 1;
            break;
          }

          // If the next one is incompatible, terminate the
          // current run, since the next one needs to be spanned.
          if next_incompatible {
            break;
          }
        }
      }

      prev_range = next_range;
      count += 1;

      // PDF 1.7 § 14.8.2.3.3 says that `/ReversedChars` show strings shall not contain
      // interior space glyphs. Thus, we check whether we have a glyph that is not the first
      // one and which has a space as its text mapping, and if so, stop after it. That a space
      // is in the same cluster as another codepoint should be exceedingly rare, so we do a
      // literal comparison against `" "` instead of a containment check and prefer to
      // continue otherwise.
      if self.reversed && count > 1 && &self.text[prev_range.clone()] == " " {
        break;
      }
    }

    // If we only had one glyph to begin with (and never entered the for loop), then
    // it should be spanned if its codepoint is incompatible.
    if count == 1 {
      use_span = Some(first_incompatible);
    }

    let (head, tail) = self.slice.split_at(count);
    let aliases = self
      .aliases
      .get(self.offset..self.offset + count)
      .unwrap_or_default();
    self.slice = tail;
    self.offset += count;

    let fragment = match use_span.unwrap_or(false) {
      true => GlyphSpan::Spanned(head, &self.text[first_range], aliases.to_vec()),
      false => GlyphSpan::Unspanned(head),
    };

    Some(fragment)
  }
}

/// What each glyph of a multi-glyph cluster maps to in ToUnicode, so a viewer that ignores
/// `/ActualText` reads each of the cluster's characters once, in order.
///
/// A glyph takes its own `cmap` codepoint, as Skia's PDF backend writes it. The glyphs without
/// one split what those leave of the cluster's decomposed text evenly, in glyph order.
/// `None` leaves a glyph to the cluster's whole text: one outside a cluster, or one the leftover
/// characters run out before.
///
/// Where that does not read as the cluster's text, the shaper reordered it, as it does a
/// Devanagari pre-base matra. Such a cluster's text is split over its glyphs as they are shown,
/// whichever draws which character, and the second return value marks them.
fn cluster_unicode(
  glyphs: &[impl Glyph],
  text: &str,
  font: &Font,
) -> (Vec<Option<String>>, Vec<bool>) {
  if !glyphs
    .windows(2)
    .any(|pair| pair[0].text_range() == pair[1].text_range())
  {
    return (Vec::new(), Vec::new());
  }

  let nfd = DecomposingNormalizerBorrowed::new_nfd();
  let mut unicode = vec![None; glyphs.len()];
  let mut reordered = Vec::new();
  let mut start = 0;

  while let Some(first) = glyphs.get(start) {
    let range = first.text_range();
    let end = start
      + glyphs[start..]
        .iter()
        .take_while(|glyph| glyph.text_range() == range)
        .count();

    if end - start > 1 {
      let cluster = &text[range];
      let mut rest = nfd.normalize(cluster).chars().collect::<Vec<_>>();
      let mut uncovered = Vec::new();

      for (index, glyph) in (start..end).zip(&glyphs[start..end]) {
        let Some(character) = font.codepoint(glyph.glyph_id()) else {
          uncovered.push(index);
          continue;
        };

        for decomposed in nfd.normalize(character.encode_utf8(&mut [0; 4])).chars() {
          if let Some(at) = rest.iter().position(|&left| left == decomposed) {
            rest.remove(at);
          }
        }

        unicode[index] = Some(character.to_string());
      }

      for (share, &index) in uncovered.iter().enumerate() {
        let from = share * rest.len() / uncovered.len();
        let to = (share + 1) * rest.len() / uncovered.len();

        if from < to {
          unicode[index] = Some(rest[from..to].iter().collect());
        }
      }

      let shown = &unicode[start..end];
      let read = shown
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<String>();
      // A glyph left to the whole cluster's text reads it a second time.
      let reads_as_cluster =
        shown.iter().all(Option::is_some) && nfd.normalize(&read) == nfd.normalize(cluster);

      // A right-to-left cluster shows its glyphs backwards, which a viewer undoes itself.
      if !reads_as_cluster && !cluster.chars().any(is_right_to_left) {
        split_over(cluster, &mut unicode[start..end]);
        reordered.resize(glyphs.len(), false);
        reordered[start..end].fill(true);
      }
    }

    start = end;
  }

  (unicode, reordered)
}

/// Gives each of `glyphs` its share of `text`, so that in order they read as `text`. With more
/// glyphs than characters the text is taken decomposed, as for a vowel sign drawn on both sides
/// of its base, and a glyph still left without one reads as a word joiner: ToUnicode has no
/// empty entry.
fn split_over(text: &str, glyphs: &mut [Option<String>]) {
  let mut characters = text.chars().collect::<Vec<_>>();

  if characters.len() < glyphs.len() {
    characters = DecomposingNormalizerBorrowed::new_nfd()
      .normalize(text)
      .chars()
      .collect();
  }

  let shares = characters.len().min(glyphs.len());

  for (index, unicode) in glyphs.iter_mut().enumerate() {
    *unicode = Some(if index < shares {
      let from = index * characters.len() / shares;
      let to = (index + 1) * characters.len() / shares;

      characters[from..to].iter().collect()
    } else {
      "\u{2060}".to_string()
    });
  }
}

/// Whether `character` belongs to a script written from right to left.
fn is_right_to_left(character: char) -> bool {
  matches!(character, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}' | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}')
}

/// The CID each glyph of a reordered cluster shows under, where its share of the cluster's text
/// is not what the glyph's own CID reads as. Empty when no cluster was reordered.
fn cluster_aliases(
  glyphs: &[impl Glyph],
  unicode: &[Option<String>],
  reordered: &[bool],
  font_container: &mut FontContainer,
) -> Vec<Option<Cid>> {
  glyphs
    .iter()
    .zip(unicode)
    .zip(reordered)
    .map(|((glyph, text), &reordered)| {
      let text = text.as_deref().filter(|_| reordered)?;

      font_container.alias(glyph.glyph_id(), text, glyph.location())
    })
    .collect()
}

pub(crate) struct GlyphGroup<'a, T>
where
  T: Glyph,
{
  pub(crate) font_slot: FontSlot,
  pub(crate) glyphs: &'a [T],
  /// The [`GlyphSpan::aliases`] of these glyphs.
  pub(crate) aliases: &'a [Option<Cid>],
  // This will be stored in normalized form (i.e. at a font size of 1).
  pub(crate) y_offset: f32,
  // This will be stored in normalized form (i.e. at a font size of 1).
  pub(crate) y_advance: f32,
}

impl<'a, T> GlyphGroup<'a, T>
where
  T: Glyph,
{
  pub fn from_props(glyphs: &'a [T], aliases: &'a [Option<Cid>], props: GlyphProps) -> Self {
    GlyphGroup {
      aliases,
      font_slot: props.font_slot,
      glyphs,
      y_offset: props.y_offset,
      y_advance: props.y_advance,
    }
  }
}

// The GlyphGrouper further segments glyph runs (that already have been segmented
// by `TextSpanner` into subruns that can be encoded as one consecutive run in PDF.
// This is necessary because:
// - The user provides a font for the whole glyph run, but in PDF, the font might
// have to be switched if the glyph maps to a different Type3 font.
// - The glyph contains a y_offset/y_advance, which cannot be expressed as an adjustment
// and requires us to start a new run with a transformation matrix that takes this
// adjustment into account.
pub(crate) struct GlyphGrouper<'a, T>
where
  T: Glyph,
{
  font_container: Rc<RefCell<FontContainer>>,
  context_color: rgb::Color,
  slice: &'a [T],
  aliases: &'a [Option<Cid>],
}

impl<'a, T> GlyphGrouper<'a, T>
where
  T: Glyph,
{
  pub fn new(
    font_container: Rc<RefCell<FontContainer>>,
    context_color: rgb::Color,
    slice: &'a [T],
    aliases: &'a [Option<Cid>],
  ) -> Self {
    Self {
      font_container,
      context_color,
      slice,
      aliases,
    }
  }
}

impl<'a, T> Iterator for GlyphGrouper<'a, T>
where
  T: Glyph,
{
  type Item = GlyphGroup<'a, T>;

  #[inline]
  fn next(&mut self) -> Option<Self::Item> {
    // Guarantees: All glyphs in `head` have the font slot that is given in
    // `props`, the same size and the same y offset.
    let (head, tail, props) = {
      let mut iter = self.slice.iter();
      let first_glyph = iter.next()?;
      let mut font_container = self.font_container.borrow_mut();
      let mut count = 1;

      let aliased = |index: usize| self.aliases.get(index).is_some_and(Option::is_some);
      let first = get_glyph_props(
        first_glyph,
        aliased(0),
        self.context_color,
        &mut font_container,
      );

      if !font_container.has_type3() && first.font_slot == FontSlot::Cid && first.y_advance == 0.0 {
        for (index, next) in iter.enumerate() {
          let y_offset = next.y_offset(1.0);
          let y_advance = next.y_advance(1.0);
          if first.y_offset != y_offset || y_advance != 0.0 {
            break;
          }
          if !aliased(index + 1) && !font_container.is_cached_cid(next.glyph_id()) {
            let temp_slot = font_container
              .add_glyph_slot(ColoredGlyph::new(next.glyph_id(), self.context_color))
              .0;
            if temp_slot != FontSlot::Cid {
              break;
            }
          }
          count += 1;
        }
      } else {
        for (index, next) in iter.enumerate() {
          let temp_glyph = get_glyph_props(
            next,
            aliased(index + 1),
            self.context_color,
            &mut font_container,
          );

          // If either of those is different, we need to start a new subrun.
          if first.font_slot != temp_glyph.font_slot
            || first.y_offset != temp_glyph.y_offset
            || first.y_advance != 0.0
            || temp_glyph.y_advance != 0.0
          {
            break;
          }

          count += 1;
        }
      }

      let (head, tail) = self.slice.split_at(count);
      (head, tail, first)
    };

    self.slice = tail;

    let (aliases, rest) = self.aliases.split_at(head.len().min(self.aliases.len()));
    self.aliases = rest;

    let glyph_group = GlyphGroup::from_props(head, aliases, props);

    Some(glyph_group)
  }
}

#[derive(Clone, Copy)]
pub(crate) struct GlyphProps {
  font_slot: FontSlot,
  y_offset: f32,
  y_advance: f32,
}

#[inline]
fn get_glyph_props<U>(
  g: &U,
  aliased: bool,
  context_color: rgb::Color,
  font_container: &mut FontContainer,
) -> GlyphProps
where
  U: Glyph,
{
  // The text spanner already added every glyph, so this only looks the glyph up. An alias is
  // in the CID font, and adding its glyph here would subset a CID that reads as nothing.
  let font_slot = if aliased {
    FontSlot::Cid
  } else {
    font_container
      .add_glyph_slot(ColoredGlyph::new(g.glyph_id(), context_color))
      .0
  };

  GlyphProps {
    font_slot,
    y_offset: g.y_offset(1.0),
    y_advance: g.y_advance(1.0),
  }
}

pub fn use_text_spanner(
  glyphs: &[impl Glyph],
  text: &str,
  context_color: rgb::Color,
  font_container: &mut FontContainer,
) -> bool {
  if glyphs.is_empty() {
    return false;
  }

  let mut do_text_span = false;
  // We _might_ need to group glyphs either if they are mapped to different PDF fonts (which
  // can only happen for Type3 fonts, not CID fonts), or if a glyph has a different y/x offset.
  // Note that it's of course possible that we always use the same Type3 font, but we need to
  // be conservative here.

  let mut check_single = |glyph, do_text_span: &mut bool| {
    // As soon as we know that the glyph run requires a text span, we do not insert any codepoints
    // anymore, because otherwise we might unnecessarily pollute the cmap with entries that
    // wouldn't be necessary. The text spanner will then iterate over the all glyphs again
    // and thus take care of inserting cmap entries for any remaining glyphs we ignore now.
    // The only reason we keep going and don't early abort is in order to fully
    // check the `do_glyph_grouping` property.
    if !*do_text_span {
      check_text_span_prop(glyph, text, context_color, font_container, do_text_span);
    }
  };

  for glyphs in glyphs.windows(2) {
    let prev = &glyphs[0];
    let next = &glyphs[1];

    // If two glyphs are part of the same cluster, we definitely need a text span.
    if prev.text_range() == next.text_range() {
      return true;
    }

    check_single(prev, &mut do_text_span);
    if do_text_span {
      return true;
    }
  }

  // Since windows checks groups of two, we need to manually check the last glyph
  if let Some(last) = glyphs.last() {
    check_single(last, &mut do_text_span);
  }

  do_text_span
}

fn check_text_span_prop(
  glyph: &impl Glyph,
  text: &str,
  context_color: rgb::Color,
  font_container: &mut FontContainer,
  do_text_span: &mut bool,
) {
  let (slot, pdf_glyph) =
    font_container.add_glyph_slot(ColoredGlyph::new(glyph.glyph_id(), context_color));
  let Some(pdf_font) = font_container.get_slot_mut(slot) else {
    return;
  };

  let text = text.get(glyph.text_range()).unwrap_or_default();
  let codepoints = pdf_font.get_codepoints(pdf_glyph);

  if codepoints.is_some_and(|t| t != text) {
    // If there already exists an entry, then the codepoints are invalid, and we will have to
    // use a text span.
    *do_text_span = true;
  } else if codepoints.is_none() {
    pdf_font.set_codepoints(pdf_glyph, text.to_string(), glyph.location());
  }
}

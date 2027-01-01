//! Blink's [`HarfBuzzShaper`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/platform/fonts/shaping/harfbuzz_shaper.cc).

use std::{borrow::Cow, cell::RefMut, collections::VecDeque, ops::Range, rc::Rc};

use harfrust::{
  Advances, Buffer, Direction as HbDirection, Feature, FontFuncs, GlyphExtents, GlyphId, GlyphInfo,
  Language, ShapeOptions, ShaperFont, shape,
};
use icu_properties::{PropertyNamesShort, props::Script};
use skrifa::MetadataProvider;

use super::{
  case_mapping_harfbuzz_buffer_filler::{CaseMapIntend, CaseMappedTexts},
  run_segmenter::{RunSegmenter, RunSegmenterRange},
  shape_result::ShapeResult,
};
use crate::{
  fonts::{
    font::Font,
    font_fallback_iterator::{FontFallbackIterator, HintCharList},
    font_fallback_priority::FontFallbackPriority,
    open_type_caps_support::OpenTypeCapsSupport,
    simple_font_data::SimpleFontData,
    small_caps_iterator::{SmallCapsBehavior, SmallCapsIterator},
  },
  style::{Direction as TextDirection, FontFeature, FontVariantCaps},
  text::{
    character::{
      IDEOGRAPHIC_SPACE, VARIATION_SELECTOR_15, VARIATION_SELECTOR_16, is_8bit,
      is_common_or_inherited_script, is_separator,
    },
    variation_sequence::{is_unicode_variation_selector, is_variation_sequence},
  },
};

/// Blink's `ShouldSubpixelPosition`.
const SHOULD_SUBPIXEL_POSITION: bool = true;

/// Blink's `ReshapeQueueItemAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReshapeQueueItemAction {
  NextFont,
  Range,
  /// Restart the font fallback, ignoring variation selectors.
  Reset,
}

/// Blink's `ReshapeQueueItem`.
#[derive(Debug, Clone, Copy)]
struct ReshapeQueueItem {
  action: ReshapeQueueItemAction,
  start_index: usize,
  num_characters: usize,
}

impl ReshapeQueueItem {
  const NEXT_FONT: Self = Self {
    action: ReshapeQueueItemAction::NextFont,
    start_index: 0,
    num_characters: 0,
  };
  const RESET: Self = Self {
    action: ReshapeQueueItemAction::Reset,
    start_index: 0,
    num_characters: 0,
  };

  fn range(start_index: usize, num_characters: usize) -> Self {
    Self {
      action: ReshapeQueueItemAction::Range,
      start_index,
      num_characters,
    }
  }
}

/// Blink's `RangeContext`.
struct RangeContext<'a> {
  font: &'a Font,
  text_direction: TextDirection,
  start: usize,
  end: usize,
  buffer: RefMut<'a, Buffer>,
  reshape_queue: VecDeque<ReshapeQueueItem>,
  case_mapped: CaseMappedTexts,
}

impl<'a> RangeContext<'a> {
  fn new(font: &'a Font, text_direction: TextDirection, start: usize, end: usize) -> Self {
    debug_assert!(end >= start);

    Self {
      font,
      text_direction,
      start,
      end,
      buffer: font.fallback_list.shape_cache.buffer.borrow_mut(),
      reshape_queue: VecDeque::new(),
      case_mapped: CaseMappedTexts::default(),
    }
  }

  /// End of the part of `item` this range shapes.
  fn shape_end(&self, item: &ReshapeQueueItem) -> usize {
    self.end.min(item.start_index + item.num_characters)
  }

  /// Blink's `HarfBuzzDirection` for horizontal text.
  fn harfbuzz_direction(&self) -> HbDirection {
    match self.text_direction {
      TextDirection::Ltr => HbDirection::LeftToRight,
      TextDirection::Rtl => HbDirection::RightToLeft,
    }
  }
}

/// Blink's `FallbackFontStage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FallbackFontStage {
  Intermediate,
  Last,
  /// A variation sequence some font lacked waits for a later font that has it.
  IntermediateWithVS,
  LastWithVS,
  /// The second pass, through every font again, ignoring variation selectors.
  IntermediateIgnoreVS,
  LastIgnoreVS,
}

impl FallbackFontStage {
  /// Blink's `IsLastFontToShape`.
  fn is_last_font_to_shape(self) -> bool {
    matches!(self, Self::Last | Self::LastIgnoreVS)
  }

  /// Blink's `StageNeedsQueueReset`.
  fn needs_queue_reset(self) -> bool {
    self == Self::LastWithVS
  }

  /// Blink's `ChangeStageToLast`.
  fn change_stage_to_last(self) -> Self {
    match self {
      Self::Intermediate => Self::Last,
      Self::IntermediateWithVS => Self::LastWithVS,
      Self::IntermediateIgnoreVS => Self::LastIgnoreVS,
      stage => stage,
    }
  }

  /// Blink's `ChangeStageToVS`.
  fn change_stage_to_vs(self) -> Self {
    match self {
      Self::Intermediate => Self::IntermediateWithVS,
      Self::Last => Self::LastWithVS,
      stage => stage,
    }
  }
}

/// Blink's `ICUScriptToHBScript`.
fn icu_script_to_hb_script(script: Script) -> harfrust::Script {
  PropertyNamesShort::<Script>::new()
    .get(script)
    .and_then(|name| {
      let tag: [u8; 4] = name.as_bytes().try_into().ok()?;

      harfrust::Script::from_iso15924_tag(harfrust::Tag::new(&tag))
    })
    .unwrap_or(harfrust::Script::UNKNOWN)
}

/// Blink's `RoundHarfBuzzPosition`.
fn round_harfbuzz_position(value: &mut i32) {
  if *value & 0xFFFF != 0 {
    *value = ((*value as f32 / 65536.0).round() as i32) << 16;
  }
}

/// Blink's `ShapeRange`.
fn shape_range(
  buffer: &mut Buffer,
  font_features: &[Feature],
  current_font: &SimpleFontData,
  current_run_script: Script,
  direction: HbDirection,
  language: Option<&Language>,
) -> Option<()> {
  // Text without marks asks for no outline, and only a face with a `unicode-range` hides glyphs.
  let needs_funcs = !current_font.face.range().is_entire_range()
    || buffer.glyph_infos().iter().any(|info| info.glyph_id > 0x7F);
  let shaper_font = ShaperFont::new(current_font.shaping_font()?)
    .with_font_funcs(needs_funcs.then_some(current_font as &dyn FontFuncs));
  let script = icu_script_to_hb_script(current_run_script);
  let plan = current_font.shape_plan(direction, script, language, font_features)?;

  buffer.set_language(language.cloned());
  buffer.set_script(Some(script));
  buffer.set_direction(direction);
  shape(
    &shaper_font,
    buffer,
    ShapeOptions::new()
      .plan(Some(&plan))
      .features(font_features)
      .point_size(Some(current_font.specified_size)),
  )
  .ok()?;

  // Approximate: Blink's HarfBuzz scales Skia's advances; see #2001.
  let scale = f64::from(current_font.size) * 65536.0 / f64::from(current_font.units_per_em);
  let to_harfbuzz_position = |units: i32| (f64::from(units) * scale).round() as i32;
  for position in buffer.glyph_positions_mut() {
    position.x_advance = to_harfbuzz_position(position.x_advance);
    position.y_advance = to_harfbuzz_position(position.y_advance);
    position.x_offset = to_harfbuzz_position(position.x_offset);
    position.y_offset = to_harfbuzz_position(position.y_offset);

    if !SHOULD_SUBPIXEL_POSITION {
      round_harfbuzz_position(&mut position.x_offset);
      round_harfbuzz_position(&mut position.y_offset);
      round_harfbuzz_position(&mut position.x_advance);
      round_harfbuzz_position(&mut position.y_advance);
    }
  }

  Some(())
}

/// Blink's `QueueCharacters`.
fn queue_characters(
  reshape_queue: &mut VecDeque<ReshapeQueueItem>,
  font_cycle_queued: &mut bool,
  characters: Range<usize>,
  font_stage: FallbackFontStage,
) {
  if !*font_cycle_queued {
    reshape_queue.push_back(if font_stage.needs_queue_reset() {
      ReshapeQueueItem::RESET
    } else {
      ReshapeQueueItem::NEXT_FONT
    });
    *font_cycle_queued = true;
  }

  debug_assert!(!characters.is_empty());

  reshape_queue.push_back(ReshapeQueueItem::range(characters.start, characters.len()));
}

/// Blink's `HarfBuzzFace` callbacks.
impl FontFuncs for SimpleFontData {
  fn nominal_glyph(&self, font: &ShaperFont, codepoint: u32) -> Option<GlyphId> {
    let glyph = |codepoint| {
      self
        .covers(codepoint)
        .then(|| font.default_nominal_glyph(codepoint))
        .flatten()
    };

    // Fonts leave these out, and a browser finds a blank glyph for them in a system font.
    glyph(codepoint).or_else(|| {
      char::from_u32(codepoint)
        .filter(|&character| is_separator(character))
        .and_then(|_| glyph(u32::from(' ')))
    })
  }

  fn variation_glyph(&self, font: &ShaperFont, codepoint: u32, selector: u32) -> Option<GlyphId> {
    self
      .covers(codepoint)
      .then(|| font.default_variation_glyph(codepoint, selector))
      .flatten()
  }

  /// Blink's `HarfBuzzGetGlyphExtents`, rounded by HarfBuzz's `round_glyph_extents`.
  fn glyph_extents(&self, _font: &ShaperFont, glyph: GlyphId) -> Option<GlyphExtents> {
    let bounds = self.outline_bounds(glyph)?;
    let (left, top) = (bounds.left.floor(), bounds.bottom.ceil());

    Some(GlyphExtents {
      x_bearing: left as i32,
      y_bearing: top as i32,
      width: (bounds.right.ceil() - left) as i32,
      height: (bounds.top.floor() - top) as i32,
    })
  }

  /// The font's own advances, batched as they are without callbacks.
  fn glyph_h_advances(&self, font: &ShaperFont, advances: Advances<'_>) {
    font.default_glyph_h_advances(advances);
  }
}

/// Blink's `HarfBuzzGetGlyph` answering `kUnmatchedVSGlyphId` for `text`'s variation sequence.
/// Approximate: checked after shaping, as harfrust has no glyph callback.
fn is_unmatched_variation_sequence(font: &SimpleFontData, text: &str) -> bool {
  let mut characters = text.chars();
  let (Some(character), Some(selector)) = (characters.next(), characters.next()) else {
    return false;
  };

  if !is_unicode_variation_selector(selector) || !is_variation_sequence(character, selector) {
    return false;
  }

  let Some(font_ref) = font.font_ref() else {
    return false;
  };
  let charmap = font_ref.charmap();

  if charmap.map_variant(character, selector).is_some() || !font.has_glyph(character) {
    return false;
  }

  // Only the base character's glyph: it is unmatched unless its color fits the presentation
  // asked for, as Blink judges by `TypefaceHasAnySupportedColorTable`.
  let is_color = font.typeface.is_color;

  match selector {
    VARIATION_SELECTOR_15 => is_color,
    VARIATION_SELECTOR_16 => !is_color,
    _ => true,
  }
}

/// Blink's `HarfBuzzShaper`, over text its caller owns.
pub(crate) struct HarfBuzzShaper<'t> {
  text: &'t str,
}

impl<'t> HarfBuzzShaper<'t> {
  pub(crate) fn new(text: &'t str) -> Self {
    Self { text }
  }

  /// Blink's `Shape`.
  pub(crate) fn shape(
    &self,
    font: &Font,
    direction: TextDirection,
    start: usize,
    end: usize,
  ) -> ShapeResult {
    assert!(end >= start);
    assert!(end <= self.text.len());

    let mut result = ShapeResult::new(start..end, direction);
    let mut range_data = RangeContext::new(font, direction, start, end);

    // Blink keeps text that fits Latin-1 in 8 bits, and shapes it as one Latin segment.
    if is_8bit(self.text) {
      let segment_range = RunSegmenterRange {
        start,
        end,
        script: Script::Latin,
        font_fallback_priority: FontFallbackPriority::Text,
      };

      self.shape_segment(&mut range_data, &segment_range, &mut result);
    } else {
      let mut run_segmenter = RunSegmenter::new(self.text);

      while let Some(segment_range) = run_segmenter.consume() {
        if start < segment_range.end && end > segment_range.start {
          self.shape_segment(&mut range_data, &segment_range, &mut result);
        }

        if segment_range.end >= end {
          break;
        }
      }
    }

    result
  }

  /// Blink's `Shape` of `start..end` in the runs `ranges`, which cover it in order.
  pub(crate) fn shape_segmented(
    &self,
    font: &Font,
    direction: TextDirection,
    start: usize,
    end: usize,
    ranges: &[RunSegmenterRange],
  ) -> ShapeResult {
    assert!(end >= start);
    assert!(end <= self.text.len());
    debug_assert_eq!(ranges.first().map(|range| range.start), Some(start));
    debug_assert_eq!(ranges.last().map(|range| range.end), Some(end));

    let mut result = ShapeResult::new(start..end, direction);
    let mut range_data = RangeContext::new(font, direction, start, end);

    for segmented_range in ranges {
      debug_assert!(segmented_range.start >= start && segmented_range.end <= end);

      self.shape_segment(&mut range_data, segmented_range, &mut result);
    }

    result
  }

  /// Blink's `Shape` of `start..end` within one run, `pre_segmented`.
  pub(crate) fn shape_pre_segmented(
    &self,
    font: &Font,
    direction: TextDirection,
    start: usize,
    end: usize,
    pre_segmented: &RunSegmenterRange,
  ) -> ShapeResult {
    assert!(end >= start);
    assert!(end <= self.text.len());
    debug_assert!(start >= pre_segmented.start && end <= pre_segmented.end);

    let mut result = ShapeResult::new(start..end, direction);
    let mut range_data = RangeContext::new(font, direction, start, end);

    self.shape_segment(&mut range_data, pre_segmented, &mut result);

    result
  }

  /// Blink's `Shape` of the whole text.
  pub(crate) fn shape_all(&self, font: &Font, direction: TextDirection) -> ShapeResult {
    self.shape(font, direction, 0, self.text.len())
  }

  /// Blink's `ShapeSegment`.
  fn shape_segment(
    &self,
    range_data: &mut RangeContext<'_>,
    segment: &RunSegmenterRange,
    result: &mut ShapeResult,
  ) {
    let font = range_data.font;
    let language = font.description.locale.as_ref();
    let shaping_language = font.description.shaping_language();
    let needs_caps_handling = font.description.variant_caps != FontVariantCaps::Normal;
    let mut fallback_iterator =
      FontFallbackIterator::new(&font.fallback_list, segment.font_fallback_priority);

    range_data
      .reshape_queue
      .push_back(ReshapeQueueItem::NEXT_FONT);
    range_data.reshape_queue.push_back(ReshapeQueueItem::range(
      segment.start,
      segment.end - segment.start,
    ));

    let mut font_cycle_queued = false;
    let mut fallback_chars_hint = HintCharList::new();
    let mut current_font = None;
    let mut fallback_stage = FallbackFontStage::Intermediate;
    let mut ignore_variation_selectors = false;

    while let Some(mut current_queue_item) = range_data.reshape_queue.pop_front() {
      if current_queue_item.action != ReshapeQueueItemAction::Range {
        if current_queue_item.action == ReshapeQueueItemAction::Reset {
          // The last font left variation sequences no font had; fonts that have their base
          // characters shape them on a second pass that ignores the selectors.
          debug_assert_eq!(fallback_stage, FallbackFontStage::LastWithVS);
          fallback_iterator.reset();
          fallback_stage = FallbackFontStage::IntermediateIgnoreVS;
          ignore_variation_selectors = true;
        }

        if !self.collect_fallback_hint_chars(
          &range_data.reshape_queue,
          fallback_iterator.needs_hint_list(),
          &mut fallback_chars_hint,
        ) {
          range_data.reshape_queue.clear();

          break;
        }

        current_font = fallback_iterator.next(&fallback_chars_hint);

        if current_font.is_none() && fallback_iterator.has_next() {
          range_data
            .reshape_queue
            .push_front(ReshapeQueueItem::NEXT_FONT);

          continue;
        }

        // Blink's last resort font always exists; takumi may have no font that parses at all.
        if current_font.is_none() {
          range_data.reshape_queue.clear();

          break;
        }

        font_cycle_queued = false;

        continue;
      }

      if !fallback_iterator.has_next() {
        fallback_stage = fallback_stage.change_stage_to_last();
      }

      let Some(font_data) = current_font else {
        continue;
      };
      let mut caps_support = OpenTypeCapsSupport::default();
      let mut small_caps_behavior = SmallCapsBehavior::SameCase;

      if needs_caps_handling && let Some(font_ref) = font_data.font_ref() {
        caps_support = OpenTypeCapsSupport::new(
          font_ref,
          font.description.variant_caps,
          font.description.font_synthesis_small_caps,
          icu_script_to_hb_script(segment.script),
        );

        if caps_support.needs_run_case_splitting() {
          small_caps_behavior = self
            .split_until_next_case_change(&mut range_data.reshape_queue, &mut current_queue_item);

          // The rest of a split may fall outside the range being shaped.
          if range_data.start >= current_queue_item.start_index + current_queue_item.num_characters
            || range_data.end <= current_queue_item.start_index
          {
            continue;
          }
        }
      }

      debug_assert!(current_queue_item.num_characters > 0);

      let shape_start = range_data.start.max(current_queue_item.start_index);
      let shape_end = range_data.shape_end(&current_queue_item);

      debug_assert!(shape_end > shape_start);

      let synthetic;
      let mut adjusted_font = font_data;
      let mut case_map_intend = CaseMapIntend::KeepSameCase;

      if needs_caps_handling {
        case_map_intend = caps_support.needs_case_change(small_caps_behavior);

        if caps_support.needs_synthetic_font(small_caps_behavior) {
          synthetic = font_data.small_caps_font_data(&font.description);
          adjusted_font = &synthetic;
        }
      }

      range_data.buffer.reset();

      case_map_intend.fill_buffer(
        &mut range_data.buffer,
        &mut range_data.case_mapped,
        language.map(Language::as_str),
        self.text,
        shape_start,
        shape_end,
      );

      // Blink's `CapsFeatureSettingsScopedOverlay`: the caps features go before the others.
      let mut caps_features = Vec::new();

      caps_support
        .font_feature_to_use(small_caps_behavior)
        .append_features(&mut caps_features);

      // Blink's `ResolveFontFeatureSettingsDescriptor`: the face's descriptor features the
      // property leaves unset, before the rest.
      let resolved_features = adjusted_font
        .face
        .descriptors
        .feature_settings
        .iter()
        .filter(|feature| !font.description.feature_setting_tags.contains(&feature.tag));
      let font_features: Cow<'_, [Feature]> =
        if caps_features.is_empty() && adjusted_font.face.descriptors.feature_settings.is_empty() {
          Cow::Borrowed(&font.description.features)
        } else {
          resolved_features
            .copied()
            .chain(caps_features.into_iter().map(FontFeature::into_harfrust))
            .chain(font.description.features.iter().copied())
            .collect()
        };

      let direction = range_data.harfbuzz_direction();

      let Some(()) = shape_range(
        &mut range_data.buffer,
        &font_features,
        adjusted_font,
        segment.script,
        direction,
        shaping_language.as_ref(),
      ) else {
        continue;
      };

      self.extract_shape_results(
        range_data,
        &mut font_cycle_queued,
        &current_queue_item,
        adjusted_font,
        segment.script,
        &mut fallback_stage,
        ignore_variation_selectors,
        result,
      );
    }
  }

  /// Blink's `SplitUntilNextCaseChange`: shortens `current_queue_item` to its first run of one
  /// case, queueing the rest, and returns that run's case.
  fn split_until_next_case_change(
    &self,
    queue: &mut VecDeque<ReshapeQueueItem>,
    current_queue_item: &mut ReshapeQueueItem,
  ) -> SmallCapsBehavior {
    let start = current_queue_item.start_index;
    let text = &self.text[start..start + current_queue_item.num_characters];
    let Some((num_characters_until_case_change, small_caps_behavior)) =
      SmallCapsIterator::new(text).consume()
    else {
      return SmallCapsBehavior::SameCase;
    };

    if num_characters_until_case_change > 0
      && num_characters_until_case_change < current_queue_item.num_characters
    {
      queue.push_front(ReshapeQueueItem::range(
        start + num_characters_until_case_change,
        current_queue_item.num_characters - num_characters_until_case_change,
      ));
      current_queue_item.num_characters = num_characters_until_case_change;
    }

    small_caps_behavior
  }

  /// Blink's `ExtractShapeResults`.
  #[allow(clippy::too_many_arguments)]
  fn extract_shape_results(
    &self,
    range_data: &mut RangeContext<'_>,
    font_cycle_queued: &mut bool,
    current_queue_item: &ReshapeQueueItem,
    current_font: &Rc<SimpleFontData>,
    current_run_script: Script,
    fallback_stage: &mut FallbackFontStage,
    ignore_variation_selectors: bool,
    shape_result: &mut ShapeResult,
  ) {
    let infos = range_data.buffer.glyph_infos();
    let positions = range_data.buffer.glyph_positions();
    let direction = range_data.text_direction;
    let space_glyph = u32::from(current_font.space_glyph);
    let shape_end = range_data.shape_end(current_queue_item);
    let script = icu_script_to_hb_script(current_run_script);
    let mut finish = |glyphs: Range<usize>, is_shaped: bool, stage: FallbackFontStage| {
      if is_shaped || stage.is_last_font_to_shape() {
        shape_result.insert_shaped(
          current_font,
          script,
          &infos[glyphs.clone()],
          &positions[glyphs],
        );

        return;
      }

      let (first, next) = match direction {
        TextDirection::Ltr => (glyphs.start, infos.get(glyphs.end)),
        TextDirection::Rtl => (glyphs.end - 1, infos[..glyphs.start].last()),
      };
      let end = next.map_or(shape_end, |info| info.cluster as usize);

      queue_characters(
        &mut range_data.reshape_queue,
        font_cycle_queued,
        infos[first].cluster as usize..end,
        stage,
      );
    };
    // The clusters since `start`, which all have glyphs in the font or all lack them.
    let mut start = 0;
    let mut was_shaped = None;
    let mut index = 0;

    for cluster in infos.chunk_by(|a, b| a.cluster == b.cluster) {
      let text = &self.text[cluster[0].cluster as usize..shape_end];
      let is_last_font = fallback_stage.is_last_font_to_shape();
      // Glyph 0 is `.notdef`:
      // https://docs.microsoft.com/en-us/typography/opentype/spec/recom#glyph-0-the-notdef-glyph
      let is_missing = |info: &GlyphInfo| {
        info.glyph_id == 0
          // HarfBuzz draws U+3000 with the space glyph (crbug.com/1193282, harfbuzz#2889).
          || (info.glyph_id == space_glyph
            && !is_last_font
            && text.starts_with(IDEOGRAPHIC_SPACE))
      };
      let mut is_shaped = !cluster.iter().any(is_missing);

      if !ignore_variation_selectors
        && !cluster.iter().all(is_missing)
        && is_unmatched_variation_sequence(current_font, text)
      {
        // Blink's `kUnmatchedVSGlyphId`: a later font may have the sequence.
        *fallback_stage = fallback_stage.change_stage_to_vs();
        is_shaped = false;
      }

      if let Some(was_shaped) = was_shaped.replace(is_shaped)
        && was_shaped != is_shaped
      {
        finish(start..index, was_shaped, *fallback_stage);
        start = index;
      }

      index += cluster.len();
    }

    if let Some(is_shaped) = was_shaped {
      finish(start..index, is_shaped, *fallback_stage);
    }
  }

  /// Blink's `CollectFallbackHintChars`.
  fn collect_fallback_hint_chars(
    &self,
    reshape_queue: &VecDeque<ReshapeQueueItem>,
    needs_hint_list: bool,
    hint: &mut HintCharList,
  ) -> bool {
    if reshape_queue.is_empty() {
      return false;
    }

    hint.clear();

    for item in reshape_queue {
      if item.action == ReshapeQueueItemAction::NextFont {
        break;
      }

      let range = &self.text[item.start_index..item.start_index + item.num_characters];

      for hint_char in range.chars() {
        hint.push(hint_char);

        if !needs_hint_list && !is_common_or_inherited_script(hint_char) {
          return true;
        }
      }
    }

    !hint.is_empty()
  }
}

#[cfg(test)]
mod tests {
  use std::fs::read;

  use super::*;
  use crate::{
    fonts::shaping::testing::{GEIST, NOTO_SANS_TC, TWEMOJI, font, geist, register},
    resources::font::{FontResource, Fonts},
    style::{FontSynthesic, FontVariantCaps},
  };

  const EB_GARAMOND_CAPS: &str = "../assets/fonts/eb-garamond/EBGaramondCaps.woff2";

  /// A 16px `family` font with `font-variant-caps: caps` and `font-synthesis-small-caps:
  /// synthesis`.
  fn caps_font(
    fonts: &Fonts,
    family: &str,
    caps: FontVariantCaps,
    synthesis: FontSynthesic,
  ) -> Font {
    let mut description = font(fonts, family).description;

    description.variant_caps = caps;
    description.font_synthesis_small_caps = synthesis;

    Font::new(fonts, description)
  }

  /// Each run's characters, font size, and glyphs.
  fn caps_runs(font: &Font, text: &str) -> Vec<(Range<usize>, f32, Vec<u16>)> {
    HarfBuzzShaper::new(text)
      .shape_all(font, TextDirection::Ltr)
      .test_runs()
      .into_iter()
      .map(|(range, glyphs, font, _)| (range, font.size, glyphs))
      .collect()
  }

  /// Whether each run of `text` draws from a color font, with no `.notdef` glyph.
  fn run_colors(font: &Font, text: &str) -> Vec<bool> {
    prefix_run_colors(font, text, text.len())
  }

  /// Whether each run shaping `text[..end]` takes a color font.
  fn prefix_run_colors(font: &Font, text: &str, end: usize) -> Vec<bool> {
    HarfBuzzShaper::new(text)
      .shape(font, TextDirection::Ltr, 0, end)
      .test_runs()
      .into_iter()
      .map(|(_, glyphs, font, _)| {
        assert!(!glyphs.contains(&0));
        font.typeface.is_color
      })
      .collect()
  }

  #[test]
  fn alternating_cases_are_case_mapped_once() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");

    let font = caps_font(
      &fonts,
      "Geist",
      FontVariantCaps::SmallCaps,
      FontSynthesic::Auto,
    );

    assert_eq!(caps_runs(&font, &"aB".repeat(16_384)).len(), 32_768);
  }

  #[test]
  fn emoji_presentation_takes_the_color_font_after_a_text_font() {
    let mut fonts = Fonts::default();

    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");
    register(&mut fonts, TWEMOJI, "Twemoji Mozilla");

    let text_first = font(&fonts, "Noto Sans TC, Twemoji Mozilla");
    let emoji_first = font(&fonts, "Twemoji Mozilla, Noto Sans TC");

    assert_eq!(run_colors(&text_first, "\u{203C}"), [false]);
    assert_eq!(run_colors(&text_first, "\u{203C}\u{FE0F}"), [true]);
    assert_eq!(run_colors(&emoji_first, "\u{203C}"), [true]);
    assert_eq!(run_colors(&emoji_first, "\u{203C}\u{FE0E}"), [false]);
  }

  #[test]
  fn a_selector_outside_the_shaped_range_keeps_the_first_font() {
    let mut fonts = Fonts::default();

    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");
    register(&mut fonts, TWEMOJI, "Twemoji Mozilla");

    let text_first = font(&fonts, "Noto Sans TC, Twemoji Mozilla");

    assert_eq!(
      prefix_run_colors(&text_first, "\u{203C}\u{FE0F}", '\u{203C}'.len_utf8()),
      [false]
    );
  }

  #[test]
  fn a_sequence_no_font_has_shapes_its_base_character() {
    let (_fonts, geist) = geist();

    assert_eq!(run_colors(&geist, "0\u{FE00}"), [false]);
  }

  #[test]
  fn synthesizes_small_caps() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");

    let plain = caps_runs(&font(&fonts, "Geist"), "AB");
    let small_caps = caps_font(
      &fonts,
      "Geist",
      FontVariantCaps::SmallCaps,
      FontSynthesic::Auto,
    );

    assert_eq!(
      caps_runs(&small_caps, "aB"),
      [
        (0..1, 11.0, vec![plain[0].2[0]]),
        (1..2, 16.0, vec![plain[0].2[1]])
      ]
    );
  }

  /// A letter whose uppercase is longer keeps all of it at its one character.
  #[test]
  fn synthesized_small_caps_keep_a_longer_uppercase() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");

    let small_caps = caps_font(
      &fonts,
      "Geist",
      FontVariantCaps::SmallCaps,
      FontSynthesic::Auto,
    );
    let runs = caps_runs(&small_caps, "\u{DF}");

    assert_eq!((&runs[0].0, runs[0].2.len()), (&(0..2), 2));
  }

  /// `font-synthesis-small-caps: none` leaves the text as it is.
  #[test]
  fn small_caps_without_synthesis() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");

    let plain = caps_runs(&font(&fonts, "Geist"), "aB");
    let small_caps = caps_font(
      &fonts,
      "Geist",
      FontVariantCaps::SmallCaps,
      FontSynthesic::None,
    );

    assert_eq!(caps_runs(&small_caps, "aB"), plain);
  }

  /// A font with `smcp` draws small capitals with it, at its size.
  #[test]
  fn small_caps_from_the_font() {
    let mut fonts = Fonts::default();

    register(&mut fonts, EB_GARAMOND_CAPS, "EB Garamond Caps");

    let plain = caps_runs(&font(&fonts, "EB Garamond Caps"), "a");
    let small_caps = caps_font(
      &fonts,
      "EB Garamond Caps",
      FontVariantCaps::SmallCaps,
      FontSynthesic::Auto,
    );
    let runs = caps_runs(&small_caps, "a");

    assert_eq!((runs.len(), runs[0].1), (1, 16.0));
    assert_ne!(runs[0].2, plain[0].2);
  }

  /// The family each run's font was registered under, as the font blob tells.
  fn run_fonts(result: &ShapeResult) -> Vec<crate::content_key::ContentKey> {
    result.run_fonts().map(|font| font.typeface.id).collect()
  }

  #[test]
  fn shape_latin_segment() {
    let (_fonts, font) = geist();
    let string = "Hello World!";
    let direction = TextDirection::Ltr;
    let shaper = HarfBuzzShaper::new(string);
    let combined = shaper.shape_all(&font, direction);
    let first = shaper.shape(&font, direction, 0, 6);
    let second = shaper.shape(&font, direction, 6, 11);
    let third = shaper.shape(&font, direction, 11, 12);

    assert_eq!(first.test_runs()[0].0, 0..6);
    assert_eq!(second.test_runs()[0].0, 6..11);
    assert_eq!(third.test_runs()[0].0, 11..12);

    let first_reference = HarfBuzzShaper::new(&string[0..6]).shape_all(&font, direction);
    let second_reference = HarfBuzzShaper::new(&string[6..11]).shape_all(&font, direction);
    let third_reference = HarfBuzzShaper::new(&string[11..12]).shape_all(&font, direction);

    assert!((first_reference.width() - first.width()).abs() <= 1.0);
    assert!((second_reference.width() - second.width()).abs() <= 1.0);
    assert!((third_reference.width() - third.width()).abs() <= 1.0);

    let total_width = first.width() + second.width() + third.width();

    assert!((combined.width() - total_width).abs() <= 1.0);
  }

  /// With no font, the text shapes to no runs.
  #[test]
  fn no_font() {
    let fonts = Fonts::default();
    let font = font(&fonts, "Geist");
    let result = HarfBuzzShaper::new("a").shape_all(&font, TextDirection::Ltr);

    assert_eq!(result.glyphs().len(), 0);
  }

  #[test]
  fn missing_glyph() {
    let (_fonts, font) = geist();

    for string in ["\u{FFF0}", "\u{FFF0}Hello", "\u{AD}"] {
      let result = HarfBuzzShaper::new(string).shape_all(&font, TextDirection::Ltr);

      assert_eq!(result.range.start, 0);
      assert_eq!(result.range.end, string.len());
    }
  }

  #[test]
  fn zero_width_space() {
    let (_fonts, font) = geist();
    let string = "\u{200B}\u{200B}\u{627}\u{631}\u{62F}\u{648}\u{200B}\u{200B}";

    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
      let result = HarfBuzzShaper::new(string).shape_all(&font, direction);

      assert_eq!(result.range.start, 0);
      assert_eq!(result.range.end, string.len());
    }
  }

  #[test]
  fn ideographic_space() {
    let mut fonts = Fonts::default();

    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");

    let font = font(&fonts, "Noto Sans TC");
    let result = HarfBuzzShaper::new("\u{3001}\u{3000}").shape_all(&font, TextDirection::Ltr);
    let mut fonts = run_fonts(&result);

    fonts.dedup();

    assert_eq!(fonts.len(), 1);
  }

  #[test]
  fn falls_back_to_the_next_family() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");
    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");

    let font = font(&fonts, "Geist, 'Noto Sans TC'");
    let geist = run_fonts(&HarfBuzzShaper::new("a").shape_all(&font, TextDirection::Ltr))[0];
    let result = HarfBuzzShaper::new("ab\u{203B}cd").shape_all(&font, TextDirection::Ltr);
    let ranges: Vec<_> = result.test_runs().into_iter().map(|run| run.0).collect();
    let fonts = run_fonts(&result);

    assert_eq!(ranges, [0..2, 2..5, 5..7]);
    assert_eq!(fonts[0], geist);
    assert_ne!(fonts[1], geist);
    assert_eq!(fonts[2], geist);
    assert_eq!(result.range.len(), "ab\u{203B}cd".len());
  }

  #[test]
  fn an_uncovered_character_keeps_the_fallback_of_the_others() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");
    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");

    let font = font(&fonts, "Geist");

    for text in [
      "\u{20C1}\u{203B}",
      "\u{20C1} \u{203B}",
      "\u{9FFF}\u{4F60}",
      "\u{203B}\u{20C1}\u{3012}",
    ] {
      let uncovered = HarfBuzzShaper::new(text)
        .shape_all(&font, TextDirection::Ltr)
        .glyphs()
        .filter(|glyph| glyph.glyph == 0)
        .count();

      assert_eq!(uncovered, 1, "{}", text.escape_unicode());
    }
  }

  #[test]
  fn a_line_separator_draws_as_a_space() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");

    let font = font(&fonts, "Geist");
    let glyphs = |text| {
      HarfBuzzShaper::new(text)
        .shape_all(&font, TextDirection::Ltr)
        .glyphs()
        .map(|glyph| glyph.glyph)
        .collect::<Vec<_>>()
    };

    for text in ["a\u{2028}b", "a\u{2029}b"] {
      assert_eq!(glyphs(text), glyphs("a b"), "{}", text.escape_unicode());
    }
  }

  #[test]
  fn a_long_run_of_unshaped_clusters_stays_within_the_stack() {
    let mut fonts = Fonts::default();

    register(&mut fonts, GEIST, "Geist");
    register(&mut fonts, NOTO_SANS_TC, "Noto Sans TC");

    // Each Han character has a font that the combining mark after it has not.
    let text: String = std::iter::once('\u{20C1}')
      .chain(('\u{4E00}'..='\u{9FA5}').flat_map(|base| [base, '\u{20F0}']))
      .collect();
    let result = HarfBuzzShaper::new(&text).shape_all(&font(&fonts, "Geist"), TextDirection::Ltr);

    assert_eq!(result.range.len(), text.len());
  }

  /// Without `GPOS` anchors, a mark is placed by the boxes of its outline and its base's.
  #[test]
  fn a_mark_without_anchors_clears_its_base() {
    let mut bytes = read("../assets/fonts/archivo/Archivo-VariableFont_wdth,wght.ttf").unwrap();
    let tag = bytes
      .windows(4)
      .position(|window| window == b"GPOS")
      .unwrap();

    bytes[tag..tag + 4].copy_from_slice(b"GPOX");

    let mut fonts = Fonts::default();

    fonts.register(FontResource::new(bytes)).unwrap();

    let shaped =
      HarfBuzzShaper::new("X\u{301}").shape_all(&font(&fonts, "Archivo"), TextDirection::Ltr);
    let offset = shaped.glyphs().nth(1).unwrap().offset;

    // Centered over the base, whose advance the mark starts after.
    assert!((offset.x + 6.976).abs() < 0.05, "{offset:?}");
    assert!((offset.y + 0.192).abs() < 0.05, "{offset:?}");
  }
}

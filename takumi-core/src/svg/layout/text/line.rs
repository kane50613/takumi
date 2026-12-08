//! The one line inline layout lays a `text` out to, after Blink's `LineBreaker` and
//! `InlineLayoutStateStack` for SVG text: never wrapped, split where characters are positioned,
//! reordered for bidi, and shifted by the baselines of its boxes.

use std::rc::Rc;

use super::{TextContent, attributes::SvgInlineNodeData};
use crate::{
  context::RenderContext,
  fonts::{
    font_baseline::FontBaseline,
    shaping::{shape_result::ShapeResult, shape_result_view::ShapeResultView},
  },
  layout::{
    inline::{inline_item::InlineItemType, inline_node_data::InlineNodeData},
    tree::RenderNode,
  },
  resources::font::PrimaryFontMetrics,
  style::{AlignmentBaseline, BaselineShift, DominantBaseline},
  text::bidi_paragraph::BidiParagraph,
};

/// The glyphs of an item that SVG text positions together, Blink's `InlineItemResult` of an SVG
/// `text` and the `FragmentItem` it becomes.
pub(super) struct TextFragment<'c> {
  /// The text's box, whose style and element it paints with.
  pub(super) node: &'c RenderNode,
  /// Where it starts in the text content, which orders fragments logically.
  pub(super) start: usize,
  /// How many addressable characters it holds.
  pub(super) characters: usize,
  pub(super) shape: ShapeResultView,
  pub(super) inline_size: f32,
  pub(super) inline_offset: f32,
  /// Where its top sits below the line's baseline.
  pub(super) block_offset: f32,
  pub(super) height: f32,
  /// The primary font's metrics, none without a font.
  pub(super) metrics: Option<PrimaryFontMetrics>,
  /// The baseline its position is of.
  pub(super) baseline: FontBaseline,
}

impl TextFragment<'_> {
  /// Blink's `FontMetrics::FixedAscent` of its baseline.
  pub(super) fn ascent(&self) -> f32 {
    self
      .metrics
      .map_or(0.0, |metrics| metrics.float_ascent(self.baseline))
  }

  /// How far its alphabetic baseline sits below its top, where its glyphs are drawn from.
  pub(super) fn glyph_ascent(&self) -> f32 {
    self.metrics.map_or(0.0, |metrics| metrics.ascent)
  }
}

/// Blink's `InlineBoxState` of an SVG text box: its font and baselines, and how far its baseline
/// moves its content.
struct BoxState {
  metrics: Option<PrimaryFontMetrics>,
  /// Blink's `ComputedStyle::GetFontBaseline`.
  baseline: FontBaseline,
  /// The baseline it aligns to its parent's by.
  alignment: FontBaseline,
  /// The baseline its text's top is measured from.
  text_baseline: FontBaseline,
  /// How far its content moves down, its ancestors' shifts included.
  shift: f32,
}

impl BoxState {
  /// Blink's `ResetStyle`, `ComputeTextMetrics`, and `ApplyBaselineShift` for SVG text.
  fn new(context: &RenderContext, parent: Option<&Self>, line_baseline: FontBaseline) -> Self {
    let style = &context.style;
    let metrics = context.primary_font_metrics(style, context.sizing.font_size);
    let dominant = style.svg_inherited_data.dominant_baseline;
    let baseline = match dominant {
      DominantBaseline::NoChange => {
        parent.map_or(FontBaseline::Alphabetic, |parent| parent.baseline)
      }
      baseline => baseline.font_baseline(),
    };
    let alignment = style
      .svg_data
      .alignment_baseline
      .font_baseline()
      .unwrap_or(baseline);
    let text_baseline = if dominant == DominantBaseline::Auto {
      line_baseline
    } else {
      baseline
    };
    let ascent = |metrics: Option<PrimaryFontMetrics>, baseline| {
      metrics.map_or(0.0, |metrics: PrimaryFontMetrics| {
        metrics.float_ascent(baseline)
      })
    };
    let height = metrics.map_or(0.0, PrimaryFontMetrics::float_height);
    let baseline_shift = match &style.svg_misc_data.baseline_shift {
      BaselineShift::Length(length) => -length.to_px(&context.sizing, context.sizing.font_size),
      BaselineShift::Sub => height / 2.0,
      BaselineShift::Super => -height / 2.0,
    };
    let alignment_shift = ascent(metrics, baseline)
      - ascent(metrics, alignment)
      - parent.map_or(0.0, |parent| {
        ascent(parent.metrics, parent.baseline) - ascent(parent.metrics, parent.alignment)
      });

    Self {
      metrics,
      baseline,
      alignment,
      text_baseline,
      shift: parent.map_or(0.0, |parent| parent.shift) + baseline_shift + alignment_shift,
    }
  }
}

impl<'c> TextFragment<'c> {
  /// The fragments of the line in visual order, each placed in the line.
  pub(super) fn lay_out(
    content: &'c TextContent,
    data: &InlineNodeData<'c>,
    svg: &SvgInlineNodeData,
  ) -> Vec<Self> {
    let root = BoxState::new(&content.root.context, None, FontBaseline::Alphabetic);
    let line_baseline = root.baseline;
    let mut boxes = vec![root];
    let mut fragments = Vec::new();
    let mut levels = Vec::new();
    let mut splitter = Splitter::new(svg);

    for item in &data.items {
      let Some(object) = item.layout_object else {
        continue;
      };

      match item.item_type {
        InlineItemType::OpenTag => {
          let state = BoxState::new(&object.node().context, boxes.last(), line_baseline);

          boxes.push(state);
        }
        InlineItemType::CloseTag => {
          boxes.pop();
        }
        InlineItemType::Text => {
          let (Some(shape), Some(state)) = (&item.shape_result, boxes.last()) else {
            continue;
          };
          let metrics = state.metrics;
          let block_offset =
            state.shift - metrics.map_or(0.0, |metrics| metrics.float_ascent(state.text_baseline));

          for (start, end, characters) in
            splitter.split(&data.text_content, item.start_offset(), shape)
          {
            let view = ShapeResultView::create_from_result_range(shape, start as u32, end as u32);

            levels.push(item.bidi_level());
            fragments.push(TextFragment {
              node: object.node(),
              start,
              characters,
              inline_size: view.width,
              shape: view,
              inline_offset: 0.0,
              block_offset,
              height: metrics.map_or(0.0, PrimaryFontMetrics::float_height),
              metrics,
              baseline: state.baseline,
            });
          }
        }
        _ => {}
      }
    }

    let mut fragments: Vec<Option<Self>> = fragments.into_iter().map(Some).collect();
    let mut line: Vec<Self> = if data.is_bidi_enabled {
      BidiParagraph::indices_in_visual_order(&levels)
        .into_iter()
        .filter_map(|index| fragments[index].take())
        .collect()
    } else {
      fragments.into_iter().flatten().collect()
    };
    let mut inline_offset = 0.0;

    for fragment in &mut line {
      fragment.inline_offset = inline_offset;
      inline_offset += fragment.inline_size;
    }

    line
  }
}

/// Blink's `LineBreaker::SplitTextIntoSegments`: where the text of an item splits into fragments,
/// before each character that is positioned, on a path, or spaced by `textLength`.
struct Splitter<'a> {
  svg: &'a SvgInlineNodeData,
  /// Whether anything splits at all.
  needed: bool,
  /// The addressable characters handled so far.
  offset: usize,
}

impl<'a> Splitter<'a> {
  fn new(svg: &'a SvgInlineNodeData) -> Self {
    let characters = &svg.characters;

    Self {
      svg,
      needed: !svg.text_path_ranges.is_empty()
        || !svg.text_length_ranges.is_empty()
        || characters.len() > 1
        || characters.first().is_some_and(|&(index, _)| index != 0),
      offset: 0,
    }
  }

  /// The text offsets and characters of the fragments of the item at `start` shaped as `shape`.
  fn split(
    &mut self,
    text: &str,
    start: usize,
    shape: &Rc<ShapeResult>,
  ) -> Vec<(usize, usize, usize)> {
    let end = shape.end_index() as usize;
    let whole = || vec![(start, end, text[start..end].chars().count())];

    if !self.needed {
      return whole();
    }

    let mut indexes = Vec::new();

    ShapeResultView::create_from_result(shape).for_each_glyph(0.0, |index, _, _, _, _| {
      indexes.push(index as usize);
    });

    if indexes.is_empty() {
      return whole();
    }

    if shape.is_rtl() {
      indexes.reverse();
    }

    let mut fragments = Vec::new();
    let (mut fragment_start, mut glyph_start, mut characters) = (start, start, 0);

    for position in 0..indexes.len() {
      let glyph_end = indexes.get(position + 1).copied().unwrap_or(end);
      let mut split = position + 1 == indexes.len();

      for _ in text[glyph_start..glyph_end.max(glyph_start)].chars() {
        self.offset += 1;
        characters += 1;
        split = split || self.svg.starts_fragment(self.offset);
      }

      glyph_start = glyph_end.max(glyph_start);

      if split {
        fragments.push((fragment_start, glyph_start, characters));
        fragment_start = glyph_start;
        characters = 0;
      }
    }

    fragments
  }
}

impl DominantBaseline {
  /// Blink's `ComputedStyle::GetFontBaseline`.
  pub(super) fn font_baseline(self) -> FontBaseline {
    match self {
      Self::Auto | Self::UseScript | Self::NoChange | Self::ResetSize | Self::Alphabetic => {
        FontBaseline::Alphabetic
      }
      Self::Ideographic => FontBaseline::IdeographicUnder,
      Self::Hanging => FontBaseline::Hanging,
      Self::Mathematical => FontBaseline::Math,
      Self::Central => FontBaseline::Central,
      Self::Middle => FontBaseline::XMiddle,
      Self::TextAfterEdge => FontBaseline::TextUnder,
      Self::TextBeforeEdge => FontBaseline::TextOver,
    }
  }
}

impl AlignmentBaseline {
  /// Blink's `InlineBoxState::ResetStyle` for SVG text, none where it takes the dominant baseline.
  fn font_baseline(self) -> Option<FontBaseline> {
    match self {
      Self::Auto | Self::Baseline => None,
      Self::BeforeEdge | Self::TextBeforeEdge => Some(FontBaseline::TextOver),
      Self::Middle => Some(FontBaseline::XMiddle),
      Self::Central => Some(FontBaseline::Central),
      Self::AfterEdge | Self::TextAfterEdge => Some(FontBaseline::TextUnder),
      Self::Ideographic => Some(FontBaseline::IdeographicUnder),
      Self::Alphabetic => Some(FontBaseline::Alphabetic),
      Self::Hanging => Some(FontBaseline::Hanging),
      Self::Mathematical => Some(FontBaseline::Math),
    }
  }
}

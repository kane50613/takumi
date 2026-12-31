//! Blink's [`text_fit_utils.cc`](https://source.chromium.org/chromium/chromium/src/+/main:third_party/blink/renderer/core/layout/inline/text_fit_utils.cc).

use std::rc::Rc;

use super::{
  inline_item::{InlineItem, InlineItemType},
  inline_item_result::HyphenResult,
  inline_layout_algorithm::PlacedLine,
  inline_node::InlineNode,
  inline_node_data::InlineNodeData,
  line_builder::LineText,
  line_info::LineInfo,
  text_fit_scale::TextFitScale,
};
use crate::{
  context::{RenderResources, ResolvedStyle},
  fonts::{
    font::Font,
    font_description::FontDescription,
    shaping::{
      harfbuzz_shaper::HarfBuzzShaper, shape_result::ShapeResult,
      shape_result_spacing::ShapeResultSpacing,
    },
  },
  layout_unit::LayoutUnit,
  style::{TextFitMode, TextFitTarget},
};

const EPSILON: LayoutUnit = LayoutUnit::from_int(2);

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ParagraphScale {
  pub(crate) scale: f32,
  pub(crate) additional_paint_time_scale: f32,
}

impl Default for ParagraphScale {
  fn default() -> Self {
    Self {
      scale: 1.0,
      additional_paint_time_scale: 1.0,
    }
  }
}

fn scale_line(scale_factor: f32, line_info: &mut LineInfo<'_, '_>) -> bool {
  let mut should_scale_line_height = false;
  let mut inline_size = line_info.text_indent;
  for item in &mut line_info.results {
    if item.item.item_type != InlineItemType::Text && !item.item.is_forced_line_break() {
      inline_size += item.inline_size;
      continue;
    }
    let fit = item
      .text_fit_scale
      .get_or_insert_with(TextFitScale::default);
    fit.scale = scale_factor;
    should_scale_line_height |= fit.scale != 1.0;
    inline_size =
      LayoutUnit::from_float(inline_size.to_float() + item.inline_size.to_float() * fit.scale);
  }
  line_info.set_width(line_info.available_width(), inline_size);
  line_info.text_fit_scale = scale_factor;
  should_scale_line_height
}

fn has_fixed_spacing(desc: &FontDescription) -> bool {
  (desc.is_letter_spacing_fixed && desc.letter_spacing != 0.0)
    || (desc.is_word_spacing_fixed && desc.word_spacing != 0.0)
}

fn shape_for_fit(
  items_data: &InlineNodeData<'_>,
  shaper: &HarfBuzzShaper<'_>,
  spacing: &mut ShapeResultSpacing<'_>,
  item: &InlineItem<'_>,
  (start, end): (usize, usize),
  font: &Font,
  spacing_desc: &FontDescription,
) -> (ShapeResult, LayoutUnit) {
  let mut shape_result =
    items_data.shape_item(shaper, item, font, (start, end, item.start_offset()));
  let unspaced = shape_result.snapped_width().clamp_negative_to_zero();
  if spacing.set_spacing_from(spacing_desc.letter_spacing, spacing_desc.word_spacing) {
    shape_result.apply_spacing(spacing);
  }
  (shape_result, unspaced)
}

fn width_without_fixed_spacing(
  items_data: &InlineNodeData<'_>,
  shaper: &HarfBuzzShaper<'_>,
  spacing: &mut ShapeResultSpacing<'_>,
  item: &InlineItem<'_>,
  range: (usize, usize),
) -> Option<LayoutUnit> {
  let font = item.layout_object?.context().inline_font();
  if !has_fixed_spacing(&font.description) {
    return None;
  }
  let mut desc = font.description.clone();
  if desc.is_letter_spacing_fixed {
    desc.letter_spacing = 0.0;
  }
  if desc.is_word_spacing_fixed {
    desc.word_spacing = 0.0;
  }
  Some(
    shape_for_fit(items_data, shaper, spacing, item, range, &font, &desc)
      .0
      .snapped_width()
      .clamp_negative_to_zero(),
  )
}

fn restrict_scale(scale: f32, is_grow: bool, limit: Option<f32>) -> f32 {
  match limit {
    None => scale,
    Some(limit) if is_grow => scale.min(limit.max(1.0)),
    Some(limit) => scale.max(limit.min(1.0)),
  }
}

fn scaled_font(font: &Font, scale_factor: f32, resources: &RenderResources) -> Rc<Font> {
  let mut desc = font.description.clone();
  desc.fallback.computed_size *= scale_factor;
  Rc::new(resources.font(desc))
}

fn line_texts<'l, 'a, 'c>(
  line: &'l PlacedLine<'a, 'c>,
) -> impl Iterator<Item = (&'a InlineItem<'c>, &'l LineText<'a, 'c>, LayoutUnit)> {
  line.items.iter().filter_map(|child| {
    let text = child.text().filter(|t| t.shape_result.is_some())?;
    Some((text.item?, text, child.inline_size))
  })
}

fn additional_paint_scale(
  items_data: &InlineNodeData<'_>,
  shaper: &HarfBuzzShaper<'_>,
  spacing: &mut ShapeResultSpacing<'_>,
  (available_width, static_total): (LayoutUnit, LayoutUnit),
  line: &PlacedLine<'_, '_>,
  scale: f32,
  context: &ResolvedStyle,
) -> f32 {
  let mut flexible = LayoutUnit::ZERO;
  for (item, text, _) in line_texts(line) {
    if item.is_forced_line_break() {
      continue;
    }
    let Some(object) = item.layout_object else {
      continue;
    };
    let font = scaled_font(&object.context().inline_font(), scale, &context.resources);
    let shape = match &text.generated {
      Some(generated) => HarfBuzzShaper::new(generated).shape_all(&font, item.direction()),
      None => {
        shape_for_fit(
          items_data,
          shaper,
          spacing,
          item,
          (text.range.start, text.range.end),
          &font,
          &font.description,
        )
        .0
      }
    };
    flexible += shape.snapped_width().clamp_negative_to_zero();
  }
  let remaining = available_width - (flexible + static_total);
  if remaining.abs() >= EPSILON {
    (flexible + remaining).to_float() / flexible.to_float()
  } else {
    1.0
  }
}

impl<'c> InlineNode<'c> {
  pub(crate) fn should_apply_text_fit(self, items_data: &InlineNodeData<'c>) -> bool {
    self.block.context.style.misc_inherited1_data.text_fit.mode != TextFitMode::None
      && !items_data.has_floats
  }

  pub(crate) fn measure_per_block_scale(
    self,
    items_data: &InlineNodeData<'c>,
    lines: &[PlacedLine<'_, 'c>],
    available_width: LayoutUnit,
  ) -> ParagraphScale {
    let context = &self.block.context;
    let text_fit = context.style.misc_inherited1_data.text_fit;
    if text_fit.target != TextFitTarget::Consistent {
      return ParagraphScale::default();
    }
    let shaper = HarfBuzzShaper::new(&items_data.text_content);
    let mut spacing = ShapeResultSpacing::new(&items_data.text_content, false);
    let mut minimum_scale = f32::INFINITY;
    let mut additional_paint_time_scale = 1.0;

    for line in lines {
      let remaining = available_width - line.inline_size;
      if remaining.abs() < EPSILON {
        continue;
      }
      let (mut flexible, mut with_spacing) = (LayoutUnit::ZERO, LayoutUnit::ZERO);
      let mut did_reshape = false;
      for (item, text, inline_size) in line_texts(line) {
        if item.is_forced_line_break() || item.layout_object.is_none() {
          continue;
        }
        let unspaced = text
          .generated
          .is_none()
          .then(|| {
            width_without_fixed_spacing(
              items_data,
              &shaper,
              &mut spacing,
              item,
              (text.range.start, text.range.end),
            )
          })
          .flatten();
        did_reshape |= unspaced.is_some();
        flexible += unspaced.unwrap_or(inline_size);
        with_spacing += inline_size;
      }
      if flexible == LayoutUnit::ZERO || remaining + flexible <= LayoutUnit::ZERO {
        continue;
      }
      let scale = (remaining + flexible).to_float() / flexible.to_float();
      if scale < minimum_scale {
        minimum_scale = scale;
        if did_reshape {
          let static_total = available_width - remaining - with_spacing;
          additional_paint_time_scale = additional_paint_scale(
            items_data,
            &shaper,
            &mut spacing,
            (available_width, static_total),
            line,
            scale,
            context,
          );
        }
      }
    }

    ParagraphScale {
      scale: if minimum_scale.is_finite() {
        restrict_scale(
          minimum_scale,
          text_fit.mode == TextFitMode::Grow,
          text_fit.limit,
        )
      } else {
        1.0
      },
      additional_paint_time_scale,
    }
  }
}

pub(crate) struct LineFitter<'l, 'a, 'c> {
  node: InlineNode<'c>,
  line_info: &'l mut LineInfo<'a, 'c>,
}

impl<'l, 'a, 'c> LineFitter<'l, 'a, 'c> {
  pub(crate) fn new(node: InlineNode<'c>, line_info: &'l mut LineInfo<'a, 'c>) -> Self {
    Self { node, line_info }
  }

  fn measure_scale(&self) -> f32 {
    let container_width = self.line_info.available_width();
    let diff = container_width - self.line_info.width();
    if diff.abs() < EPSILON {
      return 1.0;
    }
    let text_fit = self.node.block.context.style.misc_inherited1_data.text_fit;
    let target = text_fit.target;
    let grow = text_fit.mode == TextFitMode::Grow && target != TextFitTarget::Consistent;
    let shrink = text_fit.mode == TextFitMode::Shrink && target != TextFitTarget::Consistent;
    if (diff > LayoutUnit::ZERO && !grow)
      || (diff < LayoutUnit::ZERO && !shrink)
      || (target == TextFitTarget::PerLine && self.line_info.is_last_line)
    {
      return 1.0;
    }
    let items_data = self.line_info.items_data;
    let shaper = HarfBuzzShaper::new(&items_data.text_content);
    let mut spacing = ShapeResultSpacing::new(&items_data.text_content, false);
    let (mut static_total, mut flexible) = (LayoutUnit::ZERO, LayoutUnit::ZERO);
    for item in &self.line_info.results {
      if item.item.item_type != InlineItemType::Text {
        static_total += item.inline_size;
        continue;
      }
      if item.item.layout_object.is_none() {
        continue;
      }
      let size = width_without_fixed_spacing(
        items_data,
        &shaper,
        &mut spacing,
        item.item,
        (item.start_offset(), item.end_offset()),
      )
      .map_or(item.inline_size, |w| w + item.hyphen_inline_size());
      flexible += size;
      static_total += item.inline_size - size;
    }
    if flexible <= LayoutUnit::ZERO {
      return f32::INFINITY;
    }
    let scale = (container_width - static_total).to_float() / flexible.to_float();
    restrict_scale(scale, text_fit.mode == TextFitMode::Grow, text_fit.limit)
  }

  pub(crate) fn fit_line(&mut self, scale_factor: f32, additional: Option<f32>) -> bool {
    let context = &self.node.block.context;
    let has_fixed = self.line_info.results.iter().any(|item| {
      item.item.item_type == InlineItemType::Text
        && item
          .item
          .layout_object
          .is_some_and(|o| has_fixed_spacing(&o.context().inline_font().description))
    });
    if !has_fixed {
      return scale_line(scale_factor, self.line_info);
    }
    let items_data = self.line_info.items_data;
    let shaper = HarfBuzzShaper::new(&items_data.text_content);
    let mut spacing = ShapeResultSpacing::new(&items_data.text_content, false);
    let (mut static_total, mut flexible) = (LayoutUnit::ZERO, LayoutUnit::ZERO);
    for item in &mut self.line_info.results {
      let Some(object) = item.item.layout_object else {
        static_total += item.inline_size;
        continue;
      };
      let font = object.context().inline_font();
      if item.item.item_type != InlineItemType::Text {
        if item.item.is_forced_line_break() {
          item.text_fit_scale = Some(TextFitScale {
            scale: 1.0,
            font: Some(scaled_font(&font, scale_factor, &context.resources)),
          });
        }
        static_total += item.inline_size;
        continue;
      }
      let next_font = scaled_font(&font, scale_factor, &context.resources);
      let (shape_result, unspaced) = shape_for_fit(
        items_data,
        &shaper,
        &mut spacing,
        item.item,
        (item.start_offset(), item.end_offset()),
        &next_font,
        &next_font.description,
      );
      item.inline_size = shape_result.snapped_width().clamp_negative_to_zero();
      static_total += item.inline_size - unspaced;
      flexible += unspaced;
      if item.is_hyphenated
        && let Some(hyphen) = item.hyphen.take()
      {
        let hyphen = HyphenResult::shape(hyphen.text, &next_font, item.item.direction());
        item.inline_size += hyphen.inline_size();
        flexible += hyphen.inline_size();
        item.hyphen = Some(hyphen);
      }
      item.shape_result = Some(Rc::new(shape_result));
      item.text_fit_scale = Some(TextFitScale {
        scale: 1.0,
        font: Some(next_font),
      });
    }
    let is_grow = scale_factor > 1.0;
    let text_fit = context.style.misc_inherited1_data.text_fit;
    let mut total_scale = scale_factor;
    let limit = text_fit.limit.map(|l| l / total_scale);
    if let Some(extra) = additional {
      if extra != 1.0 {
        let paint_scale = restrict_scale(extra, is_grow, limit);
        scale_line(paint_scale, self.line_info);
        total_scale = paint_scale;
      }
    } else {
      let container_width = self.line_info.available_width();
      if (container_width - self.line_info.compute_width()).abs() >= EPSILON {
        let raw = (container_width - static_total).to_float() / flexible.to_float();
        let paint_scale = restrict_scale(raw, is_grow, limit);
        scale_line(paint_scale, self.line_info);
        total_scale *= paint_scale;
      }
    }
    let available = self.line_info.available_width();
    let width = self.line_info.compute_width();
    self.line_info.set_width(available, width);
    self.line_info.text_fit_scale = total_scale;
    true
  }

  pub(crate) fn measure_and_fit_line(&mut self) -> bool {
    let scale = self.measure_scale();
    scale.is_finite() && scale != 1.0 && self.fit_line(scale, None)
  }
}

#[cfg(test)]
mod tests {
  use crate::layout::{
    inline::testing::{read_lines, render_tree, span},
    node::Node,
  };

  /// A text item's scale, font size, and inline size.
  type FittedText = (f32, f32, f32);

  /// Each line's `text-fit` scale and text items.
  fn fitted_lines(text: &str, css: &str, available_width: f32) -> Vec<(f32, Vec<FittedText>)> {
    let block = render_tree([Node::text(text)], css);

    read_lines(block.root(), available_width, |_, lines| {
      lines
        .iter()
        .map(|line| {
          let items = line
            .items
            .iter()
            .filter_map(|item| {
              let text = item.text().filter(|text| text.shape_result.is_some())?;
              let scale = text.text_fit_scale.as_ref();

              Some((
                scale.map_or(1.0, |scale| scale.scale),
                scale
                  .and_then(|scale| scale.font.as_ref())
                  .map_or(10.0, |font| font.description.fallback.computed_size),
                item.inline_size.to_float(),
              ))
            })
            .collect();

          (line.text_fit_scale, items)
        })
        .collect()
    })
  }

  /// A line grows at paint time to fill its width.
  #[test]
  fn a_line_grows_to_its_width() {
    assert_eq!(
      fitted_lines("aaa", ".container { text-fit: grow per-line-all }", 36.0),
      [(2.0, vec![(2.0, 10.0, 36.0)])]
    );
  }

  /// A grown line's height scales with its text, `line-height: 1` included.
  #[test]
  fn a_grown_line_is_taller() {
    let block = render_tree(
      [Node::text("aaa")],
      ".container { text-fit: grow per-line-all }",
    );
    let block_size = read_lines(block.root(), 36.0, |_, lines| lines[0].block_size);

    assert_eq!(block_size.to_float(), 20.0);
  }

  /// A reshaped text's unitless `line-height` multiplies its scaled font size.
  #[test]
  fn a_reshaped_line_height_takes_the_scaled_font_size() {
    let block = render_tree(
      [span("aaa")],
      ".container { text-fit: grow per-line-all; letter-spacing: 1px } .span { line-height: 3 }",
    );
    let block_size = read_lines(block.root(), 42.0, |_, lines| lines[0].block_size);

    assert!(
      (block_size.to_float() - 3.0 * 10.0 * 39.0 / 18.0).abs() < 0.1,
      "{block_size:?}"
    );
  }

  /// An overflowing line shrinks.
  #[test]
  fn a_line_shrinks_to_its_width() {
    assert_eq!(
      fitted_lines(
        "aaaaaa",
        ".container { text-fit: shrink per-line-all; white-space: nowrap }",
        18.0
      ),
      [(0.5, vec![(0.5, 10.0, 18.0)])]
    );
  }

  /// `per-line` leaves the last line as it is.
  #[test]
  fn per_line_leaves_the_last_line() {
    assert_eq!(
      fitted_lines("aaa", ".container { text-fit: grow per-line }", 36.0),
      [(1.0, vec![(1.0, 10.0, 18.0)])]
    );
  }

  /// `consistent` scales every line by the scale of the line that grows least.
  #[test]
  fn consistent_lines_share_a_scale() {
    assert_eq!(
      fitted_lines("aaaa bb", ".container { text-fit: grow consistent }", 30.0),
      [
        (1.25, vec![(1.25, 10.0, 30.0)]),
        (1.25, vec![(1.25, 10.0, 15.0)])
      ]
    );
  }

  /// A fixed `letter-spacing`, which paint-time scaling would grow, reshapes the text at a larger
  /// font size.
  #[test]
  fn fixed_letter_spacing_reshapes_at_a_scaled_font_size() {
    let lines = fitted_lines(
      "aaa",
      ".container { text-fit: grow per-line-all; letter-spacing: 1px }",
      42.0,
    );
    let (line_scale, items) = &lines[0];
    let (scale, font_size, inline_size) = items[0];

    assert_eq!(scale, 1.0);
    assert!((font_size - 10.0 * 39.0 / 18.0).abs() < 0.01, "{font_size}");
    assert!((inline_size - 42.0).abs() < 2.0, "{inline_size}");
    assert!((line_scale - 39.0 / 18.0).abs() < 0.01, "{line_scale}");
  }
}

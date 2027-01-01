//! The block metrics of the inline boxes that are open while a line is built.

use std::rc::Rc;

use super::{inline_item_result::LineBoxStrut, text_fit_scale::TextFitScale};
use crate::{
  context::{BoxStyle, ResolvedStyle},
  font_style::BoxLineHeight,
  fonts::{
    font::Font,
    font_height::{FontHeight, calculate_leading_space},
    simple_font_data::SimpleFontData,
  },
  layout::tree::BoxRef,
  layout_unit::LayoutUnit,
  resources::font::PrimaryFontMetrics,
  style::{BoxDecorationBreak, TextBoxTrim, TextEdge, VerticalAlignKeyword},
};

pub(super) fn computed_line_height_as_fixed(context: &ResolvedStyle, font: &Font) -> LayoutUnit {
  BoxLineHeight::of(&context.style, context).computed_as_fixed(font)
}

/// The ascent and descent of `font`, scaled by `text-fit` when `scale` is not one.
pub(super) fn scaled_font_height(font: &Font, scale: f32) -> FontHeight {
  let Some(metrics) = font.primary_font_metrics() else {
    return FontHeight::default();
  };

  if scale == 1.0 {
    return metrics.font_height();
  }

  metrics.float_font_height().scaled(scale)
}

/// The line height of a text's box, and whether a taller font in a run grows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextLineHeight {
  used: LayoutUnit,
  grows_to_used_fonts: bool,
}

impl TextLineHeight {
  /// The line height of a run in a font with `metrics`.
  pub(crate) fn of_run(self, metrics: Option<PrimaryFontMetrics>, scale: f32) -> f32 {
    let used = self.used.to_float();

    match metrics {
      Some(metrics) if self.grows_to_used_fonts => {
        used.max(metrics.used_font_height(scale).line_height().to_float())
      }
      _ => used,
    }
  }
}

/// The leaves and boxes of a line that move together.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LineSpan {
  pub(super) leaf: usize,
  pub(super) line_box: usize,
}

/// A box that waits for the height of an ancestor before it can be aligned.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingBox {
  pub(super) start: LineSpan,
  pub(super) end: LineSpan,
  pub(super) metrics: FontHeight,
  pub(super) vertical_align: VerticalAlignKeyword,
}

/// An open inline box, or the root of the line.
#[derive(Clone)]
pub(crate) struct InlineBoxState<'c> {
  /// Its node, when it draws a box of its own.
  pub(super) node: Option<BoxRef<'c>>,
  pub(crate) style: &'c BoxStyle,
  pub(crate) font: Rc<Font>,
  /// Where its content starts on the current line.
  pub(super) start: LineSpan,
  /// The innermost box on the line at its content: its own, or its parent's.
  pub(super) line_box: Option<usize>,
  pub(crate) metrics: FontHeight,
  pub(super) text_metrics: FontHeight,
  pub(super) text_top: LayoutUnit,
  pub(super) has_start_edge: bool,
  pub(super) has_end_edge: bool,
  pub(super) margins: LineBoxStrut,
  pub(super) borders: LineBoxStrut,
  pub(super) padding: LineBoxStrut,
  pub(super) pending: Vec<PendingBox>,
  pub(crate) include_used_fonts: bool,
  pub(super) text_fit_scale: f32,
}

impl<'c> InlineBoxState<'c> {
  pub(crate) fn new(style: &'c BoxStyle) -> Self {
    Self {
      node: None,
      style,
      font: style.inline_font(),
      start: LineSpan::default(),
      line_box: None,
      metrics: FontHeight::empty(),
      text_metrics: FontHeight::empty(),
      text_top: LayoutUnit::ZERO,
      has_start_edge: false,
      has_end_edge: false,
      margins: LineBoxStrut::default(),
      borders: LineBoxStrut::default(),
      padding: LineBoxStrut::default(),
      pending: Vec::new(),
      include_used_fonts: false,
      text_fit_scale: 1.0,
    }
  }

  pub(super) fn reset_style(&mut self, style: &'c BoxStyle) {
    self.style = style;
    self.font = style.inline_font();
  }

  /// Whether each line's part of the box has all four edges.
  pub(super) fn clones_edges(&self) -> bool {
    self.node.is_some()
      && self.style.style.box_data.box_decoration_break == BoxDecorationBreak::Clone
  }

  /// Takes the metrics of its first font and line height.
  pub(crate) fn compute_text_metrics(&mut self, scale: Option<&TextFitScale>) {
    let base_font = scale
      .and_then(|scale| scale.font.as_deref())
      .unwrap_or(&self.font);
    let paint_scale = scale.map_or(1.0, |scale| scale.scale);

    self.text_metrics = scaled_font_height(base_font, paint_scale);
    self.text_top = -self.text_metrics.ascent;

    let box_line_height = BoxLineHeight::of(&self.style.style, self.style);
    let mut line_height = box_line_height.computed_as_fixed(base_font);

    if !matches!(box_line_height, BoxLineHeight::Length(_)) && paint_scale != 1.0 {
      line_height *= paint_scale;
    }

    let leading_space = calculate_leading_space(line_height, &self.text_metrics);

    self.text_metrics.add_leading(leading_space);
    self.metrics.unite(&self.text_metrics);
    self.include_used_fonts = matches!(box_line_height, BoxLineHeight::Normal);
  }

  pub(crate) fn text_line_height(&self) -> TextLineHeight {
    TextLineHeight {
      used: self.text_metrics.line_height(),
      grows_to_used_fonts: self.include_used_fonts,
    }
  }

  /// Starts another line with the metrics its first font gives.
  pub(super) fn restart(&mut self) {
    self.metrics = self.text_metrics;
    self.has_start_edge &= self.clones_edges();
  }

  pub(super) fn trim_metrics(
    &self,
    font: &Font,
    height: &mut FontHeight,
    (start, end): (bool, bool),
    scale: f32,
  ) {
    if !start && !end {
      return;
    }
    let Some(metrics) = font.primary_font_metrics() else {
      return;
    };
    let edge = self.style.style.misc_inherited1_data.text_box_edge;
    let mut trimmed = metrics.float_font_height();
    match edge.over {
      TextEdge::Cap => trimmed.ascent = LayoutUnit::from_float_round(metrics.cap_height),
      TextEdge::Ex => trimmed.ascent = LayoutUnit::from_float_round(metrics.float_x_height()),
      _ => {}
    }
    if edge.alphabetic {
      trimmed.descent = LayoutUnit::ZERO;
    }
    let trimmed = trimmed.scaled(scale);
    if start {
      height.ascent = trimmed.ascent;
    }
    if end {
      height.descent = trimmed.descent;
    }
  }

  /// Where its own box starts above the baseline, and its height, both with border and padding.
  pub(super) fn block_extent(&self, scale: &TextFitScale) -> (LayoutUnit, LayoutUnit) {
    let font = scale.font.as_deref().unwrap_or(&self.font);
    let mut height = scaled_font_height(font, scale.scale);
    if self.node.is_some_and(|node| node.boxes().has_text_box_trim) {
      let trim = self.style.style.misc3_data.text_box_trim;
      if trim != TextBoxTrim::None {
        self.trim_metrics(
          font,
          &mut height,
          (
            matches!(trim, TextBoxTrim::Start | TextBoxTrim::Both),
            matches!(trim, TextBoxTrim::End | TextBoxTrim::Both),
          ),
          scale.scale,
        );
      }
    }
    let over = self.borders.line_over + self.padding.line_over;

    (
      -height.ascent - over,
      height.line_height() + over + self.borders.line_under + self.padding.line_under,
    )
  }

  /// Makes room for fonts a text uses besides the first one.
  pub(crate) fn accumulate_used_fonts<'font>(
    &mut self,
    fonts: impl Iterator<Item = &'font SimpleFontData>,
    scale: f32,
  ) {
    for metrics in fonts.filter_map(SimpleFontData::font_metrics) {
      self.metrics.unite(&metrics.used_font_height(scale));
    }
  }

  fn scaled_font_size(&self) -> LayoutUnit {
    let font_size = LayoutUnit::from_float_round(self.style.font_size());

    if self.text_fit_scale == 1.0 {
      return font_size;
    }

    LayoutUnit::from_float(font_size.to_float() * self.text_fit_scale)
  }

  pub(super) fn sub_shift(&self) -> LayoutUnit {
    self.scaled_font_size() / 5 + LayoutUnit::from_int(1)
  }

  pub(super) fn super_shift(&self) -> LayoutUnit {
    -(self.scaled_font_size() / 3 + LayoutUnit::from_int(1))
  }

  pub(super) fn half_x_height(&self) -> LayoutUnit {
    self
      .font
      .primary_font_metrics()
      .map_or(LayoutUnit::ZERO, |metrics| {
        LayoutUnit::from_float_round(metrics.x_height.unwrap_or(0.0) / 2.0)
      })
  }

  /// The top of its text, for `vertical-align: text-top`.
  pub(super) fn aligned_text_top(&self) -> LayoutUnit {
    if !self.text_metrics.is_empty() {
      return self.text_top;
    }

    self
      .font
      .primary_font_metrics()
      .map_or(LayoutUnit::ZERO, |metrics| {
        -metrics.float_font_height().ascent
      })
  }

  /// The line height a percentage or length in `vertical-align` measures against.
  pub(super) fn aligned_line_height(&self, is_percentage: bool) -> LayoutUnit {
    if is_percentage {
      computed_line_height_as_fixed(self.style, &self.font)
    } else {
      self.text_metrics.line_height()
    }
  }
}

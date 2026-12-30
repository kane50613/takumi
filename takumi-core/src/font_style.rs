use std::{
  hash::{Hash, Hasher},
  mem::discriminant,
};

use smallvec::SmallVec;

use crate::{
  context::ResolvedStyle,
  fonts::font::Font,
  layout_unit::LayoutUnit,
  resources::font::PrimaryFontMetrics,
  shadow::SizedShadow,
  style::{Color, ComputedStyle, LineHeight as CssLineHeight},
};

/// Sized font style with computed font size and line height.
#[derive(Clone)]
#[non_exhaustive]
pub struct SizedFontStyle<'s> {
  /// Computed style this is derived from.
  pub parent: &'s ComputedStyle,
  /// Text stroke width in pixels.
  pub stroke_width: f32,
  /// Resolved text shadows.
  pub text_shadow: SmallVec<[SizedShadow; 4]>,
  /// Resolved text fill.
  pub color: Color,
  /// Text stroke color.
  pub text_stroke_color: Color,
  /// The computed font size in device pixels.
  pub font_size: f32,
  /// Device pixels per CSS px.
  pub zoom: f32,
}

impl SizedFontStyle<'_> {
  /// The visible `text-shadow` layers back to front, as Blink's `TextPainter` walks them.
  pub fn painted_text_shadows(&self) -> impl Iterator<Item = &SizedShadow> {
    self
      .text_shadow
      .iter()
      .rev()
      .filter(|shadow| shadow.color.0[3] != 0)
  }
}

#[inline]
pub(crate) fn stroke_width(style: &ResolvedStyle) -> f32 {
  style
    .style
    .misc_inherited1_data
    .webkit_text_stroke_width
    .as_ref()
    .map_or(0.0, |width| width.used_px(style.zoom(), style.font_size()))
}

pub(crate) fn resolved_text_shadows(style: &ResolvedStyle) -> SmallVec<[SizedShadow; 4]> {
  style
    .style
    .misc_inherited1_data
    .text_shadow
    .as_ref()
    .map_or_else(SmallVec::new, |shadows| {
      shadows
        .iter()
        .map(|shadow| SizedShadow::from_text_shadow(shadow, style))
        .collect()
    })
}

/// A box's `line-height` as Blink's `ComputedLineHeightAsFixed` resolves it against a font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BoxLineHeight {
  /// `normal`: the font's own line spacing.
  Normal,
  /// A length, rounded to the nearest layout unit.
  Length(LayoutUnit),
  /// A number times the font size.
  Number { value: f32, font_size: f32 },
}

impl BoxLineHeight {
  /// The line height of a box styled `style` in `context`.
  pub(crate) fn of(style: &ComputedStyle, context: &ResolvedStyle) -> Self {
    match &style.inherited_data.line_height {
      CssLineHeight::Normal => Self::Normal,
      CssLineHeight::Unitless(value) => Self::Number {
        value: *value,
        font_size: context.font_size(),
      },
      CssLineHeight::Length(length) => Self::Length(LayoutUnit::from_float(
        LayoutUnit::from_float_round(length.used_px(context.zoom(), context.font_size()).max(0.0))
          .to_float(),
      )),
    }
  }

  /// Blink's `ComputedLineHeightAsFixed` against `font`, whose size a number multiplies.
  pub(crate) fn computed_as_fixed(self, font: &Font) -> LayoutUnit {
    self.computed_with_metrics(
      font.primary_font_metrics(),
      font.description.fallback.computed_size,
    )
  }

  /// Blink's `ComputedLineHeightAsFixed` against a primary font with `metrics` at `font_size`.
  pub(crate) fn computed_with_metrics(
    self,
    metrics: Option<PrimaryFontMetrics>,
    font_size: f32,
  ) -> LayoutUnit {
    match self {
      Self::Length(line_height) => line_height,
      Self::Normal => metrics.map_or(LayoutUnit::ZERO, PrimaryFontMetrics::fixed_line_spacing),
      Self::Number { value, .. } => number_line_height(value, font_size),
    }
  }
}

impl Hash for BoxLineHeight {
  fn hash<H: Hasher>(&self, hasher: &mut H) {
    discriminant(self).hash(hasher);
    match *self {
      Self::Normal => {}
      Self::Length(line_height) => line_height.hash(hasher),
      Self::Number { value, font_size } => {
        value.to_bits().hash(hasher);
        font_size.to_bits().hash(hasher);
      }
    }
  }
}

/// A number line height, which Blink keeps as a percentage, truncated against the font size
/// rounded to a layout unit.
fn number_line_height(value: f32, font_size: f32) -> LayoutUnit {
  LayoutUnit::from_float(
    LayoutUnit::from_float_round(font_size).to_float() * (value * 100.0) / 100.0,
  )
}

impl<'s> SizedFontStyle<'s> {
  /// Resolves a sized font style from a computed style and render context.
  pub fn from_style(style: &'s ComputedStyle, context: &ResolvedStyle) -> Self {
    Self {
      font_size: context.font_size(),
      zoom: context.zoom(),
      parent: style,
      stroke_width: stroke_width(context),
      text_shadow: resolved_text_shadows(context),
      color: style
        .misc_inherited1_data
        .webkit_text_fill_color
        .as_ref()
        .unwrap_or(&style.inherited_data.color)
        .resolve(context.current_color())
        .to_rgba8(),
      text_stroke_color: style
        .misc_inherited1_data
        .webkit_text_stroke_color
        .as_ref()
        .map_or(context.current_color(), |color| {
          color.resolve(context.current_color())
        })
        .to_rgba8(),
    }
  }
}

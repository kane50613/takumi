//! Measurements at a particular face size and variation location.

#[cfg(feature = "svg")]
use crate::fonts::font_baseline::FontBaseline;
use crate::{
  fonts::{
    font_face::FontMetricsOverride,
    font_height::{FontHeight, calculate_leading_space},
  },
  layout_unit::LayoutUnit,
};
use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  instance::{LocationRef, Size},
  raw::TableProvider,
};

/// A primary font's vertical metrics at a size, each rounded as Blink's `FontMetrics` rounds them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PrimaryFontMetrics {
  pub(crate) ascent: f32,
  pub(crate) descent: f32,
  pub(crate) line_gap: f32,
  /// Unrounded, as Blink's `FontMetrics::XHeight`.
  pub(crate) x_height: Option<f32>,
  /// Blink's `FontMetrics::CapHeight`, as [`cap_height`] synthesizes it.
  pub(crate) cap_height: f32,
  /// The ascent, descent and line gap before rounding, which a scaled font rounds anew.
  pub(crate) exact: ExactFontMetrics,
  /// The `post` table's underline, when the font has one.
  pub(crate) underline: Option<FontUnderline>,
  /// How far the em box reaches below the baseline.
  pub(crate) em_descent: f32,
  /// Blink's `FontMetrics::ZeroWidth`: the advance of the `0` glyph, the `ch` unit's basis.
  pub(crate) zero_width: f32,
  /// Blink's `FontMetrics::HasZeroWidth`: whether the font maps `0` to a glyph.
  pub(crate) has_zero_width: bool,
  /// Blink's `SimpleFontData::AvgCharWidth` as `PlatformInit` reads it off FreeType outside Apple
  /// platforms: the `OS/2` average width, else the `x` glyph's advance, else the x-height.
  pub(crate) avg_char_width: f32,
  /// Blink's `SimpleFontData::MaxCharWidth` outside Windows and Apple platforms: the width of the
  /// `head` table's bounding box, in whole pixels.
  pub(crate) max_char_width: f32,
}

/// A font's own underline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FontUnderline {
  /// How far below the baseline its top sits.
  pub(crate) position: f32,
  pub(crate) thickness: f32,
}

/// Blink's `FontMetrics::CapHeight` as Skia's FreeType port synthesizes it: the `OS/2` cap height
/// from version 2 on, else the top of the `H` outline, else the ascent.
/// <https://github.com/google/skia/blob/main/src/ports/SkFontHost_FreeType.cpp>
pub(crate) fn cap_height(
  font: &FontRef,
  font_size: f32,
  location: LocationRef<'_>,
  ascent: f32,
) -> f32 {
  let reported = font.metrics(Size::new(font_size), location).cap_height;
  resolve_cap_height(font, font_size, location, ascent, reported)
}

fn resolve_cap_height(
  font: &FontRef,
  font_size: f32,
  location: LocationRef<'_>,
  ascent: f32,
  reported: Option<f32>,
) -> f32 {
  reported
    .filter(|&height| height != 0.0)
    .or_else(|| {
      let glyph = font.charmap().map('H')?;

      font
        .glyph_metrics(Size::new(font_size), location)
        .bounds(glyph)
        .map(|bounds| bounds.y_max)
    })
    .filter(|&height| height != 0.0)
    .unwrap_or(ascent)
}

/// Blink's `SimpleFontData::ZeroInlineSize`, the [`ch`](https://drafts.csswg.org/css-values-4/#ch) unit.
pub(crate) fn zero_inline_size(
  font: &FontRef,
  zero: Option<GlyphId>,
  font_size: f32,
  location: LocationRef<'_>,
) -> f32 {
  zero
    .and_then(|glyph| {
      font
        .glyph_metrics(Size::new(font_size), location)
        .advance_width(glyph)
    })
    .unwrap_or(font_size / 2.0)
}

/// How far the [em box](https://drafts.csswg.org/css-inline-3/#ascent-descent) reaches below the baseline.
pub(crate) fn em_box_descent(
  font: Option<&FontRef>,
  font_size: f32,
  ascent: f32,
  descent: f32,
) -> f32 {
  let (em_ascent, em_descent) = font
    .and_then(|font| font.os2().ok())
    .map(|os2| {
      (
        f32::from(os2.s_typo_ascender()),
        -f32::from(os2.s_typo_descender()),
      )
    })
    .filter(|(ascent, descent)| ascent + descent > 0.0)
    .unwrap_or((ascent, descent));

  if em_ascent + em_descent <= 0.0 || em_ascent < 0.0 {
    return descent;
  }

  font_size * em_descent / (em_ascent + em_descent)
}

/// A font's vertical metrics at a size, unrounded.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ExactFontMetrics {
  pub(crate) ascent: f32,
  pub(crate) descent: f32,
}

impl PrimaryFontMetrics {
  /// The metrics of `font_ref` at `font_size` and `location`, with those `metrics_override`
  /// replaces, rounded as Blink's `SimpleFontData::PlatformInit` rounds Skia's.
  pub(crate) fn of(
    font_ref: &FontRef,
    font_size: f32,
    location: LocationRef<'_>,
    metrics_override: FontMetricsOverride,
  ) -> Self {
    let zero = font_ref.charmap().map('0');
    let metrics = font_ref.metrics(Size::new(font_size), location);
    let ascent = metrics_override
      .ascent
      .map_or(metrics.ascent, |ascent| font_size * ascent);
    let descent = metrics_override
      .descent
      .map_or(metrics.descent.abs(), |descent| font_size * descent);
    let line_gap = metrics_override
      .line_gap
      .map_or(metrics.leading, |line_gap| font_size * line_gap);

    Self {
      ascent: ascent.round(),
      descent: descent.round(),
      line_gap: line_gap.round(),
      x_height: metrics.x_height,
      cap_height: resolve_cap_height(
        font_ref,
        font_size,
        location,
        metrics.ascent,
        metrics.cap_height,
      ),
      exact: ExactFontMetrics { ascent, descent },
      underline: metrics.underline.map(|underline| FontUnderline {
        position: -underline.offset,
        thickness: underline.thickness,
      }),
      em_descent: em_box_descent(Some(font_ref), font_size, ascent, descent),
      zero_width: zero_inline_size(font_ref, zero, font_size, location),
      has_zero_width: zero.is_some(),
      avg_char_width: metrics
        .average_width
        .filter(|&width| width != 0.0)
        .or_else(|| {
          let glyph = font_ref.charmap().map('x')?;

          font_ref
            .glyph_metrics(Size::new(font_size), location)
            .advance_width(glyph)
        })
        .or(metrics.x_height)
        .unwrap_or(0.0),
      max_char_width: metrics
        .bounds
        .map_or(0.0, |bounds| (bounds.x_max - bounds.x_min).round()),
    }
  }

  /// Blink's `FontMetrics::GetFontHeight` at the alphabetic baseline: the whole-pixel ascent and
  /// descent.
  pub(crate) fn font_height(self) -> FontHeight {
    FontHeight::new(
      LayoutUnit::from_float(self.ascent),
      LayoutUnit::from_float(self.descent),
    )
  }

  /// Blink's `FontMetrics::GetFloatFontHeight`: the ascent and descent in the nearest layout units.
  pub(crate) fn float_font_height(self) -> FontHeight {
    FontHeight::new(
      LayoutUnit::from_float_round(self.exact.ascent),
      LayoutUnit::from_float_round(self.exact.descent),
    )
  }

  /// Blink's `FontMetrics::FixedLineSpacing`.
  pub(crate) fn fixed_line_spacing(self) -> LayoutUnit {
    LayoutUnit::from_float_round(self.line_spacing())
  }

  /// The height a used font grows a `line-height: normal` box to at `scale`, as Blink's
  /// `InlineBoxState::AccumulateUsedFonts` leads it.
  pub(crate) fn used_font_height(self, scale: f32) -> FontHeight {
    let mut height = self.font_height();

    height.add_leading(calculate_leading_space(self.fixed_line_spacing(), &height));
    height.ascent *= scale;
    height.descent *= scale;
    height
  }

  /// The `line-height: normal` these metrics give, as Blink's `FontMetrics::SetLineSpacing`.
  pub(crate) fn line_spacing(self) -> f32 {
    self.ascent + self.descent + self.line_gap
  }

  /// Blink's `FontMetrics::FloatHeight`.
  #[cfg(feature = "svg")]
  pub(crate) fn float_height(self) -> f32 {
    self.ascent + self.descent
  }

  /// Blink's `FontMetrics::XHeight`: the font's x-height, or 56% of the ascent, as Blink's
  /// `SimpleFontData::PlatformInit` guesses for a font without one.
  #[cfg(feature = "svg")]
  fn float_x_height(self) -> f32 {
    self
      .x_height
      .filter(|x_height| *x_height > 0.0)
      .unwrap_or(self.ascent * 0.56)
  }

  /// Blink's `FontMetrics::FloatAscent`: how far `baseline` sits below the top of the text.
  #[cfg(feature = "svg")]
  pub(crate) fn float_ascent(self, baseline: FontBaseline) -> f32 {
    match baseline {
      FontBaseline::Alphabetic => self.ascent,
      FontBaseline::Central => self.float_height() / 2.0,
      FontBaseline::TextUnder | FontBaseline::IdeographicUnder => self.float_height(),
      FontBaseline::XMiddle => self.ascent - self.float_x_height() / 2.0,
      FontBaseline::Math => self.ascent * 0.5,
      FontBaseline::Hanging => self.ascent * 0.2,
      FontBaseline::TextOver => 0.0,
    }
  }
}

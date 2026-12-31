//! Shaped glyph runs resolved for painting and measuring.

use crate::{
  content_key::ContentKey,
  fonts::simple_font_data::SimpleFontData,
  geometry::{ComputedLayout, PathCommand},
  layout::intercept::skips_ink,
  resources::{
    cache::Cache,
    font::{
      ExactFontMetrics, FontBlob, FontUnderline, PrimaryFontMetrics, RunFace, RunSynthesis,
      cap_height, em_box_descent, zero_inline_size,
    },
    glyph::{ColorBudget, GlyphTable, ResolvedOutlineGlyph},
  },
  style::{Affine, Color},
};
use skrifa::{FontRef, MetadataProvider, instance::LocationRef, raw::types::F2Dot14};
use std::{cell::RefCell, ops::Range, sync::Arc};

use super::{
  TextFragment,
  decorations::{DecorationLine, DecorationSpace},
};

/// A shaped glyph positioned within its run, in run-local coordinates.
#[derive(Clone, Copy, Debug)]
pub struct PositionedGlyph {
  /// Glyph id in the run's font.
  pub id: u32,
  /// Horizontal position from the line origin, the run's own offset included.
  pub x: f32,
  /// Vertical position from the line origin, the run's baseline included.
  pub y: f32,
}

/// Vertical font metrics for a shaped run, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunMetrics {
  /// Typographic ascent.
  pub ascent: f32,
  /// Typographic descent.
  pub descent: f32,
  /// Height of the run's leaded box: the used line height, grown to a fallback face's own
  /// height under `line-height: normal`.
  pub line_height: f32,
  /// Underline offset from the baseline.
  pub underline_offset: f32,
  /// Underline stroke thickness.
  pub underline_size: f32,
}

impl RunMetrics {
  /// The metrics of a run of `font`, its line height given by `line_height`.
  pub(super) fn of(
    font: &SimpleFontData,
    line_height: impl FnOnce(Option<PrimaryFontMetrics>) -> f32,
  ) -> Self {
    let metrics = font.font_metrics();
    let underline = metrics.and_then(|metrics| metrics.underline);

    Self {
      ascent: metrics.map_or(0.0, |metrics| metrics.exact.ascent),
      descent: metrics.map_or(0.0, |metrics| metrics.exact.descent),
      line_height: line_height(metrics),
      underline_offset: underline.map_or(0.0, |underline| -underline.position),
      underline_size: underline.map_or(0.0, |underline| underline.thickness),
    }
  }
}

/// Whether `text-decoration-skip-ink` cuts a decoration around a glyph of the non-emoji cluster
/// `cluster` of `text`.
pub(super) fn glyph_skips_ink(text: &str, cluster: Range<usize>) -> bool {
  text
    .get(cluster)
    .and_then(|text| text.chars().next())
    .is_none_or(skips_ink)
}

/// The font and metrics runs draw in, which every run of a render drawing alike shares.
pub struct TextFace {
  /// Vertical font metrics for the run.
  pub metrics: RunMetrics,
  /// Font size the run was shaped at, in pixels.
  pub font_size: f32,
  /// Collection index for `skrifa::FontRef::from_index`, paired with [`Self::font_data`].
  pub font_index: u32,
  /// User-space variation coordinates the run was shaped at, e.g. `[(*b"wght", 700.0)]`.
  /// A consumer that re-reads the font must apply these or it gets the default instance.
  pub variations: Vec<([u8; 4], f32)>,
  /// Stroke width in px for synthetic bold, when the face has no weight of its own to reach.
  pub synthetic_bold: Option<f32>,
  /// Synthetic oblique angle in degrees.
  pub synthetic_skew: Option<f32>,
  /// Normalized variation coordinates the run was shaped at.
  pub(crate) normalized_coords: Vec<F2Dot14>,
  // Accessor, not a `pub` field: the backing font bytes stay out of the public API.
  pub(super) font_data: FontBlob,
  /// The glyphs its runs draw, resolved once for ink and paint.
  pub(super) glyph_table: RefCell<GlyphTable>,
}

impl TextFace {
  /// The face its glyphs resolve against.
  pub(crate) fn run_face(&self) -> RunFace<'_> {
    RunFace {
      font_id: self.font_id(),
      font_index: self.font_index,
      font_size: self.font_size,
      normalized_coords: &self.normalized_coords,
      synthesis: RunSynthesis {
        embolden: self.synthetic_bold,
        skew: self.synthetic_skew,
      },
    }
  }

  pub(super) fn new(font: &SimpleFontData, metrics: RunMetrics) -> Self {
    let typeface = &font.typeface;
    let RunSynthesis { embolden, skew } = font.synthesis();

    Self {
      metrics,
      font_size: font.size,
      font_index: typeface.index,
      variations: font.variation_settings().collect(),
      synthetic_bold: embolden,
      synthetic_skew: skew,
      normalized_coords: font.normalized_coords(),
      font_data: typeface.blob(),
      glyph_table: RefCell::default(),
    }
  }

  /// Whether runs of `font` with `metrics` draw in it.
  pub(super) fn draws(&self, font: &SimpleFontData, metrics: &RunMetrics) -> bool {
    let typeface = &font.typeface;
    let RunSynthesis { embolden, skew } = font.synthesis();

    self.font_id() == typeface.id
      && self.font_index == typeface.index
      && self.font_size == font.size
      && self.metrics == *metrics
      && self.synthetic_bold == embolden
      && self.synthetic_skew == skew
      && self
        .variations
        .iter()
        .copied()
        .eq(font.variation_settings())
  }

  /// Font bytes for `skrifa::FontRef::from_index`, paired with [`Self::font_index`].
  pub fn font_data(&self) -> &[u8] {
    self.font_data.as_ref()
  }

  /// The font file the run was shaped with.
  pub fn font_blob(&self) -> FontBlob {
    self.font_data.clone()
  }

  /// Stable identifier of the backing font blob, usable as a cache key.
  pub fn font_id(&self) -> ContentKey {
    self.font_data.id()
  }

  /// The run's font's metrics, standing in for a primary font a box lacks.
  pub(crate) fn primary_metrics(&self) -> PrimaryFontMetrics {
    let RunMetrics {
      ascent,
      descent,
      underline_offset,
      underline_size,
      ..
    } = self.metrics;
    let font = FontRef::from_index(self.font_data(), self.font_index).ok();
    let em_descent = em_box_descent(font.as_ref(), self.font_size, ascent, descent);
    let zero = font.as_ref().and_then(|font| font.charmap().map('0'));
    let zero_width = font.as_ref().map_or(self.font_size / 2.0, |font| {
      zero_inline_size(font, zero, self.font_size, LocationRef::default())
    });

    PrimaryFontMetrics {
      ascent: ascent.round(),
      descent: descent.round(),
      line_gap: 0.0,
      x_height: None,
      cap_height: font.as_ref().map_or(ascent, |font| {
        cap_height(font, self.font_size, LocationRef::default(), ascent)
      }),
      exact: ExactFontMetrics { ascent, descent },
      underline: Some(FontUnderline {
        position: -underline_offset,
        thickness: underline_size,
      }),
      em_descent,
      zero_width,
      has_zero_width: zero.is_some(),
      avg_char_width: 0.0,
      max_char_width: 0.0,
    }
  }
}

impl TextFragment<'_> {
  /// The lines the run's `text-decoration` paints in `layout`, drawn through `base` onto a device
  /// at `device`.
  pub fn decorations(
    &self,
    cache: &Cache,
    layout: ComputedLayout,
    base: Affine,
    device: Affine,
  ) -> Vec<DecorationLine> {
    self.placed_decorations(
      cache,
      layout,
      &self.decoration_placement,
      DecorationSpace {
        transform: base,
        device,
        paint_offset: self.paint_offset,
      },
    )
  }

  /// The run's transform composed onto `base`.
  pub fn transform(&self, base: Affine) -> Affine {
    self.line_scale.transform(base)
  }

  /// Resolves a COLR glyph to color and path layers for vector emission, none once `budget` is
  /// spent.
  pub fn resolve_color_layers<'g>(
    &self,
    outline: &'g ResolvedOutlineGlyph,
    foreground: Color,
    budget: &ColorBudget,
  ) -> Vec<(Color, &'g [PathCommand])> {
    let Some(layers) = outline.color_layers().filter(|layers| {
      budget
        .spend(
          layers.iter().map(|layer| layer.paths.len() as u64).sum(),
          self.node.context.resources.warnings(),
        )
        .is_some()
    }) else {
      return Vec::new();
    };
    let font = FontRef::from_index(self.font_data(), self.font_index).ok();
    let palettes = font.as_ref().map(MetadataProvider::color_palettes);
    let palette = palettes.as_ref().and_then(|palettes| palettes.get(0));

    layers
      .iter()
      .filter_map(|layer| Some((layer.color(palette.as_ref(), foreground)?, &*layer.paths)))
      .collect()
  }
}

/// A measured glyph run: its text (borrowed from the layout) and local bounding box, with text-fit
/// line scaling applied.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasuredInlineRun<'a> {
  /// The run's text content, borrowed from the layout.
  pub text: &'a str,
  /// Left edge, relative to the inline formatting context's origin.
  pub x: f32,
  /// Top edge, relative to the inline formatting context's origin.
  pub y: f32,
  /// Run width.
  pub width: f32,
  /// Run height.
  pub height: f32,
  /// URI of the nearest enclosing anchor's `href`, if any.
  pub link: Option<Arc<str>>,
}

pub(super) fn slice_text_at_char_boundaries(text: &str, byte_range: Range<usize>) -> &str {
  if byte_range.start >= byte_range.end || byte_range.start >= text.len() {
    return "";
  }

  let end = byte_range.end.min(text.len());
  let start = text.ceil_char_boundary(byte_range.start.min(end));
  let end = text.floor_char_boundary(end);
  if start >= end {
    return "";
  }

  &text[start..end]
}

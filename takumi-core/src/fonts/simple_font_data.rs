//! A face instanced for a style at one size.

use std::{
  cell::OnceCell,
  fmt::{self, Debug, Formatter},
  rc::Rc,
  sync::Arc,
};

use harfrust::{
  Direction, Feature, Language, Script, ShapePlan,
  font::{Font as ShapingFont, Variation},
};
use skrifa::{
  FontRef, GlyphId, MetadataProvider,
  instance::{Location, Size},
  outline::DrawSettings,
  raw::{TableProvider, types::F2Dot14},
};

use crate::{
  fonts::{
    font_description::{FontDescription, FontFallbackKey},
    font_face::{FaceInstance, FontFace, FontMetricsOverride},
    typeface::Typeface,
  },
  geometry::Rect,
  path::PathBuilder,
  resources::{
    font::{PrimaryFontMetrics, RunSynthesis},
    glyph::{draw_outline, synthesis_embolden_strength},
  },
  style::Affine,
};

/// Blink's `kSmallCapsFontSizeMultiplier`.
const SMALL_CAPS_FONT_SIZE_MULTIPLIER: f32 = 0.7;

/// The angle in degrees of the `-1/4` horizontal skew Skia gives a synthetic italic, which
/// Blink's `FontPlatformData::SetupSkFont` asks for.
const SYNTHETIC_ITALIC_SKEW: f32 = 14.036_243;

/// A font text is measured, shaped, and drawn with.
pub(crate) struct SimpleFontData {
  pub(crate) face: Arc<FontFace>,
  pub(crate) typeface: Arc<Typeface>,
  instance: Rc<FaceInstance>,
  /// Whether the face has no `unicode-range`, asked for every character.
  covers_all: bool,
  /// The metrics the face overrides, which synthesized small capitals leave alone.
  metrics_override: FontMetricsOverride,
  pub(crate) size: f32,
  /// The size `trak` reads.
  pub(crate) specified_size: f32,
  pub(crate) units_per_em: u16,
  pub(crate) space_glyph: u16,
  font_metrics: OnceCell<Option<PrimaryFontMetrics>>,
  shaping_font: OnceCell<Option<ShapingFont>>,
  small_caps: OnceCell<Rc<SimpleFontData>>,
}

impl SimpleFontData {
  /// `face`, whose data is `typeface`, as `key` asks for it, scaled by its `size-adjust`; none for
  /// data that does not parse.
  pub(crate) fn new(
    face: &Arc<FontFace>,
    typeface: &Arc<Typeface>,
    key: &FontFallbackKey,
  ) -> Option<Self> {
    let font = typeface.font_ref()?;
    let space_glyph = font.charmap().map(' ').unwrap_or_default().to_u32() as u16;

    Some(Self {
      face: Arc::clone(face),
      typeface: Arc::clone(typeface),
      instance: Rc::new(face.instance(typeface, &key.selection)),
      covers_all: face.range().is_entire_range(),
      metrics_override: face.descriptors.metrics_override,
      size: key.computed_size * face.descriptors.size_adjust.unwrap_or(1.0),
      specified_size: key.specified_size,
      units_per_em: font.head().ok()?.units_per_em(),
      space_glyph,
      font_metrics: OnceCell::new(),
      shaping_font: OnceCell::new(),
      small_caps: OnceCell::new(),
    })
  }

  /// This font at the size synthesized small capitals take. It scales the description's size, so
  /// `size-adjust` does not carry over.
  pub(crate) fn small_caps_font_data(&self, font_description: &FontDescription) -> Rc<Self> {
    let scaled = || Self {
      face: Arc::clone(&self.face),
      typeface: Arc::clone(&self.typeface),
      instance: Rc::clone(&self.instance),
      covers_all: self.covers_all,
      metrics_override: FontMetricsOverride::default(),
      size: (font_description.fallback.computed_size * SMALL_CAPS_FONT_SIZE_MULTIPLIER).round(),
      specified_size: self.specified_size,
      units_per_em: self.units_per_em,
      space_glyph: self.space_glyph,
      font_metrics: OnceCell::new(),
      shaping_font: OnceCell::new(),
      small_caps: OnceCell::new(),
    };

    Rc::clone(self.small_caps.get_or_init(|| Rc::new(scaled())))
  }

  /// The synthetic bold and italic the font is drawn with. A color face takes neither.
  pub(crate) fn synthesis(&self) -> RunSynthesis {
    let synthesizes = !self.typeface.is_color;

    RunSynthesis {
      embolden: (synthesizes && self.instance.synthetic_bold)
        .then(|| synthesis_embolden_strength(self.size)),
      skew: (synthesizes && self.instance.synthetic_italic).then_some(-SYNTHETIC_ITALIC_SKEW),
    }
  }

  /// The axes the font sets away from their default.
  fn variations(&self) -> &[Variation] {
    &self.instance.variations
  }

  /// The variation coordinates the face is instanced at, as user-space `(tag, value)` pairs.
  pub(crate) fn variation_settings(&self) -> impl Iterator<Item = ([u8; 4], f32)> {
    self
      .variations()
      .iter()
      .map(|variation| (variation.tag.to_be_bytes(), variation.value))
  }

  /// Where the face's variations put it on `font`'s axes.
  fn location(&self, font: &FontRef<'_>) -> Location {
    font.axes().location(
      self
        .variations()
        .iter()
        .map(|variation| (variation.tag, variation.value)),
    )
  }

  /// The box around the points of `glyph`'s outline in font units, with y up and its synthetic
  /// bold and italic applied, as Skia measures it.
  pub(crate) fn outline_bounds(&self, glyph: GlyphId) -> Option<Rect<f32>> {
    let font = self.font_ref()?;
    let outline = font.outline_glyphs().get(glyph)?;
    let mut builder = PathBuilder::new();

    draw_outline(
      &outline,
      DrawSettings::unhinted(Size::unscaled(), &self.location(&font)),
      &mut builder,
    )
    .ok()?;

    let Some(mut path) = builder.finish() else {
      return Some(Rect::default());
    };
    let synthesis = self.synthesis();

    if let Some(skew) = synthesis.skew {
      path = path.transform(Affine {
        c: -skew.to_radians().tan(),
        ..Affine::IDENTITY
      })?;
    }

    let stroke = synthesis.embolden.unwrap_or_default() / 2.0;
    let outset = stroke * f32::from(self.units_per_em) / self.size;

    Some(path.bounds().outset(outset, outset))
  }

  /// The face's variation coordinates, normalized.
  pub(crate) fn normalized_coords(&self) -> Vec<F2Dot14> {
    let Some(font) = self.font_ref() else {
      return Vec::new();
    };

    self.location(&font).coords().to_vec()
  }

  /// Blink's `SpaceWidth`: the space glyph's advance.
  pub(crate) fn space_width(&self) -> f32 {
    let Some(font) = self.font_ref() else {
      return 0.0;
    };
    let location = self.location(&font);

    font
      .glyph_metrics(Size::new(self.size), &location)
      .advance_width(GlyphId::new(u32::from(self.space_glyph)))
      .unwrap_or(0.0)
      .max(0.0)
  }

  /// Blink's `GetFontMetrics`, at the face's variation coordinates.
  pub(crate) fn font_metrics(&self) -> Option<PrimaryFontMetrics> {
    *self.font_metrics.get_or_init(|| {
      let font = self.font_ref()?;
      let location = self.location(&font);

      Some(PrimaryFontMetrics::of(
        &font,
        self.size,
        (&location).into(),
        self.metrics_override,
      ))
    })
  }

  /// The font the face reads from.
  pub(crate) fn font_ref(&self) -> Option<FontRef<'_>> {
    self.typeface.font_ref()
  }

  /// Whether the face's `unicode-range` holds `codepoint`.
  pub(crate) fn covers(&self, codepoint: u32) -> bool {
    self.covers_all || self.face.range().contains(codepoint)
  }

  /// Whether the face maps `ch` to a glyph, within its `unicode-range`.
  pub(crate) fn has_glyph(&self, ch: char) -> bool {
    self.covers(u32::from(ch))
      && self
        .font_ref()
        .is_some_and(|font| font.charmap().map(ch).is_some())
  }

  /// The face at its variation coordinates, as harfrust shapes with it, read once.
  pub(crate) fn shaping_font(&self) -> Option<&ShapingFont> {
    self
      .shaping_font
      .get_or_init(|| {
        let font = self.typeface.shaping_font()?;

        Some(if self.variations().is_empty() {
          font.clone()
        } else {
          font
            .instance_builder()
            .variations(self.variations().iter().copied())
            .build()
        })
      })
      .as_ref()
  }

  /// The harfrust plan for a segment's direction, script, language, and features, from the plans
  /// the face keeps.
  pub(crate) fn shape_plan(
    &self,
    direction: Direction,
    script: Script,
    language: Option<&Language>,
    features: &[Feature],
  ) -> Option<Arc<ShapePlan>> {
    let font = self.shaping_font()?;

    Some(
      self
        .typeface
        .shape_plan(font, direction, script, language, features),
    )
  }
}

impl Debug for SimpleFontData {
  fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
    f.debug_struct("SimpleFontData")
      .field("face", &self.face)
      .field("size", &self.size)
      .finish_non_exhaustive()
  }
}

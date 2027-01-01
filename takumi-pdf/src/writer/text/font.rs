use std::{
  hash::Hash,
  sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use rustc_hash::FxHashMap;
use skrifa::{
  Axis, FontRef, MetadataProvider, OutlineGlyphCollection,
  instance::{Location, LocationRef, NormalizedCoord, Size},
  metrics::GlyphMetrics,
  raw::{ReadError, TableProvider, types::Fixed},
  string::StringId,
};
use takumi_core::{content_key::ContentKey, geometry::Rect, style::number};
use yoke::{Yoke, Yokeable};

use crate::writer::{Data, num::FiniteF32, text::GlyphId, util::cache_key};

pub(crate) type Codepoints = Arc<OnceLock<Box<[u32]>>>;

/// An OpenType font at the variation coordinates it is embedded at, cheap to clone.
#[derive(Clone)]
pub struct Font(Arc<Repr>);

impl Font {
  /// The key of the file, the face in it and the coordinates that tell the font from another.
  pub(crate) fn id(&self) -> u128 {
    self.0.id
  }

  /// The face `index` of `data`, whose bytes `data_id` names, at `variation_coords`. `codepoints` is
  /// shared by the instances of one face.
  pub(crate) fn new_variable(
    data: Data,
    data_id: ContentKey,
    index: u32,
    variation_coords: &[(Tag, f32)],
    codepoints: Codepoints,
  ) -> Option<Self> {
    let font_info = FontInfo::new(data.as_ref(), index, variation_coords)?;

    let id = cache_key(&(data_id, index, &font_info.location));
    let yoke_data = YokeData { data, font_info };

    let font_ref_yoke = Yoke::<FontRefYoke<'static>, Box<YokeData>>::try_attach_to_cart(
      Box::new(yoke_data),
      |data| {
        let font_ref = FontRef::from_index(data.data.as_ref(), data.font_info.index)?;

        Ok::<_, ReadError>(FontRefYoke {
          glyph_metrics: font_ref.glyph_metrics(Size::unscaled(), &data.font_info.location),
          outline_glyphs: font_ref.outline_glyphs(),
          font_ref,
        })
      },
    )
    .ok()?;

    Some(Font(Arc::new(Repr {
      id,
      font_ref_yoke,
      advance_widths: Mutex::default(),
      codepoints,
      damaged_pictures: Mutex::default(),
    })))
  }

  /// Notes whether the picture of `glyph` is damaged.
  #[cfg(feature = "images")]
  pub(crate) fn note_picture(&self, glyph: GlyphId, is_damaged: bool) {
    self.pictures().insert(glyph, is_damaged);
  }

  /// Whether the picture of `glyph` is known to be sound or damaged.
  #[cfg(feature = "images")]
  pub(crate) fn has_noted_picture(&self, glyph: GlyphId) -> bool {
    self.pictures().contains_key(&glyph)
  }

  /// Whether the font carries embedded bitmap strikes (`CBDT`/`CBLC`, `sbix`, `EBDT`).
  pub(crate) fn has_bitmap_strikes(&self) -> bool {
    self.font_info().has_bitmap_strikes
  }

  /// Whether the font is the system LastResort fallback face.
  pub(crate) fn is_last_resort(&self) -> bool {
    self.font_info().is_last_resort
  }

  /// Whether the font holds a picture of `glyph` that does not decode, which its outline stands in
  /// for.
  pub(crate) fn has_damaged_picture(&self, glyph: GlyphId) -> bool {
    if !self.has_bitmap_strikes() {
      return false;
    }

    self
      .pictures()
      .get(&glyph)
      .is_some_and(|&is_damaged| is_damaged)
  }

  fn pictures(&self) -> MutexGuard<'_, FxHashMap<GlyphId, bool>> {
    self
      .0
      .damaged_pictures
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
  }

  /// Whether `glyph` has a damaged picture and nothing else to draw.
  pub(crate) fn lost_glyph(&self, glyph: GlyphId) -> bool {
    self.has_damaged_picture(glyph)
      && self
        .font_ref()
        .color_glyphs()
        .get(glyph.to_skrifa())
        .is_none()
      && super::outline::glyph_path(self, glyph).is_none()
  }

  pub(crate) fn postscript_name(&self) -> Option<&str> {
    self.font_info().postscript_name.as_deref()
  }

  pub(crate) fn font_info(&self) -> &FontInfo {
    &self.0.font_ref_yoke.backing_cart().font_info
  }

  pub(crate) fn cap_height(&self) -> Option<f32> {
    self.font_info().cap_height.map(|n| n.get())
  }

  pub(crate) fn ascent(&self) -> f32 {
    self.font_info().ascent.get()
  }

  pub(crate) fn weight(&self) -> f32 {
    self.font_info().weight.get()
  }

  pub(crate) fn stretch(&self) -> f32 {
    self.font_info().stretch.get()
  }

  pub(crate) fn descent(&self) -> f32 {
    self.font_info().descent.get()
  }

  pub(crate) fn num_glyphs(&self) -> u32 {
    self.font_info().num_glyphs
  }

  pub(crate) fn is_monospaced(&self) -> bool {
    self.font_info().is_monospaced
  }

  pub(crate) fn italic_angle(&self) -> f32 {
    self.font_info().italic_angle.get()
  }

  /// The units per em of the font.
  pub fn units_per_em(&self) -> f32 {
    self.font_info().units_per_em as f32
  }

  pub(crate) fn bbox(&self) -> Rect<f32> {
    self.font_info().global_bbox
  }

  pub(crate) fn location_ref(&self) -> LocationRef<'_> {
    (&self.font_info().location).into()
  }

  pub(crate) fn font_ref(&self) -> &FontRef<'_> {
    &self.0.font_ref_yoke.get().font_ref
  }

  pub(crate) fn glyph_metrics(&self) -> &GlyphMetrics<'_> {
    &self.0.font_ref_yoke.get().glyph_metrics
  }

  pub(crate) fn outline_glyphs(&self) -> &OutlineGlyphCollection<'_> {
    &self.0.font_ref_yoke.get().outline_glyphs
  }

  /// The lowest codepoint the font's `cmap` maps to `glyph_id`.
  pub(crate) fn codepoint(&self, glyph_id: GlyphId) -> Option<char> {
    let codepoints = self.0.codepoints.get_or_init(|| {
      let mut codepoints = vec![u32::MAX; self.num_glyphs() as usize];

      for (codepoint, glyph) in self.font_ref().charmap().mappings() {
        if let Some(slot) = codepoints.get_mut(glyph.to_u32() as usize) {
          *slot = (*slot).min(codepoint);
        }
      }

      codepoints.into_boxed_slice()
    });

    codepoints
      .get(glyph_id.to_u32() as usize)
      .copied()
      .and_then(char::from_u32)
  }

  pub(crate) fn advance_width(&self, glyph_id: GlyphId) -> Option<f32> {
    *self
      .0
      .advance_widths
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
      .entry(glyph_id)
      .or_insert_with(|| self.glyph_metrics().advance_width(glyph_id.to_skrifa()))
  }
}

/// A 4-byte OpenType tag.
#[derive(Copy, Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Tag([u8; 4]);

impl Tag {
  /// Create a new tag.
  pub fn new(tag: &[u8; 4]) -> Self {
    Self(*tag)
  }

  /// Return the value of the tag.
  pub fn get(&self) -> &[u8; 4] {
    &self.0
  }
}

struct YokeData {
  data: Data,
  font_info: FontInfo,
}

/// What the writer reads from a font once, at the coordinates it is embedded at.
pub(crate) struct FontInfo {
  index: u32,
  location: Location,
  units_per_em: u16,
  global_bbox: Rect<f32>,
  num_glyphs: u32,
  postscript_name: Option<String>,
  ascent: FiniteF32,
  descent: FiniteF32,
  cap_height: Option<FiniteF32>,
  is_monospaced: bool,
  italic_angle: FiniteF32,
  weight: FiniteF32,
  has_glyf: bool,
  has_cff: bool,
  has_cff2: bool,
  has_svg: bool,
  has_colr: bool,
  has_bitmap_strikes: bool,
  is_last_resort: bool,
  stretch: FiniteF32,
}

struct Repr {
  id: u128,
  font_ref_yoke: Yoke<FontRefYoke<'static>, Box<YokeData>>,
  /// Each glyph's advance once read: a variable font recomputes it from its variation store on
  /// every read, and a document reads the same few glyphs again and again.
  advance_widths: Mutex<FxHashMap<GlyphId, Option<f32>>>,
  /// Each glyph's lowest `cmap` codepoint, by glyph id, with `u32::MAX` for an unmapped glyph.
  codepoints: Codepoints,
  /// Whether the picture of each glyph drawn so far is damaged.
  damaged_pictures: Mutex<FxHashMap<GlyphId, bool>>,
}

impl FontInfo {
  pub(crate) fn new(data: &[u8], index: u32, var_coords: &[(Tag, f32)]) -> Option<Self> {
    let font_ref = FontRef::from_index(data, index).ok()?;
    let location = font_ref.axes().location(
      var_coords
        .iter()
        .map(|i| (skrifa::Tag::new(i.0.get()), i.1)),
    );
    let instance = Instance {
      font: &font_ref,
      location: &location,
      coordinates: var_coords,
    };

    font_ref.head().ok()?;

    let num_glyphs = font_ref.glyph_names().num_glyphs();

    let metrics = font_ref.metrics(Size::unscaled(), &location);
    let os_2 = font_ref.os2().ok();
    let ascent = FiniteF32::new(
      os_2
        .as_ref()
        .map(|s| s.s_typo_ascender() as f32)
        .unwrap_or(metrics.ascent),
    )?;
    let descent = FiniteF32::new(
      os_2
        .as_ref()
        .map(|s| s.s_typo_descender() as f32)
        .unwrap_or(metrics.descent),
    )?;
    let is_monospaced = metrics.is_monospace;
    let cap_height = metrics.cap_height.and_then(FiniteF32::new);
    // Unlike the optional cap height, the descriptor requires an italic angle, so a damaged one
    // is written as upright.
    let italic_angle = FiniteF32::new(instance.coordinate(b"slnt").unwrap_or(metrics.italic_angle))
      .or_else(|| FiniteF32::new(0.0))?;
    let weight = FiniteF32::new(
      instance
        .coordinate(b"wght")
        .unwrap_or_else(|| font_ref.attributes().weight.value()),
    )?;
    let stretch = FiniteF32::new(instance.coordinate(b"wdth").map_or_else(
      || font_ref.attributes().stretch.ratio(),
      |width| width / 100.0,
    ))?;
    let units_per_em = metrics.units_per_em;

    let global_bbox = metrics
      .bounds
      .and_then(|b| Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max))
      .unwrap_or(Rect::from_xywh(
        0.0,
        0.0,
        units_per_em as f32,
        units_per_em as f32,
      )?);

    let postscript_name = instance.postscript_name();
    let is_last_resort = postscript_name.as_deref() == Some("LastResort");
    let has_glyf = font_ref.glyf().is_ok();
    let has_cff = font_ref.cff().is_ok();
    let has_cff2 = font_ref.cff2().is_ok();
    let has_svg = font_ref.svg().is_ok();
    let has_colr = font_ref.colr().is_ok();
    let has_bitmap_strikes = font_ref.bitmap_strikes().format().is_some();

    Some(FontInfo {
      index,
      location,
      num_glyphs,
      units_per_em,
      postscript_name,
      ascent,
      cap_height,
      has_glyf,
      has_cff,
      has_cff2,
      has_svg,
      has_colr,
      has_bitmap_strikes,
      is_last_resort,
      descent,
      is_monospaced,
      weight,
      stretch,
      italic_angle,
      global_bbox,
    })
  }

  pub(crate) fn can_be_cid_font(&self) -> bool {
    self.has_cff || self.has_glyf || self.has_cff2
  }

  pub(crate) fn has_svg(&self) -> bool {
    self.has_svg
  }

  pub(crate) fn has_colr(&self) -> bool {
    self.has_colr
  }
}

/// A font at the variation coordinates it is embedded at.
struct Instance<'a> {
  font: &'a FontRef<'a>,
  location: &'a Location,
  coordinates: &'a [(Tag, f32)],
}

impl Instance<'_> {
  /// The coordinate on the axis of `tag`, `None` for a font without it.
  fn coordinate(&self, tag: &[u8; 4]) -> Option<f32> {
    let axis = self.font.axes().get_by_tag(skrifa::Tag::new(tag))?;

    Some(self.coordinate_on(&axis))
  }

  /// The coordinate skrifa draws at: 16.16 fixed-point, NaN as zero, and an axis whose maximum is
  /// under its minimum pinned to the minimum.
  fn coordinate_on(&self, axis: &Axis) -> f32 {
    self
      .coordinates
      .iter()
      .rfind(|(tag, _)| skrifa::Tag::new(tag.get()) == axis.tag())
      .map_or(axis.default_value(), |&(_, value)| {
        let drawn = Fixed::from_f64(f64::from(value)).to_f64() as f32;
        drawn.clamp(axis.min_value(), axis.max_value().max(axis.min_value()))
      })
  }

  /// The PostScript name, which a variable font generates away from its default instance.
  /// <https://adobe-type-tools.github.io/font-tech-notes/pdfs/5902.AdobePSNameGeneration.pdf>
  fn postscript_name(&self) -> Option<String> {
    let postscript = |id| postscript_characters(&self.name(id)?);
    let name = postscript(StringId::POSTSCRIPT_NAME);

    if self
      .location
      .coords()
      .iter()
      .all(|coord| *coord == NormalizedCoord::ZERO)
    {
      return name;
    }

    // Google Fonts serves files without a prefix or a typographic family, whose family name then
    // holds the default style, as in "Noto Sans TC Thin". The PostScript name sets it apart.
    let mut generated = self
      .alphanumeric_name(StringId::VARIATIONS_POSTSCRIPT_NAME_PREFIX)
      .or_else(|| alphanumeric(name.as_deref()?.split('-').next()?))
      .or_else(|| self.alphanumeric_name(StringId::TYPOGRAPHIC_FAMILY_NAME))
      .or_else(|| self.alphanumeric_name(StringId::FAMILY_NAME))?;
    let named = self
      .font
      .named_instances()
      .iter()
      .find(|named| named.location().coords() == self.location.coords());

    if let Some(named) = named {
      if let Some(name) = named.postscript_name_id().and_then(postscript) {
        return Some(name);
      }
      if let Some(style) = self.alphanumeric_name(named.subfamily_name_id()) {
        return Some(format!("{generated}-{style}"));
      }
    }

    for axis in self.font.axes().iter() {
      let coordinate = self.coordinate_on(&axis);

      if coordinate != axis.default_value() {
        generated.push('_');
        generated.push_str(&fixed_decimal(coordinate));
        generated.push_str(axis.tag().to_string().trim_end());
      }
    }
    Some(generated)
  }

  fn name(&self, id: StringId) -> Option<String> {
    self
      .font
      .localized_strings(id)
      .english_or_first()
      .map(|name| name.to_string())
      .filter(|name| !name.is_empty())
  }

  /// The name with only the letters and digits a generated PostScript name takes.
  fn alphanumeric_name(&self, id: StringId) -> Option<String> {
    alphanumeric(&self.name(id)?)
  }
}

/// The characters of `name` that a PostScript name takes, `None` without any.
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/name#name-ids>
fn postscript_characters(name: &str) -> Option<String> {
  let kept: String = name
    .chars()
    .filter(|char| char.is_ascii_graphic() && !"[](){}<>/%".contains(*char))
    .collect();
  (!kept.is_empty()).then_some(kept)
}

/// The fewest decimals that read back as the 16.16 fixed-point number `coordinate` is, without a
/// zero before the point.
fn fixed_decimal(coordinate: f32) -> String {
  let fixed = Fixed::from_f64(f64::from(coordinate));
  let text = (0..5)
    .map(|decimals| format!("{coordinate:.decimals$}"))
    .find(|text| number::parse(text).is_some_and(|value| Fixed::from_f64(value) == fixed))
    .unwrap_or_else(|| format!("{coordinate:.5}"));

  if coordinate.abs() < 1.0 {
    text.replacen("0.", ".", 1)
  } else {
    text
  }
}

/// The letters and digits of `name`, `None` without any.
fn alphanumeric(name: &str) -> Option<String> {
  let kept: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
  (!kept.is_empty()).then_some(kept)
}

/// A yoke so that we can attach a `FontRef` object to the corresponding `Font`,
/// without running into lifetime issues.
#[derive(Yokeable, Clone)]
struct FontRefYoke<'a> {
  pub font_ref: FontRef<'a>,
  pub glyph_metrics: GlyphMetrics<'a>,
  pub outline_glyphs: OutlineGlyphCollection<'a>,
}

#[cfg(test)]
mod tests {
  use std::{fs, path::Path, sync::Arc};

  use skrifa::{FontRef, MetadataProvider, raw::types::Fixed};

  use takumi_core::resources::font::FontSource;

  use super::{
    Codepoints, Data, Font, FontInfo, GlyphId, Tag, fixed_decimal, postscript_characters,
  };

  fn font(path: &str) -> Vec<u8> {
    fs::read(
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../assets/fonts")
        .join(path),
    )
    .expect("read font")
  }

  #[test]
  fn a_postscript_name_keeps_only_its_own_characters() {
    assert_eq!(
      postscript_characters("Aé (Bold)/B-1.5").as_deref(),
      Some("ABoldB-1.5")
    );
    assert_eq!(postscript_characters("é"), None);
  }

  #[test]
  fn a_coordinate_takes_the_fewest_decimals_that_tell_it_apart() {
    for (value, expected) in [
      (0.1, ".1"),
      (-0.5, "-.5"),
      (0.0, "0"),
      (10.5, "10.5"),
      (450.0, "450"),
      (-12.5, "-12.5"),
      (1.0 / 65536.0, ".00002"),
    ] {
      let drawn = Fixed::from_f64(value).to_f64() as f32;

      assert_eq!(fixed_decimal(drawn), expected);
    }
  }

  fn archivo() -> Vec<u8> {
    font("archivo/Archivo-VariableFont_wdth,wght.ttf")
  }

  /// Rewrites the `fvar` record of the axis `tag`.
  fn patch_axis(data: &mut [u8], tag: &[u8; 4], new_tag: &[u8; 4], range: [f64; 3]) {
    let table = FontRef::new(data)
      .expect("parse font")
      .table_directory
      .table_records()
      .iter()
      .find(|record| record.tag() == skrifa::Tag::new(b"fvar"))
      .map(|record| record.offset() as usize)
      .expect("fvar table");
    let axes = table + usize::from(u16::from_be_bytes([data[table + 4], data[table + 5]]));
    let size = usize::from(u16::from_be_bytes([data[table + 10], data[table + 11]]));
    let record = (axes..)
      .step_by(size)
      .find(|&record| data[record..record + 4] == *tag)
      .expect("axis");
    data[record..record + 4].copy_from_slice(new_tag);
    for (index, value) in range.into_iter().enumerate() {
      let start = record + 4 + index * 4;
      data[start..start + 4].copy_from_slice(&Fixed::from_f64(value).to_be_bytes());
    }
  }

  fn info(data: &[u8], coordinates: &[(&[u8; 4], f32)]) -> FontInfo {
    let coordinates: Vec<_> = coordinates
      .iter()
      .map(|&(tag, value)| (Tag::new(tag), value))
      .collect();
    FontInfo::new(data, 0, &coordinates).expect("font info")
  }

  fn postscript_name(data: &[u8], coordinates: &[(&[u8; 4], f32)]) -> String {
    info(data, coordinates)
      .postscript_name
      .expect("PostScript name")
  }

  #[test]
  fn files_of_equal_names_and_metrics_are_two_fonts() {
    let first = archivo();
    let mut second = first.clone();

    *second.last_mut().expect("font bytes") ^= 1;

    let id = |data: &[u8]| {
      Font::new_variable(
        data.to_vec().into(),
        FontSource::hash(data),
        0,
        &[(Tag::new(b"wght"), 500.0)],
        Codepoints::default(),
      )
      .expect("font")
      .id()
    };

    assert_eq!(id(&first), id(&first));
    assert_ne!(id(&first), id(&second));
  }

  #[test]
  fn advance_widths_cache_only_glyphs_used_in_the_pdf() {
    let data = Data::from(archivo());
    let data_id = FontSource::hash(data.as_ref());
    let font = Font::new_variable(data, data_id, 0, &[], Codepoints::default()).expect("font");
    let glyph = GlyphId::new(1);
    assert!(font.advance_width(glyph).is_some());
    assert_eq!(
      font.advance_width(glyph),
      font.glyph_metrics().advance_width(glyph.to_skrifa())
    );
    assert_eq!(font.0.advance_widths.lock().expect("width cache").len(), 1);
  }

  #[test]
  fn variation_instances_use_the_same_reverse_cmap() {
    let data = Data::from(archivo());
    let data_id = FontSource::hash(data.as_ref());
    let codepoints = Codepoints::default();
    let regular =
      Font::new_variable(data.clone(), data_id, 0, &[], codepoints.clone()).expect("font");
    let bold = Font::new_variable(
      data,
      data_id,
      0,
      &[(Tag::new(b"wght"), 700.0)],
      codepoints.clone(),
    )
    .expect("font");
    let glyph = regular.font_ref().charmap().map('A').expect("A in font");
    let glyph = GlyphId::new(glyph.to_u32());

    assert_eq!(regular.codepoint(glyph), Some('A'));
    assert_eq!(bold.codepoint(glyph), Some('A'));
    assert!(Arc::ptr_eq(&regular.0.codepoints, &bold.0.codepoints));
  }

  #[test]
  fn an_inverted_axis_clamps_to_its_minimum() {
    let mut data = archivo();
    patch_axis(&mut data, b"wght", b"wght", [900.0, 400.0, 800.0]);
    // A width no named instance takes, so the name lists the coordinates.
    let info = info(&data, &[(b"wght", 500.0), (b"wdth", 70.0)]);
    assert_eq!(info.weight.get(), 900.0);
    let name = info.postscript_name.expect("PostScript name");
    assert!(name.contains("_900wght"), "{name}");
  }

  #[test]
  fn a_nan_coordinate_is_the_zero_it_is_drawn_at() {
    let data = font("geist/geist-latin-wght-300-800.ttf");
    assert_eq!(
      postscript_name(&data, &[(b"wght", f32::NAN)]),
      postscript_name(&data, &[(b"wght", 0.0)])
    );
  }

  #[test]
  fn a_coordinate_that_rounds_to_the_default_is_not_listed() {
    let mut data = archivo();
    patch_axis(&mut data, b"wdth", b"slnt", [-10.0, 0.0, 0.0]);
    assert_eq!(
      postscript_name(&data, &[(b"wght", 650.0), (b"slnt", -0.000001)]),
      postscript_name(&data, &[(b"wght", 650.0)])
    );
  }
}

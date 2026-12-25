use std::{
  fmt::{Debug, Formatter},
  hash::{Hash, Hasher},
  ops::Deref,
  sync::{
    Arc, OnceLock,
    atomic::{AtomicU32, Ordering},
  },
};

use skrifa::{
  Axis, FontRef, MetadataProvider, OutlineGlyphCollection,
  instance::{Location, LocationRef, NormalizedCoord, Size},
  metrics::GlyphMetrics,
  raw::{ReadError, TableProvider, types::Fixed},
  string::StringId,
};
use takumi_core::geometry::Rect;
use yoke::{Yoke, Yokeable};

use crate::writer::{Data, num::FiniteF32, text::GlyphId, util::Prehashed};

/// An OpenType font. Can be a TrueType, OpenType font or a TrueType collection.
/// It holds a reference to the underlying data as well as some basic information
/// about the font.
///
/// Cloning and hashing this type is cheap.
#[derive(Clone, Hash, Eq, PartialEq)]
pub struct Font(Arc<Prehashed<Repr>>);

impl Font {
  /// Create a new font from some data. If you want to create a variable font at a specific
  /// location, use [`Font::new_variable`] instead.
  ///
  /// The `index` indicates the index that should be
  /// associated with this font for TrueType collections, otherwise this value should be
  /// set to 0.
  ///
  /// Returns `None` if the index is invalid or the font couldn't be read.
  pub fn new(data: Data, index: u32) -> Option<Self> {
    Self::new_variable(data, index, &[])
  }

  /// Like [`Font::new`], creates a new font from some data, but allows you to specify
  /// variation coordinates in case the font is variable.
  pub fn new_variable(data: Data, index: u32, variation_coords: &[(Tag, f32)]) -> Option<Self> {
    let font_info = FontInfo::new(data.as_ref(), index, variation_coords)?;

    Font::new_with_info(data.clone(), Arc::new(font_info))
  }

  fn new_with_info(data: Data, font_info: Arc<FontInfo>) -> Option<Self> {
    let yoke_data = YokeData {
      data: data.0.clone(),
      location: font_info.location.clone(),
    };

    let font_ref_yoke = Yoke::<FontRefYoke<'static>, Box<YokeData>>::try_attach_to_cart(
      Box::new(yoke_data),
      |data| {
        let font_ref = FontRef::from_index(data.data.as_ref().as_ref(), font_info.index)?;

        Ok::<_, ReadError>(FontRefYoke {
          font_ref: font_ref.clone(),
          glyph_metrics: font_ref.glyph_metrics(Size::unscaled(), &data.location),
          outline_glyphs: font_ref.outline_glyphs(),
        })
      },
    )
    .ok()?;

    Some(Font(Arc::new(Prehashed::new(Repr {
      font_data: data,
      font_ref_yoke,
      font_info,
      advance_widths: AdvanceWidths::default(),
      codepoints: OnceLock::new(),
    }))))
  }

  pub(crate) fn postscript_name(&self) -> Option<&str> {
    self.0.font_info.postscript_name.as_deref()
  }

  /// Return the index of the font.
  pub(crate) fn index(&self) -> u32 {
    self.font_info().index
  }

  pub(crate) fn font_info(&self) -> Arc<FontInfo> {
    self.0.font_info.clone()
  }

  pub(crate) fn variation_coordinates(&self) -> &[(Tag, FiniteF32)] {
    &self.0.font_info.var_coords
  }

  pub(crate) fn cap_height(&self) -> Option<f32> {
    self.0.font_info.cap_height.map(|n| n.get())
  }

  pub(crate) fn ascent(&self) -> f32 {
    self.0.font_info.ascent.get()
  }

  pub(crate) fn weight(&self) -> f32 {
    self.0.font_info.weight.get()
  }

  pub(crate) fn stretch(&self) -> f32 {
    self.0.font_info.stretch.get()
  }

  pub(crate) fn descent(&self) -> f32 {
    self.0.font_info.descent.get()
  }

  pub(crate) fn num_glyphs(&self) -> u32 {
    self.0.font_info.num_glyphs
  }

  pub(crate) fn is_monospaced(&self) -> bool {
    self.0.font_info.is_monospaced
  }

  pub(crate) fn italic_angle(&self) -> f32 {
    self.0.font_info.italic_angle.get()
  }

  /// The units per em of the font.
  pub fn units_per_em(&self) -> f32 {
    self.0.font_info.units_per_em as f32
  }

  pub(crate) fn bbox(&self) -> Rect<f32> {
    self.0.font_info.global_bbox
  }

  pub(crate) fn location_ref(&self) -> LocationRef<'_> {
    (&self.0.font_info.location).into()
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

  pub(crate) fn font_data(&self) -> Data {
    self.0.font_data.clone()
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
    self
      .0
      .advance_widths
      .get_or_read(glyph_id.to_u32(), self.num_glyphs(), || {
        self.glyph_metrics().advance_width(glyph_id.to_skrifa())
      })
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

impl Debug for Font {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    write!(f, "Font {{..}}")
  }
}

struct YokeData {
  data: Arc<dyn AsRef<[u8]> + Send + Sync>,
  location: Location,
}

impl Deref for YokeData {
  type Target = YokeData;

  fn deref(&self) -> &Self::Target {
    self
  }
}

/// `FontInfo` holds basic information about the font which is necessary
/// to distinguish a `Font` object from others. The `Hash` implementation
/// of the `Font` struct solely depends on its `FontInfo` object. The reason
/// we do this is to avoid hashing the whole font, which can be dozens of megabytes.
/// Instead, we parse the most basic information as well as additional distinguishing
/// information, such as the font name and the checksum, and has this instead.
/// This is much faster, and since we also include the checksum, the odds of two
/// different fonts ending up with the same hash is pretty much zero.
#[derive(Debug, Hash, Eq, PartialEq)]
pub(crate) struct FontInfo {
  index: u32,
  checksum: u32,
  data_len: usize,
  // `location` is derived from `var_coords`, but we need to store `var_coords` it explicitly
  // so we can later pass it to the subsetter.
  var_coords: Vec<(Tag, FiniteF32)>,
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
  stretch: FiniteF32,
}

struct Repr {
  font_info: Arc<FontInfo>,
  font_data: Data,
  font_ref_yoke: Yoke<FontRefYoke<'static>, Box<YokeData>>,
  /// Each glyph's advance once read: a variable font recomputes it from its variation store on
  /// every read, and a document reads the same few glyphs again and again.
  advance_widths: AdvanceWidths,
  /// Each glyph's lowest `cmap` codepoint, by glyph id, with `u32::MAX` for an unmapped glyph.
  codepoints: OnceLock<Box<[u32]>>,
}

/// Each glyph's advance once read, by glyph id: a variable font recomputes it from its variation
/// store on every read, and a document reads the same few glyphs again and again.
#[derive(Default)]
struct AdvanceWidths(OnceLock<Box<[AtomicU32]>>);

impl AdvanceWidths {
  /// The bits of a glyph not read yet, a NaN no advance takes.
  const UNREAD: u32 = u32::MAX;
  /// The bits of a glyph without an advance, another NaN no advance takes.
  const MISSING: u32 = u32::MAX - 1;

  /// The advance of `glyph` among `glyphs`, reading it with `read` the first time.
  fn get_or_read(
    &self,
    glyph: u32,
    glyphs: u32,
    read: impl FnOnce() -> Option<f32>,
  ) -> Option<f32> {
    let slots = self
      .0
      .get_or_init(|| (0..glyphs).map(|_| AtomicU32::new(Self::UNREAD)).collect());
    let Some(slot) = slots.get(glyph as usize) else {
      return read();
    };

    match slot.load(Ordering::Relaxed) {
      Self::UNREAD => {
        let width = read();

        slot.store(width.map_or(Self::MISSING, f32::to_bits), Ordering::Relaxed);
        width
      }
      Self::MISSING => None,
      bits => Some(f32::from_bits(bits)),
    }
  }
}

impl Hash for Repr {
  fn hash<H: Hasher>(&self, state: &mut H) {
    // We assume that if the font info is distinct, the font itself is distinct as well. This
    // doesn't have to be the case: while the font does have a checksum, it's "only" a
    // u32. The proper way would be to hash the whole font data, but this is just too expensive.
    // However, the odds of the checksum AND all font metrics (including font name) being the same
    // with the font being different is diminishingly low.
    self.font_info.hash(state);
  }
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
    let data_len = data.len();
    let checksum = font_ref.head().ok()?.checksum_adjustment();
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
    let has_glyf = font_ref.glyf().is_ok();
    let has_cff = font_ref.cff().is_ok();
    let has_cff2 = font_ref.cff2().is_ok();

    Some(FontInfo {
      index,
      data_len,
      checksum,
      var_coords: var_coords
        .iter()
        .map(|v| (v.0, FiniteF32::new(v.1).unwrap_or_default()))
        .collect(),
      location,
      num_glyphs,
      units_per_em,
      postscript_name,
      ascent,
      cap_height,
      has_glyf,
      has_cff,
      has_cff2,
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
    let Some(mut generated) = self
      .alphanumeric_name(StringId::VARIATIONS_POSTSCRIPT_NAME_PREFIX)
      .or_else(|| alphanumeric(name.as_deref()?.split('-').next()?))
      .or_else(|| self.alphanumeric_name(StringId::TYPOGRAPHIC_FAMILY_NAME))
      .or_else(|| self.alphanumeric_name(StringId::FAMILY_NAME))
    else {
      return None;
    };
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
    .find(|text| {
      text
        .parse()
        .is_ok_and(|value| Fixed::from_f64(value) == fixed)
    })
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
  use std::{fs, path::Path};

  use skrifa::{FontRef, raw::types::Fixed};

  use super::{FontInfo, Tag, fixed_decimal, postscript_characters};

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

//! The node, font, and image inputs a binding deserializes from JS before handing them to takumi.

use std::{
  collections::{BTreeSet, HashMap, HashSet},
  sync::Arc,
};

#[cfg(feature = "wasm")]
use js_sys::{ArrayBuffer, Reflect, Uint8Array};
use serde::{Deserialize, Deserializer, de::Error as DeError};
use serde_bytes::ByteBuf;
#[cfg(feature = "wasm")]
use serde_wasm_bindgen::{Error as JsError, from_value};
#[cfg(feature = "json")]
use takumi_core::layout::node::Node;
use takumi_core::{
  Cache, Fonts,
  resources::{
    font::{
      FontError, FontOverride, FontResource, FontSource, LoadedFont, PendingFontFace,
      RegisteredFamily, RegisteredSource,
    },
    image::{ImageCacheMode, ImageSource as DecodedImage, is_svg_bytes},
    unicode_range::UnicodeRange,
  },
  style::{FontStyle as CssFontStyle, FromCssStr},
};
#[cfg(feature = "wasm")]
use wasm_bindgen::{JsCast, JsValue};

use crate::registrations::FontRegistrations;

/// The node tree in `json`, failing with the message reading the tree from an object reports,
/// which carries no line and column.
#[cfg(feature = "json")]
pub fn node_from_json(json: &str) -> Result<Node, String> {
  serde_json::from_str(json).map_err(|error| {
    let message = error.to_string();
    let position = format!(" at line {} column {}", error.line(), error.column());

    message
      .strip_suffix(&position)
      .map_or(message.clone(), str::to_owned)
  })
}

/// A font a render's `fonts` list names, described before its bytes arrive.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedFont {
  /// The key it registers under.
  key: String,
  name: Option<String>,
  weight: Option<f64>,
  style: Option<FontStyle>,
  unicode_range: Option<Vec<(u32, u32)>>,
}

/// A render's `fonts` list as a needs pass reads it.
pub struct ListedFonts {
  pending: Vec<PendingFontFace>,
  /// The families a render falls back through, in order.
  /// Approximate: an unnamed font not held yet, such as a URL, is left out.
  pub families: Option<Vec<String>>,
  len: usize,
  /// The listed `unicodeRange` subsets still loading.
  subsets: Vec<usize>,
}

impl ListedFonts {
  /// `listed` read against `registrations`, which know the fonts a renderer still holds.
  pub fn read(registrations: &FontRegistrations, listed: Vec<ListedFont>) -> Self {
    let len = listed.len();
    let mut pending = Vec::new();
    let mut families: Vec<String> = Vec::new();
    let mut subsets = Vec::new();

    for (id, font) in listed.into_iter().enumerate() {
      if let Some(held) = registrations.families(&font.key) {
        families.extend(held.iter().map(|family| family.name.clone()));
        continue;
      }

      let Some(name) = font.name.filter(|name| !name.is_empty()) else {
        continue;
      };
      let mut face = PendingFontFace::new(id, name.as_str());

      families.push(name);

      if let Some(weight) = font.weight {
        face = face.weight(weight as f32, weight as f32);
      }

      if let Some(FontStyle(style)) = font.style {
        face = face.style(style);
      }

      if let Some(ranges) = font.unicode_range.filter(|ranges| !ranges.is_empty()) {
        subsets.push(id);
        face = face.unicode_range(
          ranges
            .into_iter()
            .map(|(from, to)| UnicodeRange::new(from, to))
            .collect(),
        );
      }

      pending.push(face);
    }

    let mut seen = HashSet::new();

    families.retain(|family| seen.insert(family.clone()));

    Self {
      pending,
      families: (!families.is_empty()).then_some(families),
      len,
      subsets,
    }
  }

  /// `fonts` with every listed font still loading registered as a pending face.
  pub fn fonts(&self, fonts: &Fonts) -> Fonts {
    let mut fonts = fonts.clone();

    for face in &self.pending {
      fonts.register_pending(face.clone());
    }

    fonts
  }

  /// The ids of the listed fonts a render loads, without the `unicodeRange` subsets it does not reach.
  /// <https://drafts.csswg.org/css-fonts-4/#unicode-range-desc>
  pub fn to_load(&self, faces: &BTreeSet<usize>) -> Vec<usize> {
    (0..self.len)
      .filter(|id| !self.subsets.contains(id) || faces.contains(id))
      .collect()
  }
}

/// How to register a font's bytes, each field overriding what the file says.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FontOptions {
  /// The family name to register the font under.
  name: Option<String>,
  /// The font weight, e.g. 400 or 700.
  weight: Option<f64>,
  /// The font style.
  style: Option<FontStyle>,
  /// Inclusive codepoint ranges the font serves, as `@font-face` `unicode-range`.
  unicode_range: Option<Vec<(u32, u32)>>,
  /// Deprecated: the codepoint ranges in place of `unicodeRange`.
  ranges: Option<Vec<(u32, u32)>>,
  /// Deprecated: the family to register under in place of `name`.
  subset_of: Option<String>,
  /// CSS generic family keyword this font resolves for.
  generic: Option<String>,
}

impl FontOptions {
  /// A font resource over `bytes` with these overrides applied.
  pub fn resource<'a>(
    &self,
    bytes: impl Into<FontSource<'a>>,
  ) -> Result<FontResource<'a>, FontError> {
    let resource = FontResource::new(bytes)
      .override_info(FontOverride {
        family_name: self
          .subset_of
          .as_deref()
          .or(self.name.as_deref())
          .map(Into::into),
        weight: self.weight.map(|weight| weight as f32),
        style: self.style.map(|style| style.0),
        ..Default::default()
      })
      .unicode_range(self.served_ranges().collect());

    match &self.generic {
      Some(generic) => Ok(resource.generic_family(generic.parse()?)),
      None => Ok(resource),
    }
  }

  /// The codepoints the font serves, from `unicodeRange` or else the deprecated `ranges`.
  fn served_ranges(&self) -> impl Iterator<Item = UnicodeRange> + '_ {
    self
      .unicode_range
      .as_ref()
      .or(self.ranges.as_ref())
      .into_iter()
      .flatten()
      .map(|&(from, to)| UnicodeRange::new(from, to))
  }
}

/// Details for loading a custom font.
pub struct FontDetails {
  /// The raw font bytes.
  data: ByteBuf,
  /// How to register the bytes.
  options: FontOptions,
}

/// Font input, either a details object or raw bytes.
pub enum Font {
  /// Font loaded with detailed configuration.
  Object(FontDetails),
  /// Raw font bytes.
  Buffer(ByteBuf),
}

#[cfg(feature = "wasm")]
impl Font {
  /// Reads a font input from JavaScript, copying its bytes into wasm memory once.
  pub fn from_js(value: JsValue) -> Result<Self, JsError> {
    if let Some(bytes) = js_bytes(&value) {
      return Ok(Self::Buffer(ByteBuf::from(bytes)));
    }

    let data = Reflect::get(&value, &JsValue::from_str("data")).unwrap_or(JsValue::UNDEFINED);
    let data = js_bytes(&data)
      .ok_or_else(|| JsError::new("Expected font data as an ArrayBuffer or Uint8Array"))?;

    Ok(Self::Object(FontDetails {
      data: ByteBuf::from(data),
      options: from_value(value)?,
    }))
  }
}

/// The bytes of a `Uint8Array` or `ArrayBuffer`, copied out of JavaScript memory.
#[cfg(feature = "wasm")]
fn js_bytes(value: &JsValue) -> Option<Vec<u8>> {
  if let Some(array) = value.dyn_ref::<Uint8Array>() {
    return Some(array.to_vec());
  }

  value
    .dyn_ref::<ArrayBuffer>()
    .map(|buffer| Uint8Array::new(buffer).to_vec())
}

/// A `font-style` value parsed from its CSS text.
#[derive(Clone, Copy)]
struct FontStyle(CssFontStyle);

impl<'de> Deserialize<'de> for FontStyle {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: Deserializer<'de>,
  {
    let value = String::deserialize(deserializer)?;
    Ok(Self(
      CssFontStyle::from_css_str(&value).map_err(D::Error::custom)?,
    ))
  }
}

/// An image keyed by the `src` nodes reference it with.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageSource {
  /// The source URL of the image.
  src: Arc<str>,
  /// The raw image bytes.
  data: ByteBuf,
  /// Cache policy for the decoded image. Defaults to `"auto"`.
  cache: Option<ImageCacheMode>,
}

/// Keeps the SVG images a needs pass reads, whose `text` elements the fonts draw.
pub fn retain_svg(images: &mut Option<Vec<ImageSource>>) {
  if let Some(images) = images {
    images.retain(|image| is_svg_bytes(&image.data));
  }
}

/// What registering one font adds, and the font file it holds.
pub struct RegisteredFont {
  /// The families it produced.
  pub families: Vec<RegisteredFamily>,
  /// The font file and descriptors it drew its faces from.
  pub source: RegisteredSource,
  /// The bytes of its decoded font data.
  pub bytes: u64,
  /// Its faces, which no registry holds yet.
  pub font: LoadedFont,
}

/// Decodes a font input into faces that no registry holds yet.
pub fn load_font(fonts: &mut Fonts, font: Font) -> Result<RegisteredFont, FontError> {
  match font {
    Font::Buffer(buffer) => load_resource(fonts, FontResource::new(buffer.into_vec())),
    Font::Object(details) => {
      load_resource(fonts, details.options.resource(details.data.into_vec())?)
    }
  }
}

/// Decodes `resource` into faces that no registry holds yet, sharing the bytes `fonts` decoded.
pub fn load_resource(
  fonts: &mut Fonts,
  resource: FontResource<'_>,
) -> Result<RegisteredFont, FontError> {
  let resource = match fonts.resolved(&resource) {
    Some(resolved) => resolved,
    None => resource.into_resolved()?.into_owned(),
  };

  RegisteredFont::load(fonts, resource)
}

impl RegisteredFont {
  /// Decodes `resource`, which [`FontResource::into_resolved`] or [`Fonts::resolved`] gave.
  pub fn load(fonts: &mut Fonts, resource: FontResource<'_>) -> Result<Self, FontError> {
    let source = resource
      .registered_source()
      .ok_or(FontError::UnsupportedFormat)?;
    let bytes = resource.byte_len() as u64;
    let font = fonts.load(resource)?;

    Ok(Self {
      families: font.families(),
      source,
      bytes,
      font,
    })
  }
}

/// Decodes the per-render image inputs into a `src`-keyed map, warning of and leaving out each one that fails.
pub fn decode_images(cache: &Cache, sources: &[ImageSource]) -> HashMap<Arc<str>, DecodedImage> {
  let mut images: HashMap<_, _> = sources
    .iter()
    .filter_map(
      |source| match cache.decode_image(&source.data, source.cache.unwrap_or_default()) {
        Ok(image) => Some((source.src.clone(), image)),
        Err(error) => {
          log::warn!(target: "takumi::image", "Failed to decode the image {}, so it is left out: {error}", source.src);

          None
        }
      },
    )
    .collect();
  // A node's `src` loses the whitespace around it, so its key is found without it too.
  let trimmed: Vec<_> = images
    .iter()
    .filter(|(src, _)| src.trim_ascii().len() != src.len())
    .map(|(src, image)| (Arc::from(src.trim_ascii()), image.clone()))
    .collect();

  for (src, image) in trimmed {
    images.entry(src).or_insert(image);
  }

  images
}

#[cfg(test)]
mod tests {
  use super::*;

  fn served_ranges(json: &str) -> Vec<UnicodeRange> {
    let options: FontOptions = serde_json::from_str(json).unwrap();

    options.served_ranges().collect()
  }

  #[test]
  fn reads_the_deprecated_ranges_when_unicode_range_is_absent() {
    assert_eq!(
      served_ranges(r#"{ "ranges": [[65, 90]] }"#),
      [UnicodeRange::new(65, 90)]
    );
    assert_eq!(
      served_ranges(r#"{ "unicodeRange": [[48, 57]], "ranges": [[65, 90]] }"#),
      [UnicodeRange::new(48, 57)]
    );
  }

  #[test]
  fn an_image_key_with_surrounding_whitespace_also_matches_without_it() {
    let sources = [ImageSource {
      src: " a.svg\n".into(),
      data: ByteBuf::from(*b"<svg xmlns=http://www.w3.org/2000/svg width=1 height=1/>"),
      cache: None,
    }];
    let images = decode_images(&Cache::default(), &sources);

    assert!(images.contains_key("a.svg"));
    assert!(images.contains_key(" a.svg\n"));
  }
}

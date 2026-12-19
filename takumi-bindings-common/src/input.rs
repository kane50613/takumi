//! The node, font, and image inputs a binding deserializes from JS before handing them to takumi.

use std::{
  collections::{HashMap, HashSet},
  sync::Arc,
};

#[cfg(feature = "wasm")]
use js_sys::{ArrayBuffer, Reflect, Uint8Array};
use serde::{Deserialize, Deserializer, de::Error as DeError};
use serde_bytes::ByteBuf;
#[cfg(feature = "wasm")]
use serde_wasm_bindgen::{Error as JsError, from_value};
#[cfg(all(feature = "json", feature = "html"))]
use takumi_core::html::{FromHtmlOptions, parse_element};
use takumi_core::layout::node::RgbaImage;
use takumi_core::{
  Cache, Fonts,
  diagnostics::{self, Warning},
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
#[cfg(all(feature = "json", feature = "html"))]
use crate::source_cache::ParsedSource;

/// The element tree in `json` and the CSS of its `<style>` elements, failing with the message
/// reading the tree from an object reports, which carries no line and column.
#[cfg(all(feature = "json", feature = "html"))]
pub fn element_from_json(json: &str) -> Result<ParsedSource, String> {
  let mut deserializer = serde_json::Deserializer::from_str(json);
  let parsed =
    parse_element(&mut deserializer, FromHtmlOptions::default()).map_err(json_message)?;

  deserializer.end().map_err(json_message)?;

  Ok((parsed.node, parsed.css))
}

/// The message of `error` without the line and column JSON text has and an object does not.
#[cfg(feature = "json")]
fn json_message(error: serde_json::Error) -> String {
  let message = error.to_string();
  let position = format!(" at line {} column {}", error.line(), error.column());

  message
    .strip_suffix(&position)
    .map_or(message.clone(), str::to_owned)
}

/// A font a render's `fonts` list names, described before its bytes arrive.
#[derive(Clone)]
pub struct ListedFont {
  /// The key it registers under.
  pub key: String,
  pub options: FontOptions,
}

impl ListedFont {
  /// The font under `key` with no descriptors, so a read reaches the family after it.
  pub fn bare(key: String) -> Self {
    Self {
      key,
      options: FontOptions::default(),
    }
  }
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

      let options = font.options;
      let Some(name) = options.name.filter(|name| !name.is_empty()) else {
        continue;
      };
      let mut face = PendingFontFace::new(id, name.as_str());

      families.push(name);

      if let Some(weight) = options.weight {
        face = face.weight(weight as f32, weight as f32);
      }

      if let Some(FontStyle(style)) = options.style {
        face = face.style(style);
      }

      if let Some(ranges) = options.unicode_range.filter(|ranges| !ranges.is_empty()) {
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
  pub fn to_load(&self, faces: &[usize]) -> Vec<usize> {
    (0..self.len)
      .filter(|id| !self.subsets.contains(id) || faces.binary_search(id).is_ok())
      .collect()
  }
}

/// How to register a font's bytes, each field overriding what the file says.
#[derive(Deserialize, Default, Clone)]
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
        family_name: self.name.as_deref().map(Into::into),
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

  /// Whether a read can tell when text reaches it: a named font that serves only the codepoints
  /// of a `unicodeRange`. A font named only by its file loads before any read.
  pub fn is_subset(&self) -> bool {
    self.name.as_ref().is_some_and(|name| !name.is_empty())
      && self
        .unicode_range
        .as_ref()
        .is_some_and(|ranges| !ranges.is_empty())
  }

  /// The codepoints the font serves, from `unicodeRange`.
  fn served_ranges(&self) -> impl Iterator<Item = UnicodeRange> + '_ {
    self
      .unicode_range
      .as_ref()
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

impl Font {
  /// `data` registered as `options` describe.
  pub fn new(data: Vec<u8>, options: FontOptions) -> Self {
    Self::Object(FontDetails {
      data: ByteBuf::from(data),
      options,
    })
  }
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
  data: ImageData,
  /// Cache policy for the decoded image. Defaults to `"auto"`.
  cache: Option<ImageCacheMode>,
}

impl ImageSource {
  /// The encoded image `data` fetched from `src`, decoded as `cache` says.
  pub fn fetched(src: &str, data: Vec<u8>, cache: Option<ImageCacheMode>) -> Self {
    Self {
      src: src.into(),
      data: ImageData::Bytes(ByteBuf::from(data)),
      cache,
    }
  }

  /// The `src` nodes reference it with.
  pub fn src(&self) -> &str {
    &self.src
  }

  /// Whether it is an SVG document, whose `text` elements the fonts draw.
  pub fn is_svg(&self) -> bool {
    matches!(&self.data, ImageData::Bytes(bytes) if is_svg_bytes(bytes))
  }
}

/// An image's encoded bytes, or raw RGBA pixels used without decoding.
#[derive(Deserialize)]
#[serde(untagged)]
enum ImageData {
  Pixels(RgbaImage),
  Bytes(ByteBuf),
}

/// Keeps the SVG images a needs pass reads, whose `text` elements the fonts draw.
pub fn retain_svg(images: &mut Option<Vec<ImageSource>>) {
  if let Some(images) = images {
    images.retain(ImageSource::is_svg);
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
pub fn decode_images<'a>(
  cache: &Cache,
  sources: impl IntoIterator<Item = &'a ImageSource>,
) -> HashMap<Arc<str>, DecodedImage> {
  sources
    .into_iter()
    .filter_map(|source| {
      let decoded = match &source.data {
        ImageData::Pixels(pixels) => Ok(pixels.source().clone()),
        ImageData::Bytes(bytes) => cache.decode_image(bytes, source.cache.unwrap_or_default()),
      };

      match decoded {
        Ok(image) => Some((source.src.clone(), image)),
        Err(error) => {
          diagnostics::warn(Warning::ImageDecodeFailed {
            src: Some(source.src.to_string()),
            frame: None,
            error: error.to_string(),
          });

          None
        }
      }
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn served_ranges(json: &str) -> Vec<UnicodeRange> {
    let options: FontOptions = serde_json::from_str(json).unwrap();

    options.served_ranges().collect()
  }

  #[test]
  fn ignores_the_removed_ranges_option() {
    assert_eq!(served_ranges(r#"{ "ranges": [[65, 90]] }"#), []);
    assert_eq!(
      served_ranges(r#"{ "unicodeRange": [[48, 57]], "ranges": [[65, 90]] }"#),
      [UnicodeRange::new(48, 57)]
    );
  }
}

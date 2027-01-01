//! What the pages of one document share while they are drawn.

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::collections::hash_map::Entry;
use takumi_core::{content_key::ContentKey, layout::inline::TextFragment, style::Lang};

#[cfg(feature = "images")]
use crate::paint::RasterizedImages;
#[cfg(all(feature = "svg", feature = "images"))]
use crate::writer::xobject::Form;
use crate::{
  PageRect,
  glyph::{PdfGlyph, Uncovered},
  options::PdfError,
  tags::TagCollector,
  writer::{
    Data,
    text::{Codepoints, Font, Tag},
  },
};

/// Blob identity, collection index, and the variation coordinates the run was shaped at.
type FontKey = (ContentKey, u32, SmallVec<[([u8; 4], u32); 4]>);

/// Writer fonts embedded so far, one per distinct instance.
type FontMap = FxHashMap<FontKey, Font>;

/// What every page of one document shares while it is emitted.
pub(crate) struct DocumentState {
  fonts: FontMap,
  last_static_font: Option<(ContentKey, u32, Font)>,
  pub(crate) glyph_buf: Vec<PdfGlyph>,
  codepoints: FxHashMap<(ContentKey, u32), Codepoints>,
  pub(crate) rects: Option<Vec<PageRect>>,
  /// Present when the document is tagged.
  pub(crate) tags: Option<TagCollector>,
  /// The characters no font drew.
  pub(crate) uncovered: Uncovered,
  /// The first failure worth stopping for, raised once the surface is closed.
  failure: Option<PdfError>,
  /// The document's default language.
  pub(crate) lang: Option<Lang>,
  #[cfg(feature = "images")]
  pub(crate) images: RasterizedImages,
  /// How the document has drawn each SVG picture so far, by its key.
  #[cfg(all(feature = "svg", feature = "images"))]
  pub(crate) pictures: FxHashMap<ContentKey, PictureDraws>,
}

/// How a document has drawn one SVG picture. Approximate: Chromium's PDF output, through Skia's
/// [`SkPDFDevice`](https://github.com/google/skia/blob/main/src/pdf/SkPDFDevice.cpp), shares only
/// raster images and writes a vector drawing again at each draw, where takumi writes a repeated
/// SVG once.
#[cfg(all(feature = "svg", feature = "images"))]
pub(crate) enum PictureDraws {
  /// Drawn once, in place, so a picture the document shows once costs no form XObject.
  Once,
  /// Drawn more than once, each time by invoking this form XObject.
  Shared(Form),
  /// Drawn in place each time, as a soft mask in it would wrap its form in a transparency group,
  /// which blends its marks with each other before the blend mode it is drawn under.
  InPlace,
}

impl DocumentState {
  pub(crate) fn new(
    tagged: bool,
    collect_rects: bool,
    lang: Option<Lang>,
    uncovered: Uncovered,
  ) -> Self {
    Self {
      fonts: FontMap::default(),
      last_static_font: None,
      glyph_buf: Vec::new(),
      codepoints: FxHashMap::default(),
      rects: collect_rects.then(Vec::new),
      tags: tagged.then(TagCollector::default),
      uncovered,
      failure: None,
      lang,
      #[cfg(feature = "images")]
      images: RasterizedImages::default(),
      #[cfg(all(feature = "svg", feature = "images"))]
      pictures: FxHashMap::default(),
    }
  }

  /// Keeps `error` when it is the first.
  pub(crate) fn fail(&mut self, error: PdfError) {
    self.failure.get_or_insert(error);
  }

  /// A writer font for a run's backing blob, instanced at the run's variation
  /// coordinates, sharing the blob's bytes.
  pub(crate) fn cached_font(&mut self, shaped: &TextFragment<'_>) -> Option<Font> {
    let font_id = shaped.font_id();
    let font_index = shaped.font_index;

    if shaped.variations.is_empty()
      && let Some((last_id, last_index, ref font)) = self.last_static_font
      && last_id == font_id
      && last_index == font_index
    {
      return Some(font.clone());
    }

    let key = (
      font_id,
      font_index,
      shaped
        .variations
        .iter()
        .map(|(axis, value)| (*axis, value.to_bits()))
        .collect(),
    );

    let font = match self.fonts.entry(key) {
      Entry::Occupied(entry) => entry.into_mut(),
      Entry::Vacant(entry) => {
        let variations: Vec<(Tag, f32)> = shaped
          .variations
          .iter()
          .map(|(axis, value)| (Tag::new(axis), *value))
          .collect();
        let codepoints = self.codepoints.entry((font_id, font_index)).or_default();
        let font = Font::new_variable(
          Data::from(shaped.font_blob().shared_data()),
          font_id,
          font_index,
          &variations,
          codepoints.clone(),
        )?;

        entry.insert(font)
      }
    }
    .clone();

    if shaped.variations.is_empty() {
      self.last_static_font = Some((font_id, font_index, font.clone()));
    }

    Some(font)
  }

  /// The requested rectangles once every page has succeeded.
  pub(crate) fn finish(self) -> Result<Vec<PageRect>, PdfError> {
    if let Some(error) = self.failure.or_else(|| self.uncovered.into_error()) {
      return Err(error);
    }
    Ok(self.rects.unwrap_or_default())
  }
}

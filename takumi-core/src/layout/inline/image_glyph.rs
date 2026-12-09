//! Grapheme clusters a render draws as images, such as emoji from an image set.
//!
//! This is takumi's own design, not a port. A render maps cluster text to images, and every
//! cluster it maps becomes a text item of its own, the way Blink gives a list marker's symbol an
//! item. The item shapes as spaces as wide as the image at the font size, so line breaking,
//! bidi, and baselines treat it as text, and its run paints the image where its glyphs would go.
//!
//! The alternatives were rejected for these reasons:
//! - Synthesizing a font from the images (`sbix` or `CBDT` with `GSUB` ligatures for sequences)
//!   rasterizes every image to one size, inherits the format's 16-bit glyph and offset limits, and
//!   leaves cluster matching to ligature substitution, which cannot tell a sequence it should
//!   draw whole from one with parts it lacks.
//! - Replacing the clusters with inline `<img>` nodes before layout changes the tree the
//!   stylesheet matches against and loses the text in selection, search, and PDF text.
//!
//! A cluster split across two text items, such as an emoji sequence half inside a `<span>`, is
//! left to the fonts, since no single item holds it.

use std::{mem, ops::Range, sync::Arc};

use icu_segmenter::GraphemeClusterSegmenter;

use crate::{
  context::RenderContext,
  fonts::{font::Font, shaping::shape_result::ShapeResult},
  layout::inline::inline_item::{InlineItem, InlineItemType, InlineItems, split},
  resources::image::ImageSource,
};

/// Splits every grapheme cluster of `text` that `context` draws as an image into a text item of
/// its own, marked as an image glyph.
pub(crate) fn split_image_glyphs(items: &mut InlineItems<'_>, text: &str, context: &RenderContext) {
  if !context.has_glyph_images() {
    return;
  }

  let mut index = 0;

  for Range { start, end } in grapheme_clusters(text) {
    if context.glyph_image(&text[start..end]).is_none() {
      continue;
    }

    while index < items.len() && items[index].end_offset() <= start {
      index += 1;
    }

    let Some(item) = items.get(index) else {
      break;
    };

    if item.item_type != InlineItemType::Text || !item.is_normal_text() || item.end_offset() < end {
      continue;
    }

    if start > item.start_offset() {
      split(items, index, start);
      index += 1;
    }
    if end < items[index].end_offset() {
      split(items, index, end);
    }
    items[index].set_is_image_glyph();
    index += 1;
  }
}

/// The byte range of each grapheme cluster of `text`, in order.
pub(crate) fn grapheme_clusters(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
  let mut boundary = 0;

  GraphemeClusterSegmenter::new()
    .segment_str(text)
    .skip(1)
    .map(move |end| mem::replace(&mut boundary, end)..end)
}

/// A grapheme cluster's image and the context of the text it stands in for, which hosts an SVG
/// image's fonts and current colour as an `<img>`'s box does.
#[derive(Clone)]
pub struct ImageGlyph {
  cluster: Arc<str>,
  image: ImageSource,
  host: RenderContext,
}

impl ImageGlyph {
  pub(crate) fn new(cluster: Arc<str>, image: ImageSource, host: RenderContext) -> Self {
    Self {
      cluster,
      image,
      host,
    }
  }

  /// The grapheme cluster the image stands in for, which keys it among the render's images.
  pub fn cluster(&self) -> &Arc<str> {
    &self.cluster
  }

  /// The image the cluster draws as.
  pub fn image(&self) -> &ImageSource {
    &self.image
  }

  /// The context of the text the image stands in for.
  pub fn host(&self) -> &RenderContext {
    &self.host
  }
}

/// The shape of `item` when it is an image glyph whose image resolves: one space as wide as the
/// image at `font`'s size, standing in for the cluster `start..end` of `text`.
pub(crate) fn shape(
  item: &InlineItem<'_>,
  text: &str,
  font: &Font,
  start: usize,
  end: usize,
) -> Option<ShapeResult> {
  if !item.is_image_glyph() {
    return None;
  }

  let (_, image) = item
    .layout_object?
    .context()
    .glyph_image(&text[start..end])?;

  Some(ShapeResult::create_for_cluster(
    font,
    item.direction(),
    start as u32,
    &text[start..end],
    advance(&image, font.description.fallback.computed_size),
  ))
}

/// How wide `image` draws at `font_size`: one em tall, keeping its aspect ratio.
pub(crate) fn advance(image: &ImageSource, font_size: f32) -> f32 {
  let (width, height) = image.dimensions();

  if height == 0.0 {
    return font_size;
  }

  font_size * width / height
}

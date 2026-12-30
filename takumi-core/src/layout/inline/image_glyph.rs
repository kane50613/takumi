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

use std::{collections::HashMap, mem, ops::Range, sync::Arc};

use serde::Deserialize;

use crate::{
  context::BoxStyle,
  fonts::{font::Font, shaping::shape_result::ShapeResult},
  geometry::{Point, Size},
  layout::{
    inline::inline_item::{InlineItem, InlineItemType, InlineItems},
    node::resolve_image,
  },
  resources::{
    glyph::ResolvedBitmapGlyph,
    image::{ImageError, ImageSource, RenderedImage},
  },
  text::segmenter::grapheme_boundaries,
};

/// Twemoji's inline style for an emoji `<img>`, in ems: `margin: 0 .05em 0 .1em` and
/// `vertical-align: -0.1em`, which `extractEmojis` gave its `<img>` nodes.
/// <https://github.com/jdecked/twemoji#inline-styles>
const MARGIN_LEFT: f32 = 0.1;
const MARGIN_RIGHT: f32 = 0.05;
const VERTICAL_ALIGN: f32 = -0.1;

/// The image `src` each grapheme cluster of a render draws as, resolved as an `<img>`'s `src` is.
#[derive(Clone, Default, Debug, Deserialize)]
#[serde(transparent)]
pub struct GraphemeImages(Arc<HashMap<Arc<str>, Arc<str>>>);

impl<K: Into<Arc<str>>, V: Into<Arc<str>>> FromIterator<(K, V)> for GraphemeImages {
  fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
    Self(Arc::new(
      entries
        .into_iter()
        .map(|(cluster, src)| (cluster.into(), src.into()))
        .collect(),
    ))
  }
}

impl GraphemeImages {
  pub(super) fn is_empty(&self) -> bool {
    self.0.is_empty()
  }
  pub(crate) fn get(&self, cluster: &str) -> Option<&Arc<str>> {
    self.0.get(cluster)
  }

  /// Splits every grapheme cluster of `text` that one normal text item of `items` holds and
  /// `mapped` accepts into a text item of its own, marked as an image glyph.
  pub(crate) fn split(
    &self,
    items: &mut InlineItems<'_>,
    text: &str,
    mapped: impl Fn(&str) -> bool,
  ) {
    if self.0.is_empty() {
      return;
    }

    let clusters: Vec<_> = held_clusters(items, text)
      .filter(|(cluster, _)| mapped(&text[cluster.clone()]))
      .collect();

    if clusters.is_empty() {
      return;
    }

    let capacity = items.len() + 2 * clusters.len();
    let mut source = mem::replace(items, Vec::with_capacity(capacity))
      .into_iter()
      .peekable();
    let mut taken = 0;

    for (Range { start, end }, index) in clusters {
      items.extend(source.by_ref().take(index - taken));
      taken = index;

      let Some(item) = source.peek_mut() else {
        break;
      };

      if start > item.start_offset() {
        items.push(item.split_before(start));
      }

      let mut glyph = if end < item.end_offset() {
        item.split_before(end)
      } else {
        taken += 1;

        let Some(item) = source.next() else {
          break;
        };

        item
      };

      glyph.set_is_image_glyph();
      items.push(glyph);
    }

    items.extend(source);
  }
}

/// Each grapheme cluster of `text` that one normal text item of `items` holds whole, with that
/// item's index, in order. A cluster split across items is no one item's.
pub(crate) fn held_clusters<'a>(
  items: &'a [InlineItem<'_>],
  text: &'a str,
) -> impl Iterator<Item = (Range<usize>, usize)> + 'a {
  let mut boundary = 0;
  let mut index = 0;

  grapheme_boundaries(text).skip(1).filter_map(move |end| {
    let start = mem::replace(&mut boundary, end);

    while items
      .get(index)
      .is_some_and(|item| item.end_offset() <= start)
    {
      index += 1;
    }

    let item = items.get(index)?;

    (item.item_type == InlineItemType::Text
      && item.is_normal_text()
      && item.start_offset() <= start
      && end <= item.end_offset())
    .then_some((start..end, index))
  })
}

/// A grapheme cluster's image and the context of the text it stands in for, which hosts an SVG
/// image's fonts and current colour as an `<img>`'s box does.
#[derive(Clone)]
pub struct ImageGlyph {
  src: Arc<str>,
  image: ImageSource,
  host: BoxStyle,
}

impl ImageGlyph {
  /// The image `host`'s render draws `cluster` as, when it maps it to a `src` that resolves.
  pub(crate) fn of(cluster: &str, host: &BoxStyle) -> Option<Self> {
    let src = host.resources.grapheme_images().get(cluster)?;

    Some(Self {
      src: Arc::clone(src),
      image: resolve_image(src, &host.resources).ok()?,
      host: host.clone(),
    })
  }

  /// The `src` the render maps the cluster to.
  pub fn src(&self) -> &Arc<str> {
    &self.src
  }

  /// The image the cluster draws as.
  pub fn image(&self) -> &ImageSource {
    &self.image
  }

  /// The context of the text the image stands in for.
  pub fn host(&self) -> &BoxStyle {
    &self.host
  }

  /// How far the pen moves past the image and its margins at `font_size`.
  pub(crate) fn advance(&self, font_size: f32) -> f32 {
    font_size * MARGIN_LEFT + self.size(font_size).width + font_size * MARGIN_RIGHT
  }

  /// Where the image draws from the pen on the baseline at `font_size`, and its size.
  pub(crate) fn placement(&self, font_size: f32) -> (Point<f32>, Size<f32>) {
    let size = self.size(font_size);
    let origin = Point {
      x: font_size * MARGIN_LEFT,
      y: -font_size * VERTICAL_ALIGN - size.height,
    };

    (origin, size)
  }

  /// The image's size at `font_size`: one em tall, keeping its aspect ratio.
  fn size(&self, font_size: f32) -> Size<f32> {
    let (width, height) = self.image.dimensions();
    let width = if height == 0.0 {
      font_size
    } else {
      font_size * width / height
    };

    Size {
      width,
      height: font_size,
    }
  }

  /// The image decoded at `width` by `height` pixels as a bitmap glyph stretched over `size`, or
  /// `None` when it draws nothing at that size. An SVG needs the backend's rasterizer instead.
  pub fn bitmap(
    &self,
    size: Size<f32>,
    width: u32,
    height: u32,
  ) -> Result<Option<ResolvedBitmapGlyph>, ImageError> {
    if !self.image.is_drawable_at(width, height) {
      return Ok(None);
    }

    let (RenderedImage::Rasterized(source) | RenderedImage::Sampled { source, .. }) =
      self.image.render_in_context(width, height, &self.host)?;

    Ok(Some(ResolvedBitmapGlyph::stretched(
      source,
      size.width,
      size.height,
    )))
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

  let glyph = ImageGlyph::of(&text[start..end], item.layout_object?.context())?;

  let width = glyph.advance(font.description.fallback.computed_size);

  Some(ShapeResult::of_spaces(
    font.primary_font().cloned(),
    item.direction(),
    start..end,
    [(start, width)],
  ))
}

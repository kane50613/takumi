use std::{collections::HashMap, sync::Arc};

use serde::{Deserialize, Serialize};
use typed_builder::TypedBuilder;

use crate::{
  Cache, Fonts,
  context::{BoxStyle, RenderResources},
  diagnostics::Warnings,
  layout::{inline::GraphemeImages, node::Node, tree::Boxes},
  resources::image::ImageSource,
  style::{ComputedStyle, FontFamily, Lang, SizingContext, StyleSheet},
  timeline::TimedCull,
  viewport::Viewport,
};

/// Gradient dithering for static image exports and raw buffers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum DitheringAlgorithm {
  /// Disable gradient dithering.
  #[default]
  None,
  /// Dither gradient fills with an ordered 8x8 Bayer pattern.
  OrderedBayer,
  /// Alias of [`Self::OrderedBayer`]: the whole-image error-diffusion pass it
  /// once named reduced every pixel to 128 levels and is gone.
  #[deprecated(note = "alias of OrderedBayer; the whole-image pass is gone")]
  FloydSteinberg,
}

/// A document and what it renders with, built with [`RenderOptions::builder`]. Every output takes
/// the same options.
#[derive(Clone, TypedBuilder)]
#[non_exhaustive]
pub struct RenderOptions<'g> {
  /// The viewport to render the node in, the size of its content unless set.
  #[builder(default)]
  pub viewport: Viewport,
  /// The font context.
  pub fonts: &'g Fonts,
  /// The node to render.
  pub node: Node,
  /// Whether to draw debug borders, which only raster output has.
  #[builder(default)]
  pub draw_debug_border: bool,
  /// Pre-decoded images keyed by `src`, resolved when a node references that URL.
  #[builder(default, setter(transform = |images: HashMap<Arc<str>, ImageSource>| Arc::new(images)))]
  pub images: Arc<HashMap<Arc<str>, ImageSource>>,
  /// The image `src` each grapheme cluster draws as.
  #[builder(default)]
  pub grapheme_images: GraphemeImages,
  /// What the render keeps for the renders after it, [`Cache::shared`] unless it has its own.
  #[builder(
    via_mutators(init = Cache::shared()),
    mutators(
      /// Keeps what the render reuses in `cache` instead of [`Cache::shared`].
      pub fn cache(&mut self, cache: Cache) {
        self.cache = cache;
      }
    )
  )]
  pub cache: Cache,
  /// CSS stylesheets to apply before layout.
  #[builder(default)]
  pub stylesheet: Arc<StyleSheet>,
  /// Global animation time in milliseconds.
  #[builder(default)]
  pub time_ms: u64,
  /// Dithers gradient fills before they quantize to 8-bit, which only raster output does.
  #[builder(default)]
  pub dithering: DitheringAlgorithm,
  /// Per-render font fallback chain (family names in order). `None` uses all
  /// registered families in registration order.
  #[builder(default)]
  pub font_families: Option<FontFamily>,
  /// Default BCP-47 language tag applied to the root, inherited by nodes without
  /// their own `lang`. Drives locale-aware shaping and line-breaking.
  #[builder(default)]
  pub lang: Option<Lang>,
  /// What the render warns of. Clones of the options share the list.
  #[builder(default, setter(skip))]
  pub warnings: Warnings,
}

impl<'g> RenderOptions<'g> {
  /// `node` drawn with `fonts`, every other option at its default.
  pub fn new(fonts: &'g Fonts, node: Node) -> Self {
    Self::builder().fonts(fonts).node(node).build()
  }

  /// The viewport.
  #[deprecated(note = "read the field `viewport`")]
  pub fn viewport(&self) -> &Viewport {
    &self.viewport
  }

  /// The root node.
  #[deprecated(note = "read the field `node`")]
  pub fn node(&self) -> &Node {
    &self.node
  }

  /// The font context.
  #[deprecated(note = "read the field `fonts`")]
  pub fn fonts(&self) -> &'g Fonts {
    self.fonts
  }

  /// The CSS applied before layout.
  #[deprecated(note = "read the field `stylesheet`")]
  pub fn stylesheet(&self) -> &Arc<StyleSheet> {
    &self.stylesheet
  }

  /// The pre-decoded images by `src`.
  #[deprecated(note = "read the field `images`")]
  pub fn images(&self) -> &HashMap<Arc<str>, ImageSource> {
    &self.images
  }

  /// The image `src` each grapheme cluster draws as.
  #[deprecated(note = "read the field `grapheme_images`")]
  pub fn grapheme_images(&self) -> &GraphemeImages {
    &self.grapheme_images
  }

  /// The style a tree laid out in `viewport` under these options inherits from.
  #[doc(hidden)]
  pub fn root_style(&self, viewport: Viewport) -> BoxStyle {
    self.warnings.replay(self.stylesheet.warnings());
    BoxStyle::root(
      RenderResources::builder()
        .warnings(self.warnings.clone())
        .fonts(
          self
            .fonts
            .snapshot_with_fallbacks(self.font_families.as_ref()),
        )
        .images(Arc::clone(&self.images))
        .grapheme_images(self.grapheme_images.clone())
        .cache(self.cache.clone())
        .stylesheet(Arc::clone(&self.stylesheet))
        .time_ms(self.time_ms)
        .draw_debug_border(self.draw_debug_border)
        .dither_gradients(self.dithering != DitheringAlgorithm::None)
        .build(),
      SizingContext::builder().viewport(viewport).build(),
    )
    .with_style(ComputedStyle::root(self.lang, self.font_families.clone()))
  }

  /// The styled tree of the node.
  #[doc(hidden)]
  pub fn into_render_tree(self) -> Boxes {
    Boxes::from_node(&self.root_style(self.viewport), self.node)
  }

  /// The styled tree without timed-subtree culling, so resource discovery and timeline inspection
  /// see every scene.
  #[doc(hidden)]
  #[inline(always)]
  pub fn into_unculled_render_tree(self) -> Boxes {
    TimedCull::into_unculled_render_tree(self)
  }
}

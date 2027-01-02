//! A paint document: what the backends paint for a node tree, in device pixels, recorded instead
//! of drawn.

mod document;
mod fonts;
mod paints;
mod record;
mod runs;
mod walk;

use std::sync::Arc;

use rustc_hash::FxHashMap;

pub use self::document::*;
use crate::{
  RenderOptions,
  error::Result,
  geometry::{Point, Size},
  layout::{needs::RenderNeeds, omissions},
  path_data::path_data,
  resources::{font::FontBlob, glyph::ResolvedGlyph},
  scene::Scene,
  style::Affine,
};

/// Every glyph of one run, by its index in the run, with `None` where the run's colour does not fill it.
type RunOutline = Box<[Option<(Arc<ResolvedGlyph>, Point<f32>)>]>;

/// A painted document, the font files its runs use, and its runs' glyph outlines.
pub struct PaintTree {
  /// The document.
  pub document: PaintDocument,
  fonts: Vec<FontBlob>,
  outlines: FxHashMap<usize, Box<[RunOutline]>>,
}

impl PaintTree {
  /// The file of the document's font at `index`.
  pub fn font_data(&self, index: usize) -> Option<&[u8]> {
    self.fonts.get(index).map(FontBlob::data)
  }

  /// Each glyph outline of run `run` as SVG path data, `None` for one the run's colour does not fill.
  pub fn run_outlines(&self, node: usize, run: usize) -> Option<Vec<Option<String>>> {
    Some(
      self
        .outlines
        .get(&node)?
        .get(run)?
        .iter()
        .map(|glyph| {
          let (glyph, offset) = glyph.as_ref()?;
          match glyph.as_ref() {
            ResolvedGlyph::Outline(outline) => Some(path_data(
              outline.paths(),
              Affine::translation(offset.x, offset.y),
            )),
            ResolvedGlyph::Bitmap(_) => None,
          }
        })
        .collect(),
    )
  }
}

/// What `options.node` needs fetched before it paints; see [`Boxes::needs`].
pub fn paint_tree_needs(options: RenderOptions<'_>) -> RenderNeeds {
  options.into_unculled_render_tree().needs()
}

/// Lays out `options.node` and records what painting it would draw.
pub fn paint_tree(options: RenderOptions<'_>) -> Result<PaintTree> {
  let viewport = options.viewport;
  let boxes = options.into_render_tree();

  omissions::report(&boxes);

  let scene = Scene::lay_out(boxes, viewport, false)?;

  paint_scene(&scene)
}

/// Records what painting a laid-out `scene` would draw.
pub fn paint_scene(scene: &Scene) -> Result<PaintTree> {
  let Size { width, height } = scene.size;
  let walker = walk::Walker::record(scene)?;

  let (fonts, data) = walker.fonts.finish();

  Ok(PaintTree {
    document: PaintDocument {
      width,
      height,
      nodes: walker.nodes,
      fonts,
      steps: walker.steps,
      unpainted: Unpainted::under(&scene.boxes),
      ignored_declarations: scene.boxes.ignored_declarations(),
    },
    fonts: data,
    outlines: walker.outlines,
  })
}

#[cfg(all(test, feature = "fragmentation"))]
mod tests {
  use std::sync::Arc;

  use super::*;
  use crate::{
    context::{BoxStyle, RenderResources},
    layout::{node::Node, page_sizes::PageSizer, tree::Boxes},
    resources::font::Fonts,
    scene::PagedScene,
    style::{SizingContext, StyleSheet},
    viewport::Viewport,
  };

  #[test]
  fn collapsed_table_resuming_at_block_end_paints_continuation_page() {
    let cell = Node::container([Node::container([
      Node::container([]).with_class_name("item"),
      Node::container([]).with_class_name("item"),
    ])
    .with_class_name("clip")])
    .with_class_name("td");
    let root = Node::container([
      Node::container([Node::container([cell]).with_class_name("tr")]).with_class_name("tbody"),
    ])
    .with_class_name("table");
    let css = ".table { display: table; border-collapse: collapse }
               .tbody { display: table-row-group }
               .tr { display: table-row }
               .td { display: table-cell; border: 2px solid black }
               .clip { display: block; height: 40px }
               .item { display: block; height: 70px }";
    let style = BoxStyle::root(
      RenderResources::builder()
        .fonts(Fonts::default().snapshot())
        .stylesheet(Arc::new(StyleSheet::parse(css).expect("stylesheet parses")))
        .build(),
      SizingContext::builder()
        .viewport(Viewport::new((400, 100)))
        .build(),
    );
    let boxes = Boxes::from_node(&style, root);
    let paged = PagedScene::lay_out(
      boxes,
      PageSizer::uniform(Size::new(400.0, 100.0)),
      usize::MAX,
      false,
    )
    .expect("pages lay out");
    assert!(paged.page_count() >= 2);
    walk::Walker::record(&paged.into_scene()).expect("collapsed borders paint");
  }
}

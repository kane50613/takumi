//! A paint document: what the backends paint for a node tree, in device pixels, recorded instead
//! of drawn.

mod document;
mod fonts;
mod outlines;
mod paints;
mod record;
mod runs;
mod walk;

use crate::resources::font::FontBlob;

pub use self::document::*;
use self::outlines::Outlines;
use crate::{
  RenderOptions,
  diagnostics::Warnings,
  error::Result,
  geometry::Size,
  layout::{needs::RenderNeeds, omissions},
  scene::Scene,
};

/// A painted document, the font files its runs use, and its runs' glyph outlines.
pub struct PaintTree {
  /// The document.
  pub document: PaintDocument,
  fonts: Vec<FontBlob>,
  outlines: Outlines,
}

impl PaintTree {
  /// The file of the document's font at `index`.
  pub fn font_data(&self, index: usize) -> Option<&[u8]> {
    self.fonts.get(index).map(FontBlob::data)
  }

  /// Each glyph outline of run `run` as SVG path data, `None` for one the run's colour does not fill.
  pub fn run_outlines(&self, node: usize, run: usize) -> Option<Vec<Option<String>>> {
    self.outlines.path_data(node, run)
  }
}

/// What `options.node` needs fetched before it paints; see [`Boxes::needs`].
pub fn paint_tree_needs(options: RenderOptions<'_>, warnings: &Warnings) -> RenderNeeds {
  options.into_render_tree(warnings).needs()
}

/// Lays out `options.node` and records what painting it would draw.
pub fn paint_tree(options: RenderOptions<'_>, warnings: &Warnings) -> Result<PaintTree> {
  let viewport = options.viewport;
  let boxes = options.into_render_tree(warnings);

  omissions::report(&boxes);

  let scene = Scene::lay_out(boxes, viewport, false)?;
  let Size { width, height } = scene.size;
  let walker = walk::Walker::record(&scene)?;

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

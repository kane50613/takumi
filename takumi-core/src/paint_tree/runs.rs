//! A laid-out run's text and glyphs, as the document describes them.

use std::sync::Arc;

use super::outlines::{OutlineGlyph, RunOutline};
use crate::{
  geometry::{ComputedLayout, PathCommand, Point},
  layout::inline::TextFragment,
  resources::glyph::{ColorBudget, ResolvedBitmapGlyph, ResolvedGlyph},
  style::{Affine, Color},
};

/// Whether `c` is a bidi mark layout inserts rather than text the document holds.
fn is_bidi_mark(c: char) -> bool {
  matches!(c, '\u{200E}' | '\u{200F}')
}

/// How one glyph of a run paints.
pub(super) enum GlyphPaint<'g> {
  /// An outline filled with the run's colour, stroked by `embolden` for faux bold.
  Outline {
    /// The outline.
    paths: &'g [PathCommand],
    /// The faux-bold stroke width.
    embolden: Option<f32>,
  },
  /// Colour font layers, bottom first.
  Layers(Vec<(Color, &'g [PathCommand])>),
  /// An embedded bitmap, such as colour emoji.
  Bitmap(&'g ResolvedBitmapGlyph),
}

/// A glyph of a run and where it sits.
pub(super) struct PlacedGlyph<'g> {
  /// The glyph.
  pub(super) glyph: &'g Arc<ResolvedGlyph>,
  /// Maps the glyph's own space into the block's border box, the line's `text-fit` scale included.
  pub(super) transform: Affine,
  /// The glyph's origin from the run's baseline start, before the line's scale.
  pub(super) offset: Point<f32>,
  /// How it paints.
  pub(super) paint: GlyphPaint<'g>,
}

impl TextFragment<'_> {
  /// The start of the run's baseline in the border box of the block at `layout`, before the
  /// line's `text-fit` scale.
  pub(super) fn origin(&self, layout: ComputedLayout) -> Point<f32> {
    let glyph_offset = layout.content_box_offset();

    Point {
      x: glyph_offset.x + self.offset,
      y: glyph_offset.y + self.baseline,
    }
  }

  /// The run's glyphs in the block at `layout`, in order.
  pub(super) fn placed_glyphs(
    &self,
    layout: ComputedLayout,
  ) -> impl Iterator<Item = PlacedGlyph<'_>> {
    self.each_glyph(layout).flatten()
  }

  /// Every glyph of the run in the block at `layout`, in order, `None` for one that did not
  /// resolve.
  fn each_glyph(&self, layout: ComputedLayout) -> impl Iterator<Item = Option<PlacedGlyph<'_>>> {
    let run_transform = self.transform(Affine::IDENTITY);
    let glyph_offset = layout.content_box_offset();
    let budget = ColorBudget::default();

    self.glyphs().map(move |glyph| {
      let resolved = self.resolved_glyph(glyph.id)?;
      let paint = match resolved.as_ref() {
        ResolvedGlyph::Outline(outline) => {
          let layers = self.resolve_color_layers(outline, self.style.color, &budget);

          if layers.is_empty() {
            GlyphPaint::Outline {
              paths: outline.paths(),
              embolden: outline.embolden().filter(|embolden| *embolden > 0.0),
            }
          } else {
            GlyphPaint::Layers(layers)
          }
        }
        ResolvedGlyph::Bitmap(bitmap) => GlyphPaint::Bitmap(bitmap),
      };

      Some(PlacedGlyph {
        glyph: resolved,
        transform: run_transform
          * Affine::translation(glyph_offset.x + glyph.x, glyph_offset.y + glyph.y),
        offset: Point {
          x: glyph.x - self.offset,
          y: glyph.y - self.baseline,
        },
        paint,
      })
    })
  }

  /// The glyphs the run's colour fills, one entry per glyph of the run.
  pub(super) fn outline(&self, layout: ComputedLayout) -> RunOutline {
    self
      .each_glyph(layout)
      .map(|placed| {
        let placed = placed?;

        matches!(placed.paint, GlyphPaint::Outline { .. }).then(|| OutlineGlyph {
          glyph: Arc::clone(placed.glyph),
          offset: placed.offset,
        })
      })
      .collect()
  }

  /// The faux-bold stroke width the run's outlines take.
  pub(super) fn embolden(&self, layout: ComputedLayout) -> Option<f32> {
    self
      .placed_glyphs(layout)
      .find_map(|glyph| match glyph.paint {
        GlyphPaint::Outline { embolden, .. } => embolden,
        _ => None,
      })
  }

  /// The element owning this text, excluding the formatting context itself.
  pub(super) fn element(&self) -> Option<usize> {
    self
      .text_node()?
      .source_order()
      .filter(|_| !self.node.is_untagged_text())
      .or_else(|| {
        self
          .block
          .inline_ancestors_up(self.owner)
          .next()?
          .source_order()
      })
  }

  /// The run's text without generated hyphens or the bidi marks layout inserts.
  pub(super) fn painted_text(&self) -> String {
    self
      .painted_slice()
      .chars()
      .filter(|c| !is_bidi_mark(*c))
      .collect()
  }

  /// Where each glyph's cluster starts in [`Self::painted_text`], in UTF-16 code units; every glyph outside the source slice is `None`.
  pub(super) fn glyph_clusters(&self) -> Vec<Option<u32>> {
    let slice = self.painted_slice();
    let mut units = vec![None; slice.len()];
    let mut count = 0;

    for (offset, c) in slice.char_indices() {
      units[offset] = Some(count);
      if !is_bidi_mark(c) {
        count += c.len_utf16() as u32;
      }
    }

    self
      .clusters()
      .map(|cluster| units.get(cluster.start).copied().flatten())
      .collect()
  }

  fn painted_slice(&self) -> &str {
    if self.is_generated() && self.has_text_owner {
      ""
    } else {
      self.text()
    }
  }
}

#[cfg(test)]
mod tests {
  use crate::{
    geometry::{AvailableSpace, Point, Size},
    layout::{
      inline::testing::render_tree,
      node::Node,
      tree::{BoxId, LayoutResults},
    },
  };

  #[test]
  fn a_generated_hyphen_has_no_source_cluster() {
    let block = render_tree(
      [Node::text("ab\u{ad}cdef")],
      ".container { width: 18px; hyphenate-character: '-' }",
    );
    let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
    let items = results.fragment_items(BoxId::ROOT, 0).unwrap();
    let hyphen = items
      .runs(block.root(), Point::ZERO)
      .find(|run| run.text() == "-")
      .expect("line ends with a generated hyphen");
    assert_eq!(hyphen.painted_text(), "");
    assert_eq!(hyphen.glyph_clusters(), [None]);
  }

  #[test]
  fn a_generated_ellipsis_keeps_its_painted_text_and_cluster() {
    let block = render_tree(
      [Node::text("Hello world long text")],
      ".container { width: 65px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis }",
    );
    let results = LayoutResults::compute_document(&block, Size::all(AvailableSpace::MaxContent));
    let items = results.fragment_items(BoxId::ROOT, 0).unwrap();
    let ellipsis = items
      .runs(block.root(), Point::ZERO)
      .find(|run| run.text_node().is_none())
      .expect("line ends with a generated ellipsis");
    assert_eq!(ellipsis.painted_text(), "\u{2026}");
    assert_eq!(ellipsis.glyph_clusters(), [Some(0)]);
  }
}

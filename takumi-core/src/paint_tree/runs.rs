//! A laid-out run's text and glyphs, as the document describes them.

use std::{ops::Range, sync::Arc};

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

  /// The run's text without the bidi marks layout inserts.
  pub(super) fn text(&self) -> String {
    let (_, slice) = self.text_slice();

    slice.chars().filter(|c| !is_bidi_mark(*c)).collect()
  }

  /// Where each glyph's cluster starts in [`Self::text`], in UTF-16 code units; every glyph outside the source slice is `None`.
  pub(super) fn glyph_clusters(&self) -> Vec<Option<u32>> {
    let clusters = self.clusters();

    let (start, slice) = self.text_slice();
    let mut units = vec![None; slice.len()];
    let mut count = 0;

    for (offset, c) in slice.char_indices() {
      units[offset] = Some(count);
      if !is_bidi_mark(c) {
        count += c.len_utf16() as u32;
      }
    }

    clusters
      .into_iter()
      .map(|cluster| {
        let offset = cluster.start.checked_sub(start)?;

        units.get(offset).copied().flatten()
      })
      .collect()
  }

  /// The run's slice of `text` and the byte offset it starts at.
  fn text_slice(&self) -> (usize, &str) {
    let text = self.items.text();
    let Range { start, end } = self.text_range.clone();
    if start >= self.items.generated_text_start && self.has_text_owner {
      return (start, "");
    }
    let end = end.min(text.len());
    let start = text.ceil_char_boundary(start.min(end));
    let end = text.floor_char_boundary(end);

    (start, &text[start..end])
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
      .find(|run| &items.text()[run.text_range.clone()] == "-")
      .expect("line ends with a generated hyphen");
    assert_eq!(hyphen.text(), "");
    assert_eq!(hyphen.glyph_clusters(), [None]);
  }
}
